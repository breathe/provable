//! `provable status`: where each repository stands, from its records, for a person or a
//! program that shows it (a menu bar, say).
//!
//! A status is a judgement over records (docs/design.md, One evidence model): it runs
//! nothing, asks no remote and evaluates no flake, so it is cheap to ask often and is the
//! same whenever it is asked of the same records. It reads each repository's state folder
//! (`<dir>/.provable`) and the machine's lock notes (`<cache>/machine/`), and says, as a
//! versioned schema (`provable.status.v1`) a program can rely on:
//! - each check's newest outcome outside a take's runs, and for a check that runs of itself,
//!   when it last passed and when it is next due;
//! - each input's newest take, and what it brought;
//! - the runs going on now;
//! - who holds the machine (`quiet`), and which quiet check waits for it;
//! - one level for each repository and one for all: `ok`, `attention` or `failing`.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "provable.status.v1";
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
    pub machine: Machine,
    pub repositories: Vec<Repository>,
}

/// Who holds the machine: each as it wrote itself (its run, check and checkout).
#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    pub held: Vec<String>,
    /// Quiet checks waiting for the steps that hold it.
    pub waiting: Vec<String>,
}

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
    let machine = match cache {
        Some(cache) => Machine {
            held: crate::roots::notes_in(&cache.join("machine").join("held")),
            waiting: crate::roots::notes_in(&cache.join("machine").join("waiting")),
        },
        None => Machine {
            held: vec![],
            waiting: vec![],
        },
    };
    let repositories: Vec<Repository> = folders.iter().map(|folder| repository(folder, now)).collect();
    let mut reasons = vec![];
    for repository in &repositories {
        let name = Path::new(&repository.folder)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| repository.folder.clone());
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
    }
    Status {
        schema: SCHEMA,
        at: provable_steps::timestamp(std::time::UNIX_EPOCH + std::time::Duration::from_millis(now.max(0) as u64)),
        level: repositories.iter().map(|r| r.level).max().unwrap_or(Level::Ok),
        reasons,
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
    let document = serde_json::to_vec_pretty(&status(&folders, Some(cache), now)).expect("plain data");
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
            if seen && !following.contains(step) {
                continue;
            }
            let Some(step_record) = fs::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            else {
                continue;
            };
            let failed = matches!(step_record["state"].as_str(), Some("Failed" | "Uncertain" | "Blocked"));
            if seen {
                // An older failure moves when the failures began back; anything else ends them.
                match (failed, newest.get_mut(step)) {
                    (true, Some(check)) => check.failing_since = step_record["ended"].as_str().map(str::to_owned),
                    _ => drop(following.remove(step)),
                }
                continue;
            }
            let mut found = check(&state, step, run, &record.command, &step_record, now);
            found.record = entry.path().display().to_string();
            if failed {
                found.failing_since = found.ended.clone();
                following.insert(step.to_owned());
            }
            newest.insert(step.to_owned(), found);
        }
    }
    repository.checks = newest.into_values().collect();
    repository.takes = takes(&state);
    repository.level = repository
        .checks
        .iter()
        .map(|c| c.level)
        .chain(repository.takes.iter().map(|t| t.level))
        .max()
        .unwrap_or(Level::Ok);
    repository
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
        for running in &repository.running {
            lines.push(format!(
                "  running: {} {} since {}",
                running.command, running.run, running.started
            ));
        }
    }
    for held in &status.machine.held {
        lines.push(format!("machine held by: {held}"));
    }
    for waiting in &status.machine.waiting {
        lines.push(format!("machine waited for by a quiet check: {waiting}"));
    }
    lines
}
