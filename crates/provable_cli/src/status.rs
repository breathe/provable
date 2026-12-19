//! `provable status`: where each repository stands, from its records, for a person or a
//! program that shows it (a menu bar, say).
//!
//! A status is a judgement over records (docs/design.md, One evidence model): it runs
//! nothing, asks no remote and evaluates no flake, so it is cheap to ask often and is the
//! same whenever it is asked of the same records. It reads each repository's state folder
//! (`<dir>/.provable`) and the machine's lock notes (`<cache>/machine/`), and says, as a
//! versioned schema (`provable.status.v2`) a program can rely on:
//! - each check's newest outcome outside a take's runs, and for a check that runs of itself,
//!   when it last passed and when it is next due;
//! - each input's newest take, and what it brought;
//! - the runs going on now;
//! - who holds the machine (`exclusive = true`), and which exclusive check waits for it;
//! - one level for each repository and one for all: `ok`, `attention` or `failing`.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "provable.status.v2";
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
    /// Why the level is what it is: one line for each thing that is not `ok`.
    pub reasons: Vec<String>,
    /// What is worth knowing and wants nobody now, one line each: a step that passed and
    /// wrote to its standard error where it was predicted to write nothing. Never part of
    /// the level.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    pub machine: Machine,
    pub repositories: Vec<Repository>,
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
        format!(
            "passed and wrote {lines} to standard error{runs}{first} (see {})",
            self.log
        )
    }
}

/// Who holds the machine: each as it wrote itself (its run, check and checkout).
#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    pub held: Vec<String>,
    /// Exclusive checks waiting for the steps that hold it.
    pub waiting: Vec<String>,
    /// The channels this machine follows, and what each runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub following: Vec<Followed>,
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

/// A channel this machine follows (`provable.follow.<name>`), as its follower last took it.
#[derive(Debug, Clone, Serialize)]
pub struct Followed {
    pub name: String,
    /// The channel's commit it took, and the commit that names as admitted, when a
    /// repository here holds the channel's commit.
    pub channel_commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// When it took it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The repository whose channel it is, when one here holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// A follower writes its file at every look, so one not written for a day longer than
    /// the newest is a follower that no longer looks (one removed from the configuration
    /// leaves its file): said, and not judged.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
}

/// How much older than the newest follower's file another may be before it is stale.
pub const STALE_SECONDS: i64 = 86_400;

/// What a target of a repository last admitted, and whether this machine runs it.
///
/// A follower taking a channel's commit is not the machine running what it admitted when a
/// deployment puts it in place: the deployment may wait (its command said not now) or be
/// held. So when a deployment here wants this target, the deployments say what runs; when
/// none does, the followers do, since a follower's switch is the install.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub target: String,
    pub level: Level,
    pub commit: String,
    pub at: String,
    /// The followers here that took it (switched to the channel's commit that names it).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub followed_by: Vec<String>,
    /// The deployments here that have put it in place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deployed_by: Vec<String>,
    /// The deployments here that want it and have not put it in place, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<Waiting>,
    /// The followers, and the deployments, here that still have an earlier commit it admitted.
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
struct Deploying {
    name: String,
    repository: Option<PathBuf>,
    target: String,
    commit: String,
    /// The wanted path is deployed, nothing is pending and nothing is held.
    in_place: bool,
    /// When it was last wanted (`deployment.json` written), in milliseconds since 1970.
    wanted_at: Option<i64>,
    waiting: Waiting,
}

/// How long a follower may run an earlier admitted commit before it wants a look: a
/// follower takes a channel's move in seconds.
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
    /// What it brought, in one line (`crate::claims::Span::summary`).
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

/// The machine's followers' folder: `$XDG_STATE_HOME/provable-follow`, else
/// `~/.local/state/provable-follow`.
pub fn follow_folder() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME")?).join(".local").join("state"),
    };
    Some(base.join("provable-follow"))
}

