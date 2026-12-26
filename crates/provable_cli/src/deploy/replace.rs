//! Calling the deploy command, and replacing a running service around it.

use super::attempt::{Attempt, Called, call};
use super::{Deployment, NOT_YET};
use provable_effect::service::{self, Away, Registered};
use provable_judgement::{MayDeploy, MayNotStop, MayStop, judge_going_back, judge_putting_back};
use provable_steps::attempt::Effect;
use provable_steps::held::Held;
use provable_steps::service::Open;
use std::cell::RefCell;
use std::time::Instant;

/// Call the deploy command with what it was judged that it may deploy, and only that: a
/// second call needs a second judgement.
fn deploy(attempt: &Attempt, turn: &Held, wanted: &Deployment, may: MayDeploy) -> Called {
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
    own: &Held,
    wanted: &Deployment,
    may_deploy: MayDeploy,
    before: Option<&str>,
) -> Called {
    let Some(name) = &wanted.service else {
        return deploy(attempt, own, wanted, may_deploy);
    };
    let around = Around {
        attempt,
        wanted,
        name,
        took: RefCell::default(),
    };
    let (service, turn, open) = match around.stopped() {
        Ok(stopped) => stopped,
        Err((exit, why)) => return Called::refused(exit, &why),
    };
    let began = Instant::now();
    let mut called = deploy(attempt, &turn, wanted, may_deploy);
    around.timed("command", began);
    if called.exit != Some(0) || called.stopped.is_some() {
        around.runs_as_it_was(&service, open, &mut called);
        return called;
    }
    let Err(unhealthy) = around.back_up(&service) else {
        ended(
            open,
            name,
            Ok(Effect::Kept),
            format!("it runs {}, and is healthy", wanted.path),
        );
        let line = format!(
            "the service {name} runs the new version, and is healthy{}",
            around.times()
        );
        say(&mut called, &line);
        return called;
    };
    called.exit = Some(1);
    let line = format!("the service {name} did not come back healthy on the new version: {unhealthy}");
    say(&mut called, &line);
    // Back to what was deployed before, the same way.
    match judge_putting_back(before, &wanted.path) {
        None => {
            say(&mut called, "nothing was deployed before to go back to");
            let said = format!("it was replaced by {}; {unhealthy}", wanted.path);
            ended(open, name, Err(&unhealthy), said);
        }
        Some(may) => around.goes_back(&service, &turn, open, &unhealthy, may, &mut called),
    }
    called
}

/// Add what provable did around the command to what the command said.
fn say(called: &mut Called, line: &str) {
    called.output.push_str(&format!("provable: {line}\n"));
}

/// Record how the replacement ended, once that was seen. A service that is not back yet
/// leaves it open, and the next run starts it.
fn ended(open: Open, name: &str, back: Result<Effect, &Away>, said: String) {
    let effect = match back {
        Ok(end) => end,
        Err(Away::Unhealthy(_)) => Effect::Uncertain,
        Err(Away::NotStarted(_)) => return,
    };
    if let Err(why) = open.done(effect, &said, None) {
        eprintln!("provable: how the service {name} was left could not be recorded: {why}");
    }
}

/// The exit status and the words of a replacement that called no command.
type Refused = (i32, String);

/// What is done around the command of a deployment that replaces the service `name`.
struct Around<'a> {
    attempt: &'a Attempt,
    wanted: &'a Deployment,
    name: &'a str,
    /// How long each part took, said with what became of it: a transition's time is the
    /// service's time away, and where it went is not to be measured from outside.
    took: RefCell<Vec<String>>,
}

