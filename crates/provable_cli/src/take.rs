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
//! Either way that is on record ([`TakeRecord`]), so that the
//! question "which of the repositories that use it is at this commit, and which is held,
//! and why" has an answer that was written down when it was found out. A commit that was
//! refused is not tried again until the channel names another, or the repository's branch
//! moves: one of the two has to change for the answer to.
//!
//! A take is a transaction on the branch (docs/design.md, The model). Its beginning is on
//! the disk before its commit is judged, since the branch moves with that. The commit is
//! admitted, and pushed, by an attempt of its own (`crate::attempt`), named after the take. A
//! take that was cut short is settled by the next take of the input, before anything else:
//! how its attempt to admit ended says how it did.
//! The checkout a person works in is never written to. The work is done in a checkout of
//! this command's, made for the run and removed after it.

use crate::git::{Checkout, git, is_after, short};
use crate::nix::Nix;
use provable_judgement::{Fetched, NotTaken, Offer};
use provable_records::{DirectoryStore, Name, Schema, files};
use provable_steps::admission::{self, Has};
use provable_steps::attempt::{Attempts, Began, Effect, Ended, Open, Work};
use provable_steps::runs::RunRecord;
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
    /// The target the commit that moves it is admitted to.
    pub target: String,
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

/// What a take begins with: an attempt to move the branch's lock (`provable_steps::attempt`),
/// recorded in `attempts/take/<input>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taking {
    /// The commit the publisher's gate admitted, the commit of its channel that says so,
    /// and the commit the lock named before.
    pub commit: String,
    pub channel_commit: String,
    pub from: String,
    /// The branch, and the commit it was at.
    pub branch: String,
    pub branch_at: String,
    /// The commit made on it that moves the lock. None for a take that ended before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
    /// What the take brings: the input's commits from the one the lock named to the one
    /// taken, each with what it claims (`crate::claims`). None when it could not be read,
    /// and why in `span_unread`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<crate::claims::Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_unread: Option<String>,
}

impl Work for Taking {
    const KIND: &'static str = "take";
    type Found = Found;
}

/// The commit a take made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Made {
    pub commit: String,
    /// What it changes: the lock file, and whatever the repository's own command moved.
    pub moved: Vec<String>,
}

/// How a take ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub came: Came,
    /// The attempt that was to admit the commit made ([`admission::Admission`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<String>,
    /// The run of the repository's checks, when its target has any for this system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Those that did not pass in it, when that is how it ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// Those that ended otherwise with the take than at the commit the branch was at (passed
    /// then and not now, or the other way), as its runs here say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<Differed>,
}

/// What a take came to: what the attempt to admit its commit did, or why it made none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Came {
    Unmade(Unmade),
    Attempt(admission::Came),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unmade {
    /// The input's source does not name the commit its channel admitted.
    LockNotMoved,
    /// What else names the input's commit, its crates or what the repository's own command
    /// moves, could not be moved.
    CompanionFailed,
}

/// Whether a take that came to this, by its name, learnt nothing of the two commits (the
/// input's and the branch's), and so is tried again: it was cut short, or the trouble was in
/// carrying it out. Any other that was not admitted is a finding about the two together, and
/// holds until one of them moves.
pub fn tried_again(came: &str) -> bool {
    ["not_published", "off_line", "interrupted", "cut_short", "error"].contains(&came)
}

impl Came {
    pub const ADMITTED: Came = Came::Attempt(admission::Came::Admitted);

    /// The name the record holds for it.
    pub fn name(&self) -> String {
        let name = serde_json::to_value(self).expect("a name");
        name.as_str().expect("a name").to_owned()
    }

    /// Whether the same commit of the input is not tried again from the same commit of the
    /// branch ([`tried_again`]).
    pub fn holds(&self) -> bool {
        *self != Came::ADMITTED && !self.learnt_nothing()
    }

    pub fn learnt_nothing(&self) -> bool {
        tried_again(&self.name())
    }

