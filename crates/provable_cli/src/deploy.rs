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

use crate::said::cut;
use provable_effect::service::{self, Away};
use provable_judgement::{
    Because, Came, MayDeploy, MayNotDeploy, MayNotStop, NotDue, Place, Proven, judge_due, judge_going_back,
    judge_putting_back, judge_undo,
};
use provable_records::files::{self, replace_json};
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::runs::{self, RunRecord};
use provable_steps::timestamp;
use provable_steps::transaction::End;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The exit status a deploy command uses for "not yet".
pub const NOT_YET: i32 = 75;
/// The variable naming the file a deploy or verify command may write its per-place report to.
pub const REPORT_VARIABLE: &str = "PROVABLE_DEPLOY_REPORT";
/// The variable holding the commit that wants the path a deploy or verify command is given.
pub const COMMIT_VARIABLE: &str = "PROVABLE_DEPLOY_COMMIT";
/// A log over this size is cut to its newest half when the agent next runs.
pub const LOG_LIMIT: u64 = 1 << 20;
/// How much of a command's output a record keeps: its last lines, each and all bounded in
/// bytes (a progress bar drawn with carriage returns is one very long line otherwise).
const OUTPUT_TAIL_LINES: usize = 40;
const OUTPUT_LINE_BYTES: usize = 400;
const OUTPUT_TAIL_BYTES: usize = 8 * 1024;
/// The largest per-place report a record keeps.
const PLACES_BYTES: u64 = 16 * 1024;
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
    let _turn = InHand::take(&dir, name)?;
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
    if let Some(whole) = store_path(&record.path).filter(|whole| !Path::new(whole).exists()) {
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
    let file = Name::new(format!("{}.json", crate::check::run_id(now))).map_err(|e| e.to_string())?;
    provable_records::create(&DirectoryStore::new(dir.join("undos")), &file, &undone).map_err(|e| e.to_string())?;
    // Pending first, as in `want`.
    mark_pending(&dir)?;
    let _ = fs::remove_file(dir.join("held.json"));
    replace_json(&dir.join("undone.json"), &undone)?;
    Ok(undone)
}

/// Hold a path that just verified in the Nix store, and the one that verified before it: what
/// [`undo`] goes back to. Each deployment holds these two and lets earlier ones go.
fn hold_verified(dir: &Path, path: &str) -> Result<(), String> {
    let Some(whole) = store_path(path).filter(|whole| Path::new(whole).exists()) else {
        return Ok(());
    };
    let (newest, before) = (dir.join("verified"), dir.join("verified_before"));
    match fs::read_link(&newest) {
        Ok(held) if held == Path::new(&whole) => return Ok(()),
        Ok(held) if held.exists() => hold_in_store(&held.display().to_string(), &before)?,
        _ => {}
    }
    hold_in_store(&whole, &newest)
}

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

/// The command that copies `whole` from the Nix store `from` into this machine's: Nix
/// itself, or, read as an authority, Nix as this program gives that authority to one
/// command (`provable authority with`), which unseals it for the copy and no longer.
pub fn fetch_command(
    provable: &str,
    from: &str,
    whole: &str,
    authority: Option<&str>,
    routes: Option<&str>,
) -> Vec<String> {
    let copy = [
        "nix",
        "--extra-experimental-features",
        "nix-command",
        "copy",
        "--from",
        from,
        whole,
    ];
    let mut command: Vec<String> = match authority {
        None => vec![],
        Some(authority) => {
            let mut with = vec![provable.to_owned(), "authority".into(), "with".into(), authority.into()];
            if let Some(routes) = routes {
                with.extend(["--routes".to_owned(), routes.to_owned()]);
            }
            with.push("--".into());
            with
        }
    };
    command.extend(copy.map(str::to_owned));
    command
}

/// What brings a wanted path into this machine's store and holds it there: the store it
/// is fetched from, the path, and the deployment's folder, where what holds it is kept.
/// Its answer is the hash of what the path holds, as this machine's store records it.
pub type Fetch<'a> = &'a dyn Fn(&str, &str, &Path) -> Result<String, String>;

