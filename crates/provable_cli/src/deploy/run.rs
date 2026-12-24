//! `provable deploy run`: put the wanted path into place, when it is due.

use super::attempt::{Attempt, Called, InHand, bound_log, left_open, tail};
use super::replace::replace;
use super::store::{Fetch, held_here};
use super::{
    Attempts, DeployRecord, Deployed, LOG_LIMIT, NOT_YET, Outcome, folder, mark_pending, read_json, read_wanted, reason,
};
use provable_effect::service;
use provable_judgement::{Because, Came, MayNotDeploy, NotDue, Place, judge_due};
use provable_records::files::replace_json;
use provable_records::{DirectoryStore, Name};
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
    let turn = InHand::take(&dir, name)?;

    let Some(wanted) = read_wanted(&dir)? else {
        let _ = fs::remove_file(dir.join("pending"));
        return Ok(Ran::NothingWanted);
    };
    // What was cut short on the service it replaces, by an earlier run killed half way or by
    // a check that borrowed it, is settled whether or not there is anything to deploy: the
    // deployment's agent comes at its interval and at the machine's start.
    if let Some(service) = &wanted.service {
        match service::settle_if_left(service, &format!("deployment {name}")) {
            Ok(None) => {}
            Ok(Some(settled)) => eprintln!("provable deploy {name}: {settled}"),
            Err(why) => eprintln!("provable deploy {name}: {why}"),
        }
    }
    // An earlier run of this deployment that was killed half way: whatever is recorded as
    // deployed, what is in place is not known until the command has been called again.
    let left = left_open(&dir);
    if let Some(left) = &left {
        eprintln!(
            "provable deploy {name}: run {} began at {} and was cut short; what is in place is settled by this one",
            left.run, left.started
        );
    }
    // A log that cannot be cut is no reason not to deploy.
    if let Some(log) = &wanted.log
        && let Err(why) = bound_log(Path::new(log), LOG_LIMIT)
    {
        eprintln!("provable deploy {name}: the log could not be kept small: {why}");
    }
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let pending = dir.join("pending").exists();
    // A held deployment: the command is given the id it may act on when something
    // authorizes it (judged now, as the command is started). Without that the agent leaves
    // it be; a person's run calls the command again, which says afresh what it would do.
    let holding = crate::hold::current(&dir, &wanted)?;
    let crate::hold::Authorization { by: authorized, not } = holding.as_ref().map_or_else(Default::default, |held| {
        crate::hold::authorization(&dir, &wanted, held, SystemTime::now(), &crate::shared::verifies)
    });
    let judged = judge_due(&Place {
        wanted: &wanted.path,
        deployed: deployed.as_ref().map(|deployed| deployed.path.as_str()),
        pending,
        cut_short: left.as_ref().map(|left| left.run.as_str()),
        held: holding.as_ref().map(|held| held.hold.id.as_str()),
        authorized: authorized.is_some(),
        by_machine: options.agent,
        forced: options.force,
    });
    let due = match (judged, &holding) {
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
    let attempt = Attempt::begin(&dir, name, "deploy");
    attempt.say(serde_json::json!({ "kind": "due", "why": because }));
    if let Some(left) = &left {
        attempt.say(serde_json::json!({ "kind": "settles", "run": left.run }));
    }
    let fetched = wanted.from.as_deref().map(|from| {
        let began = Instant::now();
        let fetched = fetch(from, &wanted.path, &dir);
        attempt.say(serde_json::json!({
            "kind": "fetch",
            "from": from,
            "path": wanted.path,
            "ok": fetched.is_ok(),
            "seconds": began.elapsed().as_secs_f64(),
            "why": fetched.as_ref().err(),
        }));
        fetched
    });
    let came = match &fetched {
        None => Came::Brought,
        Some(Ok(holds)) => Came::Holds(holds),
        Some(Err(why)) => Came::Not(why),
    };
    let Called {
        started,
        finished,
        exit,
        stopped,
        mut output,
        places,
        places_cut,
    } = match due.arrived(came, wanted.nar_hash.as_deref()) {
        Ok(may) => replace(
            &attempt,
            &turn,
            &wanted,
            may,
            deployed.as_ref().map(|deployed| deployed.path.as_str()),
        ),
        // As a command that found its far side unready would say, and one that failed.
        Err(MayNotDeploy::NotYet(why)) => Called::refused(NOT_YET, &why),
        Err(MayNotDeploy::Another(why)) => Called::refused(1, &why),
    };
    let mut outcome = if stopped.is_some() {
        Outcome::Failed
    } else {
        Outcome::of(exit)
    };
    // Held is an answer only with what is held: the id to approve.
    let mut held = None;
    if outcome == Outcome::Held {
        match crate::hold::Hold::of(places.as_ref()) {
            Ok(hold) if approved.as_deref() == Some(hold.id.as_str()) => {
                outcome = Outcome::Failed;
                output.push_str(&format!(
                    "{}: it said it is held (exit {}) for {}, the id it was given as approved\n",
                    wanted.command,
                    crate::hold::HELD,
                    hold.id
                ));
            }
            Ok(hold) => held = Some(hold),
            Err(why) => {
                outcome = Outcome::Failed;
                output.push_str(&format!(
                    "{}: it said it is held (exit {}), but {why}\n",
                    wanted.command,
                    crate::hold::HELD
                ));
            }
        }
    }
    let (output_tail, output_cut) = tail(&output);
    attempt.end(
        match outcome {
            Outcome::Deployed => "Succeeded",
            Outcome::NotYet => "NotYet",
            Outcome::Held => "Held",
            Outcome::Failed => "Failed",
        },
        serde_json::to_value(outcome)
            .ok()
            .as_ref()
            .and_then(|word| word.as_str())
            .unwrap_or_default(),
        exit,
    );

    // Records only when the outcome changes; a repeat only counts.
    let previous: Option<Attempts> = read_json(&dir.join("attempts.json"))?;
    let same_path = previous.as_ref().filter(|p| p.path == wanted.path);
    let attempts = same_path.map_or(0, |p| p.attempts) + 1;
    let first_attempt = same_path.map_or_else(|| timestamp(started), |p| p.first_attempt.clone());
    let held_id = held.as_ref().map(|hold| hold.id.clone());
    let repeat =
        same_path.is_some_and(|p| p.outcome == outcome && p.exit == exit && p.held == held_id) && !options.force;
    let said_reason = reason(places.as_ref(), &output_tail);
    let record = if repeat {
        None
    } else {
        let id = crate::check::run_id(started);
        let record = DeployRecord {
            deployment: name.to_owned(),
            commit: wanted.commit.clone(),
            path: wanted.path.clone(),
            command: wanted.command.clone(),
            due: Some(because),
            outcome,
            exit,
            stopped,
            attempts,
            first_attempt: first_attempt.clone(),
            started: timestamp(started),
            finished: timestamp(finished),
            by: if options.agent { "agent" } else { "hand" }.into(),
            forced: options.force,
            places,
            places_cut,
            output_tail,
            output_cut,
            held: held.clone(),
            authorized: authorized.clone().filter(|_| approved.is_some()),
        };
        let file = format!("{id}.json");
        let store = DirectoryStore::new(dir.join("records"));
        provable_records::create(&store, &Name::new(file.clone()).map_err(|e| e.to_string())?, &record)
            .map_err(|e| e.to_string())?;
        Some(file)
    };
    let began = record
        .clone()
        .or_else(|| same_path.map(|p| p.record.clone()))
        .unwrap_or_default();
    replace_json(
        &dir.join("attempts.json"),
        &Attempts {
            path: wanted.path.clone(),
            command: Some(wanted.command.clone()),
            commit: wanted.commit.clone(),
            outcome,
            exit,
            held: held_id,
            attempts,
            first_attempt,
            last_attempt: timestamp(started),
            record: began.clone(),
            reason: said_reason,
        },
    )?;
    match &held {
        // The hold the agent then waits on. An id named before keeps when it was first named.
        Some(hold) => {
            let before = holding.as_ref().filter(|before| before.hold.id == hold.id);
            replace_json(
                &dir.join("held.json"),
                &crate::hold::Held {
                    path: wanted.path.clone(),
                    command: wanted.command.clone(),
                    commit: wanted.commit.clone(),
                    hold: hold.clone(),
                    since: before.map_or_else(|| timestamp(started), |before| before.since.clone()),
                    record: before.map_or_else(|| began.clone(), |before| before.record.clone()),
                },
            )?;
        }
        None if outcome == Outcome::Deployed => {
            let _ = fs::remove_file(dir.join("held.json"));
        }
        None => {}
    }
    if outcome == Outcome::Held {
        // Nothing to try again until someone approves, which marks it pending.
        let _ = fs::remove_file(dir.join("pending"));
    } else if outcome == Outcome::Deployed {
        replace_json(
            &dir.join("deployed.json"),
            &Deployed {
                path: wanted.path.clone(),
                commit: wanted.commit.clone(),
                record: began,
            },
        )?;
        let _ = fs::remove_file(dir.join("pending"));
    } else {
        mark_pending(&dir)?;
    }
    Ok(Ran::Attempted {
        outcome,
        exit,
        record,
        output,
        held,
        authorized: authorized.filter(|_| approved.is_some()),
    })
}