    /// What the take came to, by how the attempt to admit its commit `ended`. Only an
    /// admitted commit is pushed, so where the branch has it, and the channel too where there
    /// is one, the take was made, whatever came after; and where one of the two has it, it
    /// was admitted.
    fn of(ended: &admission::Ended) -> Came {
        use admission::Came::{Admitted, CutShort, Error, NotPublished};
        let found = &ended.found;
        let on_branch = found.branch == Some(Has::Yes);
        Came::Attempt(match found.came {
            CutShort | Error | NotPublished if on_branch && matches!(found.channel, None | Some(Has::Yes)) => Admitted,
            CutShort | Error if on_branch || found.channel == Some(Has::Yes) => NotPublished,
            came => came,
        })
    }
}

/// One take, by its two records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TakeRecord {
    pub began: Began<Taking>,
    pub ended: Ended<Found>,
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

impl From<&(String, String, String)> for Differed {
    /// As a repository says it of its takes, which names no run.
    fn from((check, before, after): &(String, String, String)) -> Differed {
        Differed {
            check: check.clone(),
            before: before.clone(),
            after: after.clone(),
            run_before: String::new(),
        }
    }
}

/// The steps recorded in a run's folder, each with its name, in the order they were declared.
fn steps(run: &Path) -> Vec<(String, serde_json::Value)> {
    files::within(&run.join("steps"))
        .iter()
        .filter_map(|file| files::json::<serde_json::Value>(file))
        .filter_map(|record| Some((record["step"].as_str()?.to_owned(), record)))
        .collect()
}

fn passed(record: &serde_json::Value) -> bool {
    matches!(record["state"].as_str(), Some("Succeeded" | "Reused"))
}

/// Of the `runs` an attempt made, the one of the repository's checks, and those that did not
/// pass in it.
fn checked(state: &Path, runs: &[String]) -> (Option<String>, Vec<String>) {
    let of_checks = |run: &&String| {
        files::record::<RunRecord>(&state.join("runs").join(run).join("run.json"))
            .is_some_and(|record| record.command != "build")
    };
    let Some(run) = runs.iter().find(of_checks) else {
        return (None, vec![]);
    };
    let failed = steps(&state.join("runs").join(run))
        .into_iter()
        .filter(|(_, record)| !passed(record))
        .map(|(name, _)| name)
        .collect();
    (Some(run.clone()), failed)
}