/// The top of a store path: the store's folder and the one name under it.
fn store_path(path: &str) -> Option<String> {
    let name = path.strip_prefix("/nix/store/")?.split('/').next()?;
    (!name.is_empty()).then(|| format!("/nix/store/{name}"))
}

/// Run one of Nix's programs; the error is the last thing it said.
fn nix_ran(program: &str, arguments: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("it said nothing")
            .trim()
            .to_owned()),
    }
}

/// Hold the store path `whole` by the link `held`, a root of the garbage collector's.
fn hold_in_store(whole: &str, held: &Path) -> Result<(), String> {
    nix_ran(
        "nix-store",
        &["--realise", whole, "--add-root", &held.display().to_string()],
    )
    .map_err(|why| format!("{whole} could not be held by {}: {why}", held.display()))
}

/// Fetch `path` from the Nix store `from` when it is not in this machine's, and hold it:
/// `<folder>/fetched` is a root of the garbage collector's for it, one for the deployment,
/// which moves with what is wanted, so what was held before is let go. Nix checks what it
/// fetches against the keys the machine trusts.
pub(crate) fn held_here(
    from: &str,
    path: &str,
    folder: &Path,
    authority: Option<&str>,
    routes: Option<&str>,
) -> Result<String, String> {
    let whole = store_path(path).ok_or_else(|| format!("{path} is not a path in the Nix store"))?;
    // The store, held shared from the copy, which leaves the path unrooted, until it is
    // held: no collection runs between.
    let _store = crate::cache::CacheConfig::default_root()
        .and_then(|cache| crate::check::held_store("/nix/store", &cache, &format!("deployment fetching {whole}")));
    if !Path::new(&whole).exists() {
        let provable = std::env::current_exe()
            .map_err(|e| format!("provable's own executable cannot be named: {e}"))?
            .display()
            .to_string();
        let command = fetch_command(&provable, from, &whole, authority, routes);
        let arguments: Vec<&str> = command[1..].iter().map(String::as_str).collect();
        nix_ran(&command[0], &arguments).map_err(|why| {
            let read = authority.map_or(String::new(), |authority| format!(" as the authority {authority}"));
            format!("{whole} is not in this machine's store and could not be fetched from {from}{read}: {why}")
        })?;
    }
    // Not `held`: that is what a command holds for an approval.
    hold_in_store(&whole, &folder.join("fetched"))?;
    // What the store records the path holds, which it checked when the path came in.
    use crate::nix::Nix as _;
    crate::nix::NixCli
        .nar_hashes(None, std::slice::from_ref(&whole), None)
        .and_then(|hashes| {
            hashes
                .get(&whole)
                .cloned()
                .ok_or_else(|| format!("this machine's store says nothing of what {whole} holds"))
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

/// The turn to change what a deployment or a service has in place: a locked file. A deploy
/// command is given it as its standard input, where there is nothing to read, so the turn
/// is held while the command runs though the run that called it was killed: nobody settles
/// what is still being done, or does it a second time beside it. It is let go when the
/// run ends, whatever the command left running.
struct InHand(File);

impl InHand {
    /// The turn of the deployment kept in `dir`, waited for, saying so.
    fn take(dir: &Path, name: &str) -> Result<InHand, String> {
        let failed = |error: std::io::Error| format!("lock {}: {error}", dir.display());
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("lock"))
            .map_err(failed)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                eprintln!(
                    "provable deploy {name}: waiting for another run of it to end, or for the command of one that was killed"
                );
                lock.lock().map_err(failed)?;
            }
            Err(fs::TryLockError::Error(error)) => return Err(failed(error)),
        }
        Ok(InHand(lock))
    }
}

