//! `provable deploy`: a machine's deployments, the first, machine-local slice of the design's
//! Deploy.
//!
//! A deployment has a name, and what is wanted of it: a store path, the commit that wants it
//! (the one a channel names, or the configuration's own), and the command that puts it into place
//! everywhere it runs (its places: an application folder, a set of phones). It is told what is
//! wanted (`want`: by a switch, or by asking its channel); `run` calls the command with the path until it succeeds; `status`
//! and `wait` judge from the recorded outcome, so an operator or a script can confirm a
//! deployment before doing what depends on it.
//!
//! The command's exit status is its answer: 0 deployed everywhere, 75 (`EX_TEMPFAIL`) not yet (a
//! place out of reach, an application that must not be interrupted now), anything else failed.
//! It may write a JSON value to the file `PROVABLE_DEPLOY_REPORT` names, describing each place;
//! the record keeps it.
//!
//! State, under `<root>/<name>/` (`root` is `~/.local/state/provable-deploy`):
//! `deployment.json` (what is wanted; written by `want` alone), `pending` (present until the
//! wanted path is deployed), `deployed.json`, `attempts.json` (the current run of identical
//! outcomes), `lock`, and `records/`, one create-only `provable.deploy.v3` record each time the
//! outcome for the wanted path changes, never one per retry.
//!
//! A deployment may declare a verify command: `verify` calls it with the deployed path to prove
//! the deployment by looking at each place. Its answer is kept in `verification.json` and, each
//! time it changes, as a create-only `provable.verify.v1` record under `verifications/`.
//! Nothing is undone when it fails.
//!
//! `undo` puts the deployment back to the last other path that verified. `undone.json` then
//! says so, and that path stands for the wanted one everywhere (`read_wanted`) until another
//! path is wanted. Each undo is also kept as a create-only record under `undos/`. The last
//! two verified paths are held in the Nix store (`verified`, `verified_before`), so that
//! there is something to go back to.
//!
//! A command may instead answer that it holds (77) and name what it would do: the deployment
//! then waits for an approval of exactly that ([`crate::hold`]), and the command is called
//! with what was approved.

mod attempt;
mod replace;
mod run;
mod status;
mod store;
mod verify;

pub use attempt::bound_log;
pub(crate) use attempt::overdue;
#[cfg(test)]
pub(crate) use attempt::tail;
pub use run::{Ran, RunOptions, await_retry, run, run_fetching};
pub use status::{HeldStatus, NotDeployed, Status, WaitOptions, said_held, status, wait};
#[cfg(test)]
pub(crate) use store::held_here;
pub use store::{Fetch, fetch_command};
pub use verify::{Proof, Verification, Verified, VerifyRecord, verify};

use crate::said::cut;
use provable_judgement::{Because, Proven, judge_undo};
use provable_records::files::{self, replace_json};
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::{State, timestamp};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The exit status a deploy command uses for "not yet".
pub const NOT_YET: i32 = 75;
/// The variable naming the file a deploy or verify command may write its per-place report to.
pub const REPORT_VARIABLE: &str = "PROVABLE_DEPLOY_REPORT";
/// The variable holding the commit that wants the path a deploy or verify command is given.
pub const COMMIT_VARIABLE: &str = "PROVABLE_DEPLOY_COMMIT";
/// A log over this size is cut to its newest half when the agent next runs.
pub const LOG_LIMIT: u64 = 1 << 20;
/// How long a deploy command may run when the deployment names no limit.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(3600);

