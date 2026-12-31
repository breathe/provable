//! `provable status`: where each repository stands, from its records, for a person or a
//! program that shows it (a menu bar, say).
//!
//! A status is a judgement over records (docs/design.md, One evidence model): it runs
//! nothing, asks no remote and evaluates no flake, so it is cheap to ask often and is the
//! same whenever it is asked of the same records. It reads each repository's state folder
//! (`<dir>/.provable`) and the machine's lock notes (`<cache>/machine/`), and says, as a
//! versioned schema (`provable.status.v4`) a program can rely on:
//! - each check's newest outcome outside a take's runs, and for a check that runs of itself,
//!   when it last passed and when it is next due;
//! - each input's newest take, and what it brought;
//! - the runs going on now;
//! - who holds the machine (`exclusive = true`), and which exclusive check waits for it;
//! - one level for each repository and one for all: `ok`, `attention` or `failing`.

use crate::stderr::Wrote;
use provable_observation::admissions;
use provable_records::files;
use provable_steps::admission;
use provable_steps::runs::{self, Run, Unread};
use provable_steps::timestamp_of;
use provable_steps::{State, StepRecord};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "provable.status.v4";
/// The newest runs of a repository that are read for its checks' outcomes. A check that
/// none of them ran (one since removed, say) is not shown.
pub const RUNS: usize = 200;

/// How much a thing wants a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Nothing to do.
    Ok,
    /// Not failing, and not as it should be: a take held, a scheduled check unmeasured.
    Attention,
    /// A check's newest outcome is a failure.
    Failing,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub schema: &'static str,
    pub at: String,
    pub level: Level,
    /// Why the level is what it is: one for each thing that is not `ok`.
    pub reasons: Vec<Reason>,
    /// What is worth knowing and wants nobody now: a step that passed and wrote to its
    /// standard error where it was predicted to write nothing. Never part of the level.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    pub machine: Machine,
    pub repositories: Vec<Repository>,
}

/// One thing that is not `ok`: a program tells them apart by `kind` and shows `text`, a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub kind: Kind,
    pub text: String,
}

/// What a reason is about, which says where in the status the rest of it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `machine.root_pending`: a request for root waits for this machine's approval.
    RootPending,
    /// `machine.outside_collectors`: something not provable's collects the store.
    OutsideCollector,
    /// `machine.authority_drift`: a key held here is not the one a repository's lock has.
    AuthorityDrift,
    /// `machine.collection`: provable's newest garbage collection failed.
    Collection,
    /// `machine.waiting`: an exclusive check waits, and every step that starts waits behind it.
    ExclusiveWaiting,
    /// The `overdue` or `unverified` of one of `machine.deploying`: a run of it that should
    /// have ended has not, or it is in place and its verify command failed.
    Deployment,
    /// A repository's `unread`: its folder could not be read.
    Repository,
    /// One of a repository's `checks`.
    Check,
    /// One of a repository's `takes`.
    Take,
    /// One of a repository's `targets`.
    Target,
}

/// A line worth knowing, and the log that holds all of what it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub text: String,
    pub log: String,
}

/// What a step that passed wrote to its standard error, where it was predicted to write
/// nothing (a check's `silent`; a deployment's verify command): a notice, said once for the
/// same words however many runs wrote them, and gone at the first run that writes none.
#[derive(Debug, Clone, Serialize)]
pub struct Noise {
    /// The deployment whose verify command it is; none for a check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment: Option<String>,
    pub lines: u64,
    /// Its first lines.
    pub first: Vec<String>,
    /// The SHA-256 of all of it.
    pub digest: String,
    /// The runs in a row, the newest included, that wrote the same, among the runs read;
    /// and when the oldest of them ended.
    pub runs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The log that holds it all.
    pub log: String,
}

/// The characters of a notice's first line its one-line saying quotes.
const SAID_CHARS: usize = 100;

impl Noise {
    fn of(wrote: crate::stderr::Wrote, since: Option<String>, log: String) -> Noise {
        Noise {
            deployment: None,
            lines: wrote.lines,
            first: wrote.first,
            digest: wrote.digest,
            runs: 1,
            since,
            log,
        }
    }

    /// In a line, after the name of what wrote it.
    fn said(&self) -> String {
        let lines = match self.lines {
            1 => "1 line".to_owned(),
            lines => format!("{lines} lines"),
        };
        let runs = match self.runs {
            1 => String::new(),
            runs => format!(", the same in its last {runs} runs"),
        };
        let first = self
            .first
            .first()
            .map(|first| {
                // A line of the notice is read at a glance: the record and the log have the rest.
                let cut = first.char_indices().nth(SAID_CHARS).map(|(at, _)| at);
                match cut {
                    Some(at) => format!(", beginning {:?}", format!("{}…", &first[..at])),
                    None => format!(", beginning {first:?}"),
                }
            })
            .unwrap_or_default();
        format!("passed and wrote {lines} to standard error{runs}{first}")
    }
}