impl Drop for InHand {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The newest run of the deploy command kept in `dir`, when it has no end: an attempt is a
/// transaction, whose beginning is its `run.json` and whose end is its step's record. Read
/// by whoever holds the deployment's lock, so it is not under way: it was cut short. A
/// later run that ended settled it, so only the newest is looked at.
fn left_open(dir: &Path) -> Option<RunRecord> {
    let runs = runs::newest(dir).ok()?;
    let (run, record) = runs.iter().find_map(|run| {
        let record = run.record().ok()??;
        (record.checks == ["deploy"]).then_some((run, record))
    })?;
    run.step("deploy").ok()?.is_none().then_some(record)
}

/// What calling a deployment's command gave.
struct Called {
    started: SystemTime,
    finished: SystemTime,
    exit: Option<i32>,
    stopped: Option<String>,
    /// The end of what it printed.
    output: String,
    places: Option<serde_json::Value>,
    places_cut: bool,
}

impl Called {
    /// What provable itself has to say when it did not call the command, with the status the
    /// command would have said it by.
    fn refused(exit: i32, why: &str) -> Called {
        Called {
            started: SystemTime::now(),
            finished: SystemTime::now(),
            exit: Some(exit),
            stopped: None,
            output: format!("provable: {why}\n"),
            places: None,
            places_cut: false,
        }
    }
}

/// How many of a deployment's attempts keep their run (log, events, step record, samples):
/// of each step, the newest that succeeded, which say what is normal for it, and the newest
/// that did not, which are the ones looked at.
const KEPT_SUCCEEDED: usize = 20;
const KEPT_OTHER: usize = 10;

/// One call of a command within an attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptProcess {
    pub command: String,
    pub path: String,
    pub started: String,
    pub ended: String,
    pub exit_code: Option<i32>,
}

/// What an attempt's run says of its one step when it ends
/// (`runs/<run>/steps/01_<step>.json`), in the fields a check's step record has for the
/// same things, so that a sample reads either.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptStep {
    /// `deploy` or `verify`.
    pub name: String,
    pub deployment: String,
    /// `Succeeded` (deployed, or verified), `NotStarted` (no command was called), `NotYet`,
    /// `Held` or `Failed`.
    pub state: String,
    /// The outcome as the deployment's own records say it.
    pub outcome: String,
    pub exit: Option<i32>,
    pub started: String,
    pub ended: String,
    /// Each call of a command, in order: the first is the wanted path's.
    pub processes: Vec<AttemptProcess>,
    /// `quiet_seconds`: the longest the first command went without adding to the log;
    /// `usage`: what it used of the machine;
    /// `log_cut`: the log was over its limit and keeps only its end; `stderr`: what a
    /// verify command wrote to its standard error, when it wrote any.
    pub output: serde_json::Map<String, serde_json::Value>,
}

impl Schema for AttemptStep {
    const SCHEMA: &'static str = "provable.deploy_step.v1";
}

impl AttemptStep {
    /// What the step `ended`, of a deployment's own runs, recorded.
    pub(crate) fn read(ended: &runs::Step) -> Option<AttemptStep> {
        files::record(&ended.path)
    }
}

/// An attempt of a deployment as a run of one step, in the deployment's own folder, laid
/// out as a check's run is (`runs/<run>/`: `run.json`, `logs/<step>.log`,
/// `events/<step>.jsonl`, `steps/01_<step>.json`), so that what reads a check's step while
/// it runs reads a deployment's (`provable sample --deployment`). Nothing here decides an
/// attempt: what cannot be written is left unwritten, and the deployment goes on.
struct Attempt {
    dir: PathBuf,
    run: String,
    step: &'static str,
    deployment: String,
    started: SystemTime,
    began: Instant,
    processes: std::cell::RefCell<Vec<AttemptProcess>>,
    quiet: std::cell::Cell<Option<f64>>,
    /// What the first command used of the machine.
    usage: std::cell::RefCell<Option<provable_steps::output::Usage>>,
    /// What the first command wrote to its standard error, for a verify step.
    wrote: std::cell::RefCell<Option<crate::stderr::Wrote>>,
}