/// As [`status`], and with what the machine runs, read from `follow` (its followers'
/// folder, [`follow_folder`]) and the deployments' folder beside it (`provable-deploy`).
pub fn status_with(folders: &[PathBuf], cache: Option<&Path>, follow: Option<&Path>, now: i64) -> Status {
    status_of(folders, cache, follow, SYSTEM_ROOT.get().map(PathBuf::as_path), now)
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
    follow: Option<&Path>,
    root: Option<&Path>,
    now: i64,
) -> Status {
    let mut machine = match cache {
        Some(cache) => Machine {
            held: crate::roots::notes_in(&cache.join("machine").join("held")),
            waiting: crate::roots::notes_in(&cache.join("machine").join("waiting")),
            following: vec![],
            noise: vec![],
            collection: Some(Collection::of(cache)),
            outside_collectors: vec![],
            authority_drift: vec![],
            root_pending: crate::root::pending_seen(cache, (now.max(0) / 1000) as u64)
                .into_iter()
                .map(|(host, request)| RootPending {
                    approve: format!("provable root approve {host} {}", request.id),
                    command: request.said(),
                    asked_by: request.asked_by,
                    expires: provable_steps::timestamp(
                        std::time::UNIX_EPOCH + std::time::Duration::from_secs(request.expires),
                    ),
                    id: request.id,
                    host,
                })
                .collect(),
        },
        None => Machine {
            held: vec![],
            waiting: vec![],
            following: vec![],
            noise: vec![],
            collection: None,
            outside_collectors: vec![],
            authority_drift: vec![],
            root_pending: vec![],
        },
    };
    if let Some(root) = root {
        machine.outside_collectors = crate::collect::outside_collectors(root);
        // The keys this machine holds against each repository's lock, as its own routes have
        // them: read on the machine itself, as what else collects is.
        if let Ok(routes) = crate::deploy::machine_routes(None) {
            machine.authority_drift = authority_drift(folders, &routes);
        }
    }
    let mut repositories: Vec<Repository> = folders.iter().map(|folder| repository(folder, now)).collect();
    if let Some(follow) = follow {
        machine.following = following(follow, folders);
        let root = follow.with_file_name("provable-deploy");
        let deploying = deployments(&root);
        machine.noise = verify_noise(&root, &deploying);
        for repository in &mut repositories {
            judge_targets(repository, &machine.following, &deploying, now);
        }
    }
    let mut reasons = vec![];
    for outside in machine.outside_collectors.iter().chain(&machine.authority_drift) {
        reasons.push(format!("machine: {outside}"));
    }
    if let Some(error) = machine.collection.as_ref().and_then(|c| c.error.as_ref()) {
        reasons.push(format!("machine: the newest garbage collection failed: {error}"));
    }
    // An exclusive check that waits holds every step that starts after it, on the whole machine,
    // for as long as what it waits for runs: the one state in which nothing of provable's
    // starts, and it looks like nothing at all. It wants a look while it lasts.
    for waiting in &machine.waiting {
        reasons.push(format!(
            "machine: an exclusive check waits for the machine, and every step that starts now waits behind it: {waiting}; it waits for {}",
            match machine.held.is_empty() {
                true => "nothing that says so".to_owned(),
                false => machine.held.join("; "),
            }
        ));
    }
    for pending in &machine.root_pending {
        reasons.push(format!(
            "machine: root on {}: `{}`, asked by {}, waits for approval until {} ({})",
            pending.host, pending.command, pending.asked_by, pending.expires, pending.approve
        ));
    }
    // Something else collecting, provable's collection failing, or a request for root that
    // waits, wants a person; none is a check's failure.
    let machine_level = match reasons.is_empty() {
        true => Level::Ok,
        false => Level::Attention,
    };
    // What passed and wrote to its standard error: said, and never judged.
    let mut notices: Vec<String> = machine
        .noise
        .iter()
        .map(|noise| {
            format!(
                "{}: verify {}",
                noise.deployment.as_deref().unwrap_or_default(),
                noise.said()
            )
        })
        .collect();
    for repository in &repositories {
        let name = Path::new(&repository.folder)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| repository.folder.clone());
        for check in &repository.checks {
            if let Some(noise) = &check.noise {
                notices.push(format!("{name}: {} {}", check.check, noise.said()));
            }
        }
        if let Some(why) = &repository.unread {
            reasons.push(format!("{name}: {why}"));
        }
        for check in repository.checks.iter().filter(|c| c.level != Level::Ok) {
            reasons.push(format!(
                "{name}: {} {}",
                check.check,
                check.why.as_deref().unwrap_or_default()
            ));
        }
        for take in repository.takes.iter().filter(|t| t.level != Level::Ok) {
            reasons.push(format!("{name}: take of {} {}", take.input, take.ended));
        }
        for target in repository.targets.iter().filter(|t| t.level != Level::Ok) {
            reasons.push(format!(
                "{name}: {} {}",
                target.target,
                target.why.as_deref().unwrap_or_default()
            ));
        }
    }
    Status {
        schema: SCHEMA,
        at: provable_steps::timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_millis(now.max(0) as u64)),
        level: repositories
            .iter()
            .map(|r| r.level)
            .max()
            .unwrap_or(Level::Ok)
            .max(machine_level),
        reasons,
        notices,
        machine,
        repositories,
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
    let mut folders: Vec<PathBuf> = fs::read_dir(registry(cache))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read_to_string(entry.path()).ok())
        .map(|folder| PathBuf::from(folder.trim()))
        .filter(|folder| folder.join(".provable").is_dir())
        .collect();
    folders.sort();
    folders
}