/// Who holds the machine: each as it wrote itself (its run, check and checkout).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Machine {
    pub held: Vec<String>,
    /// Exclusive checks waiting for the steps that hold it.
    pub waiting: Vec<String>,
    /// The deployments here, each with the commit it wants and whether that is in place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deploying: Vec<Deploying>,
    /// The deployments here whose verify command passed and wrote to its standard error.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub noise: Vec<Noise>,
    /// The store's garbage collection: provable's newest, and whether one is due.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection: Option<Collection>,
    /// What else on this machine collects the store, each a line naming the file to change:
    /// a collection not provable's deletes what no record says was let go.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outside_collectors: Vec<String>,
    /// The keys held here that are not what a repository's `authorities.lock` has, each a
    /// line naming the repository and the authority: never re-pinned by themselves.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authority_drift: Vec<String>,
    /// The requests for root that wait on other machines for this one's approval, as
    /// `provable root pending HOST` last left them here, those not yet ended.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub root_pending: Vec<RootPending>,
}

/// A request for root that waits on a machine (`provable root`).
#[derive(Debug, Clone, Serialize)]
pub struct RootPending {
    pub host: String,
    pub id: String,
    /// The command, as a person reads it, and who asked.
    pub command: String,
    pub asked_by: String,
    /// When it ends unapproved.
    pub expires: String,
    /// What approves it, from this machine.
    pub approve: String,
}

/// provable's garbage collection of the store, as its records say (`provable machine gc`).
#[derive(Debug, Clone, Serialize)]
pub struct Collection {
    /// When the newest ended, how many paths it deleted, and whether it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why one is due (`first`, or roots let go since the newest), none when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
}

impl Collection {
    fn of(cache: &Path) -> Collection {
        let last = crate::collect::last(cache);
        Collection {
            last: last.as_ref().map(|last| last.ended.clone()),
            deleted: last.as_ref().map(|last| last.deleted),
            error: last.and_then(|last| last.error),
            due: match crate::collect::due(cache) {
                crate::collect::Due::First => Some("none has run here".into()),
                crate::collect::Due::Released { releases, since } => Some(format!("{releases} releases since {since}")),
                crate::collect::Due::Not { .. } => None,
            },
        }
    }
}

/// How much longer ago than the newest a deployment may have been wanted before it is one
/// the configuration no longer declares.
pub const STALE_SECONDS: i64 = 86_400;

/// What a target of a repository last admitted, and whether this machine runs it: the
/// deployments here that want the target say so.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub target: String,
    pub level: Level,
    pub commit: String,
    pub at: String,
    /// The deployments here that have put it in place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deployed_by: Vec<String>,
    /// The deployments here that want it and have not put it in place, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    /// The deployments here that still want an earlier commit it admitted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub behind: Vec<String>,
    /// The consumers here whose newest take of it was refused for it (`taken_by`): a
    /// contradiction of the admission, each as its checkout's folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refused_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// A deployment that wants a target's newest admitted commit and has not put it in place,
/// as its folder says (`provable deploy status`).
#[derive(Debug, Clone, Serialize)]
pub struct Waiting {
    pub deployment: String,
    /// Its latest attempt's outcome for the wanted path: `not_yet` (its command said not
    /// now, and it tries again), `held` (until what the command named is approved) or
    /// `failed`; none before the first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// Attempts with that outcome, and when the first began.
    pub attempts: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// What the command said: the summary of what it holds for, or its output's last line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The reason alone, in words for a person, when one was said as such: what it holds
    /// for, the `reason` its command reported, or what provable itself said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A deployment on this machine, as its folder says.
#[derive(Debug, Clone, Serialize)]
pub struct Deploying {
    pub name: String,
    /// The checkout whose commit it wants, for one of a configuration's own content. One
    /// that asks a channel names none: its commit says whose it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<PathBuf>,
    pub target: String,
    /// The commit that wants it. For one that a configuration declares, this is the newest
    /// commit that gives the machine the configuration it has: a commit that changes nothing
    /// there is not switched to, and wants the same.
    pub commit: String,
    /// The commit it was last put in place for, while that is what it still wants.
    #[serde(skip)]
    put_for: Option<String>,
    /// The wanted path is deployed, nothing is pending and nothing is held.
    pub in_place: bool,
    /// Why it is not verified though it is in place: what its verify command last came to
    /// for that path, when that is a failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified: Option<String>,
    /// When it was last wanted (`deployment.json` written).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wanted: Option<String>,
    #[serde(skip)]
    wanted_at: Option<i64>,
    /// Its latest attempt at what it wants, which says why when that is not in place.
    pub waiting: Waiting,
    /// Its run that has not ended though its time is over, which holds up all that follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overdue: Option<String>,
}

/// How long a deployment may want an earlier admitted commit before it wants a look: a
/// machine asks a channel that moved within seconds.
pub const BEHIND_SECONDS: i64 = 600;

#[derive(Debug, Clone, Serialize)]
pub struct Repository {
    pub folder: String,
    pub level: Level,
    /// When its newest run started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    pub checks: Vec<Check>,
    pub takes: Vec<Take>,
    pub running: Vec<Running>,
    /// Each target's newest admitted commit here, and whether this machine runs it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<Target>,
    /// Why the folder could not be read, when it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<String>,
    /// The records of its runs that could not be read, and that nothing here counts. It asks
    /// for no look: a record of a later form is one the provable that wrote it reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_records: Option<String>,
}

/// A check's newest outcome.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub check: String,
    pub level: Level,
    pub state: String,
    /// The cause's code and summary, for a step that did not succeed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    pub run: String,
    /// The provable command that made the run (`check`, `admit`, `due`, `recheck`).
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// For a check that runs of itself: how often, when it last passed, and the seconds
    /// until it is due (none or less than one: due now).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_passed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_in_seconds: Option<i64>,
    /// Why it wants a person, in words, when it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The step record this is read from.
    pub record: String,
    /// For a failing check, when the newest of the failures it has had without a pass in
    /// between began: the end of the oldest of them among the runs read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failing_since: Option<String>,
    /// What the check said it found, in a line of its own (`summary`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What it wrote to its standard error when it passed, declared `silent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub noise: Option<Noise>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cause {
    pub code: String,
    pub summary: String,
}

