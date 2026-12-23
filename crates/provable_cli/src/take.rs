//! `provable take`: a repository takes the newest commit of an input that its publisher's
//! gate admitted, through its own gate.
//!
//! A repository that uses another through a flake input is behind it until someone moves
//! the lock, and nobody learns that a newer commit breaks it until someone does. This
//! does it as soon as the publisher's channel moves: it asks the channel what it admitted,
//! and when the lock names something else, it moves the lock on a commit of its own, in a
//! checkout of its own, and takes that commit through the repository's own target as
//! `provable admit` does. Admitted, the commit is pushed to the branch, and the repository
//! is at the newest proved commit of its input with its own evidence that it works there.
//! Refused, nothing is pushed, and the record says which commit of the input this
//! repository does not pass with, and at what.
//!
//! Either way a record is written (`takes/<input>/<at>-<commit>.json`), so that the
//! question "which of the repositories that use it is at this commit, and which is held,
//! and why" has an answer that was written down when it was found out. A commit that was
//! refused is not tried again until the channel names another, or the repository's branch
//! moves: one of the two has to change for the answer to.
//!
//! A take is a transaction on the branch (docs/design.md, The model). Its beginning is on
//! the disk before its commit is judged, since the branch moves with that, and its record
//! is its end. One that was cut short between the two is settled by the next take of the
//! input, before anything else: what the branch has says how it ended.
//!
//! The checkout a person works in is never written to. The work is done in a checkout of
//! this command's, made for the run and removed after it.

use crate::admit::Ended;
use crate::nix::{Land, Nix, Turn};
use provable_judgement::{Fetched, MayLand, NotTaken, Offer};
use provable_records::{DirectoryStore, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone)]
pub struct TakeOptions {
    /// A checkout of the repository that takes: asked for its remote and its objects, and
    /// never written to.
    pub flake: PathBuf,
    pub state: PathBuf,
    /// The flake input to move.
    pub input: String,
    /// The branch the lock is moved on, and the remote it is on.
    pub branch: String,
    pub remote: String,
    /// The publisher's target, whose channel says what it admitted.
    pub channel: String,
    /// The publisher's project, which its channel must name.
    pub project: String,
    /// SSH public keys, one of which must have signed the channel's commit for it to be
    /// taken; none: any commit the ref names is.
    pub signed_by: Vec<String>,
}

/// What became of the commit made for a take, as whoever admits says it.
pub struct Taken {
    pub ended: Ended,
    /// The judgement that it may land, when it was admitted.
    pub may_land: Option<MayLand>,
    /// The run of the checks, and the checks that did not pass.
    pub run: Option<String>,
    pub failed: Vec<String>,
    /// Why the channel of an admitted commit did not move, when it did not.
    pub unpublished: Option<String>,
    /// What was not met, when the gate refused it (`GateReport::unmet`).
    pub unmet: Option<String>,
}

/// One take, as it ended: `takes/<input>/<at>-<commit>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeRecord {
    pub input: String,
    /// The commit the publisher's gate admitted, the commit of its channel that says so,
    /// and the commit the lock named before.
    pub commit: String,
    pub channel_commit: String,
    pub from: String,
    /// The branch, the commit it was at, and the commit made on it that moves the lock.
    pub branch: String,
    pub branch_at: String,
    pub at: String,
    /// In words, for whoever reads it.
    pub said: String,
    /// What the take brings: the input's commits from the one the lock named to the one
    /// taken, each with what it claims (`crate::claims`). None when it could not be read,
    /// and why in `span_unread`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<crate::claims::Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_unread: Option<String>,
    /// The repository's checks that ended otherwise with the take than at the commit the
    /// branch was at (passed then and not now, or the other way), as its runs here say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<Differed>,
    /// How it ended (`ended`), with what there was by then.
    #[serde(flatten)]
    pub ended: TakeEnded,
}

/// A check of the repository's that ended otherwise with a take: its state before, at the
/// commit the branch was at, and after, in the take's run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Differed {
    pub check: String,
    pub before: String,
    pub after: String,
    /// The run before that it is compared with.
    pub run_before: String,
}

/// Of the steps of `run` in `state`, those that ended otherwise than the newest step of the
/// same name in another run here at `at` (with nothing changed in the tree): passed (or
/// reused) there and not in `run`, or the other way. A step with none there is not said.
pub fn differed(state: &Path, run: &str, at: &str) -> Vec<Differed> {
    let steps = |run: &Path| -> Vec<(String, serde_json::Value)> {
        fs::read_dir(run.join("steps"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|file| serde_json::from_slice::<serde_json::Value>(&fs::read(file.path()).ok()?).ok())
            .filter_map(|record| Some((record["step"].as_str()?.to_owned(), record)))
            .collect()
    };
    let passed = |record: &serde_json::Value| matches!(record["state"].as_str(), Some("Succeeded" | "Reused"));
    let runs = state.join("runs");
    let mut others: Vec<String> = fs::read_dir(&runs)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name != run)
        .collect();
    others.sort();
    let mut differed = vec![];
    for (check, after) in steps(&runs.join(run)) {
        if after["state"] == "NotStarted" {
            continue;
        }
        let before = others.iter().rev().find_map(|other| {
            steps(&runs.join(other)).into_iter().find_map(|(name, record)| {
                (name == check
                    && record["output"]["source"]["revision"] == at
                    && record["output"]["source"]["dirty"] == false
                    && record["state"] != "NotStarted")
                    .then(|| (other.clone(), record))
            })
        });
        if let Some((run_before, before)) = before
            && passed(&before) != passed(&after)
        {
            differed.push(Differed {
                check,
                before: before["state"].as_str().unwrap_or_default().to_owned(),
                after: after["state"].as_str().unwrap_or_default().to_owned(),
                run_before,
            });
        }
    }
    differed.sort_by(|a, b| a.check.cmp(&b.check));
    differed
}