/// What the configuration wants deployed. `want` writes it; nothing else does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub name: String,
    /// The repository whose gate publishes the channel, and the channel's target: where `wait
    /// --commit` asks Git which commit came first.
    /// None when that repository is not on this machine: the channel is published elsewhere.
    #[serde(default)]
    pub repository: Option<String>,
    pub target: String,
    /// The channel's admitted commit the switch took the path from.
    pub commit: String,
    /// The store path to deploy.
    pub path: String,
    /// The consumer's command, called with the path.
    pub command: String,
    /// The agent's log, kept under `LOG_LIMIT` by `run`.
    pub log: Option<String>,
    /// Seconds the command may run before its processes are stopped; `DEFAULT_TIMEOUT` if none.
    #[serde(default)]
    pub timeout: Option<u64>,
    /// Seconds the agent leaves between attempts while the command does not succeed; with
    /// none, it does not wait.
    #[serde(default)]
    pub retry_interval: Option<u64>,
    /// The consumer's command that proves the deployment, called with the path as the deploy
    /// command is; with none, nothing verifies it.
    #[serde(default)]
    pub verify: Option<String>,
    /// The verify command is started by the machine's service manager, apart from provable's
    /// processes, as a `detached` check's command is (`crate::detached`): for a verify that
    /// observes the machine, which on macOS a process below provable sees less of.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verify_detached: bool,
    /// The authority whose key signs what this deployment verified, as the machine's
    /// routes have it; with one, each path its verify command proves is published on the
    /// deployment's verified ref.
    #[serde(default)]
    pub verified_authority: Option<String>,
    /// The machine's routes file, for that authority; none: what `PROVABLE_AUTHORITIES`
    /// holds or names.
    #[serde(default)]
    pub routes: Option<String>,
    /// The Git remote, by name or URL, that ref is pushed to.
    #[serde(default)]
    pub verified_remote: Option<String>,
    /// The keys that may approve what the command holds (`mldsa65 <base64>`); with none,
    /// nothing can authorize a hold.
    #[serde(default)]
    pub approved_by: Vec<String>,
    /// The authority whose key signs an approval made on this machine, as its routes have it.
    #[serde(default)]
    pub approve_authority: Option<String>,
    /// The service of the machine this deployment replaces, by the name the machine declares
    /// it under: it is stopped while the command runs, started after it, and asked its
    /// health, by provable (see `service`).
    #[serde(default)]
    pub service: Option<String>,
    /// The Nix store the path is fetched from when it is not in this machine's: the binary
    /// cache the channel says holds it. With one, the path is fetched and held here before
    /// the command is called, so the configuration that wants it need not bring it, and any
    /// machine can evaluate that configuration without having the path.
    #[serde(default)]
    pub from: Option<String>,
    /// The authority that store is read as, by the name the machine's routes have it under
    /// (`routes`): a cache that asks for credentials is read with these and no others. With
    /// none, it is asked with whatever the caller's environment holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_authority: Option<String>,
    /// The hash of what the path holds, as the channel's record names it under its
    /// signatures, when it names one: a path fetched is deployed only when this machine's
    /// store records that hash for it, so the binary cache's own signature decides only
    /// where the bytes came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nar_hash: Option<String>,
    /// The version of the state folder's files (`STATE`). A folder a newer provable wrote is
    /// refused, never misread.
    #[serde(default = "first_state")]
    pub state: u32,
}

/// This machine's routes: the file named, or what `PROVABLE_AUTHORITIES` holds or names.
pub fn machine_routes(file: Option<&str>) -> Result<provable_trust::Routes, String> {
    let named = match file {
        Some(file) => file.to_owned(),
        None => crate::machine::told("PROVABLE_AUTHORITIES").unwrap_or_default(),
    };
    if named.starts_with('/') && !named.contains('=') {
        provable_trust::Routes::read(Path::new(&named))
    } else {
        provable_trust::Routes::parse(&named).map_err(|e| format!("PROVABLE_AUTHORITIES: {e}"))
    }
}

/// The version of the state files this provable reads and writes.
pub const STATE: u32 = 1;

fn first_state() -> u32 {
    1
}

/// What `want` was told, or none yet; refused when a newer provable wrote the folder.
fn read_told(dir: &Path) -> Result<Option<Deployment>, String> {
    let wanted: Option<Deployment> = read_json(&dir.join("deployment.json"))?;
    match wanted {
        Some(w) if w.state > STATE => Err(format!(
            "{} was written by a newer provable (state {}, this one reads {STATE}); use the provable that deploys it, `provable-deploy-{}`",
            dir.display(),
            w.state,
            w.name
        )),
        other => Ok(other),
    }
}

/// What is to be in place: what `want` was told, or the path an undo went back to instead.
pub(crate) fn read_wanted(dir: &Path) -> Result<Option<Deployment>, String> {
    let Some(told) = read_told(dir)? else {
        return Ok(None);
    };
    Ok(Some(match undone(dir, &told)? {
        None => told,
        Some(undone) => Deployment {
            path: undone.path,
            commit: undone.commit,
            // It is on this machine, where it verified, and is never fetched again: the hash
            // the channel names is another path's.
            from: None,
            nar_hash: None,
            ..told
        },
    }))
}