impl Attempt {
    /// Begin the run of `step` (`deploy` or `verify`) for the deployment kept in `dir`: it
    /// says what it is before anything is done, so a reader finds it while it runs.
    fn begin(dir: &Path, deployment: &str, step: &'static str) -> Attempt {
        let started = SystemTime::now();
        let run = crate::check::run_id(started);
        let begun = RunRecord {
            run: run.clone(),
            pid: std::process::id(),
            started: timestamp(started),
            command: "deploy".into(),
            checks: vec![step.to_owned()],
            subject: None,
        };
        if let Ok(name) = Name::new(format!("runs/{run}/run.json")) {
            let _ = provable_records::create(&DirectoryStore::new(dir), &name, &begun);
        }
        Attempt {
            dir: dir.to_path_buf(),
            run,
            step,
            deployment: deployment.to_owned(),
            started,
            began: Instant::now(),
            processes: Default::default(),
            quiet: Default::default(),
            usage: Default::default(),
            wrote: Default::default(),
        }
    }

    fn run_dir(&self) -> PathBuf {
        self.dir.join("runs").join(&self.run)
    }

    fn log(&self) -> PathBuf {
        crate::events::log(&self.run_dir(), self.step)
    }

    /// Say what provable itself did, among the step's events.
    fn say(&self, event: serde_json::Value) {
        let _ = crate::events::say(&self.run_dir(), self.step, event);
    }

    /// The step's end: its event, then its record; the log held to its limit; and the
    /// attempts before it held to how many are kept.
    fn end(self, state: &str, outcome: &str, exit: Option<i32>) {
        let state = match self.processes.borrow().is_empty() {
            true if state != "Succeeded" => "NotStarted",
            _ => state,
        };
        self.say(serde_json::json!({
            "kind": "step",
            "check": self.step,
            "phase": "ended",
            "state": state,
            "outcome": outcome,
            "exit": exit,
            "seconds": self.began.elapsed().as_secs_f64(),
        }));
        let mut output = serde_json::Map::new();
        if let Some(quiet) = self.quiet.get() {
            output.insert("quiet_seconds".into(), quiet.into());
            output.insert("usage".into(), crate::usage::recorded(self.usage.take().as_ref()));
        }
        if let Some(wrote) = self.wrote.take() {
            output.insert("stderr".into(), serde_json::to_value(wrote).expect("plain data"));
        }
        let log = self.log();
        if fs::metadata(&log).is_ok_and(|meta| meta.len() > LOG_LIMIT) && bound_log(&log, LOG_LIMIT).is_ok() {
            output.insert("log_cut".into(), true.into());
        }
        let record = AttemptStep {
            name: self.step.to_owned(),
            deployment: self.deployment.clone(),
            state: state.to_owned(),
            outcome: outcome.to_owned(),
            exit,
            started: timestamp(self.started),
            ended: timestamp(SystemTime::now()),
            processes: self.processes.take(),
            output,
        };
        if let Ok(name) = Name::new(format!("runs/{}/steps/01_{}.json", self.run, self.step)) {
            let _ = provable_records::create(&DirectoryStore::new(&self.dir), &name, &record);
        }
        let _ = fs::remove_dir_all(self.run_dir().join(".provable"));
        forget_attempts(&self.dir, self.step);
    }
}

/// Hold the runs of `step` kept in a deployment's folder to their number: beyond the newest
/// that succeeded and the newest that did not, a run goes, with the samples taken of it.
/// Under the deployment's lock, as every attempt is.
fn forget_attempts(dir: &Path, step: &str) {
    let (mut succeeded, mut other) = (0, 0);
    for run in runs::newest(dir).unwrap_or_default() {
        let ended = run.step(step).ok().flatten();
        if ended.is_none() && !run.events(step).is_file() {
            // Another step's run, or one that has said nothing yet.
            continue;
        }
        let passed = ended
            .and_then(|ended| AttemptStep::read(&ended))
            .is_some_and(|record| record.state == "Succeeded");
        let (kept, limit) = match passed {
            true => (&mut succeeded, KEPT_SUCCEEDED),
            false => (&mut other, KEPT_OTHER),
        };
        *kept += 1;
        if *kept > limit {
            let _ = fs::remove_dir_all(&run.folder);
            let _ = fs::remove_dir_all(dir.join("samples").join(&run.id));
        }
    }
}