/// An input's newest take.
#[derive(Debug, Clone, Serialize)]
pub struct Take {
    pub input: String,
    pub level: Level,
    pub commit: String,
    pub ended: String,
    pub at: String,
    pub said: String,
    /// What it brought, in one line (`provable_steps::claims::Span::summary`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brings: Option<String>,
}

/// A run whose process lives.
#[derive(Debug, Clone, Serialize)]
pub struct Running {
    pub run: String,
    pub command: String,
    pub started: String,
    pub checks: Vec<String>,
}

/// The status of each folder in `folders` and of the machine whose cache is `cache`, at
/// `now` (milliseconds since 1970).
pub fn status(folders: &[PathBuf], cache: Option<&Path>, now: i64) -> Status {
    status_with(folders, cache, None, now)
}

/// As [`status`], and with what the machine runs, read from `deploy`, its deployments'
/// folder ([`crate::deploy::default_root`]).
pub fn status_with(folders: &[PathBuf], cache: Option<&Path>, deploy: Option<&Path>, now: i64) -> Status {
    status_of(folders, cache, deploy, SYSTEM_ROOT.get().map(PathBuf::as_path), now)
}

/// The keys held here, as `routes` have them, that are not what each of `folders`' lock
/// has, each said with the repository's folder.
pub fn authority_drift(folders: &[PathBuf], routes: &provable_trust::Routes) -> Vec<String> {
    folders
        .iter()
        .filter_map(|folder| Some((folder, crate::authorities::Lock::read(folder).ok()?)))
        .flat_map(|(folder, lock)| {
            crate::authorities::drift(&lock, routes)
                .into_iter()
                .map(move |said| format!("{}: {said}", folder.display()))
        })
        .collect()
}

/// The machine's root folder, whose files say what else collects the store: set once by
/// the `provable` command (`/`), and by nothing else, so a status made elsewhere (a test's)
/// reads none of the machine it runs on.
pub static SYSTEM_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// As [`status_with`], and with what else collects the store, read from the files under
/// `root` (the machine's `/`) that say so ([`crate::collect::outside_collectors`]).
pub fn status_of(
    folders: &[PathBuf],
    cache: Option<&Path>,
    deploy: Option<&Path>,
    root: Option<&Path>,
    now: i64,
) -> Status {
    let mut machine = cache.map_or_else(Machine::default, |cache| Machine::of(cache, now));
    if let Some(root) = root {
        machine.outside_collectors = crate::collect::outside_collectors(root);
        // The keys this machine holds against each repository's lock, as its own routes have
        // them: read on the machine itself, as what else collects is.
        if let Ok(routes) = crate::deploy::machine_routes(None) {
            machine.authority_drift = authority_drift(folders, &routes);
        }
    }
    let mut repositories: Vec<Repository> = folders.iter().map(|folder| repository(folder, now)).collect();
    if let Some(root) = deploy {
        let deploying = deployments(root, now);
        machine.noise = verify_noise(root, &deploying);
        for repository in &mut repositories {
            judge_targets(repository, &deploying, now);
        }
        machine.deploying = deploying;
    }
    // What the machine itself wants of a person is attention, and never a check's failure.
    let mut reasons = machine.wants();
    let mut level = match reasons.is_empty() {
        true => Level::Ok,
        false => Level::Attention,
    };
    let mut notices: Vec<Notice> = machine.notices().collect();
    for repository in &repositories {
        reasons.extend(repository.wants());
        notices.extend(repository.notices());
        level = level.max(repository.level);
    }
    Status {
        schema: SCHEMA,
        at: timestamp_of(now),
        level,
        reasons,
        notices,
        machine,
        repositories,
    }
}

impl Machine {
    /// Who holds the machine, its collection and what waits for its owner, from its `cache`.
    fn of(cache: &Path, now: i64) -> Machine {
        let root_pending = crate::root::pending_seen(cache, (now.max(0) / 1000) as u64);
        let ends = |seconds: u64| std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        Machine {
            held: crate::locks::notes_in(&cache.join("machine").join("held")),
            waiting: crate::locks::notes_in(&cache.join("machine").join("waiting")),
            collection: Some(Collection::of(cache)),
            root_pending: root_pending
                .into_iter()
                .map(|(host, request)| RootPending {
                    approve: format!("provable root approve {host} {}", request.id),
                    command: request.said(),
                    asked_by: request.asked_by,
                    expires: provable_steps::timestamp(ends(request.expires)),
                    id: request.id,
                    host,
                })
                .collect(),
            ..Machine::default()
        }
    }

