//! `provable deploy status` and `provable deploy wait`: how a deployment stands.

use super::attempt::left_open;
use super::{
    Attempts, Deployed, Deployment, Outcome, Proof, Undone, Verification, folder, read_json, read_told, read_wanted,
    undone,
};
use provable_effect::service;
use serde::Serialize;
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// What `status` says.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub name: String,
    pub wanted: Option<Deployment>,
    pub deployed: Option<Deployed>,
    pub pending: bool,
    pub attempts: Option<Attempts>,
    /// The wanted path is deployed and nothing is pending.
    pub done: bool,
    /// What the verify command last said, when one is declared and has run.
    pub verification: Option<Verification>,
    /// `done`, and the verify command's latest answer for the wanted path was yes.
    pub verified: bool,
    /// What the command holds for what is wanted now, and whether anything authorizes it.
    pub held: Option<HeldStatus>,
    /// The turn of the service the deployment replaces, when another holds it now, and who:
    /// a deployment waiting for it says so here rather than nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<service::Turn>,
    /// What was begun on that service, or on the deployment itself, and has no end, though
    /// nobody has it in hand: it was cut short, and the service may be stopped or what is in
    /// place half changed. The next `provable deploy run` settles it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_short: Option<CutShort>,
    /// Why what the deployment's channel names now was not accepted, when it reads what it
    /// wants from one and would not: what is wanted is then what was accepted before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The undo in force: `wanted` is then the path it went back to, and not the one the
    /// deployment was told to want.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undone: Option<Undone>,
}

/// An attempt that has no end, and that nobody carries out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CutShort {
    /// What was being changed: a service, or the deployment.
    pub of: String,
    /// What was being done to it: `stopped`, `replaced`, `deployed`.
    pub act: String,
    /// For whom.
    pub by: String,
    pub began: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HeldStatus {
    #[serde(flatten)]
    pub held: crate::hold::Held,
    #[serde(flatten)]
    pub authorization: crate::hold::Authorization,
}

pub fn status(root: &Path, name: &str) -> Result<Status, String> {
    let dir = folder(root, name)?;
    let wanted = read_wanted(&dir)?;
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let pending = dir.join("pending").exists();
    let held = match &wanted {
        Some(w) => crate::hold::current(&dir, w)?.map(|held| HeldStatus {
            authorization: crate::hold::authorization(
                &dir,
                w,
                &held,
                SystemTime::now(),
                &provable_trust::algorithms::verifies,
            ),
            held,
        }),
        None => None,
    };
    // Asked before whether anybody has the turn: one that nobody has then was cut short, and
    // is under way otherwise.
    let newest = || Ok::<_, String>(left_open(&dir)?.into_iter().next());
    let left = newest()?.map(|(run, began)| CutShort {
        of: format!("deployment {name}"),
        act: "deployed".into(),
        by: format!("run {}", run.id),
        began,
    });
    // A command that holds says the places are not as the path would have them, and one that
    // has not ended may have them half way.
    let done = !pending
        && held.is_none()
        && left.is_none()
        && matches!((&wanted, &deployed), (Some(w), Some(d)) if w.path == d.path);
    let verification: Option<Verification> = read_json(&dir.join("verification.json"))?;
    let verified = done
        && matches!((&wanted, &verification), (Some(w), Some(q)) if q.path == w.path && q.outcome == Proof::Verified);
    // Open before the turn was seen free and still open after it: nobody had it in hand then.
    let open = || {
        let service = wanted.as_ref()?.service.as_ref()?;
        let began = service::acts(service).ok()?.open().ok()?.pop()?.began;
        Some(CutShort {
            of: began.of,
            act: began.work.act,
            by: began.work.by,
            began: began.began,
        })
    };
    let open_before = open();
    let turn =
        wanted
            .as_ref()
            .and_then(|w| w.service.as_ref())
            .and_then(|service| match service::registered(service) {
                Ok(Some(registered)) => service::held(&registered.label),
                Ok(None) => None,
                Err(why) => Some(service::Turn {
                    label: service.clone(),
                    holder: None,
                    error: Some(why),
                }),
            });
    let cut_short = match open_before.filter(|began| turn.is_none() && open().as_ref() == Some(began)) {
        Some(service) => Some(service),
        None => {
            // The command of a deployment that replaces a service holds that service's turn.
            let free = File::open(dir.join("lock")).is_ok_and(|lock| lock.try_lock_shared().is_ok());
            // And still open once the turn was seen free: no run ended it in between.
            left.filter(|_| turn.is_none() && free)
                .filter(|_| matches!(newest(), Ok(Some(_))))
        }
    };
    Ok(Status {
        undone: read_told(&dir)?.map_or(Ok(None), |told| undone(&dir, &told))?,
        turn,
        cut_short,
        refused: fs::read_to_string(dir.join("refused"))
            .ok()
            .map(|why| why.trim().to_owned()),
        name: name.to_owned(),
        attempts: read_json(&dir.join("attempts.json"))?,
        verification,
        verified,
        wanted,
        deployed,
        pending,
        done,
        held,
    })
}