/// Of the steps of `run` in `state`, those that ended otherwise than the newest step of the
/// same name in another run here at `at` (with nothing changed in the tree): passed (or
/// reused) there and not in `run`, or the other way. A step with none there is not said.
pub fn differed(state: &Path, run: &str, at: &str) -> Vec<Differed> {
    let runs = state.join("runs");
    let others: Vec<String> = files::names(&runs).into_iter().filter(|name| name != run).collect();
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
            short(&change.commit),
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
    /// How the take ended (`Came::name`), and whether that contradicts the admission.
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
    use admission::Came::{Admitted, BuildsFailed, ChecksFailed, NotPublished, Refused};
    let (began, found) = (&record.began, &record.ended.found);
    let contradicts = match found.came {
        Came::Attempt(ChecksFailed | BuildsFailed | Refused) => true,
        // One that could not be published was admitted all the same.
        Came::Attempt(Admitted | NotPublished) => false,
        _ => return vec![],
    };
    let (input, commit) = (&began.of, &began.work.commit);
    let consumer = consumer.canonicalize().unwrap_or_else(|_| consumer.to_path_buf());
    let told = TakenBy {
        consumer: consumer.display().to_string(),
        input: input.clone(),
        take: recorded_as(Path::new(""), input, &began.name).display().to_string(),
        target: target.to_owned(),
        commit: commit.clone(),
        at: began.began.clone(),
        ended: found.came.name(),
        contradicts,
        failed: found.failed.clone(),
        said: record.ended.said.clone(),
    };
    let from = provable_records::digest(&told.consumer);
    let mut written = vec![];
    for folder in crate::status::registered(cache) {
        let state = folder.join(".provable");
        if folder == consumer || !state.join("admissions").join(target).join(commit).is_dir() {
            continue;
        }
        let Ok(name) = Name::new(format!("taken_by/{target}/{commit}/{}-{from}.json", began.name)) else {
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
    let mut newest: std::collections::BTreeMap<String, TakenBy> = Default::default();
    for told in files::within(&folder)
        .iter()
        .filter_map(|file| files::record::<TakenBy>(file))
    {
        newest.insert(told.consumer.clone(), told);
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

/// Every take of `input` that ended, oldest first by when it began.
pub fn takes(state: &Path, input: &str) -> Vec<TakeRecord> {
    let all = attempts(state, input).and_then(|takes| takes.all().map_err(|e| e.to_string()));
    all.unwrap_or_default()
        .into_iter()
        .filter_map(|take| {
            Some(TakeRecord {
                began: take.began,
                ended: take.ended?,
            })
        })
        .collect()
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
        .max_by(|a, b| a.began.began.cmp(&b.began.began))
        .map(|record| record.began.work.commit.clone());
    let stands = all
        .into_iter()
        .map(|(folder, mut records)| {
            let of_newest = records
                .iter()
                .rposition(|record| Some(&record.began.work.commit) == newest.as_ref());
            let stands = match of_newest.map(|at| records.swap_remove(at)) {
                None => Stands::Behind(records.pop()),
                Some(record) if record.ended.found.came == Came::ADMITTED => Stands::At(record),
                Some(record) if record.ended.found.came.holds() => Stands::Held(record),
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
        "schema": "provable.taken.v2",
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

/// One line for where a repository is, for a person.
pub fn stands_said(folder: &Path, stands: &Stands) -> String {
    let folder = folder.display();
    let (Stands::At(take) | Stands::Held(take) | Stands::Unsettled(take) | Stands::Behind(Some(take))) = stands else {
        return format!("{folder}: no take recorded");
    };
    let (at, from, commit) = (
        &take.began.began,
        short(&take.began.work.from),
        short(&take.began.work.commit),
    );
    let (came, said) = (take.ended.found.came.name(), &take.ended.said);
    match stands {
        Stands::At(_) => format!("{folder}: at {commit}, admitted {at}"),
        Stands::Held(_) => format!("{folder}: held at {from}: {commit} was tried {at} and ended {came}: {said}"),
        Stands::Unsettled(_) => {
            format!("{folder}: not yet at {commit}: tried {at} and ended {came}, which is tried again: {said}")
        }
        Stands::Behind(_) => format!("{folder}: no take of it; its newest is of {commit}, {at} and ended {came}"),
    }
}

/// The source commit `commit` stands for: itself, or, for a commit of a channel, the commit
/// its record says was admitted. Fetched from `url` into `holding` when it is not there.
fn source_commit(holding: &Path, url: &str, commit: &str) -> Result<String, String> {
    if !crate::git::has(holding, commit) {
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

/// The takes of `input` recorded in the state folder `state`. The turn on the input
/// (`take/<input>.lock`) is their lock.
pub(crate) fn attempts(state: &Path, input: &str) -> Result<Attempts<Taking>, String> {
    Attempts::new(folder(state), input).map_err(|e| e.to_string())
}

fn folder(state: &Path) -> PathBuf {
    state.join("attempts").join(Taking::KIND)
}

/// The inputs that a take is recorded of in `state`.
pub fn inputs(state: &Path) -> Vec<String> {
    files::names(&folder(state))
}

/// The record of how the take `name` of `input` ended.
pub fn recorded_as(state: &Path, input: &str, name: &str) -> PathBuf {
    folder(state).join(input).join(format!("{name}.ended.json"))
}

/// The take of `input` that has begun and has no end: one going on, or one cut short that the
/// next take settles.
pub fn open(state: &Path, input: &str) -> Option<Began<Taking>> {
    Some(attempts(state, input).ok()?.open().ok()?.pop()?.began)
}

/// The attempt that admits the commit of the take that `began`.
fn admission_of(began: &Began<Taking>) -> String {
    format!("take-{}-{}", began.of, began.name)
}

/// Settle the takes of the input that were cut short: record how each ended, by how its
/// attempt to admit did. The caller has the input's turn, so nobody is carrying one out. The
/// newest of them.
fn settle(options: &TakeOptions) -> Result<Option<TakeRecord>, String> {
    let mut settled = None;
    for open in attempts(&options.state, &options.input)?.open()? {
        let by = format!("a later take of {}", options.input);
        let admission = admission_of(&open.began);
        let ended = crate::attempt::settled(&options.flake, &options.state, &options.target, &admission, &by)?;
        let (ended, effect) = match ended {
            Some(ended) => (came(&options.state, &open.began, &ended), ended.effect),
            None => (
                Found::of(Came::Attempt(admission::Came::CutShort)).said(&format!(
                    "it was cut short before it said how it ended, and {} does not have its commit",
                    open.began.work.branch
                )),
                Some(Effect::Undone),
            ),
        };
        settled = Some(end(options, open, ended, effect, Some(by))?);
    }
    Ok(settled)
}

impl Found {
    pub(crate) fn of(came: Came) -> Found {
        Found {
            came,
            admission: None,
            run: None,
            failed: vec![],
            differed: vec![],
        }
    }

    fn said(self, said: &str) -> (Found, String) {
        (self, said.to_owned())
    }
}

/// How the take that `began` ended, and that in words, by what came of the attempt to admit
/// the commit it made.
fn came(state: &Path, began: &Began<Taking>, attempt: &admission::Ended) -> (Found, String) {
    let (run, failed) = checked(state, &attempt.found.runs);
    let mut found = Found {
        admission: Some(admission_of(began)),
        run,
        ..Found::of(Came::of(attempt))
    };
    let (input, at, branch) = (&began.of, short(&began.work.commit), &began.work.branch);
    let said = match (found.came, attempt.found.came) {
        (Came::ADMITTED, admission::Came::Admitted) => {
            format!("{input} is at {at}, admitted and pushed to {branch}")
        }
        (Came::ADMITTED, _) => format!("{input} is at {at} and pushed to {branch}; then: {}", attempt.said),
        (Came::Attempt(admission::Came::ChecksFailed), _) => {
            found.failed = failed;
            let failed = found.failed.join(", ");
            format!("with {input} at {at} these checks do not pass: {failed}")
        }
        _ => format!("with {input} at {at}: {}", attempt.said),
    };
    (found, said)
}

/// What a take read before it judged or changed anything.
struct Reading {
    /// The branch's commit at its remote, which what is taken is committed on top of.
    branch_at: String,
    /// Where the input is fetched from, and the commit of it the branch's lock names.
    url: String,
    from: String,
    /// The channel's ref there, and the commit the ref names.
    reference: String,
    channel_commit: String,
    /// The commit the channel says is admitted.
    commit: String,
    /// A repository of this command's that has the channel's commits, and the publisher's.
    holding: PathBuf,
}

/// Read the branch as its remote has it, whatever the checkout holds, and what the
/// publisher's channel names, refusing one that is not signed as `options` asks or is
/// another project's. `folder` is where this command keeps its repositories. The other
/// answer is that the input publishes no such channel.
fn read(options: &TakeOptions, folder: &Path) -> Result<Result<Reading, Took>, String> {
    let flake = &options.flake;
    git(flake, &["fetch", "--quiet", &options.remote, &options.branch])?;
    let branch_at = git(flake, &["rev-parse", "FETCH_HEAD"])?;
    let lock = git(flake, &["show", &format!("{branch_at}:flake.lock")])?;
    let (url, from) = locked(&lock, &options.input)?;

    let reference = crate::channel::reference(&options.channel);
    let named = git(flake, &["ls-remote", &url, &reference])?;
    let Some(channel_commit) = named.split_whitespace().next().map(str::to_owned) else {
        return Ok(Err(Took::NoChannel { url, reference }));
    };
    let holding = folder.join(format!("{}.git", options.input));
    if !holding.is_dir() {
        git(folder, &["init", "--quiet", "--bare", &holding.display().to_string()])?;
    }
    git(
        &holding,
        &["fetch", "--quiet", &url, &format!("+{reference}:{reference}")],
    )?;
    if git(&holding, &["rev-parse", &reference])? != channel_commit {
        return Err(format!("{reference} of {url} moved while it was being read"));
    }
    let refused = |why: String, option: &str| {
        Err(format!(
            "{reference} of {url} names {channel_commit}, which {why} ({option}); not taking it"
        ))
    };
    // As a deployment that asks a channel requires it: the SSH signature on the channel's
    // commit by a key named for it, and, where a co-signing key is named, its post-quantum
    // co-signature too. Whoever breaks the classical key alone moves nothing taken here.
    if let Some(why) = crate::channel::not_signed(&holding, &options.channel, &channel_commit, &options.signed_by)? {
        return refused(why, "--signed-by");
    }
    let record = git(&holding, &["show", &format!("{channel_commit}:channel.json")])?;
    let record: serde_json::Value =
        serde_json::from_str(&record).map_err(|e| format!("channel.json of {channel_commit}: {e}"))?;
    if let Some(why) = crate::project::refused(&options.project, record["project"].as_str()) {
        return refused(why, "--project");
    }
    let commit = record["commit"]
        .as_str()
        .ok_or(format!("channel.json of {channel_commit} names no commit"))?
        .to_owned();
    Ok(Ok(Reading {
        branch_at,
        url,
        from,
        reference,
        channel_commit,
        commit,
        holding,
    }))
}

/// Why no commit was made to take the input with.
enum NotMade {
    /// What the input fetches is not yet what its channel admitted: a look made too early,
    /// from which nothing was learnt about the two commits.
    NotYet,
    /// The take ended here, and why.
    Ended(Unmade, String),
    Failed(String),
}

impl From<String> for NotMade {
    fn from(why: String) -> Self {
        NotMade::Failed(why)
    }
}

impl Reading {
    /// Commit in `checkout`, which is at the branch, the lock moved to what the channel
    /// admitted, with whatever else the repository says moves with this input: one commit
    /// takes the input whole.
    fn commits(
        &self,
        nix: &dyn Nix,
        options: &TakeOptions,
        offer: &Offer,
        checkout: &Path,
        span: Option<&crate::claims::Span>,
        also: &mut Also,
    ) -> Result<Made, NotMade> {
        let (input, url, reference) = (&options.input, &self.url, &self.reference);
        // What moves with the input (`provable.takes`) is read from the branch as it is,
        // before anything is changed.
        let with = nix.takes_with(checkout, input)?;
        nix.update_input(checkout, input)?;
        let now = fs::read_to_string(checkout.join("flake.lock")).map_err(|e| format!("flake.lock: {e}"))?;
        let (_, got) = locked(&now, input)?;
        // The input may still fetch what the lock has: the channel named the commit, and what
        // the input fetches (the publisher's branch, which lands after its channel moves) does
        // not yet. Or it fetches a commit before the admitted one, in the publisher's history
        // or its channel's (a cache of what a ref names, a remote that has not caught up). Both
        // are the same look made too early, and holding the repository for it would hold it
        // until the publisher's channel next moved.
        let before = |later: &str| got != later && is_after(&self.holding, &got, later);
        match offer.judge_fetched(&got, before(&self.commit) || before(&self.channel_commit)) {
            Fetched::Admitted => {}
            Fetched::NotYet => return Err(NotMade::NotYet),
            Fetched::Another => {
                return Err(NotMade::Ended(
                    Unmade::LockNotMoved,
                    format!(
                        "{reference} of {url} says {} is admitted, and the input {input} fetches {got}: what the \
                         input names is not what the channel admitted",
                        self.commit
                    ),
                ));
            }
        }
        let companion = |why: String| NotMade::Ended(Unmade::CompanionFailed, why);
        // The crates that come from the input's repository move only when they changed.
        let stay = match with.crates {
            true => crates_moved(checkout, &self.holding, url, &self.commit).map_err(|why| {
                companion(format!(
                    "the crates the repository says move with {input} could not be moved: {why}"
                ))
            })?,
            false => None,
        };
        // A repository may name the input's commit in more than its lock file (another lock
        // that pins the same source). Its own command moves those, in the same checkout.
        if !with.also.is_empty() {
            also(checkout, &with.also, &self.commit).map_err(|why| {
                companion(format!(
                    "the command the repository says moves with {input} ({}) did not succeed: {why}",
                    with.also.join(" ")
                ))
            })?;
        }
        let mut message = format!(
            "Take {input}'s provable channel to {}\n\nThe commit its gate admitted, which {reference} of {url} names.",
            short(&self.commit)
        );
        if let Some(said) = stay {
            message.push_str(&format!(" {said}"));
        }
        if let Some(span) = span {
            message.push_str(&format!("\n\nIt brings {}:", span.summary()));
            for line in span.said() {
                message.push_str(&format!("\n- {line}"));
            }
        }
        message.push_str("\n\nChange: dependency");
        git(checkout, &["add", "--all"])?;
        git(checkout, &["commit", "--quiet", "-m", &message])?;
        let made = git(checkout, &["rev-parse", "HEAD"])?;
        let moved = git(checkout, &["show", "--name-only", "--format=", &made])?;
        Ok(Made {
            commit: made,
            moved: moved.lines().map(str::to_owned).collect(),
        })
    }
}

/// Record how the take `open` ended: what it `found`, and that in words, beside what that
/// says of the commits it brought.
fn end(
    options: &TakeOptions,
    open: Open<Taking>,
    (mut found, mut said): (Found, String),
    effect: Option<Effect>,
    settled_by: Option<String>,
) -> Result<TakeRecord, String> {
    let began = open.began.clone();
    let work = &began.work;
    // What it brought is said beside how it ended: a check that no longer passes is most of
    // the way explained by what the input's commits claim.
    if let (Some(span), Some(_)) = (&work.span, &work.made) {
        said.push_str(&format!("; it brings {}", span.summary()));
    }
    // And the repository's checks that ended otherwise than at the commit the branch was at,
    // beside the claims that might explain them.
    if let Some(run) = &found.run {
        found.differed = differed(&options.state, run, &work.branch_at);
    }
    if let Some(more) = differed_said(&found.differed, work.span.as_ref()) {
        said.push_str(&format!("; {more}"));
    }
    let ended = Ended {
        effect,
        said,
        ended: provable_steps::timestamp(SystemTime::now()),
        settled_by,
        found,
    };
    open.end(&ended)
        .map_err(|e| format!("how the take {} ended: {e}", began.name))?;
    Ok(TakeRecord { began, ended })
}

/// Take what the channel of `options.input` admitted, when the branch's lock names
/// something else: see the module. `update` moves the input in the lock file of the
/// checkout it is given (Nix's part), and `admit` admits that checkout's commit to the target
/// and pushes it to the branch, as the attempt it is told the name of.
pub fn take(
    nix: &dyn Nix,
    options: &TakeOptions,
    admit: &mut dyn FnMut(&Path, &str) -> Result<admission::Ended, String>,
    also: &mut Also,
) -> Result<Took, String> {
    let folder = options.state.join("take");
    // By its whole path: Git is run in other folders and told of what is in this one, and a
    // path from here (`.provable`, as `--flake .` makes it) would name something else there.
    let folder = fs::create_dir_all(&folder)
        .and_then(|()| folder.canonicalize())
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    // One take of an input at a time in a state folder.
    let turn =
        fs::File::create(folder.join(format!("{}.lock", options.input))).map_err(|e| format!("take lock: {e}"))?;
    turn.lock().map_err(|e| format!("take lock: {e}"))?;
    if let Some(settled) = settle(options)? {
        // One that was taken after all is this take's answer, and so is one that was refused:
        // whoever is told how takes ended has not been told of it. Any other is tried again
        // now, as after any interruption.
        if !settled.ended.found.came.learnt_nothing() {
            return Ok(Took::Tried(settled));
        }
        eprintln!(
            "provable take: the one begun {}: {}",
            settled.began.began, settled.ended.said
        );
    }

    let reading = match read(options, &folder)? {
        Ok(reading) => reading,
        Err(none) => return Ok(none),
    };
    let commit = &reading.commit;
    let tried: Vec<TakeRecord> = takes(&options.state, &options.input)
        .into_iter()
        .filter(|before| &before.began.work.commit == commit)
        .collect();
    let refused = tried
        .iter()
        .rfind(|before| before.began.work.branch == options.branch)
        .filter(|before| before.ended.found.came.holds());
    let offer = Offer {
        commit,
        channel_commit: &reading.channel_commit,
        locked: &reading.from,
        branch_at: &reading.branch_at,
        refused_at: refused.map(|before| before.began.work.branch_at.as_str()),
    };
    match (offer.judge(), refused) {
        (Ok(()), _) => {}
        (Err(NotTaken::Held), Some(before)) => return Ok(Took::Held(before.clone())),
        (Err(NotTaken::Current | NotTaken::Held), _) => return Ok(Took::Current { commit: commit.clone() }),
    }

    // What the take brings, with what each commit of it claims: read before anything is
    // committed, so the commit that moves the lock can say it.
    let (span, span_unread) = match span_of(&reading.holding, &reading.url, &reading.from, commit) {
        Ok(span) => (Some(span), None),
        Err(why) => (None, Some(why)),
    };
    // A checkout of this command's, at the branch as the remote has it.
    let place = folder.join(format!("{}.checkout", options.input));
    let checkout = Checkout::new(&options.flake, place, &reading.branch_at)?;
    let made = reading.commits(nix, options, &offer, &checkout.folder, span.as_ref(), also);
    let mut taking = Taking {
        commit: commit.clone(),
        channel_commit: reading.channel_commit.clone(),
        from: reading.from.clone(),
        branch: options.branch.clone(),
        branch_at: reading.branch_at.clone(),
        made: None,
        span,
        span_unread,
    };
    let attempts = attempts(&options.state, &options.input)?;
    let (came, said) = match made {
        Ok(made) => {
            // On the disk before the branch can move, so that one cut short from here on is
            // settled by the next.
            taking.made = Some(made);
            let open = attempts.begin(taking)?;
            let ended = admit(&checkout.folder, &admission_of(&open.began));
            let (came, effect) = match &ended {
                Ok(ended) => (came(&options.state, &open.began, ended), ended.effect),
                // What cannot begin moves nothing.
                Err(why) => (Found::of(Came::Attempt(admission::Came::Error)).said(why), None),
            };
            return end(options, open, came, effect, None).map(Took::Tried);
        }
        Err(NotMade::NotYet) => {
            return Ok(Took::NotYet {
                commit: commit.clone(),
                fetches: reading.from.clone(),
            });
        }
        Err(NotMade::Ended(unmade, said)) => (Came::Unmade(unmade), said),
        Err(NotMade::Failed(why)) => (Came::Attempt(admission::Came::Error), why),
    };
    // An error is tried again, and one that comes back word for word is not written again:
    // the record of the first says it, and none accrues for each look.
    let again = |before: &&TakeRecord| {
        let (found, work) = (&before.ended.found, &before.began.work);
        came.learnt_nothing() && found.came == came && before.ended.said == said && work.branch_at == taking.branch_at
    };
    if let Some(before) = tried.last().filter(again) {
        return Ok(Took::Tried(before.clone()));
    }
    let open = attempts.begin(taking)?;
    end(options, open, Found::of(came).said(&said), None, None).map(Took::Tried)
}

impl TakeRecord {
    /// How the take ended, as its repository says it where others read it
    /// ([`crate::channel::Took`]): the commits and the names of its checks, and none of
    /// the words said of it.
    pub fn took(&self) -> crate::channel::Took {
        let (work, found) = (&self.began.work, &self.ended.found);
        crate::channel::Took {
            // Who took is said where it is published, by the repository that does.
            project: None,
            input: self.began.of.clone(),
            commit: work.commit.clone(),
            channel_commit: work.channel_commit.clone(),
            from: work.from.clone(),
            branch: work.branch.clone(),
            branch_at: work.branch_at.clone(),
            made: work.made.as_ref().map(|made| made.commit.clone()),
            at: self.began.began.clone(),
            ended: found.came.name(),
            failed: found.failed.clone(),
            differed: found
                .differed
                .iter()
                .map(|differed| (differed.check.clone(), differed.before.clone(), differed.after.clone()))
                .collect(),
        }
    }
}