    /// What of the machine wants a look.
    fn wants(&self) -> Vec<Reason> {
        let wants = |kind: Kind, text: String| Reason {
            kind,
            text: format!("machine: {text}"),
        };
        let outside = self.outside_collectors.iter();
        let mut reasons: Vec<Reason> = outside.map(|it| wants(Kind::OutsideCollector, it.clone())).collect();
        let drift = self.authority_drift.iter();
        reasons.extend(drift.map(|it| wants(Kind::AuthorityDrift, it.clone())));
        if let Some(error) = self.collection.as_ref().and_then(|c| c.error.as_ref()) {
            reasons.push(wants(
                Kind::Collection,
                format!("the newest garbage collection failed: {error}"),
            ));
        }
        // An exclusive check that waits holds every step that starts after it, on the whole
        // machine, for as long as what it waits for runs: the one state in which nothing of
        // provable's starts, and it looks like nothing at all. It wants a look while it lasts.
        let held = match self.held.is_empty() {
            true => "nothing that says so".to_owned(),
            false => self.held.join("; "),
        };
        reasons.extend(self.waiting.iter().map(|waiting| {
            wants(
                Kind::ExclusiveWaiting,
                format!(
                    "an exclusive check waits for the machine, and every step that starts now waits behind it: {waiting}; it waits for {held}"
                ),
            )
        }));
        reasons.extend(self.root_pending.iter().map(|pending| {
            wants(
                Kind::RootPending,
                format!(
                    "root on {}: `{}`, asked by {}, waits for approval until {} ({})",
                    pending.host, pending.command, pending.asked_by, pending.expires, pending.approve
                ),
            )
        }));
        reasons.extend(self.deploying.iter().filter_map(|deployment| {
            let (overdue, unverified) = (deployment.overdue.as_ref(), deployment.unverified.as_ref());
            let why = match overdue {
                Some(overdue) => format!(": {overdue}"),
                None => format!(" is in place and not verified: {}", unverified?),
            };
            Some(wants(
                Kind::Deployment,
                format!("the deployment {}{why}", deployment.name),
            ))
        }));
        reasons
    }

    /// What passed here and wrote to its standard error: said, and never judged.
    fn notices(&self) -> impl Iterator<Item = Notice> {
        self.noise.iter().map(|noise| Notice {
            text: format!(
                "{}: verify {}",
                noise.deployment.as_deref().unwrap_or_default(),
                noise.said()
            ),
            log: noise.log.clone(),
        })
    }
}

impl Repository {
    /// The folder's own name, as a person knows the repository.
    fn name(&self) -> String {
        let name = Path::new(&self.folder).file_name();
        name.map_or_else(|| self.folder.clone(), |name| name.to_string_lossy().into_owned())
    }

    /// What of the repository wants a look.
    fn wants(&self) -> Vec<Reason> {
        let name = self.name();
        let wants = |kind: Kind, text: String| Reason {
            kind,
            text: format!("{name}: {text}"),
        };
        let unread = self.unread.iter().map(|why| wants(Kind::Repository, why.clone()));
        let checks = self.checks.iter().filter(|c| c.level != Level::Ok).map(|check| {
            let why = check.why.as_deref().unwrap_or_default();
            wants(Kind::Check, format!("{} {why}", check.check))
        });
        let takes = self.takes.iter().filter(|t| t.level != Level::Ok);
        let takes = takes.map(|take| wants(Kind::Take, format!("take of {} {}", take.input, take.ended)));
        let targets = self.targets.iter().filter(|t| t.level != Level::Ok).map(|target| {
            let why = target.why.as_deref().unwrap_or_default();
            wants(Kind::Target, format!("{} {why}", target.target))
        });
        unread.chain(checks).chain(takes).chain(targets).collect()
    }

    /// What passed here and wrote to its standard error.
    fn notices(&self) -> impl Iterator<Item = Notice> {
        self.checks.iter().filter_map(|check| {
            let noise = check.noise.as_ref()?;
            Some(Notice {
                text: format!("{}: {} {}", self.name(), check.check, noise.said()),
                log: noise.log.clone(),
            })
        })
    }
}

/// Where the machine's status is published (`publish`): one document, replaced whole.
pub fn file(cache: &Path) -> PathBuf {
    cache.join("status.json")
}

/// The repositories that publish to the machine's status, one file each naming its folder.
fn registry(cache: &Path) -> PathBuf {
    cache.join("status").join("repositories")
}

/// The repositories a run has happened in on this machine, as the registry under `cache`
/// names them, whose state folders are still there.
pub fn registered(cache: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = files::within(&registry(cache))
        .iter()
        .filter_map(|entry| fs::read_to_string(entry).ok())
        .map(|folder| PathBuf::from(folder.trim()))
        .filter(|folder| folder.join(".provable").is_dir())
        .collect();
    folders.sort();
    folders
}

/// Write the machine's status to [`file`], for a program that watches it, after naming the
/// repository whose state folder is `state` among those it covers. Every repository a run
/// happens in is named, so the list is the machine's own and nobody keeps it; one whose
/// state folder is gone is dropped. Best effort: a status not written is said by the
/// caller, and fails nothing.
pub fn publish(cache: &Path, state: &Path) -> Result<PathBuf, String> {
    let registry = registry(cache);
    // Only a state folder at its usual place names a repository status can read.
    let state = state.canonicalize().unwrap_or_else(|_| state.to_path_buf());
    if state.file_name().is_some_and(|name| name == ".provable")
        && let Some(folder) = state.parent()
    {
        let folder = folder.display().to_string();
        let id = provable_records::digest(&folder);
        let entry = registry.join(id);
        if fs::read_to_string(&entry).ok().as_deref() != Some(folder.as_str()) {
            files::replace(&entry, &folder)?;
        }
    }
    for entry in files::within(&registry) {
        if fs::read_to_string(&entry).is_ok_and(|folder| !Path::new(folder.trim()).join(".provable").is_dir()) {
            let _ = fs::remove_file(entry);
        }
    }
    let now = provable_observe::now_ms();
    // The machine's deployments are the machine's: read only into its own cache's status.
    let deploy = (crate::cache::CacheConfig::default_root().as_deref() == Some(cache))
        .then(crate::deploy::default_root)
        .flatten();
    let target = file(cache);
    let status = status_with(&registered(cache), Some(cache), deploy.as_deref(), now);
    files::replace_json(&target, &status)?;
    Ok(target)
}