/// An undo: the deployment went back to `path` and stays there while `instead_of` is wanted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undone {
    pub deployment: String,
    /// The path that was wanted, and the commit that wanted it.
    pub instead_of: String,
    pub instead_of_commit: String,
    /// The path it went back to, the commit that wanted it when it verified, and the record
    /// that says it did, under `verifications/`.
    pub path: String,
    pub commit: String,
    pub verified: String,
    pub at: String,
    /// Who asked for it.
    pub by: String,
}

impl Schema for Undone {
    const SCHEMA: &'static str = "provable.deploy_undo.v1";
}

/// The undo in force for what `want` was told: none when nothing was undone, or when another
/// path is wanted since.
fn undone(dir: &Path, told: &Deployment) -> Result<Option<Undone>, String> {
    let undone: Option<Undone> = read_json(&dir.join("undone.json"))?;
    Ok(undone.filter(|undone| undone.instead_of == told.path))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Deployed,
    NotYet,
    Failed,
    /// The command will not act until what it named is approved.
    Held,
}

impl Outcome {
    fn of(exit: Option<i32>) -> Self {
        match exit {
            Some(0) => Outcome::Deployed,
            Some(NOT_YET) => Outcome::NotYet,
            Some(crate::hold::HELD) => Outcome::Held,
            _ => Outcome::Failed,
        }
    }

    /// The state of the step that came to it, and the code of its cause.
    fn state(self) -> (State, &'static str) {
        match self {
            Outcome::Deployed => (State::Succeeded, ""),
            Outcome::NotYet => (State::Uncertain, "not_yet"),
            Outcome::Held => (State::NotStarted, "held"),
            Outcome::Failed => (State::Failed, "command_failed"),
        }
    }
}

/// Who ran a command, as a record says it: the machine's agent, or a person or a script.
fn by(agent: bool) -> String {
    if agent { "agent" } else { "hand" }.to_owned()
}

/// One change of outcome for a wanted path: written once, never changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeployRecord {
    pub deployment: String,
    pub commit: String,
    pub path: String,
    pub command: String,
    /// Why it was judged due; none in a record before `v3`.
    #[serde(default)]
    pub due: Option<Because>,
    pub outcome: Outcome,
    /// The command's exit status; none when a signal ended it or it could not start.
    pub exit: Option<i32>,
    /// Why its processes were stopped before it exited: `timed_out`. A command stopped is failed.
    pub stopped: Option<String>,
    /// Attempts for this path so far, this one included, and when the first one began.
    pub attempts: u64,
    pub first_attempt: String,
    /// When this attempt began and ended.
    pub started: String,
    pub finished: String,
    /// `agent` (the launchd agent) or `hand` (a person or a script).
    pub by: String,
    pub forced: bool,
    /// What the command reported about each place, when it wrote `PROVABLE_DEPLOY_REPORT`.
    pub places: Option<serde_json::Value>,
    /// The report was over its limit (or not JSON) and is not kept.
    pub places_cut: bool,
    /// The end of the command's output (standard output and error, as written).
    pub output_tail: Vec<String>,
    /// Lines of the output, or the end of a line, were left out to keep the tail small.
    pub output_cut: bool,
    /// What the command said it is held for, when it said so.
    pub held: Option<crate::hold::Hold>,
    /// What authorized the id the command was given to act on, when it was given one.
    pub authorized: Option<crate::hold::Authorized>,
}

impl Schema for DeployRecord {
    const SCHEMA: &'static str = "provable.deploy.v3";
    const BEFORE: &'static [&'static str] = &["provable.deploy.v2"];
}

/// The current run of identical outcomes, updated in place on each attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempts {
    pub path: String,
    /// The command attempted; none in a file written before it was kept.
    #[serde(default)]
    pub command: Option<String>,
    pub commit: String,
    pub outcome: Outcome,
    pub exit: Option<i32>,
    /// The id the command said it is held for, when that was its outcome.
    #[serde(default)]
    pub held: Option<String>,
    /// Attempts for this path, and the first and the latest one's start.
    pub attempts: u64,
    pub first_attempt: String,
    pub last_attempt: String,
    /// The record that began this run of outcomes, under `records/`.
    pub record: String,
    /// The latest attempt's reason, in words for a person, when one was said as such
    /// ([`reason`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The most an attempt's `reason` holds.