/// Call `command` with the wanted path, `report` naming the file for its per-place report. As a
/// check's command: in its own process group, every process of it stopped on the timeout, so a
/// hung command neither holds the lock nor runs forever. Its output is the log of the
/// attempt's step and nothing else is; it is given a channel for its events
/// (`PROVABLE_EVENTS`), followed while it runs, as a check's command is. It holds `turn`, when
/// given one, for as long as it runs.
fn call(
    attempt: &Attempt,
    turn: Option<&InHand>,
    command: &str,
    wanted: &Deployment,
    approved: Option<&str>,
) -> Called {
    let dir = &attempt.dir;
    let report = dir.join("report.json");
    let _ = fs::remove_file(&report);
    let (run_dir, log_path) = (attempt.run_dir(), attempt.log());
    // Where this call's output begins in the log: an attempt may call a command twice.
    let before = fs::metadata(&log_path).map(|meta| meta.len()).unwrap_or(0);
    let first = attempt.processes.borrow().is_empty();
    let started = SystemTime::now();
    let supervised = fs::create_dir_all(log_path.parent().expect("logs/<step>.log"))
        .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&log_path))
        .and_then(|out| {
            attempt.say(match first {
                true => serde_json::json!({ "kind": "step", "check": attempt.step, "phase": "started" }),
                false => serde_json::json!({ "kind": "command", "phase": "started", "path": wanted.path }),
            });
            let mut program = std::process::Command::new(command);
            program
                .arg(&wanted.path)
                .env(REPORT_VARIABLE, &report)
                // The commit whose path it is called with: a command that switches to a
                // configuration tells that configuration's own deployments which commit
                // wants them, so the configuration need not hold its own commit.
                .env(COMMIT_VARIABLE, &wanted.commit)
                .env_remove(crate::hold::APPROVED_VARIABLE)
                .env_remove(provable_events::VARIABLE)
                .stdin(match turn {
                    Some(turn) => turn.0.try_clone()?.into(),
                    None => std::process::Stdio::null(),
                });
            if let Some(id) = approved {
                program.env(crate::hold::APPROVED_VARIABLE, id);
            }
            let channel = crate::events::open(&run_dir).ok();
            if let Some(channel) = &channel {
                program.env(provable_events::VARIABLE, channel);
            }
            let limits = provable_supervise::Limits {
                timeout: Some(wanted.timeout.map_or(DEFAULT_TIMEOUT, Duration::from_secs)),
                ..Default::default()
            };
            let following = channel
                .as_deref()
                .and_then(|channel| crate::events::Follow::start(channel, &run_dir, attempt.step).ok());
            // A verify may be a job of the service manager's. The job's environment is then
            // the verify's own variables and what launchd gives every job of the user's,
            // never the caller's: it does not differ with who asked.
            let verify = attempt.step == "verify";
            let said = |text: &std::ffi::OsStr| text.to_string_lossy().into_owned();
            let environment = program
                .get_envs()
                .filter_map(|(name, value)| Some((said(name), said(value?))))
                .collect();
            let scratch = run_dir.join("detached");
            let detached = (verify && wanted.verify_detached).then(|| crate::detached::Job {
                label: format!("provable.deploy.{}.{}", wanted.name, attempt.run),
                program: command,
                arguments: std::slice::from_ref(&wanted.path),
                directory: dir,
                environment: &environment,
                log: &log_path,
                scratch: &scratch,
            });
            let watched = crate::command::Watched {
                run_dir: &run_dir,
                step: attempt.step,
                log_path: &log_path,
                log: out,
                // A verify command is predicted to write nothing to its standard error. A
                // deploy command's goes to the log as its output does.
                silent: verify,
                following,
                detached,
                limits,
                interrupted: &std::sync::atomic::AtomicBool::new(false),
            };
            let seen = crate::command::run(program, watched)?;
            if first {
                attempt.quiet.set(Some(seen.quiet));
                let used = seen.supervised.as_ref().ok().and_then(|ended| ended.usage.clone());
                attempt.usage.replace(used);
                *attempt.wrote.borrow_mut() = seen.wrote;
            }
            seen.supervised
        });
    let finished = SystemTime::now();
    let (exit, stopped) = match &supervised {
        Ok(s) => (
            s.status.and_then(|status| status.code()),
            (s.reason == provable_supervise::Reason::TimedOut).then(|| "timed_out".to_owned()),
        ),
        Err(_) => (None, None),
    };
    attempt.processes.borrow_mut().push(AttemptProcess {
        command: command.to_owned(),
        path: wanted.path.clone(),
        started: timestamp(started),
        ended: timestamp(finished),
        exit_code: exit,
    });
    attempt.say(serde_json::json!({
        "kind": "command",
        "phase": "ended",
        "path": wanted.path,
        "exit": exit,
        "stopped": stopped,
    }));
    let mut output = read_from(&log_path, before, (OUTPUT_TAIL_BYTES * 4) as u64);
    if let Err(e) = &supervised {
        output.push_str(&format!("{command}: could not start: {e}\n"));
    }
    let (places, places_cut) = match fs::metadata(&report) {
        Ok(m) if m.len() <= PLACES_BYTES => match files::json(&report) {
            Some(value) => (Some(value), false),
            None => (None, true),
        },
        Ok(_) => (None, true),
        Err(_) => (None, false),
    };
    let _ = fs::remove_file(&report);
    Called {
        started,
        finished,
        exit,
        stopped,
        output,
        places,
        places_cut,
    }
}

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
fn replace(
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

/// What a verify command said of a deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Proof {
    /// Exit 0: every place runs the path.
    Verified,
    /// Exit 75: it could not tell now (a place out of reach).
    NotYet,
    /// Anything else, or stopped: some place does not run it.
    Failed,
}