/// The checks that ended otherwise, said beside what the span claims: a `refactor` claims
/// that nothing ends otherwise, which they contradict; the other kinds might explain them.
pub fn differed_said(differed: &[Differed], span: Option<&crate::claims::Span>) -> Option<String> {
    if differed.is_empty() {
        return None;
    }
    let checks: Vec<String> = differed
        .iter()
        .map(|d| format!("{} ({} then, {} now)", d.check, d.before, d.after))
        .collect();
    let mut said = format!("ended otherwise than before the take: {}", checks.join(", "));
    let claiming: Vec<&crate::claims::Change> = span
        .map(|span| span.commits.iter().filter(|c| !c.claims.changes.is_empty()).collect())
        .unwrap_or_default();
    let line = |change: &&crate::claims::Change| {
        format!(
            "{} {} ({})",
            &change.commit[..change.commit.len().min(12)],
            change.claims.changes.join(", "),
            change.subject
        )
    };
    let contradicted: Vec<String> = claiming
        .iter()
        .filter(|c| c.claims.changes.iter().any(|kind| kind == "refactor"))
        .map(line)
        .collect();
    let explaining: Vec<String> = claiming
        .iter()
        .filter(|c| c.claims.changes.iter().any(|kind| kind != "refactor"))
        .map(line)
        .collect();
    match explaining.is_empty() {
        true => said.push_str("; no commit it brings claims a change that might explain that"),
        false => said.push_str(&format!("; what might explain it: {}", explaining.join("; "))),
    }
    if !contradicted.is_empty() {
        said.push_str(&format!(
            "; it contradicts what these claim, that nothing ends otherwise: {}",
            contradicted.join("; ")
        ));
    }
    Some(said)
}

/// The commit a take made, and what it changes: the lock file, and whatever the
/// repository's own command moved with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub made: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<String>,
    /// The run of the repository's checks, when its target has any for this system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

/// How a take ended. Each ending holds what there was by then and no more: no commit
/// before one was made, no run before checks ran.
///
/// The names before `v3` are still read (`lock`, `also`, `checks`, `builds`, `refused`,
/// `not_pushed`): `refused` then meant a commit the gate did not admit or a channel that
/// could not be published, and is read as the first, which holds; `error` meant an
/// interrupted take too, and neither holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "ended", rename_all = "snake_case")]
pub enum TakeEnded {
    /// The input's source does not name the commit its channel admitted: nothing was
    /// committed.
    #[serde(alias = "lock")]
    LockNotMoved,
    /// What else names the input's commit, its crates or what the repository's own command
    /// moves, could not be moved: nothing was committed.
    #[serde(alias = "also")]
    CompanionFailed,
    /// The commit was made, and these checks of the repository's did not pass with it.
    #[serde(alias = "checks")]
    ChecksFailed {
        #[serde(flatten)]
        commit: Made,
        failed: Vec<String>,
    },
    /// A build entry was not built and read back.
    #[serde(alias = "builds")]
    BuildsFailed {
        #[serde(flatten)]
        commit: Made,
    },
    /// The gate judged the commit and did not admit it.
    #[serde(alias = "refused")]
    GateRefused {
        #[serde(flatten)]
        commit: Made,
    },
    /// The gate admitted the commit and could not publish its channel or land it.
    ChannelNotPublished {
        #[serde(flatten)]
        commit: Made,
    },
    /// Admitted, and the commit could not be pushed to the branch.
    #[serde(alias = "not_pushed")]
    AdmittedNotPushed {
        #[serde(flatten)]
        commit: Made,
    },
    /// Admitted and pushed to the branch.
    Admitted {
        #[serde(flatten)]
        commit: Made,
    },
    /// Stopped from outside while the commit's checks ran: nothing was learnt of it.
    Interrupted {
        #[serde(flatten)]
        commit: Made,
    },
    /// The take itself could not be carried out.
    Error,
}