impl Around<'_> {
    /// What became of the service at one part, among the attempt's events as it happens.
    fn said(&self, phase: &str, more: serde_json::Value) {
        let mut event = serde_json::json!({ "kind": "service", "service": self.name, "phase": phase });
        if let (Some(event), Some(more)) = (event.as_object_mut(), more.as_object()) {
            event.extend(more.clone());
        }
        self.attempt.say(event);
    }

    fn became(&self, phase: &str, began: Instant, result: &Result<(), String>) {
        self.said(
            phase,
            serde_json::json!({
                "ok": result.is_ok(),
                "seconds": began.elapsed().as_secs_f64(),
                "why": result.as_ref().err(),
            }),
        )
    }

    fn timed(&self, part: &str, began: Instant) {
        self.took
            .borrow_mut()
            .push(format!("{part} {:.1}s", began.elapsed().as_secs_f64()));
    }

    fn times(&self) -> String {
        format!(" ({})", self.took.borrow().join(", "))
    }

    /// Stop the service, once this deployment has its turn and it may be stopped, with that
    /// on record: the service, its turn, and the record to be ended.
    fn stopped(&self) -> Result<(Registered, Held, Open), Refused> {
        let (name, by) = (self.name, format!("deployment {}", self.wanted.name));
        let refused = |why: String| (1, why);
        let service = service::registered(name).map_err(refused)?.ok_or_else(|| {
            refused(format!(
                "this machine declares no service {name:?}, which the deployment replaces"
            ))
        })?;
        // A wait for the service's turn is said while it lasts, with who holds it.
        let mut waiting = |holder: Option<&service::Holder>| {
            self.attempt.say(serde_json::json!({
                "kind": "wait",
                "check": self.attempt.step,
                "for": "service",
                "service": name,
                "holder": holder,
            }))
        };
        let turn = Held::new(service::locked(&service.label, &by, &mut waiting).map_err(refused)?);
        // What was cut short is settled first. That it cannot be is no reason not to deploy: a
        // service that does not start may be what the deployment puts right.
        match service::settle(&service, &by) {
            Ok(None) => {}
            Ok(Some(settled)) => self.said("settled", serde_json::json!({ "said": settled.to_string() })),
            Err(why) => self.said("settled", serde_json::json!({ "ok": false, "why": why })),
        }
        let may = self.may_stop(&service)?;
        // On record before the service is touched, so that a run killed from here on is settled
        // by the next: this deployment's own, or whoever has the turn before it.
        let open = service::acts(name)
            .and_then(|on| on.act(service::REPLACED, &by))
            .map_err(|why| {
                refused(format!(
                    "the service {name} was not stopped, since that could not be recorded: {why}"
                ))
            })?;
        let began = Instant::now();
        let stopped = service.stopped(may);
        self.timed("stop", began);
        self.became("stopped", began, &stopped);
        let Err(why) = stopped else {
            return Ok((service, turn, open));
        };
        // It may be half stopped.
        let now = service::runs_again(&service);
        let seen = now.as_ref().map_or_else(Away::to_string, |seen| (*seen).to_owned());
        let said = format!("it could not be stopped, so nothing was replaced; {seen}");
        ended(open, name, now.as_ref().map(|_| Effect::Undone), said);
        Err(refused(format!(
            "the service {name} could not be stopped, so nothing was replaced: {why}; now {seen}"
        )))
    }

    /// Ask, while the service still runs, what a stop would cut short. Not now is the
    /// command's own "not yet", with nothing touched, and it is tried again as that is.
    fn may_stop(&self, service: &Registered) -> Result<MayStop, Refused> {
        let (name, may) = (self.name, service.may_stop());
        self.said(
            "may_stop",
            match &may {
                Ok(_) => serde_json::json!({ "answer": "yes" }),
                Err(MayNotStop::NotNow(said)) => serde_json::json!({ "answer": "not_now", "said": said }),
                Err(MayNotStop::Unknown(why)) => serde_json::json!({ "answer": "unknown", "why": why }),
            },
        );
        may.map_err(|not| match not {
            MayNotStop::NotNow(said) => (
                NOT_YET,
                format!("the service {name} may not be stopped now, so nothing was replaced: {said}"),
            ),
            MayNotStop::Unknown(why) => (
                1,
                format!(
                    "whether the service {name} may be stopped now could not be told, so nothing was replaced: {why}"
                ),
            ),
        })
    }

    /// Start the service and ask its health: what is wrong with it, when something is.
    fn back_up(&self, service: &Registered) -> Result<(), Away> {
        let began = Instant::now();
        let started = service.started();
        self.timed("start", began);
        self.became("started", began, &started);
        started.map_err(Away::NotStarted)?;
        let began = Instant::now();
        let healthy = service::healthy(service, true);
        self.timed("health", began);
        self.became("health", began, &healthy);
        healthy.map_err(Away::Unhealthy)
    }

    /// The command did not succeed, so nothing was replaced: start the service again.
    fn runs_as_it_was(&self, service: &Registered, open: Open, called: &mut Called) {
        let name = self.name;
        let back = self.back_up(service);
        let (said, line) = match &back {
            Ok(()) => (
                "the command did not succeed; it runs again as it was".to_owned(),
                format!("the service {name} runs again as it was{}", self.times()),
            ),
            Err(why) => (
                format!("the command did not succeed; {why}"),
                format!("the service {name} did not come back as it was: {why}{}", self.times()),
            ),
        };
        ended(open, name, back.as_ref().map(|()| Effect::Undone), said);
        say(called, &line);
    }

    /// The service is `unhealthy` on the new path: stop it, call the command with the path
    /// that `may` be put back, and start it.
    fn goes_back(
        &self,
        service: &Registered,
        turn: &Held,
        open: Open,
        unhealthy: &Away,
        may: MayDeploy,
        called: &mut Called,
    ) {
        let (before, failed) = (may.path().to_owned(), &self.wanted.path);
        let began = Instant::now();
        let stopped = match judge_going_back(self.name, Err(&unhealthy.to_string())) {
            Ok(may) => service.stopped(may),
            Err(MayNotStop::NotNow(why) | MayNotStop::Unknown(why)) => Err(why),
        };
        let went =
            stopped
                .map_err(Away::NotStarted)
                .and_then(|()| match deploy(self.attempt, turn, self.wanted, may).exit {
                    Some(0) => self.back_up(service),
                    status => Err(Away::NotStarted(format!(
                        "the command for {before} ended with {status:?}"
                    ))),
                });
        self.became("went_back", began, &went.clone().map_err(|why| why.to_string()));
        let (said, line) = match &went {
            Ok(()) => (
                format!("{failed} was not healthy; it runs {before} again"),
                format!("it went back to {before}, which is healthy"),
            ),
            Err(why) => (
                format!("{failed} was not healthy, nor {before} after it: {why}"),
                format!("it could not go back to {before}: {why}"),
            ),
        };
        ended(open, self.name, went.as_ref().map(|()| Effect::Undone), said);
        say(called, &line);
    }
}
