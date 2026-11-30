//! `provable deploy`: a machine's deployments of what followed channels offer, the first,
//! machine-local slice of the design's Deploy.
//!
//! A deployment has a name (the followed channel's), and what the configuration wants: a store
//! path, the channel commit that offered it, and the consumer's command that puts it into place
//! everywhere it runs (its places: an application folder, a set of phones). Each switch tells it
//! what is wanted (`want`); `run` calls the command with the path until it succeeds; `status`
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
//! outcomes), `lock`, and `records/`, one create-only `provable.deploy.v1` record each time the
//! outcome for the wanted path changes, never one per retry.

use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::timestamp;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// The exit status a deploy command uses for "not yet".
pub const NOT_YET: i32 = 75;
/// The variable naming the file a deploy command may write its per-place report to.
pub const REPORT_VARIABLE: &str = "PROVABLE_DEPLOY_REPORT";
/// A log over this size is cut to its newest half when the agent next runs.
pub const LOG_LIMIT: u64 = 1 << 20;
/// How much of a command's output a record keeps (its end).
const OUTPUT_TAIL_LINES: usize = 40;

/// What the configuration wants deployed. `want` writes it; nothing else does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub name: String,
    /// The repository whose gate publishes the channel, and the channel's target: where `wait
    /// --commit` asks Git which commit came first.
    pub repository: String,
    pub target: String,
    /// The channel's admitted commit the switch took the path from.
    pub commit: String,
    /// The store path to deploy.
    pub path: String,
    /// The consumer's command, called with the path.
    pub command: String,
    /// The agent's log, kept under `LOG_LIMIT` by `run`.
    pub log: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Deployed,
    NotYet,
    Failed,
}

impl Outcome {
    fn of(exit: Option<i32>) -> Self {
        match exit {
            Some(0) => Outcome::Deployed,
            Some(NOT_YET) => Outcome::NotYet,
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
    pub outcome: Outcome,
    /// The command's exit status; none when a signal ended it or it could not start.
    pub exit: Option<i32>,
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
    /// The end of the command's output (standard output, then standard error).
    pub output_tail: Vec<String>,
}

impl Schema for DeployRecord {
    const SCHEMA: &'static str = "provable.deploy.v1";
}

/// The current run of identical outcomes, updated in place on each attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempts {
    pub path: String,
    pub commit: String,
    pub outcome: Outcome,
    pub exit: Option<i32>,
    /// Attempts for this path, and the first and the latest one's start.
    pub attempts: u64,
    pub first_attempt: String,
    pub last_attempt: String,
    /// The record that began this run of outcomes, under `records/`.
    pub record: String,
}

/// The path the command last succeeded with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployed {
    pub path: String,
    pub commit: String,
    pub record: String,
}

/// `~/.local/state/provable-deploy`, from `HOME`.
pub fn default_root() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".local/state/provable-deploy"))
}

/// The follower's state folder, next to the deployments': where it says why it would not follow.
pub fn follow_state(root: &Path) -> PathBuf {
    root.with_file_name("provable-follow")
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

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Replace a state file whole: written next to it, then renamed over it.
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let new = path.with_extension("json.new");
    fs::write(&new, bytes)
        .and_then(|()| fs::rename(&new, path))
        .map_err(|e| format!("{}: {e}", path.display()))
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
    let before: Option<Deployment> = read_json(&dir.join("deployment.json"))?;
    write_json(&dir.join("deployment.json"), wanted)?;
    let changed = before.is_none_or(|b| b.path != wanted.path || b.command != wanted.command);
    if changed {
        mark_pending(&dir)?;
    }
    Ok(changed)
}

/// What `run` did.
#[derive(Debug, Clone, PartialEq)]
pub enum Ran {
    /// Nothing is wanted yet.
    NothingWanted,
    /// The wanted path is deployed and nothing is pending: the command was not called.
    AlreadyDeployed,
    /// The command was called.
    Attempted {
        outcome: Outcome,
        exit: Option<i32>,
        /// The record written, when the outcome changed; none for a repeated outcome.
        record: Option<String>,
        /// What the command printed.
        output: String,
    },
}

pub struct RunOptions {
    /// Run as the launchd agent: print only when a record is written.
    pub agent: bool,
    /// Call the command even when the wanted path is recorded as deployed.
    pub force: bool,
}