/// Whether the attempt that `run`, in the state folder `state`, is a part of goes on.
fn attempt_goes_on(state: &Path, run: &Run) -> bool {
    let of = || {
        let of = run.began().ok()??.work.attempt?;
        let attempts = admission::attempts(state, &of.target).ok()?;
        attempts.read(&of.name).ok()?
    };
    of().is_some_and(|attempt| attempt.ended.is_none() && matches!(attempt.running, Ok(true)))
}

fn repository(folder: &Path, now: i64) -> Repository {
    let state = folder.join(".provable");
    let mut repository = Repository {
        folder: folder.display().to_string(),
        level: Level::Ok,
        updated_at: None,
        checks: vec![],
        takes: vec![],
        running: vec![],
        targets: vec![],
        unread: None,
        unread_records: None,
    };
    // A folder that is not there is a list that is wrong, which wants a look; one where
    // nothing has run yet has nothing to say.
    if !folder.is_dir() {
        repository.unread = Some(format!("{} is not a folder", folder.display()));
        repository.level = Level::Attention;
        return repository;
    }
    let mut unread = Unread::default();
    let runs = unread.or_count(&state, runs::newest(&state)).unwrap_or_default();
    let mut newest: BTreeMap<String, Check> = BTreeMap::new();
    // The failing checks whose run of failures is still being followed back.
    let mut following: std::collections::BTreeSet<String> = Default::default();
    // The checks whose standard error is still being followed back ([`trail`]).
    let mut noisy: std::collections::BTreeSet<String> = Default::default();
    for (index, run) in runs.iter().take(RUNS).enumerate() {
        let Some(record) = unread.or_count(&run.folder, run.record()).flatten() else {
            continue;
        };
        if repository.updated_at.is_none() {
            repository.updated_at = Some(record.started.clone());
        }
        // A run is said to go on while the attempt it is a part of does (an `admit` is
        // running while it gates, after its checks ended); only the newest are asked.
        if index < 20 && (run.goes_on() || attempt_goes_on(&state, run)) {
            repository.running.push(Running {
                run: run.id.clone(),
                command: record.command.clone(),
                started: record.started.clone(),
                checks: record.checks.clone(),
            });
        }
        // A take's runs are of a commit not on the branch: what they found is the take's.
        if record.command == "take" {
            continue;
        }
        for ended in unread.or_count(&run.folder, run.steps()).unwrap_or_default() {
            let step = ended.step.as_str();
            let seen = newest.contains_key(step);
            if seen && !following.contains(step) && !noisy.contains(step) {
                continue;
            }
            let Some(step_record) = unread.or_count(&ended.path, ended.read()) else {
                continue;
            };
            let failed = failing(step_record.state);
            let wrote = || Wrote::of(step_record.observed("stderr"));
            let at = || step_record.ended.clone();
            let log = || run.log(step).display().to_string();
            if seen {
                // An older failure moves when the failures began back; anything else ends them.
                if following.contains(step) {
                    match (failed, newest.get_mut(step)) {
                        (true, Some(check)) => check.failing_since = at(),
                        _ => drop(following.remove(step)),
                    }
                }
                // An older pass that wrote the same is one more run of it; anything else
                // but a reuse, which ran nothing, ends the count.
                if noisy.contains(step)
                    && !newest
                        .get_mut(step)
                        .is_some_and(|c| trail(&mut c.noise, step_record.state, wrote(), at(), log))
                {
                    noisy.remove(step);
                }
                continue;
            }
            let mut found = check(&state, step, &run.id, &record.command, &step_record, now);
            found.record = ended.path.display().to_string();
            if trail(&mut found.noise, step_record.state, wrote(), at(), log) {
                noisy.insert(step.to_owned());
            }
            if failed {
                found.failing_since = found.ended.clone();
                following.insert(step.to_owned());
            }
            newest.insert(step.to_owned(), found);
        }
    }
    repository.unread_records = unread.said();
    repository.checks = newest.into_values().collect();
    repository.takes = takes(&state);
    repository.targets = targets(&state);
    repository.level = repository
        .checks
        .iter()
        .map(|c| c.level)
        .chain(repository.takes.iter().map(|t| t.level))
        .max()
        .unwrap_or(Level::Ok);
    repository
}

/// Whether a step that ended so wants somebody to act.
fn failing(state: State) -> bool {
    matches!(state, State::Failed | State::Uncertain | State::Blocked)
}