impl TakeEnded {
    /// The name the record holds for it.
    pub fn name(&self) -> &'static str {
        match self {
            TakeEnded::LockNotMoved => "lock_not_moved",
            TakeEnded::CompanionFailed => "companion_failed",
            TakeEnded::ChecksFailed { .. } => "checks_failed",
            TakeEnded::BuildsFailed { .. } => "builds_failed",
            TakeEnded::GateRefused { .. } => "gate_refused",
            TakeEnded::ChannelNotPublished { .. } => "channel_not_published",
            TakeEnded::AdmittedNotPushed { .. } => "admitted_not_pushed",
            TakeEnded::Admitted { .. } => "admitted",
            TakeEnded::Interrupted { .. } => "interrupted",
            TakeEnded::Error => "error",
        }
    }

    /// Whether the same commit of the input, taken from the same commit of the branch,
    /// would end the same way: then it is held, and not tried until one of the two moves.
    /// That is so when the ending is a finding about the two commits together. It is not
    /// when the take was cut short or the trouble was in carrying it out (publishing,
    /// pushing, an interruption, an error): nothing was learnt, and it is tried again.
    pub fn holds(&self) -> bool {
        match self {
            TakeEnded::LockNotMoved
            | TakeEnded::CompanionFailed
            | TakeEnded::ChecksFailed { .. }
            | TakeEnded::BuildsFailed { .. }
            | TakeEnded::GateRefused { .. } => true,
            TakeEnded::ChannelNotPublished { .. }
            | TakeEnded::AdmittedNotPushed { .. }
            | TakeEnded::Admitted { .. }
            | TakeEnded::Interrupted { .. }
            | TakeEnded::Error => false,
        }
    }

    /// Whether it ended with nothing learnt of the two commits, and so is tried again.
    pub fn learnt_nothing(&self) -> bool {
        !self.holds() && !matches!(self, TakeEnded::Admitted { .. })
    }

    /// The commit that was made, where the take got that far.
    pub fn made(&self) -> Option<&Made> {
        match self {
            TakeEnded::LockNotMoved | TakeEnded::CompanionFailed | TakeEnded::Error => None,
            TakeEnded::ChecksFailed { commit, .. }
            | TakeEnded::BuildsFailed { commit }
            | TakeEnded::GateRefused { commit }
            | TakeEnded::ChannelNotPublished { commit }
            | TakeEnded::AdmittedNotPushed { commit }
            | TakeEnded::Admitted { commit }
            | TakeEnded::Interrupted { commit } => Some(commit),
        }
    }
}

impl Schema for TakeRecord {
    const SCHEMA: &'static str = "provable.take.v6";
    /// `v4` had no `differed`, and `v5` called a claim's `metrics` `measures`.
    const BEFORE: &'static [&'static str] = &[
        "provable.take.v1",
        "provable.take.v2",
        "provable.take.v3",
        "provable.take.v4",
        "provable.take.v5",
    ];
}

/// A take of an admitted commit, as the repository whose gate admitted it is told of it
/// (`<state>/taken_by/<target>/<commit>/<at>-<consumer>.json`): that a consumer took it and
/// was refused for it, a contradiction of what the input's gate admitted, or took it and
/// admitted it. The input learns a change it admitted broke a consumer without asking it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenBy {
    /// The consumer's checkout, the input's name there, and its take's record.
    pub consumer: String,
    pub input: String,
    pub take: String,
    pub target: String,
    pub commit: String,
    pub at: String,
    /// How the take ended (`TakeEnded::name`), and whether that contradicts the admission.
    pub ended: String,
    pub contradicts: bool,
    /// The consumer's checks that did not pass, when that is why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    pub said: String,
}

impl Schema for TakenBy {
    const SCHEMA: &'static str = "provable.taken_by.v1";
}

/// Tell each repository here whose gate admitted the commit `record` took for `target` (a
/// repository a run has happened in, `status::registered`) how the take ended, when it
/// says something of the commit: admitted, or refused for what the commit did with the
/// consumer's (its checks, its builds, its gate). An ending that says nothing of it (the
/// lock could not move, the consumer's own command failed, publishing, an interruption)
/// is not told. Returns the records written.
pub fn tell_input(cache: &Path, consumer: &Path, target: &str, record: &TakeRecord) -> Vec<PathBuf> {
    let contradicts = matches!(
        record.ended,
        TakeEnded::ChecksFailed { .. } | TakeEnded::BuildsFailed { .. } | TakeEnded::GateRefused { .. }
    );
    let admitted = matches!(
        record.ended,
        TakeEnded::Admitted { .. } | TakeEnded::AdmittedNotPushed { .. }
    );
    if !contradicts && !admitted {
        return vec![];
    }
    let consumer = consumer.canonicalize().unwrap_or_else(|_| consumer.to_path_buf());
    let told = TakenBy {
        consumer: consumer.display().to_string(),
        input: record.input.clone(),
        take: format!(
            "takes/{}/{}-{}.json",
            record.input,
            record.at.replace([':', '.'], ""),
            short(&record.commit)
        ),
        target: target.to_owned(),
        commit: record.commit.clone(),
        at: record.at.clone(),
        ended: record.ended.name().to_owned(),
        contradicts,
        failed: match &record.ended {
            TakeEnded::ChecksFailed { failed, .. } => failed.clone(),
            _ => vec![],
        },
        said: record.said.clone(),
    };
    let from = crate::roots::digest(&told.consumer);
    let mut written = vec![];
    for folder in crate::status::registered(cache) {
        let state = folder.join(".provable");
        if folder == consumer || !state.join("admissions").join(target).join(&record.commit).is_dir() {
            continue;
        }
        let Ok(name) = Name::new(format!(
            "taken_by/{target}/{}/{}-{from}.json",
            record.commit,
            record.at.replace([':', '.'], "")
        )) else {
            continue;
        };
        // What the input is told is evidence of the consumer's; not told, the take stands.
        match provable_records::create(&DirectoryStore::new(&state), &name, &told) {
            Ok(_) => written.push(state.join(name.as_str())),
            Err(error) => eprintln!("provable take: {} was not told: {error}", folder.display()),
        }
    }
    written
}

/// The newest of each consumer's takes of `commit` for `target`, as the repository whose
/// state folder is `state` was told of them.
pub fn taken_by(state: &Path, target: &str, commit: &str) -> Vec<TakenBy> {
    let folder = state.join("taken_by").join(target).join(commit);
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    let mut newest: std::collections::BTreeMap<String, TakenBy> = Default::default();
    for file in files {
        if let Some(told) = fs::read(&file)
            .ok()
            .and_then(|bytes| provable_records::decode::<TakenBy>(&bytes).ok())
        {
            newest.insert(told.consumer.clone(), told);
        }
    }
    newest.into_values().collect()
}

