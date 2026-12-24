//! Calling the deploy command, and replacing a running service around it.

use super::attempt::{Attempt, Called, InHand, call};
use super::{Deployment, NOT_YET};
use provable_effect::service::{self, Away};
use provable_judgement::{MayDeploy, MayNotStop, judge_going_back, judge_putting_back};
use provable_steps::transaction::End;
use std::time::Instant;

/// Call the deploy command with what it was judged that it may deploy, and only that: a
/// second call needs a second judgement.
fn deploy(attempt: &Attempt, turn: &InHand, wanted: &Deployment, may: MayDeploy) -> Called {
    let judged = Deployment {
        path: may.path().to_owned(),
        ..wanted.clone()
    };
    call(attempt, Some(turn), &wanted.command, &judged, may.approved())
}

/// Call the deploy command, and for a deployment that names a service of the machine, do
/// what replacing a running service takes around it, as `proofs/service.lean` states it:
/// hold the service's turn; stop it; run the command while nothing runs; start it; ask its
/// health. What the command says is its own; what provable did around it is said after, in
/// lines that begin `provable:`.
///
/// - The service will not stop: the command is not called, and nothing was changed.
/// - The command does not succeed (it failed, is not ready yet, or holds): the service is
///   started again as it was. An install replaces the copy whole or not at all.
/// - The command succeeds and the service does not come back healthy: that is a failure,
///   and the path that was deployed before is put back the same way, so that what runs is
///   the version that last did.
///
/// The command holds the deployment's turn (`own`), or the service's when there is one: a
/// later run of the deployment waits for that too.
pub(super) fn replace(
    attempt: &Attempt,
    own: &InHand,
    wanted: &Deployment,
    may_deploy: MayDeploy,
    before: Option<&str>,
) -> Called {
    let Some(name) = &wanted.service else {
        return deploy(attempt, own, wanted, may_deploy);
    };
    // What became of the service at each part, among the attempt's events as it happens.
    let service_said = |phase: &str, more: serde_json::Value| {
        let mut event = serde_json::json!({ "kind": "service", "service": name, "phase": phase });
        if let (Some(event), Some(more)) = (event.as_object_mut(), more.as_object()) {
            event.extend(more.clone());
        }
        attempt.say(event);
    };
    let became = |phase: &str, began: Instant, result: &Result<(), String>| {
        service_said(
            phase,
            serde_json::json!({
                "ok": result.is_ok(),
                "seconds": began.elapsed().as_secs_f64(),
                "why": result.as_ref().err(),
            }),
        )
    };
    let refused = |why: String| Called::refused(1, &why);
    let service = match service::registered(name) {
        Ok(Some(service)) => service,
        Ok(None) => {
            return refused(format!(
                "this machine declares no service {name:?}, which the deployment replaces"
            ));
        }
        Err(why) => return refused(why),
    };
    // A wait for the service's turn is said while it lasts, with who holds it.
    let mut waiting = |holder: Option<&service::Holder>| {
        attempt.say(serde_json::json!({
            "kind": "wait",
            "check": attempt.step,
            "for": "service",
            "service": name,
            "holder": holder,
        }))
    };
    let turn = match service::locked(&service.label, &format!("deployment {}", wanted.name), &mut waiting) {
        Ok(turn) => InHand(turn),
        Err(why) => return refused(why),
    };
    // What was cut short is settled first. That it cannot be is no reason not to deploy: a
    // service that does not start may be what the deployment puts right.
    match service::settle(&service, &format!("deployment {}", wanted.name)) {
        Ok(None) => {}
        Ok(Some(settled)) => service_said("settled", serde_json::json!({ "said": settled.to_string() })),
        Err(why) => service_said("settled", serde_json::json!({ "ok": false, "why": why })),
    }
    // What a stop would cut short is asked while the service still runs: not now is the
    // command's own "not yet", with nothing touched, and it is tried again as that is.
    let may = service.may_stop();
    service_said(
        "may_stop",
        match &may {
            Ok(_) => serde_json::json!({ "answer": "yes" }),
            Err(MayNotStop::NotNow(said)) => serde_json::json!({ "answer": "not_now", "said": said }),
            Err(MayNotStop::Unknown(why)) => serde_json::json!({ "answer": "unknown", "why": why }),
        },
    );
    let may = match may {
        Ok(may) => may,
        Err(MayNotStop::NotNow(said)) => {
            return Called::refused(
                NOT_YET,
                &format!("the service {name} may not be stopped now, so nothing was replaced: {said}"),
            );
        }
        Err(MayNotStop::Unknown(why)) => {
            return refused(format!(
                "whether the service {name} may be stopped now could not be told, so nothing was replaced: {why}"
            ));
        }
    };
    // How long each part took, said with what became of it: a transition's time is the
    // service's time away, and where it went is not to be measured from outside.
    let took = std::cell::RefCell::new(Vec::<String>::new());
    let timed = |part: &str, began: std::time::Instant| {
        took.borrow_mut()
            .push(format!("{part} {:.1}s", began.elapsed().as_secs_f64()));
    };
    // On record before the service is touched, so that a run killed from here on is settled
    // by the next: this deployment's own, or whoever has the turn before it.
    let open = match service::transactions(name)
        .and_then(|on| on.begin(service::REPLACED, &format!("deployment {}", wanted.name)))
    {
        Ok(open) => open,
        Err(why) => {
            return refused(format!(
                "the service {name} was not stopped, since that could not be recorded: {why}"
            ));
        }
    };
    // How it ended, once that was seen. A service that is not back yet leaves it open, and
    // the next run starts it.
    let ended = |back: Result<End, &Away>, said: String| {
        let end = match back {
            Ok(end) => end,
            Err(Away::Unhealthy(_)) => End::Uncertain,
            Err(Away::NotStarted(_)) => return,
        };
        if let Err(why) = open.end(end, &said, None) {
            eprintln!("provable: how the service {name} was left could not be recorded: {why}");
        }
    };
    let began = std::time::Instant::now();
    let stopped = service.stopped(may);
    timed("stop", began);
    became("stopped", began, &stopped);
    if let Err(why) = stopped {
        // It may be half stopped.
        let now = service::runs_again(&service);
        let seen = now.as_ref().map_or_else(Away::to_string, |seen| (*seen).to_owned());
        ended(
            now.as_ref().map(|_| End::Undone),
            format!("it could not be stopped, so nothing was replaced; {seen}"),
        );
        return refused(format!(
            "the service {name} could not be stopped, so nothing was replaced: {why}; now {seen}"
        ));
    }
    let began = std::time::Instant::now();
    let mut called = deploy(attempt, &turn, wanted, may_deploy);
    timed("command", began);
    let say = |called: &mut Called, line: String| called.output.push_str(&format!("provable: {line}\n"));
    // Started and asked its health: what is wrong with it, when something is.
    let back_up = |service: &service::Registered| {
        let began = std::time::Instant::now();
        let started = service.started();
        timed("start", began);
        became("started", began, &started);
        started.map_err(Away::NotStarted).and_then(|()| {
            let began = std::time::Instant::now();
            let healthy = service::healthy(service, true);
            timed("health", began);
            became("health", began, &healthy);
            healthy.map_err(Away::Unhealthy)
        })
    };
    let times = || format!(" ({})", took.borrow().join(", "));
    if called.exit != Some(0) || called.stopped.is_some() {
        // Nothing was replaced: it runs again as it was.
        let back = back_up(&service);
        ended(
            back.as_ref().map(|()| End::Undone),
            match &back {
                Ok(()) => "the command did not succeed; it runs again as it was".to_owned(),
                Err(why) => format!("the command did not succeed; {why}"),
            },
        );
        match back {
            Ok(()) => say(
                &mut called,
                format!("the service {name} runs again as it was{}", times()),
            ),
            Err(why) => say(
                &mut called,
                format!("the service {name} did not come back as it was: {why}{}", times()),
            ),
        }
        return called;
    }
    let Err(unhealthy) = back_up(&service) else {
        ended(Ok(End::Kept), format!("it runs {}, and is healthy", wanted.path));
        say(
            &mut called,
            format!("the service {name} runs the new version, and is healthy{}", times()),
        );
        return called;
    };
    called.exit = Some(1);
    say(
        &mut called,
        format!("the service {name} did not come back healthy on the new version: {unhealthy}"),
    );
    // Back to what was deployed before, the same way.
    match judge_putting_back(before, &wanted.path) {
        None => {
            say(&mut called, "nothing was deployed before to go back to".to_owned());
            ended(
                Err(&unhealthy),
                format!("it was replaced by {}; {unhealthy}", wanted.path),
            );
        }
        Some(may_put_back) => {
            let before = may_put_back.path().to_owned();
            let began = Instant::now();
            let stopped = match judge_going_back(name, Err(&unhealthy.to_string())) {
                Ok(may) => service.stopped(may),
                Err(MayNotStop::NotNow(why) | MayNotStop::Unknown(why)) => Err(why),
            };
            let went = stopped.map_err(Away::NotStarted).and_then(|()| {
                let again = deploy(attempt, &turn, wanted, may_put_back);
                match again.exit {
                    Some(0) => back_up(&service),
                    status => Err(Away::NotStarted(format!(
                        "the command for {before} ended with {status:?}"
                    ))),
                }
            });
            became("went_back", began, &went.clone().map_err(|why| why.to_string()));
            ended(
                went.as_ref().map(|()| End::Undone),
                match &went {
                    Ok(()) => format!("{} was not healthy; it runs {before} again", wanted.path),
                    Err(why) => format!("{} was not healthy, nor {before} after it: {why}", wanted.path),
                },
            );
            match went {
                Ok(()) => say(&mut called, format!("it went back to {before}, which is healthy")),
                Err(why) => say(&mut called, format!("it could not go back to {before}: {why}")),
            }
        }
    }
    called
}