/// Follow a step's standard error back one record, newest first: `noise` is what is known of
/// it so far, and the rest is of the next older record of the step: how and when it ended,
/// what it wrote there, and its log. Whether an older record could still say more.
///
/// - A reuse ran nothing: it says nothing either way, and the run that made the pass is
///   looked for behind it.
/// - A pass that wrote to its standard error begins the notice, or is one more run of it
///   when it wrote the same words.
/// - Anything else ends it: a pass that wrote nothing or other words, or a step that did
///   not pass, whose standard error is what it has to say.
fn trail(
    noise: &mut Option<Noise>,
    state: State,
    wrote: Option<Wrote>,
    ended: Option<String>,
    log: impl Fn() -> String,
) -> bool {
    match (state, wrote) {
        (State::Reused, _) => true,
        (State::Succeeded, Some(wrote)) => match noise {
            None => {
                *noise = Some(Noise::of(wrote, ended, log()));
                true
            }
            Some(known) if known.digest == wrote.digest => {
                known.runs += 1;
                known.since = ended;
                true
            }
            Some(_) => false,
        },
        _ => false,
    }
}

/// The deployments in `root` whose verify command, at its newest run, passed and wrote to
/// its standard error: each with the runs in a row that wrote the same.
fn verify_noise(root: &Path, deploying: &[Deploying]) -> Vec<Noise> {
    deploying
        .iter()
        .filter_map(|deployment| {
            let mut noise = None;
            for run in runs::newest(&root.join(&deployment.name)).ok()? {
                // A run of the deploy step has no verify record.
                let Some(ended) = run.step("verify").ok().flatten() else {
                    continue;
                };
                // Nor one that an earlier provable wrote, in a form of its own.
                let Ok(record) = ended.read() else {
                    continue;
                };
                let wrote = record.output.get("stderr").and_then(Wrote::of);
                let log = || run.log("verify").display().to_string();
                if !trail(&mut noise, record.state, wrote, record.ended, log) {
                    break;
                }
            }
            noise.map(|noise| Noise {
                deployment: Some(deployment.name.clone()),
                ..noise
            })
        })
        .collect()
}

/// Each target's newest admitted commit.
fn targets(state: &Path) -> Vec<Target> {
    let newest = |target: String| {
        let admission = admissions::newest_of(state, &target)?;
        Some(Target {
            target,
            level: Level::Ok,
            commit: admission.commit,
            at: admission.at,
            deployed_by: vec![],
            waiting: vec![],
            behind: vec![],
            refused_by: vec![],
            why: None,
        })
    };
    admissions::targets(state).into_iter().filter_map(newest).collect()
}