/// One change of what the verify command says of a deployed path: written once, never changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyRecord {
    pub deployment: String,
    /// The commit that wanted the path when this ran.
    pub commit: String,
    pub path: String,
    /// The verify command.
    pub command: String,
    /// The deploy record that put the path into place, under `records/`.
    pub deployed_by: String,
    pub outcome: Proof,
    pub exit: Option<i32>,
    /// Why its processes were stopped before it exited: `timed_out`.
    pub stopped: Option<String>,
    /// Times the command has run for this path so far, this one included, and the first one.
    pub attempts: u64,
    pub first_attempt: String,
    pub started: String,
    pub finished: String,
    /// `agent` or `hand`.
    pub by: String,
    /// What the command reported each place runs, when it wrote `PROVABLE_DEPLOY_REPORT`.
    pub places: Option<serde_json::Value>,
    pub places_cut: bool,
    pub output_tail: Vec<String>,
    pub output_cut: bool,
}

impl Schema for VerifyRecord {
    const SCHEMA: &'static str = "provable.verify.v1";
}

/// What the verify command last said, updated in place each time it runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verification {
    pub path: String,
    pub commit: String,
    pub command: String,
    pub outcome: Proof,
    pub exit: Option<i32>,
    pub attempts: u64,
    pub first_attempt: String,
    pub last_attempt: String,
    /// The record that began this run of answers, under `verifications/`.
    pub record: String,
}

/// What `verify` did.
#[derive(Debug, Clone, PartialEq)]
pub enum Verified {
    /// The verify command was not called, and why: none is declared, nothing is wanted, or
    /// the wanted path is not deployed.
    Nothing(String),
    /// The verify command was called.
    Attempted {
        outcome: Proof,
        exit: Option<i32>,
        /// The record written, when the answer changed; none for a repeated answer.
        record: Option<String>,
        /// The end of what the command printed.
        output: String,
        /// What publishing the proof did, or why it could not be published, when the path
        /// is verified and the deployment has a key to sign with.
        published: Option<Result<crate::channel::VerifiedRef, String>>,
    },
}