/// Write the machine's status to [`file`], for a program that watches it, after naming the
/// repository whose state folder is `state` among those it covers. Every repository a run
/// happens in is named, so the list is the machine's own and nobody keeps it; one whose
/// state folder is gone is dropped. The document is written beside the file and renamed
/// over it, so a reader sees the old one or the new one whole. Best effort: a status not
/// written is said by the caller, and fails nothing.
pub fn publish(cache: &Path, state: &Path) -> Result<PathBuf, String> {
    let io = |what: &Path, error: std::io::Error| format!("{}: {error}", what.display());
    let registry = registry(cache);
    fs::create_dir_all(&registry).map_err(|e| io(&registry, e))?;
    // Only a state folder at its usual place names a repository status can read.
    let state = state.canonicalize().unwrap_or_else(|_| state.to_path_buf());
    if state.file_name().is_some_and(|name| name == ".provable")
        && let Some(folder) = state.parent()
    {
        let folder = folder.display().to_string();
        use sha2::Digest as _;
        let id: String = sha2::Sha256::digest(folder.as_bytes())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        let entry = registry.join(id);
        if fs::read_to_string(&entry).ok().as_deref() != Some(folder.as_str()) {
            fs::write(&entry, &folder).map_err(|e| io(&entry, e))?;
        }
    }
    let mut folders = vec![];
    for entry in fs::read_dir(&registry).map_err(|e| io(&registry, e))?.flatten() {
        let Ok(folder) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let folder = PathBuf::from(folder.trim());
        match folder.join(".provable").is_dir() {
            true => folders.push(folder),
            false => drop(fs::remove_file(entry.path())),
        }
    }
    folders.sort();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0);
    // The machine's followers are the machine's: read only into its own cache's status.
    let follow = (crate::cache::CacheConfig::default_root().as_deref() == Some(cache))
        .then(follow_folder)
        .flatten();
    let document =
        serde_json::to_vec_pretty(&status_with(&folders, Some(cache), follow.as_deref(), now)).expect("plain data");
    let target = file(cache);
    let beside = cache.join(format!(
        "status.json.{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::write(&beside, document).map_err(|e| io(&beside, e))?;
    fs::rename(&beside, &target).map_err(|e| {
        let _ = fs::remove_file(&beside);
        io(&target, e)
    })?;
    Ok(target)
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
    };
    // A folder that is not there is a list that is wrong, which wants a look; one where
    // nothing has run yet has nothing to say.
    if !folder.is_dir() {
        repository.unread = Some(format!("{} is not a folder", folder.display()));
        repository.level = Level::Attention;
        return repository;
    }
    let runs = state.join("runs");
    let mut names: Vec<String> = fs::read_dir(&runs)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.reverse();
    let mut newest: BTreeMap<String, Check> = BTreeMap::new();
    // The failing checks whose run of failures is still being followed back.
    let mut following: std::collections::BTreeSet<String> = Default::default();
    // The checks whose standard error is still being followed back ([`trail`]).
    let mut noisy: std::collections::BTreeSet<String> = Default::default();
    for (index, run) in names.iter().take(RUNS).enumerate() {
        let Some(record) = run_record(&runs, run) else {
            continue;
        };
        if repository.updated_at.is_none() {
            repository.updated_at = Some(record.started.clone());
        }
        // A run is going on while the command that made it lives (an `admit` is running
        // while it gates, after its checks ended); only the newest are asked.
        if index < 20 && crate::sample::alive(record.pid) {
            repository.running.push(Running {
                run: run.clone(),
                command: record.command.clone(),
                started: record.started.clone(),
                checks: record.checks.clone(),
            });
        }
        // A take's runs are of a commit not on the branch: what they found is the take's.
        if record.command == "take" {
            continue;
        }
        let Ok(steps) = fs::read_dir(runs.join(run).join("steps")) else {
            continue;
        };
        for entry in steps.flatten() {
            let Ok(file) = entry.file_name().into_string() else {
                continue;
            };
            let Some(step) = file.split_once('_').and_then(|(_, rest)| rest.strip_suffix(".json")) else {
                continue;
            };
            let seen = newest.contains_key(step);
            if seen && !following.contains(step) && !noisy.contains(step) {
                continue;
            }
            let Some(step_record) = fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            else {
                continue;
            };
            let failed = matches!(step_record["state"].as_str(), Some("Failed" | "Uncertain" | "Blocked"));
            let log = || crate::events::log(&runs.join(run), step).display().to_string();
            if seen {
                // An older failure moves when the failures began back; anything else ends them.
                if following.contains(step) {
                    match (failed, newest.get_mut(step)) {
                        (true, Some(check)) => check.failing_since = step_record["ended"].as_str().map(str::to_owned),
                        _ => drop(following.remove(step)),
                    }
                }
                // An older pass that wrote the same is one more run of it; anything else
                // but a reuse, which ran nothing, ends the count.
                if noisy.contains(step)
                    && !newest
                        .get_mut(step)
                        .is_some_and(|c| trail(&mut c.noise, &step_record, log))
                {
                    noisy.remove(step);
                }
                continue;
            }
            let mut found = check(&state, step, run, &record.command, &step_record, now);
            found.record = entry.path().display().to_string();
            if trail(&mut found.noise, &step_record, log) {
                noisy.insert(step.to_owned());
            }
            if failed {
                found.failing_since = found.ended.clone();
                following.insert(step.to_owned());
            }
            newest.insert(step.to_owned(), found);
        }
    }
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

/// Follow a step's standard error back one record, newest first: `noise` is what is known of
/// it so far, `record` the next older record of the step, `log` that record's log. Whether an
/// older record could still say more.
///
/// - A reuse ran nothing: it says nothing either way, and the run that made the pass is
///   looked for behind it.
/// - A pass that wrote to its standard error begins the notice, or is one more run of it
///   when it wrote the same words.
/// - Anything else ends it: a pass that wrote nothing or other words, or a step that did
///   not pass, whose standard error is what it has to say.
fn trail(noise: &mut Option<Noise>, record: &serde_json::Value, log: impl Fn() -> String) -> bool {
    let ended = || record["ended"].as_str().map(str::to_owned);
    match (record["state"].as_str(), crate::stderr::Wrote::of(record)) {
        (Some("Reused"), _) => true,
        (Some("Succeeded"), Some(wrote)) => match noise {
            None => {
                *noise = Some(Noise::of(wrote, ended(), log()));
                true
            }
            Some(known) if known.digest == wrote.digest => {
                known.runs += 1;
                known.since = ended();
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
            let runs = root.join(&deployment.name).join("runs");
            let mut names: Vec<String> = fs::read_dir(&runs)
                .ok()?
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect();
            names.sort();
            let mut noise = None;
            for run in names.iter().rev() {
                // A run of the deploy step has no verify record.
                let Some(record) = fs::read(runs.join(run).join("steps").join("01_verify.json"))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                else {
                    continue;
                };
                let log = || crate::events::log(&runs.join(run), "verify").display().to_string();
                if !trail(&mut noise, &record, log) {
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

/// Each target's newest admitted commit (`admissions/<target>/<commit>/<at>.json`): the
/// commit folders newest first by when they last changed, the first that holds an
/// admission that admitted.
fn targets(state: &Path) -> Vec<Target> {
    let Ok(names) = fs::read_dir(state.join("admissions")) else {
        return vec![];
    };
    let mut targets: Vec<Target> = names
        .flatten()
        .filter_map(|target| {
            let name = target.file_name().into_string().ok()?;
            let mut commits: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(target.path())
                .ok()?
                .flatten()
                .filter_map(|commit| Some((commit.metadata().ok()?.modified().ok()?, commit.path())))
                .collect();
            commits.sort_by_key(|commit| std::cmp::Reverse(commit.0));
            commits.iter().take(20).find_map(|(_, folder)| {
                let mut files: Vec<PathBuf> = fs::read_dir(folder).ok()?.flatten().map(|f| f.path()).collect();
                files.sort();
                files.iter().rev().find_map(|file| {
                    let record: serde_json::Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
                    (record["admitted"] == true).then(|| Target {
                        target: name.clone(),
                        level: Level::Ok,
                        commit: record["commit"].as_str().unwrap_or_default().to_owned(),
                        at: record["at"].as_str().unwrap_or_default().to_owned(),
                        followed_by: vec![],
                        deployed_by: vec![],
                        waiting: vec![],
                        behind: vec![],
                        refused_by: vec![],
                        why: None,
                    })
                })
            })
        })
        .collect();
    targets.sort_by(|a, b| a.target.cmp(&b.target));
    targets
}

/// The channels the machine follows, from its followers' folder: each `<name>` file that
/// holds a commit. A channel's commit is resolved, in the repository here that holds it,
/// to the commit its `channel.json` says was admitted.
pub(crate) fn following(follow: &Path, folders: &[PathBuf]) -> Vec<Followed> {
    let Ok(entries) = fs::read_dir(follow) else {
        return vec![];
    };
    let mut followed: Vec<Followed> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if name.contains('.') {
                return None;
            }
            let text = fs::read_to_string(entry.path()).ok()?;
            let commit = text.trim();
            if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let at = entry.metadata().ok()?.modified().ok().map(provable_steps::timestamp);
            Some(Followed {
                name,
                channel_commit: commit.to_owned(),
                commit: None,
                at,
                repository: None,
                stale: false,
            })
        })
        .collect();
    followed.sort_by(|a, b| a.name.cmp(&b.name));
    let looked = |f: &Followed| f.at.as_deref().and_then(crate::sample::millis);
    if let Some(newest) = followed.iter().filter_map(looked).max() {
        for f in &mut followed {
            f.stale = looked(f).is_some_and(|at| newest - at > STALE_SECONDS * 1000);
        }
    }
    for folder in folders {
        let open: Vec<String> = followed
            .iter()
            .filter(|f| f.repository.is_none())
            .map(|f| f.channel_commit.clone())
            .collect();
        if open.is_empty() {
            break;
        }
        for (channel_commit, admitted) in channel_records(folder, &open) {
            for f in followed.iter_mut().filter(|f| f.channel_commit == channel_commit) {
                f.commit = Some(admitted.clone());
                f.repository = Some(folder.display().to_string());
            }
        }
    }
    followed
}

/// Of `channel_commits`, those the repository at `folder` holds, each with the commit its
/// `channel.json` names: one `git cat-file --batch` for all.
fn channel_records(folder: &Path, channel_commits: &[String]) -> Vec<(String, String)> {
    use std::io::Write as _;
    let Ok(mut child) = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["cat-file", "--batch"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return vec![];
    };
    if let Some(mut stdin) = child.stdin.take() {
        for commit in channel_commits {
            let _ = writeln!(stdin, "{commit}:channel.json");
        }
    }
    let Ok(output) = child.wait_with_output() else {
        return vec![];
    };
    // Each answer is `<object> blob <size>`, a newline, the content and a newline; or
    // `<asked> missing`.
    let bytes = output.stdout;
    let mut found = vec![];
    let mut at = 0;
    for commit in channel_commits {
        let Some(end) = bytes[at..].iter().position(|b| *b == b'\n').map(|n| at + n) else {
            break;
        };
        let header = String::from_utf8_lossy(&bytes[at..end]).into_owned();
        at = end + 1;
        let size = match header.split(' ').collect::<Vec<_>>()[..] {
            [_, "blob", size] => size.parse::<usize>().ok(),
            _ => None,
        };
        let Some(size) = size else {
            continue;
        };
        let Some(content) = bytes.get(at..at + size) else {
            break;
        };
        at += size + 1;
        if let Some(admitted) = serde_json::from_slice::<serde_json::Value>(content)
            .ok()
            .and_then(|record| record["commit"].as_str().map(str::to_owned))
        {
            found.push((commit.clone(), admitted));
        }
    }
    found
}

/// The deployments in `root` (`provable deploy`'s folder), each as `provable deploy status`
/// reads it: one a newer provable wrote, or that wants nothing, is left out.
fn deployments(root: &Path) -> Vec<Deploying> {
    use crate::deploy::{Attempts, Deployed, Deployment, read_json};
    let Ok(entries) = fs::read_dir(root) else {
        return vec![];
    };
    let mut found: Vec<Deploying> = entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let wanted: Deployment = read_json(&dir.join("deployment.json")).ok()??;
            if wanted.state > crate::deploy::STATE {
                return None;
            }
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
            let in_place = !pending && held.is_none() && deployed.is_some_and(|d| d.path == wanted.path);
            let wanted_at = fs::metadata(dir.join("deployment.json"))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|at| at.as_millis() as i64);
            Some(Deploying {
                wanted_at,
                repository: wanted
                    .repository
                    .as_deref()
                    .map(|r| fs::canonicalize(r).unwrap_or_else(|_| PathBuf::from(r))),
                target: wanted.target,
                commit: wanted.commit,
                in_place,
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
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The last line of a deploy record's output that says anything.
fn last_line(record: &Path) -> Option<String> {
    let record: serde_json::Value = serde_json::from_slice(&fs::read(record).ok()?).ok()?;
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
/// The deployments here that want a target from this repository say so when there are any:
/// each has put the newest in place (`deployed_by`), wants it and waits (`waiting`), or
/// still wants an earlier commit this repository admitted (`behind`). Otherwise its
/// followers do: each took the newest (`followed_by`) or an earlier admitted one (`behind`);
/// one admitted elsewhere is neither. Still behind an admission older than
/// [`BEHIND_SECONDS`], or waiting on a hold, a failure, or for a first attempt that long,
/// wants a look. A deployment whose command said not now is waiting as it should: said, and
/// not judged.
fn judge_targets(repository: &mut Repository, following: &[Followed], deploying: &[Deploying], now: i64) {
    let state = Path::new(&repository.folder).join(".provable");
    let here = fs::canonicalize(&repository.folder).unwrap_or_else(|_| PathBuf::from(&repository.folder));
    for target in &mut repository.targets {
        let admitted_here = |commit: &str| state.join("admissions").join(&target.target).join(commit).is_dir();
        let wanting: Vec<&Deploying> = deploying
            .iter()
            .filter(|d| d.repository.as_deref() == Some(here.as_path()) && d.target == target.target)
            .collect();
        for followed in following
            .iter()
            .filter(|f| !f.stale && f.repository.as_deref() == Some(repository.folder.as_str()))
        {
            let Some(commit) = &followed.commit else {
                continue;
            };
            if *commit == target.commit {
                target.followed_by.push(followed.name.clone());
            } else if wanting.is_empty() && admitted_here(commit) {
                target.behind.push(followed.name.clone());
            }
        }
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
        let admitted = crate::sample::millis(&target.at).unwrap_or(now);
        let long = now - admitted > BEHIND_SECONDS * 1000;
        let short = &target.commit[..target.commit.len().min(12)];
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
        for told in crate::take::taken_by(&state, &target.target, &target.commit)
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

fn run_record(runs: &Path, run: &str) -> Option<crate::sample::RunRecord> {
    provable_records::decode(&fs::read(runs.join(run).join("run.json")).ok()?).ok()
}

fn check(state: &Path, step: &str, run: &str, command: &str, record: &serde_json::Value, now: i64) -> Check {
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    let state_word = text(&record["state"]).unwrap_or_default();
    let cause = record["cause"]["code"].as_str().map(|code| Cause {
        code: code.to_owned(),
        summary: text(&record["cause"]["summary"]).unwrap_or_default(),
    });
    let every = record["output"]["on"]["every"].as_u64();
    let mut level = match state_word.as_str() {
        "Failed" | "Uncertain" | "Blocked" => Level::Failing,
        _ => Level::Ok,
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
    if record["output"]["on"]["named"] == true {
        let name = step.split('.').next().unwrap_or(step);
        last_passed = crate::due::last_ran(state, name).map(|at| {
            provable_steps::timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_millis(at.max(0) as u64))
        });
    }
    if let Some(every) = every {
        // A check of a family is scheduled by its family's name.
        let name = step.split('.').next().unwrap_or(step);
        let passed = crate::due::last_ran(state, name);
        last_passed = passed.map(|at| {
            provable_steps::timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_millis(at.max(0) as u64))
        });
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
        ended: text(&record["ended"]),
        every,
        last_passed,
        due_in_seconds,
        why,
        record: String::new(),
        failing_since: None,
        summary: text(&record["output"]["summary"]),
        noise: None,
    }
}

fn takes(state: &Path) -> Vec<Take> {
    let Ok(inputs) = fs::read_dir(state.join("takes")) else {
        return vec![];
    };
    let mut inputs: Vec<String> = inputs
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    inputs.sort();
    inputs
        .into_iter()
        .filter_map(|input| {
            let record = crate::take::takes(state, &input).pop()?;
            let level = match record.ended {
                crate::take::TakeEnded::Admitted { .. } => Level::Ok,
                _ => Level::Attention,
            };
            Some(Take {
                input,
                level,
                commit: record.commit.clone(),
                ended: record.ended.name().to_owned(),
                at: record.at.clone(),
                said: record.said.clone(),
                brings: record.span.as_ref().map(|span| span.summary()),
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
                    &target.commit[..target.commit.len().min(12)],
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
        lines.push(format!("notice: {notice}"));
    }
    lines
}