/// The deployments in `root` (`provable deploy`'s folder), each as `provable deploy status`
/// reads it: one a newer provable wrote, or that wants nothing, is left out.
pub(crate) fn deployments(root: &Path, now: i64) -> Vec<Deploying> {
    use crate::deploy::{Attempts, Deployed, Proof, Verification, read_json, read_wanted};
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    let mut found: Vec<Deploying> = entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let wanted = read_wanted(&dir).ok()??;
            let deployed: Option<Deployed> = read_json(&dir.join("deployed.json")).ok()?;
            let pending = dir.join("pending").exists();
            let held = crate::hold::current(&dir, &wanted).ok()?;
            let attempts: Option<Attempts> = read_json::<Attempts>(&dir.join("attempts.json"))
                .ok()?
                .filter(|a| a.path == wanted.path);
            let (why, reason) = match (&held, &attempts) {
                (Some(held), _) => (Some(held.hold.summary.clone()), Some(held.hold.summary.clone())),
                (None, Some(attempts)) => (
                    last_line(&dir.join("records").join(&attempts.record)),
                    attempts.reason.clone(),
                ),
                (None, None) => (None, None),
            };
            let deployed = deployed.filter(|d| !pending && held.is_none() && d.path == wanted.path);
            let in_place = deployed.is_some();
            let verification: Option<Verification> = read_json(&dir.join("verification.json")).ok()?;
            let unverified = verification
                .filter(|said| in_place && said.path == wanted.path && said.outcome == Proof::Failed)
                .map(|said| {
                    format!(
                        "its verify command failed ({}) at {}; see verifications/{}",
                        said.exit.map_or("by a signal".into(), |code| format!("exit {code}")),
                        said.last_attempt,
                        said.record
                    )
                });
            let wanted_at = fs::metadata(dir.join("deployment.json"))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|at| at.as_millis() as i64);
            Some(Deploying {
                overdue: crate::deploy::overdue(&dir, &wanted, now),
                wanted: wanted_at.map(timestamp_of),
                wanted_at,
                repository: wanted
                    .repository
                    .as_deref()
                    .map(|r| fs::canonicalize(r).unwrap_or_else(|_| PathBuf::from(r))),
                target: wanted.target,
                commit: wanted.commit,
                put_for: deployed.map(|d| d.commit),
                in_place,
                unverified,
                waiting: Waiting {
                    deployment: wanted.name.clone(),
                    outcome: attempts.as_ref().and_then(|a| {
                        serde_json::to_value(a.outcome)
                            .ok()
                            .and_then(|o| o.as_str().map(str::to_owned))
                    }),
                    attempts: attempts.as_ref().map_or(0, |a| a.attempts),
                    since: attempts.map(|a| a.first_attempt),
                    why,
                    reason,
                },
                name: wanted.name,
            })
        })
        .collect();
    // Every deployment the configuration declares is wanted again at each switch, so one
    // wanted a day before the newest is one it no longer declares (its folder stays).
    if let Some(newest) = found.iter().filter_map(|d| d.wanted_at).max() {
        found.retain(|d| d.wanted_at.is_some_and(|at| newest - at <= STALE_SECONDS * 1000));
    }
    // What a configuration declares was wanted when the machine last switched to it. A later
    // commit that gives the same configuration is no switch, so only the configuration's own
    // deployment has heard of it.
    let later: BTreeMap<String, String> = found
        .iter()
        .filter(|d| d.repository.is_none())
        .filter_map(|d| Some((d.put_for.clone()?, d.commit.clone())))
        .collect();
    for declared in found.iter_mut().filter(|d| d.repository.is_some()) {
        declared.commit = later.get(&declared.commit).unwrap_or(&declared.commit).clone();
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The last line of a deploy record's output that says anything.
fn last_line(record: &Path) -> Option<String> {
    let record: serde_json::Value = files::json(record)?;
    record["output_tail"]
        .as_array()?
        .iter()
        .rev()
        .filter_map(|line| line.as_str())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

/// Whether the machine runs each target's newest admitted commit.
///
/// The deployments here that want a target from this repository say so: each has put the
/// newest in place (`deployed_by`), wants it and waits (`waiting`), or still wants an earlier
/// commit this repository admitted (`behind`). A deployment of a configuration's own content
/// names the repository; one that asks a channel names none, and is this repository's when
/// the commit it wants is one this repository admitted for the target, so no list of which
/// deployment asks which repository is kept. Still behind an admission older than
/// [`BEHIND_SECONDS`], or waiting on a hold, a failure, or for a first attempt that long,
/// wants a look. A deployment whose command said not now is waiting as it should: said, and
/// not judged.
fn judge_targets(repository: &mut Repository, deploying: &[Deploying], now: i64) {
    let state = Path::new(&repository.folder).join(".provable");
    let here = fs::canonicalize(&repository.folder).unwrap_or_else(|_| PathBuf::from(&repository.folder));
    for target in &mut repository.targets {
        let admitted_here = |commit: &str| admissions::any(&state, &target.target, commit);
        let wanting: Vec<&Deploying> = deploying
            .iter()
            .filter(|d| {
                d.target == target.target
                    && match d.repository.as_deref() {
                        Some(of) => of == here.as_path(),
                        None => admitted_here(&d.commit),
                    }
            })
            .collect();

        for deployment in &wanting {
            if deployment.commit == target.commit {
                if deployment.in_place {
                    target.deployed_by.push(deployment.name.clone());
                } else {
                    target.waiting.push(deployment.waiting.clone());
                }
            } else if admitted_here(&deployment.commit) {
                target.behind.push(deployment.name.clone());
            }
        }
        let admitted = provable_steps::millis(&target.at).unwrap_or(now);
        let long = now - admitted > BEHIND_SECONDS * 1000;
        let short = provable_steps::short(&target.commit);
        let mut why = vec![];
        if !target.behind.is_empty() && long {
            why.push(format!(
                "{short} admitted at {} and {} still runs an earlier commit",
                target.at,
                target.behind.join(", ")
            ));
        }
        // A consumer that took it and was refused for it: what the input's gate admitted is
        // contradicted where it landed, until that consumer's newer take of it is admitted.
        for told in crate::told::taken_by(&state, &target.target, &target.commit)
            .into_iter()
            .filter(|told| told.contradicts)
        {
            let name = Path::new(&told.consumer)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| told.consumer.clone());
            why.push(match told.failed.is_empty() {
                true => format!("{name} took {short} and was refused ({}): {}", told.ended, told.said),
                false => format!(
                    "{name} took {short} and its checks {} did not pass",
                    told.failed.join(", ")
                ),
            });
            target.refused_by.push(told.consumer);
        }
        for waiting in &target.waiting {
            let said = waiting.why.as_deref().unwrap_or("it said nothing");
            match waiting.outcome.as_deref() {
                Some("held") => why.push(format!("{} holds {short} for approval: {said}", waiting.deployment)),
                Some("failed") => why.push(format!("{} failed to put {short} in place: {said}", waiting.deployment)),
                None if long => why.push(format!("{} wants {short} and has not tried it", waiting.deployment)),
                _ => {}
            }
        }
        if !why.is_empty() {
            target.level = Level::Attention;
            target.why = Some(why.join("; "));
        }
    }
    repository.level = repository
        .targets
        .iter()
        .map(|t| t.level)
        .chain([repository.level])
        .max()
        .unwrap_or(Level::Ok);
}

fn check(state: &Path, step: &str, run: &str, command: &str, record: &StepRecord, now: i64) -> Check {
    let state_word = format!("{:?}", record.state);
    let cause = record.cause.as_ref().map(|cause| Cause {
        code: cause.code.clone(),
        summary: cause.summary.clone(),
    });
    let on = record.observed("on");
    let every = on["every"].as_u64();
    let mut level = match failing(record.state) {
        true => Level::Failing,
        false => Level::Ok,
    };
    let mut why = (level == Level::Failing).then(|| {
        cause
            .as_ref()
            .map(|cause| cause.summary.clone())
            .unwrap_or_else(|| state_word.clone())
    });
    let (mut last_passed, mut due_in_seconds) = (None, None);
    // One that runs only when named is never due: when it last passed is said, and judged
    // by nothing but its newest outcome.
    if on["named"] == true {
        let name = step.split('.').next().unwrap_or(step);
        last_passed = crate::due::last_ran(state, name).map(timestamp_of);
    }
    if let Some(every) = every {
        // A check of a family is scheduled by its family's name.
        let name = step.split('.').next().unwrap_or(step);
        let passed = crate::due::last_ran(state, name);
        last_passed = passed.map(timestamp_of);
        due_in_seconds = passed.map(|at| (at + every as i64 * 1000 - now) / 1000);
        // Not measured for more than one interval past when it was due: it wants a look,
        // whatever its newest run said (each "not now" is right, and together they say
        // nothing was observed).
        let unmeasured = due_in_seconds.is_none_or(|due| due < -(every as i64));
        if unmeasured && level == Level::Ok {
            level = Level::Attention;
            why = Some(match &last_passed {
                Some(at) => format!("not passed since {at}, and due every {every}s"),
                None => "never passed here".to_owned(),
            });
        }
    }
    Check {
        check: step.to_owned(),
        level,
        state: state_word,
        cause,
        run: run.to_owned(),
        command: command.to_owned(),
        ended: record.ended.clone(),
        every,
        last_passed,
        due_in_seconds,
        why,
        record: String::new(),
        failing_since: None,
        summary: record.observed("summary").as_str().map(str::to_owned),
        noise: None,
    }
}

fn takes(state: &Path) -> Vec<Take> {
    provable_steps::take::inputs(state)
        .into_iter()
        .filter_map(|input| {
            let mut records = provable_steps::take::takes(state, &input);
            let record = records.pop()?;
            let came = record.ended.found.came;
            let before = records.pop().map(|before| before.ended.found.came);
            let level = match came {
                provable_steps::take::Came::ADMITTED => Level::Ok,
                // It learnt nothing and is tried again unasked. Twice running, it does not
                // get past what stopped it by itself.
                _ if came.learnt_nothing() && !before.is_some_and(|before| before.learnt_nothing()) => Level::Ok,
                _ => Level::Attention,
            };
            Some(Take {
                input,
                level,
                commit: record.began.work.commit,
                ended: came.name(),
                at: record.began.began,
                said: record.ended.said,
                brings: record.began.work.span.as_ref().map(|span| span.summary()),
            })
        })
        .collect()
}

/// For a person: one line for all, then each repository's level and what wants a look.
pub fn said(status: &Status) -> Vec<String> {
    let word = |level: Level| match level {
        Level::Ok => "ok",
        Level::Attention => "attention",
        Level::Failing => "failing",
    };
    let mut lines = vec![format!("provable status: {}", word(status.level))];
    for repository in &status.repositories {
        lines.push(format!("{}: {}", repository.folder, word(repository.level)));
        if let Some(why) = &repository.unread {
            lines.push(format!("  not read: {why}"));
        }
        if let Some(records) = &repository.unread_records {
            lines.push(format!("  {records}"));
        }
        for check in repository.checks.iter().filter(|c| c.level != Level::Ok) {
            lines.push(format!(
                "  {} {}: {}",
                word(check.level),
                check.check,
                check.why.as_deref().unwrap_or_default()
            ));
        }
        for take in repository.takes.iter().filter(|t| t.level != Level::Ok) {
            lines.push(format!("  take of {} {}: {}", take.input, take.ended, take.said));
        }
        for target in &repository.targets {
            if target.level != Level::Ok {
                lines.push(format!(
                    "  {} {}: {}",
                    word(target.level),
                    target.target,
                    target.why.as_deref().unwrap_or_default()
                ));
            }
            for waiting in &target.waiting {
                lines.push(format!(
                    "  {} {}: {} waits ({}, {} attempts{}){}",
                    target.target,
                    provable_steps::short(&target.commit),
                    waiting.deployment,
                    waiting.outcome.as_deref().unwrap_or("not tried"),
                    waiting.attempts,
                    waiting
                        .since
                        .as_deref()
                        .map(|s| format!(" since {s}"))
                        .unwrap_or_default(),
                    waiting.why.as_deref().map(|w| format!(": {w}")).unwrap_or_default()
                ));
            }
        }
        for running in &repository.running {
            lines.push(format!(
                "  running: {} {} since {}",
                running.command, running.run, running.started
            ));
        }
    }
    // An exclusive check that waits stops every step that starts after it, for as long as what
    // holds the machine holds it: said first, and with what it stops.
    for waiting in &status.machine.waiting {
        lines.push(format!(
            "attention: an exclusive check waits for the machine, and every step that starts now waits behind it: {waiting}"
        ));
    }
    for held in &status.machine.held {
        lines.push(match status.machine.waiting.is_empty() {
            true => format!("machine held by: {held}"),
            false => format!("  it waits for: {held}"),
        });
    }
    for pending in &status.machine.root_pending {
        lines.push(format!(
            "attention: root on {}: `{}`, asked by {}, waits until {}: {}",
            pending.host, pending.command, pending.asked_by, pending.expires, pending.approve
        ));
    }
    if let Some(collection) = &status.machine.collection {
        let last = match (&collection.last, collection.deleted, &collection.error) {
            (None, _, _) => "none yet".to_owned(),
            (Some(at), _, Some(error)) => format!("{at}, failed: {error}"),
            (Some(at), deleted, None) => format!("{at}, {} paths deleted", deleted.unwrap_or(0)),
        };
        let due = collection
            .due
            .as_deref()
            .map(|why| format!("; due: {why}"))
            .unwrap_or_default();
        lines.push(format!("garbage collection: {last}{due}"));
    }
    for outside in status
        .machine
        .outside_collectors
        .iter()
        .chain(&status.machine.authority_drift)
    {
        lines.push(format!("attention: {outside}"));
    }
    for notice in &status.notices {
        lines.push(format!("notice: {} (see {})", notice.text, notice.log));
    }
    lines
}