/// Converge: call the command with the wanted path, unless it is deployed and nothing is pending.
/// One run of a deployment at a time (`lock`); deployments and followers do not wait for each other.
pub fn run(root: &Path, name: &str, options: &RunOptions) -> Result<Ran, String> {
    let dir = folder(root, name)?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let lock = File::create(dir.join("lock")).map_err(|e| format!("{}: {e}", dir.display()))?;
    lock.lock().map_err(|e| format!("lock {}: {e}", dir.display()))?;

    let Some(wanted) = read_json::<Deployment>(&dir.join("deployment.json"))? else {
        let _ = fs::remove_file(dir.join("pending"));
        return Ok(Ran::NothingWanted);
    };
    if let Some(log) = &wanted.log {
        bound_log(Path::new(log), LOG_LIMIT)?;
    }
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let pending = dir.join("pending").exists();
    if !options.force && !pending && deployed.as_ref().is_some_and(|d| d.path == wanted.path) {
        return Ok(Ran::AlreadyDeployed);
    }

    let report = dir.join("report.json");
    let _ = fs::remove_file(&report);
    let started = SystemTime::now();
    let result = std::process::Command::new(&wanted.command)
        .arg(&wanted.path)
        .env(REPORT_VARIABLE, &report)
        .stdin(std::process::Stdio::null())
        .output();
    let finished = SystemTime::now();
    let (exit, output) = match result {
        Ok(out) => (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        ),
        Err(e) => (None, format!("{}: could not start: {e}\n", wanted.command)),
    };
    let outcome = Outcome::of(exit);
    let places = fs::read(&report).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let _ = fs::remove_file(&report);

    // Records only when the outcome changes; a repeat only counts.
    let previous: Option<Attempts> = read_json(&dir.join("attempts.json"))?;
    let same_path = previous.as_ref().filter(|p| p.path == wanted.path);
    let attempts = same_path.map_or(0, |p| p.attempts) + 1;
    let first_attempt = same_path.map_or_else(|| timestamp(started), |p| p.first_attempt.clone());
    let repeat = same_path.is_some_and(|p| p.outcome == outcome && p.exit == exit) && !options.force;
    let record = if repeat {
        None
    } else {
        let id = crate::check::run_id(started);
        let record = DeployRecord {
            deployment: name.to_owned(),
            commit: wanted.commit.clone(),
            path: wanted.path.clone(),
            command: wanted.command.clone(),
            outcome,
            exit,
            attempts,
            first_attempt: first_attempt.clone(),
            started: timestamp(started),
            finished: timestamp(finished),
            by: if options.agent { "agent" } else { "hand" }.into(),
            forced: options.force,
            places,
            output_tail: tail(&output, OUTPUT_TAIL_LINES),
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
    write_json(
        &dir.join("attempts.json"),
        &Attempts {
            path: wanted.path.clone(),
            commit: wanted.commit.clone(),
            outcome,
            exit,
            attempts,
            first_attempt,
            last_attempt: timestamp(started),
            record: began.clone(),
        },
    )?;
    if outcome == Outcome::Deployed {
        write_json(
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
    })
}

fn tail(text: &str, lines: usize) -> Vec<String> {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|l| (*l).to_owned())
        .collect()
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
}

pub fn status(root: &Path, name: &str) -> Result<Status, String> {
    let dir = folder(root, name)?;
    let wanted: Option<Deployment> = read_json(&dir.join("deployment.json"))?;
    let deployed: Option<Deployed> = read_json(&dir.join("deployed.json"))?;
    let pending = dir.join("pending").exists();
    let done = !pending && matches!((&wanted, &deployed), (Some(w), Some(d)) if w.path == d.path);
    Ok(Status {
        name: name.to_owned(),
        attempts: read_json(&dir.join("attempts.json"))?,
        wanted,
        deployed,
        pending,
        done,
    })
}

/// Why `wait` ended without the deployment.
#[derive(Debug, Clone, PartialEq)]
pub enum NotDeployed {
    TimedOut(String),
    /// The command failed (not "not yet") for the wanted path.
    Failed(String),
    /// The follower would not move the configuration to the channel's commit.
    NotFollowing(String),
}

impl std::fmt::Display for NotDeployed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotDeployed::TimedOut(why) | NotDeployed::Failed(why) | NotDeployed::NotFollowing(why) => f.write_str(why),
        }
    }
}

pub struct WaitOptions {
    /// Deployed only once the wanted commit is this one or comes after it.
    pub commit: Option<String>,
    pub timeout: Duration,
    pub poll: Duration,
}

/// Return once the wanted path is deployed (for `--commit`: once what is wanted comes from that
/// commit or a later one, and is deployed), or say why not: a timeout, a failed command, or a
/// follower that would not follow.
pub fn wait(root: &Path, name: &str, options: &WaitOptions) -> Result<Result<Status, NotDeployed>, String> {
    let began = Instant::now();
    let refused = follow_state(root).join(format!("{name}.refused"));
    loop {
        let now = status(root, name)?;
        let commit_reached = match (&options.commit, &now.wanted) {
            (None, wanted) => wanted.is_some(),
            (Some(_), None) => false,
            (Some(c), Some(w)) => is_ancestor(&w.repository, c, &w.commit)?,
        };
        if commit_reached && now.done {
            return Ok(Ok(now));
        }
        if !commit_reached && let Ok(reason) = fs::read_to_string(&refused) {
            return Ok(Err(NotDeployed::NotFollowing(format!(
                "the follower is not following: {}",
                reason.trim()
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
                match &options.commit {
                    Some(c) => format!("not deployed: the configuration doesn't want {c} or a later commit yet"),
                    None => "not deployed: nothing is wanted yet".into(),
                }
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

/// Whether `commit` is `of` or an ancestor of it, in `repository`. A commit Git doesn't know
/// (not yet fetched, or never) is not.
fn is_ancestor(repository: &str, commit: &str, of: &str) -> Result<bool, String> {
    if commit == of {
        return Ok(true);
    }
    let status = std::process::Command::new("git")
        .args(["-C", repository, "merge-base", "--is-ancestor", commit, of])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("git: {e}"))?;
    Ok(status.success())
}
