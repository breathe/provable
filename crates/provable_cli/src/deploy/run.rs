//! `provable deploy run`: put the wanted path into place, when it is due.

use super::attempt::{Attempt, Called, bound_log, kept, left_open, tail, turn};
use super::replace::replace;
use super::store::{Fetch, held_here};
use super::{
    Attempts, DeployRecord, Deployed, Deployment, LOG_LIMIT, NOT_YET, Outcome, folder, mark_pending, read_json,
    read_wanted, reason,
};
use crate::hold;
use provable_effect::service;
use provable_judgement::{Because, Before, Came, MayNotDeploy, NotDue, Place, count_attempt, judge_due};
use provable_observation::observer::Asked;
use provable_records::files::replace_json;
use provable_steps::timestamp;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// As the agent, before `run`: wait until the next attempt is due. The agent is started again
/// as soon as it exits while the deployment is pending, so the pause between attempts is
/// here: `retry_interval` seconds from the end of the last attempt, when that attempt was for
/// what is still wanted (the same path and command) and did not succeed. Anything else is
/// due at once: a first attempt, and a switch that wants another path or command, which ends
/// a wait already begun. Returns how long it waited. It holds no lock, so a run by hand
/// does not wait for it.
pub fn await_retry(root: &Path, name: &str, poll: Duration) -> Result<Duration, String> {
    let dir = folder(root, name)?;
    let began = Instant::now();
    while let Some(left) = until_retry(&dir)? {
        std::thread::sleep(left.min(poll));
    }
    Ok(began.elapsed())
}

/// How long until the agent's next attempt is due; none when it is due now.
fn until_retry(dir: &Path) -> Result<Option<Duration>, String> {
    let Some(wanted) = read_wanted(dir)? else {
        return Ok(None);
    };
    let Some(retry) = wanted.retry_interval else {
        return Ok(None);
    };
    if !dir.join("pending").exists() {
        return Ok(None);
    }
    let attempts = dir.join("attempts.json");
    let last: Option<Attempts> = read_json(&attempts)?;
    let same = last.is_some_and(|a| {
        // (A held deployment that is pending again was approved: due at once.)
        a.path == wanted.path
            && a.command.as_deref() == Some(wanted.command.as_str())
            && matches!(a.outcome, Outcome::NotYet | Outcome::Failed)
    });
    if !same {
        return Ok(None);
    }
    // (An attempt recorded without its command, by a provable before it was kept, is not known
    // to be for what is wanted, so the next one is due.)
    // The file is replaced at the end of each attempt. One from the future (a clock set back)
    // is not waited for.
    Ok(fs::metadata(&attempts)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|ended| SystemTime::now().duration_since(ended).ok())
        .and_then(|since| Duration::from_secs(retry).checked_sub(since)))
}

/// What `run` did.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Ran {
    /// Nothing is wanted yet.
    NothingWanted,
    /// The wanted path is deployed and nothing is pending: the command was not called.
    AlreadyDeployed,
    /// The deployment is held and nothing authorizes what it holds: as the agent, the
    /// command was not called.
    Held(Box<crate::hold::Held>, Vec<String>),
    /// The command was called.
    Attempted {
        outcome: Outcome,
        exit: Option<i32>,
        /// The record written, when the outcome changed; none for a repeated outcome.
        record: Option<String>,
        /// The end of what the command printed.
        output: String,
        /// What the command is held for now, when that was its outcome.
        held: Option<crate::hold::Hold>,
        /// What authorized the id it was given to act on.
        authorized: Option<crate::hold::Authorized>,
    },
}

pub struct RunOptions {
    /// Run as the launchd agent: print only when a record is written.
    pub agent: bool,
    /// Call the command even when the wanted path is recorded as deployed.
    pub force: bool,
    /// Who watches the commands it calls, the verify command that follows included.
    pub observer: Option<Asked>,
}

/// Converge: call the command with the wanted path, unless it is deployed and nothing is pending.
/// One run of a deployment at a time (`lock`).
pub fn run(root: &Path, name: &str, options: &RunOptions) -> Result<Ran, String> {
    // How the store a wanted path is fetched from is read is the deployment's to say.
    let wanted = read_wanted(&folder(root, name)?)?;
    let authority = wanted.as_ref().and_then(|wanted| wanted.from_authority.clone());
    let routes = wanted.and_then(|wanted| wanted.routes);
    run_fetching(root, name, options, &|from, path, folder| {
        held_here(from, path, folder, authority.as_deref(), routes.as_deref())
    })
}