pub const REASON_BYTES: usize = 200;

/// An attempt's reason, as such: the `reason` its command reported (a string member of what
/// it wrote to `PROVABLE_DEPLOY_REPORT`), else the last line provable itself said in its
/// output (`provable: …`); its first line, cut to [`REASON_BYTES`]. What the command
/// printed is its own, and no reason.
pub fn reason(places: Option<&serde_json::Value>, output_tail: &[String]) -> Option<String> {
    let reported = places.and_then(|places| places["reason"].as_str()).map(str::to_owned);
    let said = || {
        output_tail
            .iter()
            .rev()
            .filter_map(|line| line.trim().strip_prefix("provable: "))
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    let reason = reported.or_else(said)?;
    let line = cut(reason.lines().next().unwrap_or_default().trim(), REASON_BYTES);
    (!line.is_empty()).then_some(line)
}

/// The path the command last succeeded with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployed {
    pub path: String,
    pub commit: String,
    pub record: String,
}

/// Where this machine's deployments are kept.
pub fn default_root() -> Option<PathBuf> {
    provable_steps::machine_state("deploy")
}

/// The folder of the deployment `name`, which holds its attempts as runs: what a sample of
/// a deployment reads as its state folder.
///
/// A reader that waits (`waiting`) is given the folder before any attempt is in it: the
/// first attempt beginning is something it waits for.
pub fn attempts(root: &Path, name: &str, waiting: bool) -> Result<PathBuf, String> {
    let dir = folder(root, name)?;
    match waiting || dir.join("runs").is_dir() {
        true => Ok(dir),
        false => Err(format!(
            "the deployment {name} has recorded no attempt here (looked in {})",
            dir.join("runs").display()
        )),
    }
}

/// Say why what the deployment's channel names was not accepted (`provable deploy want
/// --channel`), for `status` and `wait`, or, with no reason, that it was.
pub fn refused(root: &Path, name: &str, why: Option<&str>) -> Result<(), String> {
    let dir = folder(root, name)?;
    let file = dir.join("refused");
    match why {
        Some(why) => {
            fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            fs::write(&file, format!("{why}\n")).map_err(|e| format!("{}: {e}", file.display()))
        }
        None => match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
            _ => Ok(()),
        },
    }
}

/// The folder of the deployment `name` under `root`, for the `provable` command.
pub fn folder_of(root: &Path, name: &str) -> Result<PathBuf, String> {
    folder(root, name)
}

fn folder(root: &Path, name: &str) -> Result<PathBuf, String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        || name.starts_with('.')
    {
        return Err(format!("{name:?} is not a deployment name"));
    }
    Ok(root.join(name))
}