/// Runs what a repository says moves with an input: in the checkout, the command's words,
/// and the commit taken.
pub type Also<'a> = dyn FnMut(&Path, &[String], &str) -> Result<(), String> + 'a;

/// How a take ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Took {
    /// The publisher has no channel for the target yet.
    NoChannel { url: String, reference: String },
    /// The lock names what the channel admitted.
    Current { commit: String },
    /// The channel admitted `commit`, and what the input names still fetches the commit
    /// the lock has: the publisher's branch lands after its channel moves, and a take that
    /// looks between the two finds this. Nothing is recorded and nothing is held: the next
    /// look tries again.
    NotYet { commit: String, fetches: String },
    /// This commit was tried from this commit of the branch before, and did not get
    /// through: nothing has changed that could change that.
    Held(TakeRecord),
    /// Tried now: admitted and pushed, or not, as the record says.
    Tried(TakeRecord),
}

pub(crate) fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = crate::git::command()
        .arg("-C")
        .arg(dir)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} in {} ended with {}: {}",
            arguments.join(" "),
            dir.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The Git source the lock file names for `input`, and the commit it is locked to.
fn locked(lock: &str, input: &str) -> Result<(String, String), String> {
    let lock: serde_json::Value = serde_json::from_str(lock).map_err(|e| format!("flake.lock: {e}"))?;
    let key = lock["nodes"]["root"]["inputs"][input]
        .as_str()
        .ok_or(format!("flake.lock has no input {input:?}"))?;
    let node = &lock["nodes"][key]["locked"];
    match (node["type"].as_str(), node["url"].as_str(), node["rev"].as_str()) {
        (Some("git"), Some(url), Some(rev)) => Ok((url.to_owned(), rev.to_owned())),
        _ => Err(format!(
            "flake.lock does not lock the input {input:?} to a commit of a Git source (git+ssh or git+https), so its \
             channel cannot be asked"
        )),
    }
}

/// The records of takes of `commit` for `input`, oldest first.
fn tried(store: &dyn Store, input: &str, commit: &str) -> Vec<TakeRecord> {
    let Ok(prefix) = Name::new(format!("takes/{input}")) else {
        return vec![];
    };
    // A record's name begins with when it was made.
    let mut names = store.list(&prefix).unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| provable_records::read::<TakeRecord>(store, &name).ok()?)
        .filter(|record| record.commit == commit)
        .collect()
}

/// Every take recorded for `input`, oldest first by when it was made.
pub fn takes(state: &Path, input: &str) -> Vec<TakeRecord> {
    let store = DirectoryStore::new(state);
    let Ok(prefix) = Name::new(format!("takes/{input}")) else {
        return vec![];
    };
    let mut records: Vec<TakeRecord> = store
        .list(&prefix)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| provable_records::read::<TakeRecord>(&store, &name).ok()?)
        .collect();
    records.sort_by(|a, b| a.at.cmp(&b.at));
    records
}

/// Where one repository is with the newest commit of an input that any of those asked
/// about has a take of, as its own records say.
///
/// Written for a program as `{"stands": "at" | "held" | "unsettled" | "behind", "take":
/// the record, or null}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "stands", content = "take", rename_all = "snake_case")]
pub enum Stands {
    /// It took that commit: admitted through its own gate and pushed.
    At(TakeRecord),
    /// It tried that commit and found something about the two together; it does not try
    /// again until its branch or the input's channel moves.
    Held(TakeRecord),
    /// It tried that commit and the take did not finish or could not be carried out; it
    /// tries again.
    Unsettled(TakeRecord),
    /// It has no take of that commit; its newest take, when it has any, is of another.
    Behind(Option<TakeRecord>),
}

/// The newest commit of `input` that a take in any of `folders` is of, and where each
/// folder's repository is with it. Read from the folders' records alone: no remote is
/// asked, so this is what was found out when each take ran. A repository whose lock was
/// moved to the commit by hand has no take of it, and is said to be behind.
pub fn taken(input: &str, folders: &[PathBuf]) -> (Option<String>, Vec<(PathBuf, Stands)>) {
    let all: Vec<(PathBuf, Vec<TakeRecord>)> = folders
        .iter()
        .map(|folder| (folder.clone(), takes(&folder.join(".provable"), input)))
        .collect();
    let newest = all
        .iter()
        .flat_map(|(_, records)| records)
        .max_by(|a, b| a.at.cmp(&b.at))
        .map(|record| record.commit.clone());
    let stands = all
        .into_iter()
        .map(|(folder, mut records)| {
            let of_newest = records
                .iter()
                .rposition(|record| Some(&record.commit) == newest.as_ref());
            let stands = match of_newest.map(|at| records.swap_remove(at)) {
                None => Stands::Behind(records.pop()),
                Some(record) if matches!(record.ended, TakeEnded::Admitted { .. }) => Stands::At(record),
                Some(record) if record.ended.holds() => Stands::Held(record),
                Some(record) => Stands::Unsettled(record),
            };
            (folder, stands)
        })
        .collect();
    (newest, stands)
}

/// What `provable show taken --json` writes: for a program to read, as the lines are for a
/// person.
pub fn taken_json(input: &str, newest: Option<&str>, stands: &[(PathBuf, Stands)]) -> serde_json::Value {
    serde_json::json!({
        "schema": "provable.taken.v1",
        "input": input,
        "newest": newest,
        "repositories": stands
            .iter()
            .map(|(folder, stands)| {
                let mut said = serde_json::to_value(stands).expect("JSON");
                said["folder"] = folder.display().to_string().into();
                said
            })
            .collect::<Vec<_>>(),
    })
}

fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// One line for where a repository is, for a person.
pub fn stands_said(folder: &Path, stands: &Stands) -> String {
    let folder = folder.display();
    match stands {
        Stands::At(record) => format!("{folder}: at {}, admitted {}", short(&record.commit), record.at),
        Stands::Held(record) => format!(
            "{folder}: held at {}: {} was tried {} and ended {}: {}",
            short(&record.from),
            short(&record.commit),
            record.at,
            record.ended.name(),
            record.said
        ),
        Stands::Unsettled(record) => format!(
            "{folder}: not yet at {}: tried {} and ended {}, which is tried again: {}",
            short(&record.commit),
            record.at,
            record.ended.name(),
            record.said
        ),
        Stands::Behind(Some(record)) => format!(
            "{folder}: no take of it; its newest is of {}, {} and ended {}",
            short(&record.commit),
            record.at,
            record.ended.name()
        ),
        Stands::Behind(None) => format!("{folder}: no take recorded"),
    }
}

/// Take what the channel of `options.input` admitted, when the branch's lock names
/// something else: see the module. `update` moves the input in the lock file of the
/// checkout it is given (Nix's part), and `admit` takes that checkout's commit through the
/// repository's target.
/// The source commit `commit` stands for: itself, or, for a commit of a channel, the commit
/// its record says was admitted. Fetched from `url` into `holding` when it is not there.
fn source_commit(holding: &Path, url: &str, commit: &str) -> Result<String, String> {
    if git(holding, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_err() {
        git(holding, &["fetch", "--quiet", url, commit])?;
    }
    match git(holding, &["show", &format!("{commit}:channel.json")]) {
        Err(_) => Ok(commit.to_owned()),
        Ok(record) => serde_json::from_str::<serde_json::Value>(&record)
            .ok()
            .and_then(|record| record["commit"].as_str().map(str::to_owned))
            .ok_or(format!("channel.json of {commit} names no commit")),
    }
}

/// What moving the lock from `from` to `to` brings, with what each commit claims.
fn span_of(holding: &Path, url: &str, from: &str, to: &str) -> Result<crate::claims::Span, String> {
    let from = source_commit(holding, url, from)?;
    let to = source_commit(holding, url, to)?;
    crate::claims::span(holding, &from, &to)
}

/// Move the crates that `checkout` takes from the repository at `url` to its commit `to`,
/// when what they are built from is different there. When it is not they stay, and what is
/// said of that is returned. `holding` has the repository's commits.
fn crates_moved(checkout: &Path, holding: &Path, url: &str, to: &str) -> Result<Option<String>, String> {
    let lock = fs::read_to_string(checkout.join("Cargo.lock")).map_err(|e| format!("Cargo.lock: {e}"))?;
    let crates = crate::crates::Crates::of(&lock, url)?;
    source_commit(holding, url, &crates.at)?;
    if crates.changed(holding, to)?.is_empty() {
        return Ok(Some(format!(
            "Its crates stay at {}: what they are built from is the same ({}).",
            short(&crates.at),
            crates.names.join(", ")
        )));
    }
    crates.moved(checkout, url, to)?;
    Ok(None)
}

/// The name a take's record has.
fn recorded_as(record: &TakeRecord) -> Result<Name, String> {
    Name::new(format!(
        "takes/{}/{}-{}.json",
        record.input,
        record.at.replace([':', '.'], ""),
        short(&record.commit)
    ))
    .map_err(|e| e.to_string())
}

/// The take of `input` that has begun and has no end yet: what would be recorded of it if
/// nothing more came of it, an interruption, with the commit it made.
fn begun(input: &str) -> Result<Name, String> {
    Name::new(format!("take/{input}.begun.json")).map_err(|e| e.to_string())
}

fn end(state: &Path, input: &str) -> Result<(), String> {
    let path = state.join(begun(input)?.as_str());
    match fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {error}", path.display())),
        _ => Ok(()),
    }
}