/// Prove the deployment: call the verify command with the wanted path, when that path is
/// deployed. It runs each time it is asked, since a place can change after it was proven; a
/// record is written only when its answer for the path changes. Under the deployment's lock,
/// so never while the deploy command runs.
pub fn verify(root: &Path, name: &str, agent: bool) -> Result<Verified, String> {
    let dir = folder(root, name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let _turn = InHand::take(&dir, name)?;

    let Some(wanted) = read_wanted(&dir)? else {
        return Ok(Verified::Nothing("nothing is wanted yet".into()));
    };
    let Some(verify) = &wanted.verify else {
        return Ok(Verified::Nothing("the deployment declares no verify command".into()));
    };
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let settled = !dir.join("pending").exists() && left_open(&dir).is_none();
    let Some(deployed) = deployed.filter(|d| d.path == wanted.path && settled) else {
        return Ok(Verified::Nothing("the wanted path is not deployed yet".into()));
    };

    let attempt = Attempt::begin(&dir, name, "verify");
    let Called {
        started,
        finished,
        exit,
        stopped,
        output,
        places,
        places_cut,
    } = call(&attempt, None, verify, &wanted, None);
    let outcome = match (&stopped, exit) {
        (None, Some(0)) => Proof::Verified,
        (None, Some(NOT_YET)) => Proof::NotYet,
        _ => Proof::Failed,
    };
    attempt.end(
        match outcome {
            Proof::Verified => "Succeeded",
            Proof::NotYet => "NotYet",
            Proof::Failed => "Failed",
        },
        serde_json::to_value(outcome)
            .ok()
            .as_ref()
            .and_then(|word| word.as_str())
            .unwrap_or_default(),
        exit,
    );
    let (output_tail, output_cut) = tail(&output);

    let previous: Option<Verification> = read_json(&dir.join("verification.json"))?;
    let same = previous
        .as_ref()
        .filter(|p| p.path == wanted.path && p.command == *verify);
    let attempts = same.map_or(0, |p| p.attempts) + 1;
    let first_attempt = same.map_or_else(|| timestamp(started), |p| p.first_attempt.clone());
    let record = if same.is_some_and(|p| p.outcome == outcome && p.exit == exit) {
        None
    } else {
        let file = format!("{}.json", crate::check::run_id(started));
        let record = VerifyRecord {
            deployment: name.to_owned(),
            commit: wanted.commit.clone(),
            path: wanted.path.clone(),
            command: verify.clone(),
            deployed_by: deployed.record.clone(),
            outcome,
            exit,
            stopped,
            attempts,
            first_attempt: first_attempt.clone(),
            started: timestamp(started),
            finished: timestamp(finished),
            by: if agent { "agent" } else { "hand" }.into(),
            places,
            places_cut,
            output_tail,
            output_cut,
        };
        let store = DirectoryStore::new(dir.join("verifications"));
        provable_records::create(&store, &Name::new(file.clone()).map_err(|e| e.to_string())?, &record)
            .map_err(|e| e.to_string())?;
        Some(file)
    };
    // The record that holds this answer: the one just written, or the one before.
    let proven = record
        .clone()
        .or_else(|| same.map(|p| p.record.clone()))
        .unwrap_or_default();
    replace_json(
        &dir.join("verification.json"),
        &Verification {
            path: wanted.path.clone(),
            commit: wanted.commit.clone(),
            command: verify.clone(),
            outcome,
            exit,
            attempts,
            first_attempt,
            last_attempt: timestamp(started),
            record: proven.clone(),
        },
    )?;
    if outcome == Proof::Verified
        && let Err(why) = hold_verified(&dir, &wanted.path)
    {
        eprintln!("provable deploy {name}: verified, but an undo may not find it later: {why}");
    }
    // What is verified is published, signed, for those who follow what was proven here. Each
    // time, since an earlier push may have failed; a ref that names it already stays.
    // A path an undo went back to was published when it first verified, and is not said to
    // be the newest again.
    let back = read_told(&dir)?.map_or(Ok(None), |told| undone(&dir, &told))?.is_some();
    let authority = wanted.verified_authority.as_ref().filter(|_| !back);
    let published = match (authority, outcome) {
        (Some(authority), Proof::Verified) => Some(match &wanted.repository {
            // The key is had by name, for this one publication.
            Some(repository) => machine_routes(wanted.routes.as_deref())
                .and_then(|routes| crate::channel::Held::of(&routes, authority, "the deployment's verified authority"))
                .and_then(|held| {
                    crate::channel::publish_verified(
                        Path::new(repository),
                        &crate::channel::Proved {
                            target: &wanted.target,
                            commit: &wanted.commit,
                            path: &wanted.path,
                            deployment: name,
                            record: &proven,
                        },
                        &crate::channel::Publication {
                            remote: wanted.verified_remote.as_deref(),
                            key: held.key.as_deref(),
                            hardware: held.hardware.as_ref(),
                            ..Default::default()
                        },
                    )
                }),
            None => Err(
                "the channel's repository is not on this machine, and what is verified is published to a ref of it"
                    .into(),
            ),
        }),
        _ => None,
    };
    Ok(Verified::Attempted {
        outcome,
        exit,
        record,
        output,
        published,
    })
}

/// The last lines of a command's output, split at newlines and carriage returns, each line
/// and the whole bounded in bytes; and whether anything was left out.
pub(crate) fn tail(text: &str) -> (Vec<String>, bool) {
    let all: Vec<&str> = text.split(['\n', '\r']).filter(|l| !l.is_empty()).collect();
    let mut left_out = all.len() > OUTPUT_TAIL_LINES;
    let mut kept: Vec<String> = vec![];
    let mut bytes = 0;
    for line in all[all.len().saturating_sub(OUTPUT_TAIL_LINES)..].iter().rev() {
        left_out |= line.len() > OUTPUT_LINE_BYTES;
        let line = cut(line, OUTPUT_LINE_BYTES);
        if bytes + line.len() > OUTPUT_TAIL_BYTES {
            left_out = true;
            break;
        }
        bytes += line.len();
        kept.push(line);
    }
    kept.reverse();
    (kept, left_out)
}

/// The last `limit` bytes of what a file holds from `from` on, as text; empty when it
/// cannot be read.
fn read_from(path: &Path, from: u64, limit: u64) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(from.max(length.saturating_sub(limit))));
    let mut bytes = vec![];
    let _ = file.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Keep a log under `limit` bytes: over it, the log keeps its newest half (from a line start).