/// As [`run`], with what fetches a wanted path given: a test gives its own.
pub fn run_fetching(root: &Path, name: &str, options: &RunOptions, fetch: Fetch) -> Result<Ran, String> {
    let dir = folder(root, name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let turn = turn(&dir, name)?;

    let Some(wanted) = read_wanted(&dir)? else {
        let _ = fs::remove_file(dir.join("pending"));
        return Ok(Ran::NothingWanted);
    };
    settle_service(name, &wanted);
    // Earlier runs of this deployment that were killed half way: whatever is recorded as
    // deployed, what is in place is not known until the command has been called again.
    let left = left_open(&dir)?;
    let cut_short = left.first().map(|(run, ..)| run.id.as_str());
    for (run, began) in &left {
        eprintln!(
            "provable deploy {name}: run {} began at {} and was cut short; what is in place is settled by this one",
            run.id, began
        );
    }
    // A log that cannot be cut is no reason not to deploy.
    if let Some(log) = &wanted.log
        && let Err(why) = bound_log(Path::new(log), LOG_LIMIT)
    {
        eprintln!("provable deploy {name}: the log could not be kept small: {why}");
    }
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let deployed = deployed.as_ref().map(|deployed| deployed.path.as_str());
    // A held deployment: the command is given the id it may act on when something
    // authorizes it (judged now, as the command is started). Without that the agent leaves
    // it be; a person's run calls the command again, which says afresh what it would do.
    let holding = hold::current(&dir, &wanted)?;
    let hold::Authorization { by: authorized, not } = holding.as_ref().map_or_else(Default::default, |held| {
        hold::authorization(
            &dir,
            &wanted,
            held,
            SystemTime::now(),
            &provable_trust::algorithms::verifies,
        )
    });
    let judged = judge_due(&Place {
        wanted: &wanted.path,
        deployed,
        pending: dir.join("pending").exists(),
        cut_short,
        held: holding.as_ref().map(|held| held.hold.id.as_str()),
        authorized: authorized.is_some(),
        by_machine: options.agent,
        forced: options.force,
    });
    let due = match (judged, holding.as_ref()) {
        (Ok(due), _) => due,
        (Err(NotDue::Held), Some(held)) => {
            let _ = fs::remove_file(dir.join("pending"));
            return Ok(Ran::Held(Box::new(held.clone()), not));
        }
        (Err(NotDue::Deployed | NotDue::Held), _) => return Ok(Ran::AlreadyDeployed),
    };
    let because = due.because().clone();
    let approved = match &because {
        Because::Approved { id } => Some(id.clone()),
        _ => None,
    };

    // The attempt, as a run of one step that can be read while it lasts.
    let attempt = Attempt::begin(&dir, name, "deploy", options.observer.as_ref())?;
    attempt.say(serde_json::json!({ "kind": "due", "why": because }));
    // Until this one has ended, it is the one that says that what is in place is not known.
    for (run, ..) in &left {
        attempt.say(serde_json::json!({ "kind": "settles", "run": run.id }));
        run.settle(&format!("run {}", attempt.run()))
            .map_err(|e| format!("run {} was cut short, and that could not be recorded: {e}", run.id))?;
    }
    let fetched = fetched(&attempt, &wanted, &dir, fetch);
    let came = match &fetched {
        None => Came::Brought,
        Some(Ok(holds)) => Came::Holds(holds),
        Some(Err(why)) => Came::Not(why),
    };
    let mut called = match due.arrived(came, wanted.nar_hash.as_deref()) {
        Ok(may) => replace(&attempt, &turn, &wanted, may, deployed),
        // As a command that found its far side unready would say, and one that failed.
        Err(MayNotDeploy::NotYet(why)) => Called::refused(NOT_YET, &why),
        Err(MayNotDeploy::Another(why)) => Called::refused(1, &why),
    };
    let (outcome, held) = answer(&mut called, &wanted.command, approved.as_deref());
    attempt.end(outcome.state(), &outcome, &called);

    let ended = Ended {
        outcome,
        held,
        because,
        authorized: authorized.filter(|_| approved.is_some()),
        called,
    };
    let (record, holds) = ended.recorded(&dir, &wanted, options)?;
    ended.leaves(&dir, &wanted, holds, holding.as_ref())?;
    Ok(Ran::Attempted {
        outcome,
        exit: ended.called.exit,
        record,
        output: ended.called.output,
        held: ended.held,
        authorized: ended.authorized,
    })
}

/// Settle what was cut short on the service the deployment replaces, by an earlier run killed
/// half way or by a check that borrowed it. It is done whether or not there is anything to
/// deploy: the deployment's agent comes at its interval and at the machine's start.
fn settle_service(name: &str, wanted: &Deployment) {
    let Some(service) = &wanted.service else {
        return;
    };
    match service::settle_if_left(service, &format!("deployment {name}")) {
        Ok(None) => {}
        Ok(Some(settled)) => eprintln!("provable deploy {name}: {settled}"),
        Err(why) => eprintln!("provable deploy {name}: {why}"),
    }
}

/// Bring the wanted path here, when the deployment names a store to fetch it from: the hash
/// of what it holds, or why it did not come. None when whoever wants it brought it.
fn fetched(attempt: &Attempt, wanted: &Deployment, dir: &Path, fetch: Fetch) -> Option<Result<String, String>> {
    let from = wanted.from.as_deref()?;
    let began = Instant::now();
    let fetched = fetch(from, &wanted.path, dir);
    attempt.say(serde_json::json!({
        "kind": "fetch",
        "from": from,
        "path": wanted.path,
        "ok": fetched.is_ok(),
        "seconds": began.elapsed().as_secs_f64(),
        "why": fetched.as_ref().err(),
    }));
    Some(fetched)
}

/// What the call of `command` came to, and what it is held for. Held is an answer only with
/// what is held, the id to approve, and that is another than the id `approved`: a command
/// that says it is held without one has failed, and its output says why.
fn answer(called: &mut Called, command: &str, approved: Option<&str>) -> (Outcome, Option<hold::Hold>) {
    let outcome = match called.stopped {
        Some(_) => Outcome::Failed,
        None => Outcome::of(called.exit),
    };
    if outcome != Outcome::Held {
        return (outcome, None);
    }
    let said = match hold::Hold::of(called.places.as_ref()) {
        Ok(hold) if approved != Some(hold.id.as_str()) => return (outcome, Some(hold)),
        Ok(hold) => format!(" for {}, the id it was given as approved", hold.id),
        Err(why) => format!(", but {why}"),
    };
    called
        .output
        .push_str(&format!("{command}: it said it is held (exit {}){said}\n", hold::HELD));
    (Outcome::Failed, None)
}

/// An attempt that ended, and what it came to.
struct Ended {
    outcome: Outcome,
    /// What the command holds for now, when that was its answer.
    held: Option<hold::Hold>,
    because: Because,
    /// What authorized the id it was given to act on, when it was given one.
    authorized: Option<hold::Authorized>,
    called: Called,
}

impl Ended {
    /// Count the attempt, and record it when its answer is new. Returns the record it wrote,
    /// and the one that holds the answer: that one, or the earlier one it repeats.
    fn recorded(
        &self,
        dir: &Path,
        wanted: &Deployment,
        options: &RunOptions,
    ) -> Result<(Option<String>, String), String> {
        let called = &self.called;
        let (exit, started) = (called.exit, timestamp(called.started));
        let held = self.held.as_ref().map(|hold| hold.id.clone());
        let (output_tail, output_cut) = tail(&called.output);
        let reason = reason(called.places.as_ref(), &output_tail);
        let previous: Option<Attempts> = read_json(&dir.join("attempts.json"))?;
        let before = previous.as_ref().filter(|p| p.path == wanted.path).map(|p| Before {
            attempts: p.attempts,
            first: &p.first_attempt,
            record: &p.record,
            repeated: p.outcome == self.outcome && p.exit == exit && p.held == held,
        });
        let count = count_attempt(before, &started, options.force);
        let (written, holds) = kept(dir, "records", called.started, &count, || DeployRecord {
            deployment: wanted.name.clone(),
            commit: wanted.commit.clone(),
            path: wanted.path.clone(),
            command: wanted.command.clone(),
            due: Some(self.because.clone()),
            outcome: self.outcome,
            exit,
            stopped: called.stopped.clone(),
            attempts: count.attempts,
            first_attempt: count.first.clone(),
            started: started.clone(),
            finished: timestamp(called.finished),
            by: super::by(options.agent),
            forced: options.force,
            places: called.places.clone(),
            places_cut: called.places_cut,
            output_tail,
            output_cut,
            held: self.held.clone(),
            authorized: self.authorized.clone(),
        })?;
        let attempts = Attempts {
            path: wanted.path.clone(),
            command: Some(wanted.command.clone()),
            commit: wanted.commit.clone(),
            outcome: self.outcome,
            exit,
            held,
            attempts: count.attempts,
            first_attempt: count.first,
            last_attempt: started,
            record: holds.clone(),
            reason,
        };
        replace_json(&dir.join("attempts.json"), &attempts)?;
        Ok((written, holds))
    }

    /// Leave the deployment as the attempt's answer has it: deployed, held until someone
    /// approves, or still to be tried. `record` holds that answer, and `holding` is what the
    /// deployment was held for before.
    fn leaves(
        &self,
        dir: &Path,
        wanted: &Deployment,
        record: String,
        holding: Option<&hold::Held>,
    ) -> Result<(), String> {
        if let Some(hold) = &self.held {
            // The hold the agent then waits on. An id named before keeps when it was first named.
            let before = holding.filter(|before| before.hold.id == hold.id);
            let held = hold::Held {
                path: wanted.path.clone(),
                command: wanted.command.clone(),
                commit: wanted.commit.clone(),
                hold: hold.clone(),
                since: before.map_or_else(|| timestamp(self.called.started), |before| before.since.clone()),
                record: before.map_or(record, |before| before.record.clone()),
            };
            replace_json(&dir.join("held.json"), &held)?;
        } else if self.outcome == Outcome::Deployed {
            let _ = fs::remove_file(dir.join("held.json"));
            let deployed = Deployed {
                path: wanted.path.clone(),
                commit: wanted.commit.clone(),
                record,
            };
            replace_json(&dir.join("deployed.json"), &deployed)?;
        } else {
            return mark_pending(dir);
        }
        // Deployed; or held, with nothing to try again until someone approves, which marks it
        // pending.
        let _ = fs::remove_file(dir.join("pending"));
        Ok(())
    }
}