/// Why `wait` ended without the deployment.
#[derive(Debug, Clone, PartialEq)]
pub enum NotDeployed {
    TimedOut(String),
    /// The command failed (not "not yet") for the wanted path.
    Failed(String),
    /// What the deployment's channel names is not accepted (`refused`).
    NotFollowing(String),
    /// Deployed, but not verified: the verify command failed, or none is declared.
    NotVerified(String),
    /// The command holds, and nothing authorizes what it holds.
    Held(String),
}

impl std::fmt::Display for NotDeployed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotDeployed::TimedOut(why)
            | NotDeployed::Failed(why)
            | NotDeployed::NotFollowing(why)
            | NotDeployed::Held(why)
            | NotDeployed::NotVerified(why) => f.write_str(why),
        }
    }
}

pub struct WaitOptions {
    /// Deployed only once the wanted commit is this one or comes after it.
    pub commit: Option<String>,
    /// Return only once it is also verified.
    pub verified: bool,
    pub timeout: Duration,
    pub poll: Duration,
}

/// Return once the wanted path is deployed (for `--commit`: once what is wanted comes from that
/// commit or a later one, and is deployed), or say why not: a timeout, a failed command, or a
/// channel whose commit is not accepted.
pub fn wait(root: &Path, name: &str, options: &WaitOptions) -> Result<Result<Status, NotDeployed>, String> {
    let began = Instant::now();
    loop {
        let now = status(root, name)?;
        let commit_reached = match (&options.commit, &now.wanted) {
            (None, wanted) => wanted.is_some(),
            (Some(_), None) => false,
            // Without the repository here Git cannot say which commit came first; the channel
            // the deployment reads says which was admitted first.
            (Some(c), Some(w)) => match &w.repository {
                Some(repository) => {
                    *c == w.commit || provable_supervise::git::is_after(Path::new(repository), c, &w.commit)
                }
                None => *c == w.commit || crate::offered::came_to(&folder(root, name)?, c, &w.commit)?,
            },
        };
        if commit_reached && now.done && (!options.verified || now.verified) {
            return Ok(Ok(now));
        }
        if options.verified
            && commit_reached
            && now.done
            && let Some(w) = &now.wanted
        {
            if w.verify.is_none() {
                return Ok(Err(NotDeployed::NotVerified(
                    "deployed, but the deployment declares no verify command, so nothing verifies it".into(),
                )));
            }
            if let Some(q) = &now.verification
                && q.path == w.path
                && q.outcome == Proof::Failed
            {
                return Ok(Err(NotDeployed::NotVerified(format!(
                    "deployed, but not verified: the verify command failed (exit {}); see verifications/{}",
                    q.exit.map_or("by a signal".into(), |e| e.to_string()),
                    q.record
                ))));
            }
        }
        if commit_reached
            && let Some(held) = &now.held
            && held.authorization.by.is_none()
        {
            return Ok(Err(NotDeployed::Held(said_held(
                name,
                &held.held,
                &held.authorization.not,
            ))));
        }
        if !commit_reached && let Some(undone) = &now.undone {
            return Ok(Err(NotDeployed::NotFollowing(format!(
                "{} was undone by {} at {}: it stays at {} until something else is wanted",
                undone.instead_of, undone.by, undone.at, undone.path
            ))));
        }
        if !commit_reached && let Some(reason) = &now.refused {
            return Ok(Err(NotDeployed::NotFollowing(format!(
                "what the channel names is not accepted: {reason}"
            ))));
        }
        if commit_reached
            && let (Some(w), Some(a)) = (&now.wanted, &now.attempts)
            && a.path == w.path
            && a.outcome == Outcome::Failed
        {
            return Ok(Err(NotDeployed::Failed(format!(
                "the command failed (exit {}) after {} attempt(s); see records/{}",
                a.exit.map_or("by a signal".into(), |e| e.to_string()),
                a.attempts,
                a.record
            ))));
        }
        if began.elapsed() >= options.timeout {
            let why = if !commit_reached {
                match (&options.commit, &now.wanted) {
                    (Some(c), Some(w)) => format!(
                        "not deployed: {c} or a later commit is not wanted here yet; what is wanted is of {}",
                        w.commit
                    ),
                    _ => "not deployed: nothing is wanted yet".into(),
                }
            } else if now.done {
                "deployed, but not verified yet: the verify command has not run for it, or could not tell".into()
            } else if let Some(left) = &now.cut_short {
                format!(
                    "not deployed: what {} began on {} at {} was cut short, and no run has settled it yet",
                    left.by, left.of, left.began
                )
            } else {
                "not deployed yet".into()
            };
            return Ok(Err(NotDeployed::TimedOut(format!(
                "{why} (after {}s)",
                options.timeout.as_secs()
            ))));
        }
        std::thread::sleep(options.poll);
    }
}

/// What is said of a hold nothing authorizes: what is held, how to approve it, and why
/// what was looked at does not.
pub fn said_held(name: &str, held: &crate::hold::Held, not: &[String]) -> String {
    let mut said = format!(
        "held since {}, waiting for approval of {}: {}. To approve: provable deploy approve {name} --id {}",
        held.since, held.hold.id, held.hold.summary, held.hold.id
    );
    for why in not {
        said.push_str(&format!("\n  {why}"));
    }
    said
}