pub fn bound_log(log: &Path, limit: u64) -> Result<(), String> {
    let Ok(meta) = fs::metadata(log) else { return Ok(()) };
    if meta.len() <= limit {
        return Ok(());
    }
    let err = |e: std::io::Error| format!("{}: {e}", log.display());
    let mut file = fs::OpenOptions::new().read(true).write(true).open(log).map_err(err)?;
    file.seek(SeekFrom::Start(meta.len() - limit / 2)).map_err(err)?;
    let mut kept = vec![];
    file.read_to_end(&mut kept).map_err(err)?;
    let start = kept.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    file.set_len(0).map_err(err)?;
    file.seek(SeekFrom::Start(0)).map_err(err)?;
    file.write_all(&kept[start..]).map_err(err)
}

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
    pub cut_short: Option<provable_steps::transaction::Began>,
    /// Why what the deployment's channel names now was not accepted, when it reads what it
    /// wants from one and would not: what is wanted is then what was accepted before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// The undo in force: `wanted` is then the path it went back to, and not the one the
    /// deployment was told to want.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undone: Option<Undone>,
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
            authorization: crate::hold::authorization(&dir, w, &held, SystemTime::now(), &crate::shared::verifies),
            held,
        }),
        None => None,
    };
    // Asked before whether anybody has the turn: one that nobody has then was cut short, and
    // is under way otherwise.
    let left = left_open(&dir).map(|left| provable_steps::transaction::Began {
        resource: format!("deployment {name}"),
        effect: "deployed".into(),
        by: format!("run {}", left.run),
        pid: left.pid,
        began: left.started,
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
        let open = service::transactions(service).ok()?.open().ok()?.pop()?;
        Some(open.began)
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
    let cut_short = open_before
        .filter(|began| turn.is_none() && open().as_ref() == Some(began))
        .or_else(|| {
            // The command of a deployment that replaces a service holds that service's turn.
            let free = File::open(dir.join("lock")).is_ok_and(|lock| lock.try_lock_shared().is_ok());
            // And still open once the turn was seen free: no run ended it in between.
            left.filter(|_| turn.is_none() && free && left_open(&dir).is_some())
        });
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
                Some(repository) => *c == w.commit || crate::git::is_after(Path::new(repository), c, &w.commit),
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
                    left.by, left.resource, left.began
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