pub(crate) fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn mark_pending(dir: &Path) -> Result<(), String> {
    File::create(dir.join("pending"))
        .map(drop)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

/// Record what a switch wants. The deployment becomes pending only when the path or the command
/// changed: a newer commit offering the same path (a commit that changed nothing it is built
/// from) is recorded and deploys nothing. Returns whether it marked the deployment pending.
pub fn want(root: &Path, wanted: &Deployment) -> Result<bool, String> {
    let dir = folder(root, &wanted.name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let before = read_told(&dir)?;
    let moved = before.as_ref().is_none_or(|b| b.path != wanted.path);
    let changed = moved || before.is_some_and(|b| b.command != wanted.command);
    // An undo lasts until another path is wanted. It is removed, so that it does not come
    // back into force should the path it was of be wanted again later.
    if moved {
        let _ = fs::remove_file(dir.join("undone.json"));
    }
    // Pending before the new want is written: in between, `status` must not say done.
    if changed {
        mark_pending(&dir)?;
        // A hold was for the path and command wanted then.
        let _ = fs::remove_file(dir.join("held.json"));
    }
    replace_json(&dir.join("deployment.json"), wanted)?;
    Ok(changed)
}

/// Put `name` back to the last path that verified, other than the one wanted now. This says
/// so and marks it pending; the next `run` does it. It lasts until another path is wanted.
pub fn undo(root: &Path, name: &str, by: &str) -> Result<Undone, String> {
    let dir = folder(root, name)?;
    if !dir.is_dir() {
        return Err(format!("nothing is wanted for {name} yet, so there is nothing to undo"));
    }
    let _turn = attempt::turn(&dir, name)?;
    let told = read_told(&dir)?.ok_or(format!("nothing is wanted for {name} yet, so there is nothing to undo"))?;
    if let Some(undone) = undone(&dir, &told)? {
        return Err(format!(
            "{name} was undone already, by {} at {}: it stays at {} until something other than {} is wanted",
            undone.by, undone.at, undone.path, undone.instead_of
        ));
    }
    let mut seen: Vec<(String, VerifyRecord)> = files::records(&dir.join("verifications"));
    seen.reverse();
    let answers: Vec<Proven> = seen
        .iter()
        .map(|(_, record)| Proven {
            path: &record.path,
            verified: match record.outcome {
                Proof::Verified => Some(true),
                Proof::Failed => Some(false),
                Proof::NotYet => None,
            },
        })
        .collect();
    let Some(at) = judge_undo(&told.path, &answers) else {
        return Err(format!(
            "{name} has no path to go back to: no path but the one wanted now ({}) verified the last time it was asked about",
            told.path
        ));
    };
    let (verified, record) = &seen[at];
    if let Some(whole) = store::store_path(&record.path).filter(|whole| !Path::new(whole).exists()) {
        return Err(format!(
            "{name} would go back to {whole}, which verified at {}, but it is no longer in this machine's store",
            record.finished
        ));
    }
    let now = SystemTime::now();
    let undone = Undone {
        deployment: name.to_owned(),
        instead_of: told.path,
        instead_of_commit: told.commit,
        path: record.path.clone(),
        commit: record.commit.clone(),
        verified: verified.clone(),
        at: timestamp(now),
        by: by.to_owned(),
    };
    let file = Name::new(format!("{}.json", provable_steps::runs::run_id(now))).map_err(|e| e.to_string())?;
    provable_records::create(&DirectoryStore::new(dir.join("undos")), &file, &undone).map_err(|e| e.to_string())?;
    // Pending first, as in `want`.
    mark_pending(&dir)?;
    let _ = fs::remove_file(dir.join("held.json"));
    replace_json(&dir.join("undone.json"), &undone)?;
    Ok(undone)
}

/// The deployment's folder and what it wants, for what acts on a hold.
fn holding(root: &Path, name: &str) -> Result<(PathBuf, Deployment), String> {
    let dir = folder(root, name)?;
    let wanted = read_wanted(&dir)?.ok_or(format!("nothing is wanted for {name} yet, so nothing is held"))?;
    Ok((dir, wanted))
}

/// Approve the id `name` is held for: see [`crate::hold::approve`]. The deployment is
/// pending again, so its agent runs.
pub fn approve(
    root: &Path,
    name: &str,
    id: &str,
    seconds: Option<u64>,
    signing: &crate::hold::Signing,
) -> Result<(String, String, crate::hold::Held), String> {
    let (dir, wanted) = holding(root, name)?;
    let approved = crate::hold::approve(&dir, &wanted, id, seconds, signing)?;
    mark_pending(&dir)?;
    Ok(approved)
}

/// Bless what `name`'s command says is within `scope`: see [`crate::hold::bless`].
pub fn bless(
    root: &Path,
    name: &str,
    scope: &str,
    seconds: Option<u64>,
    signing: &crate::hold::Signing,
) -> Result<(String, String), String> {
    let (dir, wanted) = holding(root, name)?;
    let blessed = crate::hold::bless(&dir, &wanted, scope, seconds, signing)?;
    if crate::hold::current(&dir, &wanted)?.is_some() {
        mark_pending(&dir)?;
    }
    Ok(blessed)
}

/// Record that `by` looked at what `name` is held for: see [`crate::hold::confirm`].
pub fn confirm(root: &Path, name: &str, id: &str, by: &str) -> Result<(String, crate::hold::Held), String> {
    let (dir, wanted) = holding(root, name)?;
    let confirmed = crate::hold::confirm(&dir, &wanted, id, by)?;
    mark_pending(&dir)?;
    Ok(confirmed)
}

/// Void every approval and blessing of `name` signed so far: see [`crate::hold::revoke`].
pub fn revoke(root: &Path, name: &str, by: &str) -> Result<usize, String> {
    let (dir, wanted) = holding(root, name)?;
    crate::hold::revoke(&dir, &wanted, by)
}