/// Whether `branch` of `remote` has `commit`, asked of the remote.
fn on_branch(flake: &Path, remote: &str, branch: &str, commit: &str) -> Result<bool, String> {
    git(flake, &["fetch", "--quiet", remote, branch])?;
    let tip = git(flake, &["rev-parse", "FETCH_HEAD"])?;
    // One the branch had would have come with it.
    if git(flake, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_err() {
        return Ok(false);
    }
    Ok(git(flake, &["merge-base", "--is-ancestor", commit, &tip]).is_ok())
}

/// Settle the take of the input that was cut short, if one was: record how it ended, by
/// what the branch has now. The caller has the input's turn, so nobody is carrying it out.
/// Settling is itself safe to cut short: what is recorded is not recorded again.
fn settle(options: &TakeOptions) -> Result<Option<TakeRecord>, String> {
    let store = DirectoryStore::new(&options.state);
    let name = begun(&options.input)?;
    let Some(mut record) = provable_records::read::<TakeRecord>(&store, &name).map_err(|e| format!("{name}: {e}"))?
    else {
        return Ok(None);
    };
    let recorded = recorded_as(&record)?;
    let known = provable_records::read::<TakeRecord>(&store, &recorded).map_err(|e| format!("{recorded}: {e}"))?;
    if known.is_none() {
        let made = record
            .ended
            .made()
            .cloned()
            .ok_or(format!("{name} names no commit made"))?;
        if on_branch(&options.flake, &options.remote, &record.branch, &made.made)? {
            record.said = format!(
                "{} is at {}: the take was cut short before it said how it ended, and {} of {} has its commit, which \
                 only an admitted one is pushed to",
                record.input,
                short(&record.commit),
                record.branch,
                options.remote
            );
            record.ended = TakeEnded::Admitted { commit: made };
        }
        provable_records::create(&store, &recorded, &record).map_err(|e| format!("{recorded}: {e}"))?;
    }
    end(&options.state, &options.input)?;
    Ok(known.is_none().then_some(record))
}

pub fn take(
    nix: &dyn Nix,
    options: &TakeOptions,
    admit: &mut dyn FnMut(&Path, &Turn) -> Result<Taken, String>,
    also: &mut Also,
) -> Result<Took, String> {
    let flake = &options.flake;
    let folder = options.state.join("take");
    // By its whole path: Git is run in other folders and told of what is in this one, and a
    // path from here (`.provable`, as `--flake .` makes it) would name something else there.
    let folder = fs::create_dir_all(&folder)
        .and_then(|()| folder.canonicalize())
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    // One take of an input at a time in a state folder.
    let held =
        fs::File::create(folder.join(format!("{}.lock", options.input))).map_err(|e| format!("take lock: {e}"))?;
    held.lock().map_err(|e| format!("take lock: {e}"))?;
    let turn = Turn(std::sync::Arc::new(held));
    if let Some(settled) = settle(options)? {
        // One that was taken after all is this take's answer. One that was not is tried
        // again now, as after any interruption.
        if matches!(settled.ended, TakeEnded::Admitted { .. }) {
            return Ok(Took::Tried(settled));
        }
        eprintln!("provable take: the one begun {}: {}", settled.at, settled.said);
    }

    // The branch as its remote has it: what is taken is committed on top of that, whatever
    // the checkout holds.
    git(flake, &["fetch", "--quiet", &options.remote, &options.branch])?;
    let branch_at = git(flake, &["rev-parse", "FETCH_HEAD"])?;
    let lock = git(flake, &["show", &format!("{branch_at}:flake.lock")])?;
    let (url, from) = locked(&lock, &options.input)?;

    // What the publisher's channel names, read into a repository of this command's.
    let reference = crate::channel::reference(&options.channel);
    let named = git(flake, &["ls-remote", &url, &reference])?;
    let Some(channel_commit) = named.split_whitespace().next().map(str::to_owned) else {
        return Ok(Took::NoChannel { url, reference });
    };
    let holding = folder.join(format!("{}.git", options.input));
    if !holding.is_dir() {
        git(&folder, &["init", "--quiet", "--bare", &holding.display().to_string()])?;
    }
    git(
        &holding,
        &["fetch", "--quiet", &url, &format!("+{reference}:{reference}")],
    )?;
    if git(&holding, &["rev-parse", &reference])? != channel_commit {
        return Err(format!("{reference} of {url} moved while it was being read"));
    }
    // As a deployment that asks a channel requires it: the SSH signature on the channel's
    // commit by a key named for it, and, where a co-signing key is named, its post-quantum
    // co-signature too. Whoever breaks the classical key alone moves nothing taken here.
    if let Some(why) = crate::channel::not_signed(&holding, &options.channel, &channel_commit, &options.signed_by)? {
        return Err(format!(
            "{reference} of {url} names {channel_commit}, which {why} (--signed-by); not taking it"
        ));
    }
    let record = git(&holding, &["show", &format!("{channel_commit}:channel.json")])?;
    let record: serde_json::Value =
        serde_json::from_str(&record).map_err(|e| format!("channel.json of {channel_commit}: {e}"))?;
    if let Some(why) = crate::project::refused(&options.project, record["project"].as_str()) {
        return Err(format!(
            "{reference} of {url} names {channel_commit}, which {why} (--project); not taking it"
        ));
    }
    let commit = record["commit"]
        .as_str()
        .ok_or(format!("channel.json of {channel_commit} names no commit"))?
        .to_owned();
    let store = DirectoryStore::new(&options.state);
    let refused = tried(&store, &options.input, &commit)
        .into_iter()
        .rfind(|before| before.branch == options.branch)
        .filter(|before| before.ended.holds());
    let offer = Offer {
        commit: &commit,
        channel_commit: &channel_commit,
        locked: &from,
        branch_at: &branch_at,
        refused_at: refused.as_ref().map(|before| before.branch_at.as_str()),
    };
    match (offer.judge(), &refused) {
        (Ok(()), _) => {}
        (Err(NotTaken::Held), Some(before)) => return Ok(Took::Held(before.clone())),
        (Err(NotTaken::Current | NotTaken::Held), _) => return Ok(Took::Current { commit }),
    }

    // What the take brings, with what each commit of it claims: read before anything is
    // committed, so the commit that moves the lock can say it.
    let (span, span_unread) = match span_of(&holding, &url, &from, &commit) {
        Ok(span) => (Some(span), None),
        Err(why) => (None, Some(why)),
    };
    let brings = span.as_ref().map(|span| {
        let mut said = format!("\n\nIt brings {}:\n", span.summary());
        for line in span.said() {
            said.push_str(&format!("- {line}\n"));
        }
        said
    });

    // A checkout of this command's, at the branch as the remote has it.
    let checkout = folder.join(format!("{}.checkout", options.input));
    let remove = || {
        let _ = fs::remove_dir_all(&checkout);
        let _ = git(flake, &["worktree", "prune"]);
    };
    remove();
    git(
        flake,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            "--force",
            &checkout.display().to_string(),
            &branch_at,
        ],
    )?;
    let at = provable_steps::timestamp(SystemTime::now());
    let not_yet = std::cell::Cell::new(false);
    // What is known of the take before anything is done.
    let begins = TakeRecord {
        input: options.input.clone(),
        commit: commit.clone(),
        channel_commit: channel_commit.clone(),
        from: from.clone(),
        branch: options.branch.clone(),
        branch_at: branch_at.clone(),
        at,
        said: String::new(),
        span: span.clone(),
        span_unread,
        differed: vec![],
        ended: TakeEnded::Error,
    };
    let worked = (|| -> Result<(TakeEnded, String), String> {
        // What else the repository says moves with this input (`provable.takes`), read
        // from the branch as it is, before anything is changed.
        let with = nix.takes_with(&checkout, &options.input)?;
        nix.update_input(&checkout, &options.input)?;
        let now = fs::read_to_string(checkout.join("flake.lock")).map_err(|e| format!("flake.lock: {e}"))?;
        let (_, got) = locked(&now, &options.input)?;
        // What the input names is still what the lock has: the channel named the commit
        // and what the input fetches (the publisher's branch, which lands after its
        // channel moves) does not yet. Nothing was learnt about the two commits.
        // And so it is when what the input fetches is a commit before the admitted one, in
        // the publisher's history or its channel's: the input's source lags the channel
        // (a cache of what a ref names, a remote that has not caught up). That is the same
        // look made too early, whatever the lock had, and holding the repository for it
        // would hold it until the publisher's channel next moved.
        let before = |earlier: &str, later: &str| {
            earlier != later && git(&holding, &["merge-base", "--is-ancestor", earlier, later]).is_ok()
        };
        match offer.judge_fetched(&got, before(&got, &commit) || before(&got, &channel_commit)) {
            Fetched::Admitted => {}
            Fetched::NotYet => {
                not_yet.set(true);
                return Err(String::new());
            }
            Fetched::Another => {
                return Ok((
                    TakeEnded::LockNotMoved,
                    format!(
                        "{reference} of {url} says {commit} is admitted, and the input {} fetches {got}: what the \
                         input names is not what the channel admitted",
                        options.input
                    ),
                ));
            }
        }
        // The crates that come from the input's repository move only when they changed.
        let mut stay = None;
        if with.crates {
            match crates_moved(&checkout, &holding, &url, &commit) {
                Ok(said) => stay = said,
                Err(why) => {
                    return Ok((
                        TakeEnded::CompanionFailed,
                        format!(
                            "the crates the repository says move with {} could not be moved: {why}",
                            options.input
                        ),
                    ));
                }
            }
        }
        // A repository may name the input's commit in more than its lock file (another
        // lock that pins the same source). Its own command moves those, in the same
        // checkout, and they go in the same commit: one commit takes the input whole.
        if !with.also.is_empty()
            && let Err(why) = also(&checkout, &with.also, &commit)
        {
            return Ok((
                TakeEnded::CompanionFailed,
                format!(
                    "the command the repository says moves with {} ({}) did not succeed: {why}",
                    options.input,
                    with.also.join(" ")
                ),
            ));
        }
        git(&checkout, &["add", "--all"])?;
        git(
            &checkout,
            &[
                "commit",
                "--quiet",
                "-m",
                &format!(
                    "Take {}'s provable channel to {}\n\nThe commit its gate admitted, which {} of {url} names.{}{}\n\n\
                     Change: dependency",
                    options.input,
                    short(&commit),
                    reference,
                    stay.map(|said| format!(" {said}")).unwrap_or_default(),
                    brings.as_deref().unwrap_or_default().trim_end()
                ),
            ],
        )?;
        let moved = git(&checkout, &["rev-parse", "HEAD"])?;
        let changed: Vec<String> = git(&checkout, &["show", "--name-only", "--format=", &moved])?
            .lines()
            .map(str::to_owned)
            .collect();
        // On the disk before the branch can move.
        let beginning = TakeRecord {
            said: format!(
                "it was cut short before it said how it ended, and {} does not have its commit",
                options.branch
            ),
            ended: TakeEnded::Interrupted {
                commit: Made {
                    made: moved.clone(),
                    moved: changed.clone(),
                    run: None,
                },
            },
            ..begins.clone()
        };
        let name = begun(&options.input)?;
        provable_records::create(&store, &name, &beginning).map_err(|e| format!("{name}: {e}"))?;
        let taken = match admit(&checkout, &turn) {
            Ok(taken) => taken,
            // It may have failed after the branch moved.
            Err(why) => {
                return match on_branch(flake, &options.remote, &options.branch, &moved) {
                    Ok(true) => Ok((
                        TakeEnded::Admitted {
                            commit: Made {
                                made: moved,
                                moved: changed,
                                run: None,
                            },
                        },
                        format!(
                            "{} is at {} and pushed to {} of {}; then: {why}",
                            options.input,
                            short(&commit),
                            options.branch,
                            options.remote
                        ),
                    )),
                    _ => Err(why),
                };
            }
        };
        let failed = taken.failed;
        let commit_made = Made {
            made: moved.clone(),
            moved: changed,
            run: taken.run,
        };
        Ok(match taken.ended {
            Ended::Admitted => {
                // Never forced: a branch that moved meanwhile refuses it, and the next take
                // starts from where it is then.
                let to = Land {
                    remote: options.remote.clone(),
                    branch: options.branch.clone(),
                    turn: Some(turn.clone()),
                };
                let landed = match taken.may_land.filter(|may| may.commit() == moved) {
                    Some(may) => crate::channel::land(&checkout, may, &to),
                    None => Err(format!("nothing judged that {moved} may land")),
                };
                match landed {
                    Ok(_) => (
                        TakeEnded::Admitted { commit: commit_made },
                        format!(
                            "{} is at {}, admitted and pushed to {} of {}",
                            options.input,
                            short(&commit),
                            options.branch,
                            options.remote
                        ),
                    ),
                    Err(why) => (
                        TakeEnded::AdmittedNotPushed { commit: commit_made },
                        format!("admitted, and not pushed: {why}"),
                    ),
                }
            }
            Ended::Checks { interrupted: true } => (
                TakeEnded::Interrupted { commit: commit_made },
                "interrupted while its checks ran".to_owned(),
            ),
            Ended::Checks { .. } => {
                let said = format!(
                    "with {} at {} these checks do not pass: {}",
                    options.input,
                    short(&commit),
                    failed.join(", ")
                );
                (
                    TakeEnded::ChecksFailed {
                        commit: commit_made,
                        failed,
                    },
                    said,
                )
            }
            // A branch that moved during the take, or a channel off the branch's line: nothing
            // was learnt of the two commits, and the next take asks again.
            Ended::OffLine => (
                TakeEnded::ChannelNotPublished { commit: commit_made },
                format!(
                    "with {} at {} the commit could not land, so nothing was run{}",
                    options.input,
                    short(&commit),
                    taken.unpublished.map(|why| format!(": {why}")).unwrap_or_default()
                ),
            ),
            Ended::NotPublished => (
                TakeEnded::ChannelNotPublished { commit: commit_made },
                format!(
                    "with {} at {} the gate admitted the commit, and its channel was not published or the commit \
                     not landed{}",
                    options.input,
                    short(&commit),
                    taken.unpublished.map(|why| format!(": {why}")).unwrap_or_default()
                ),
            ),
            Ended::Builds => (
                TakeEnded::BuildsFailed { commit: commit_made },
                format!(
                    "with {} at {} a build entry was not built and read back",
                    options.input,
                    short(&commit)
                ),
            ),
            Ended::Refused => (
                TakeEnded::GateRefused { commit: commit_made },
                format!(
                    "with {} at {} the gate did not admit the commit{}",
                    options.input,
                    short(&commit),
                    taken.unmet.map(|what| format!(": {what}")).unwrap_or_default()
                ),
            ),
        })
    })();
    remove();
    if not_yet.get() {
        return Ok(Took::NotYet { commit, fetches: from });
    }
    let (ended, said) = match worked {
        Ok((ended, said)) => (ended, said),
        Err(why) => (TakeEnded::Error, why),
    };
    // What it brought is said beside how it ended: a check that no longer passes is most of
    // the way explained by what the input's commits claim.
    let said = match (&span, ended.made()) {
        (Some(span), Some(_)) => format!("{said}; it brings {}", span.summary()),
        _ => said,
    };
    // And the repository's checks that ended otherwise than at the commit the branch was
    // at, beside the claims that might explain them.
    let differed = match ended.made().and_then(|made| made.run.as_deref()) {
        Some(run) => differed(&options.state, run, &branch_at),
        None => vec![],
    };
    let said = match differed_said(&differed, span.as_ref()) {
        Some(more) => format!("{said}; {more}"),
        None => said,
    };
    let record = TakeRecord {
        differed,
        said,
        ended,
        ..begins
    };
    // An error is tried again, and one that comes back word for word is not written
    // again: the record of the first says it, and none accrues for each look.
    if record.ended == TakeEnded::Error
        && tried(&store, &options.input, &commit).last().is_some_and(|before| {
            before.ended == TakeEnded::Error && before.said == record.said && before.branch_at == record.branch_at
        })
    {
        end(&options.state, &options.input)?;
        return Ok(Took::Tried(record));
    }
    let name = recorded_as(&record)?;
    provable_records::create(&store, &name, &record).map_err(|e| format!("{name}: {e}"))?;
    end(&options.state, &options.input)?;
    Ok(Took::Tried(record))
}

impl TakeRecord {
    /// How the take ended, as its repository says it where others read it
    /// ([`crate::channel::Took`]): the commits and the names of its checks, and none of
    /// the words said of it.
    pub fn took(&self) -> crate::channel::Took {
        let (made, failed) = match &self.ended {
            TakeEnded::ChecksFailed { commit, failed } => (Some(commit.made.clone()), failed.clone()),
            other => (
                serde_json::to_value(other)
                    .ok()
                    .and_then(|ended| ended["made"].as_str().map(str::to_owned)),
                vec![],
            ),
        };
        crate::channel::Took {
            // Who took is said where it is published, by the repository that does.
            project: None,
            input: self.input.clone(),
            commit: self.commit.clone(),
            channel_commit: self.channel_commit.clone(),
            from: self.from.clone(),
            branch: self.branch.clone(),
            branch_at: self.branch_at.clone(),
            made,
            at: self.at.clone(),
            ended: self.ended.name().to_owned(),
            failed,
            differed: self
                .differed
                .iter()
                .map(|differed| (differed.check.clone(), differed.before.clone(), differed.after.clone()))
                .collect(),
        }
    }
}
