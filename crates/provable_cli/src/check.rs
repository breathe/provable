//! `provable prove`: run a flake's declared checks, each as one recorded step, reusing a
//! stored pass when the check's key has one.
//!
//! A check runs its command in a writable copy of its inputs, inside a fresh scratch folder
//! under the system's temporary directory, never inside a source tree. Its environment is its
//! shell's variables (none without a shell) and `HOME` (the scratch folder), `TMPDIR` (inside
//! it). Its
//! standard output and error go to one log file under the run's records. The scratch folder
//! is removed when the check passes and kept, named in its cause, when it fails.
//!
//! A check that declares `outputs` is given an empty folder to fill. When it passes, the
//! folder is added to the Nix store, held by a root of its own, and named in the pass. A
//! later hit holds those outputs again. A check's root holds its latest outputs only: the
//! ones it held before are deleted from the store. When the store no longer has a pass's
//! outputs, the check runs to make them only if they are needed: a check that consumes
//! them may run, or the check was named on the command line.
//!
//! A check that declares `consumes` reads other checks' outputs: it runs after them, each
//! variable set to the store path of the outputs it names, and those paths are part of its
//! key. A producer that ran again and made the same outputs leaves the consumer's pass
//! standing.
//!
//! A check that declares `each` is a family: one step for each item at the top of its
//! producer's outputs, named `<check>.<item>`, given a copy of that item alone and keyed by
//! the item's own manifest, so a member runs again only when its item differs.

use crate::cache::{CacheConfig, Slot, evict, sync_tree};
use crate::confine::Confinement;
use crate::nix::{Nix, Spec};
use crate::passes::Records;
use crate::roots::{self, OutputsError, Released, check_root, expire, hold_outputs, mark_used, outputs_root};
use crate::scratch;
use crate::shell::{ShellEnv, ShellError};
use provable_judgement::{
    Consumed, Item, KeyInputs, Manifest, Outputs, Pass, Remade, Reuse, Source, compare, explain, find_pass, pass_name,
    read_manifest, record_manifest, record_pass, record_remade,
};
use provable_records::{Name, Schema, Store};
use provable_steps::{ActsAs, Cause, Kind, Process, State, StepRecord, runs, timestamp};
use provable_supervise::{Limits, Reason, Supervision};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The runner contract, part of every check's key. Raise it when something a check can
/// observe changes: its environment, its working directory, how its program is found, where it may write,
/// what it may reach. A
/// pass made under another contract is then not reused.
const RUNNER: u32 = 5;

/// The runner contract of a check on `system`: one number for all, but for a confined check
/// on Linux, which since 6 finds files of provable's in place of the machine's own
/// (`confine::GIVEN`) and runs as one user on a machine of one name.
pub fn runner(system: &str, host: bool) -> u32 {
    let given = system.ends_with("-linux") && !host;
    if given { 6 } else { RUNNER }
}

#[derive(Clone)]
pub struct Options {
    pub flake: PathBuf,
    /// Where passes and runs are kept; `<flake>/.provable` by default.
    pub state: PathBuf,
    /// Only these checks; all when empty.
    pub only: Vec<String>,
    /// Where checks that declare caches keep them.
    pub cache: CacheConfig,
    /// Raised to stop the running check and start no other.
    pub interrupted: Arc<AtomicBool>,
    /// Run each check again though a pass is stored under its key, and record whether it
    /// ends as the pass says: see [`Recheck`].
    pub recheck: bool,
    /// How many steps may run at once (`crate::schedule`); 1 runs them one after another.
    pub jobs: usize,
    /// For a check named here that declares `selectTests`, only these of its tests: they
    /// are written to the file its variable names, and are part of its key.
    pub select: BTreeMap<String, Vec<String>>,
    /// What the run is of (docs/design.md, A run's subject): taken once at its start.
    pub of: crate::subject::Of,
}

/// How many steps run at once when nothing says: the machine's processors, at most four. A
/// step's own command often uses many processors; more steps at once than that rarely ends
/// sooner.
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(4)
}

/// What one check came to.
#[derive(Debug)]
pub struct Outcome {
    pub name: String,
    pub record: StepRecord,
    pub record_name: Name,
    pub seconds: f64,
}

/// How long each part of a step took, in the order they ran: so a slow step says where its
/// time went (time-to-explain strategy S4) rather than leaving it to be guessed.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Phases(Vec<Phase>);

#[derive(Debug, Clone, Serialize)]
pub struct Phase {
    pub phase: &'static str,
    pub seconds: f64,
}

/// What the Nix store gained while a step ran, phase by phase: a measurement, read from
/// the store's own numbering of what it registered, and no part of the step's key or its
/// pass. Nix fetched or built those paths for whoever asked while the phase ran: the
/// step, or anything else on the machine then, which this cannot tell apart. A path the
/// store had kept is not among them, so after a garbage collection the same step shows
/// what that cost it.
pub struct StoreWatch {
    /// The newest registration read and what the store held then, or why the store could
    /// not be read.
    last: Result<(u64, crate::nix::Held), String>,
    said: serde_json::Map<String, serde_json::Value>,
}

impl StoreWatch {
    pub fn start(nix: &dyn Nix) -> StoreWatch {
        StoreWatch {
            last: nix.registered(None).map(|read| (read.newest, read.held)),
            said: Default::default(),
        }
    }

    /// What the store gained and lost since the last mark, as `phase`, written to `record`
    /// at once, so that a step that ends early says what it got to.
    pub fn mark(&mut self, nix: &dyn Nix, phase: &str, record: &mut StepRecord) {
        if let Ok((after, before)) = self.last {
            match nix.registered(Some(after)) {
                Ok(read) => {
                    let added = crate::nix::Added::of(&read.after);
                    // What it held, and gained, and holds no more: removed. Which paths
                    // they were is not read, only how many and their bytes.
                    let removed = crate::nix::Held {
                        paths: (before.paths + added.paths as u64).saturating_sub(read.held.paths),
                        bytes: (before.bytes + added.bytes).saturating_sub(read.held.bytes),
                    };
                    let mut said = serde_json::to_value(added).expect("JSON");
                    said["removed"] = serde_json::to_value(removed).expect("JSON");
                    said["held"] = serde_json::to_value(read.held).expect("JSON");
                    self.said.insert(phase.into(), said);
                    self.last = Ok((read.newest, read.held));
                }
                Err(why) => self.last = Err(why),
            }
        }
        let mut said = self.said.clone();
        if let Err(why) = &self.last {
            said.insert("unread".into(), why.clone().into());
        }
        record.output.insert("store".into(), serde_json::Value::Object(said));
    }
}

impl Phases {
    /// Run `f`, recording how long it took as `phase`.
    pub fn time<T>(&mut self, phase: &'static str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let value = f();
        self.0.push(Phase {
            phase,
            seconds: started.elapsed().as_secs_f64(),
        });
        value
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.0.iter().map(|p| p.phase).collect()
    }
}

#[derive(Debug)]
pub struct Report {
    pub run: String,
    pub run_dir: PathBuf,
    pub system: String,
    pub outcomes: Vec<Outcome>,
    /// Whether the run was interrupted.
    pub interrupted: bool,
    /// How long evaluating the flake took, before any step, when the command measured it.
    pub evaluated: Option<f64>,
    /// The passes this run ran again and how many it contradicted, then the same of every
    /// run recorded in the state folder; none unless the run was asked to recheck.
    pub rechecked: Option<(Tally, Tally)>,
    /// The claims of the commit the run was at, judged again, when a claim judged by
    /// metrics was unobserved (`crate::claims::judge_again`): a measurement read now may
    /// bear it out.
    pub claims: Option<Result<crate::claims::Judgement, String>>,
    /// What the run was of (docs/design.md, A run's subject); none for a folder in no Git
    /// repository.
    pub subject: Option<runs::Subject>,
    /// The files that were in the working tree when the run began and are no part of it
    /// (`crate::subject::left_out`).
    pub left_out: Vec<String>,
}

/// Why a step ran, each part by itself, from the `reuse` of its record: a file that changed
/// wherever its key holds it, and otherwise the part of the key.
fn reasons(reuse: &serde_json::Value) -> BTreeSet<String> {
    let words = |value: &serde_json::Value| -> Vec<String> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|word| word.as_str().map(str::to_owned))
            .collect()
    };
    match reuse["outcome"].as_str() {
        Some("miss") => {}
        Some("first_run") => return BTreeSet::from(["no earlier pass".to_owned()]),
        Some(other) => return BTreeSet::from([other.replace('_', " ")]),
        None => return BTreeSet::new(),
    }
    let mut found = BTreeSet::new();
    let consumed = reuse["consumed"].as_array().map(Vec::as_slice).unwrap_or_default();
    // The parts of a key that hold files, each with the lists of those that changed.
    let held: [(&str, Vec<&serde_json::Value>); 3] = [
        ("inputs", vec![&reuse["files"]]),
        ("item", vec![&reuse["item"]["files"]]),
        ("consumes", consumed.iter().map(|one| &one["files"]).collect()),
    ];
    for part in words(&reuse["changed"]) {
        let lists = held.iter().find(|(name, _)| *name == part).map(|(_, lists)| lists);
        let files: Vec<String> = lists
            .into_iter()
            .flatten()
            .flat_map(|files| ["added", "removed", "changed"].map(|how| words(&files[how])))
            .flatten()
            // An input that is one file has no name of its own.
            .filter(|file| file != ".")
            .collect();
        let moved = if files.is_empty() { vec![part] } else { files };
        found.extend(moved.into_iter().map(|what| format!("{what} changed")));
    }
    found
}

impl Report {
    /// What most of the checks that ran have in common as the reason, in one line, when at
    /// least half of them share one: one changed file in every key is a different thing to
    /// look at from many changes. None when nothing ran.
    pub fn ran_for(&self) -> Option<String> {
        let ran: Vec<&serde_json::Value> = self
            .outcomes
            .iter()
            .filter(|o| o.record.state != State::Reused)
            .filter_map(|o| o.record.output.get("reuse"))
            .collect();
        let mut shared: BTreeMap<String, usize> = BTreeMap::new();
        for reuse in &ran {
            for reason in reasons(reuse) {
                *shared.entry(reason).or_default() += 1;
            }
        }
        // Of two as common, the first by name, so that the same run says the same.
        let (reason, count) = shared
            .into_iter()
            .max_by(|(a, m), (b, n)| m.cmp(n).then_with(|| b.cmp(a)))?;
        (count * 2 >= ran.len()).then(|| format!("{count} of the {} that ran: {reason}", ran.len()))
    }

    pub fn all_passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.record.state.is_success())
    }

    /// What did not pass, each by its name and how it ended, in one line; none when all did.
    /// A run ends by saying it, since the end is what is read of a long output.
    pub fn short_of(&self) -> Option<String> {
        let short: Vec<String> = self
            .outcomes
            .iter()
            .filter(|o| !o.record.state.is_success())
            .map(|o| format!("{} ({:?})", o.name, o.record.state))
            .collect();
        (!short.is_empty()).then(|| format!("{} of {}: {}", short.len(), self.outcomes.len(), short.join(", ")))
    }

    /// Whether every check that did not pass said it could not observe now (`notNow`), and
    /// one at least did: nothing failed, and something is left for the next look.
    pub fn only_not_now(&self) -> bool {
        let not_now = |o: &Outcome| o.record.cause.as_ref().is_some_and(|c| c.code == "not_now");
        !self.all_passed() && self.outcomes.iter().all(|o| o.record.state.is_success() || not_now(o))
    }
}

/// How many passes were run again, and how many of those runs failed under the pass's key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub rechecked: usize,
    pub contradicted: usize,
    /// How many passed again and made outputs that are not the pass's.
    pub outputs_differed: usize,
}

/// A pass run again: `rechecks/<key>/<run>.json`. Reuse claims that a check with a pass
/// under its key would pass if it ran; this is one test of that.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Recheck {
    pub key: String,
    pub check: String,
    /// The run that made the pass.
    pub pass_run: String,
    /// The run that ran it again, and its step's state.
    pub run: String,
    pub state: String,
    /// Whether it ended as the pass says. `false` only when the command itself failed: a
    /// run that was interrupted, timed out or could not start observed nothing.
    pub agreed: bool,
    /// For a check with outputs that passed again: whether it made the outputs the pass
    /// names, byte for byte. The pass's are kept either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs_agreed: Option<bool>,
    /// What the machine's observer saw of the run's command, when the run had one (see
    /// `observe`): the files its processes opened outside the step's own folders. It is
    /// held here, with the run of the pass again, so that it goes where that goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed: Option<provable_observation::observer::Observed>,
    /// The version of the system it ran on, as a pass says its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_version: Option<String>,
}

impl Schema for Recheck {
    const SCHEMA: &'static str = "provable.recheck.v3";
    /// v2 says nothing of the system's version, and v1 nothing of an observer either.
    const BEFORE: &'static [&'static str] = &["provable.recheck.v2", "provable.recheck.v1"];
}

/// What has been observed of a key since its pass: each run of the check under it again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Observed {
    /// How many times it ran again, and how many of those its command failed.
    pub runs: usize,
    pub failed: usize,
    /// The newest of those runs, when its command failed: the freshest evidence says the
    /// check does not pass under this key, so its pass is not taken until it passes again.
    pub newest_failed: Option<String>,
    /// How many of those runs an observer watched, and what the newest of them saw.
    pub watched: usize,
    pub newest_watched: Option<provable_observation::observer::Observed>,
}

/// What `rechecks/<key>/` holds, read in the order the runs began. A record that cannot be
/// read is not counted.
pub fn observed(store: &dyn Store, key: &str) -> Observed {
    summed(rechecks(store, key).into_iter().map(|(_, recheck)| recheck))
}

/// Each run of a pass again that `rechecks/<key>/` holds, with its record's name, in the
/// order the runs began.
pub fn rechecks(store: &dyn Store, key: &str) -> Vec<(Name, Recheck)> {
    let Ok(prefix) = Name::new(format!("rechecks/{key}")) else {
        return vec![];
    };
    let mut names = store.list(&prefix).unwrap_or_default();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let recheck = provable_records::read::<Recheck>(store, &name).ok()??;
            Some((name, recheck))
        })
        .collect()
}

/// What runs of a pass again come to, given in the order they began.
pub fn summed(rechecks: impl Iterator<Item = Recheck>) -> Observed {
    let mut seen = Observed::default();
    let mut runs = vec![];
    for recheck in rechecks {
        runs.push((recheck.run, recheck.agreed));
        if let Some(observed) = recheck.observed {
            seen.watched += 1;
            seen.newest_watched = Some(observed);
        }
    }
    // What the runs come to, and that the newest decides, is the judgement crate's.
    let since = provable_judgement::since(runs.into_iter());
    (seen.runs, seen.failed, seen.newest_failed) = (since.runs, since.failed, since.newest_failed);
    seen
}

/// Say in a step's record which of its inputs the machine's observer saw its command open
/// or ask about (`output.inputs_read`, `by` the observer), and keep them for the check's
/// next run to predict from when the command ended well.
///
/// `within` is every path the step's processes opened or asked about in the folder the
/// command worked in; those that are files of the check's inputs are what it read of them.
/// A check that keeps a cache is kept only from an observer that covers `look`: a build
/// that finds its work done opens none of its sources, and asks about each.
fn observed_reads(
    store: &Records,
    run: &str,
    spec: &Spec,
    record: &mut StepRecord,
    within: BTreeSet<String>,
    covers: &[String],
    passed: bool,
) {
    let Some(key) = record.key.clone() else { return };
    let pass = format!("passes/{key}.json");
    // The inputs' files, from the manifest the pass names: only a pass is compared with.
    let files: Option<BTreeSet<String>> = fs::read(store.root().join(&pass))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|pass| pass["inputs_manifest"].as_str().map(str::to_owned))
        .and_then(|manifest| read_manifest(store, &manifest).ok())
        .map(|manifest| {
            manifest
                .entries
                .into_iter()
                .filter(|(_, entry)| matches!(entry, provable_judgement::Entry::File { .. }))
                .map(|(path, _)| path)
                .collect()
        });
    let Some(files) = files else { return };
    let looks = covers.iter().any(|kind| kind == "look");
    if !spec.cache.is_empty() && !looks {
        return;
    }
    let seen = crate::reads::Seen {
        files: files.len(),
        read: within.into_iter().filter(|path| files.contains(path)).collect(),
    };
    record.output.insert(
        "inputs_read".into(),
        json!({ "files": seen.files, "read": seen.read.len(), "by": "observer", "looks": looks }),
    );
    if passed
        && let Err(error) = crate::reads::keep(store.root(), &spec.name, &pass, run, &seen, crate::reads::OBSERVED)
    {
        record.output.insert("inputs_read_error".into(), error.into());
    }
}

/// Record what a step that ran a pass again observed, and when its command failed, say so
/// in its cause. A step that reused or had no pass is left.
fn rechecked(store: &Records, run: &str, record: &mut StepRecord, now: &mut Tally) -> Result<(), String> {
    let reuse = record.output.get("reuse").cloned().unwrap_or_default();
    if !matches!(
        reuse["outcome"].as_str(),
        Some("recheck" | "contradicted" | "system_updated")
    ) {
        return Ok(());
    }
    let (Some(key), Some(pass_run)) = (record.key.clone(), reuse["run"].as_str().map(str::to_owned)) else {
        return Ok(());
    };
    let failed = record.state == State::Failed && record.cause.as_ref().is_some_and(|c| c.code == "check_failed");
    if !failed && record.state != State::Succeeded {
        return Ok(());
    }
    now.rechecked += 1;
    let outputs_agreed = match record.output.get("outputs") {
        Some(outputs) if !failed => Some(outputs.get("made_again").is_none()),
        _ => None,
    };
    now.outputs_differed += usize::from(outputs_agreed == Some(false));
    let observed = Recheck {
        key: key.clone(),
        check: record.step.clone(),
        pass_run: pass_run.clone(),
        run: run.into(),
        state: format!("{:?}", record.state),
        agreed: !failed,
        outputs_agreed,
        // A step that says it was not observed holds a reason there and nothing seen.
        observed: record
            .output
            .get("observed")
            .filter(|said| said.get("not_observed").is_none())
            .and_then(|said| serde_json::from_value(said.clone()).ok()),
        system_version: record.observed("ran_on")["version"].as_str().map(str::to_owned),
    };
    record
        .output
        .insert("recheck".into(), json!({ "pass_run": pass_run, "agreed": !failed }));
    let name = Name::new(format!("rechecks/{key}/{run}.json")).map_err(|e| e.to_string())?;
    provable_records::create(store, &name, &observed).map_err(|e| format!("{name}: {e}"))?;
    if failed {
        now.contradicted += 1;
        // The one thing known to differ, when it does: the first place to look.
        let updated = match (reuse["outcome"].as_str(), reuse["now"].as_str()) {
            (Some("system_updated"), Some(version)) => format!(
                " This was its first run on {version}; {}.",
                reuse["was"]
                    .as_str()
                    .map_or("its pass does not say what it was made on".into(), |was| format!(
                        "its pass was made on {was}"
                    ))
            ),
            _ => String::new(),
        };
        if let Some(cause) = &mut record.cause {
            cause.summary = format!(
                "{} passed in run {pass_run} and failed now under the same key, so what it does is not fixed by what \
                 its key holds; its pass is not taken again until it passes under this key.{updated} {}",
                record.step, cause.summary
            );
            cause.details["contradicts"] = json!({ "pass_run": pass_run, "key": key });
        }
    }
    Ok(())
}

/// A check that borrowed a service and did not leave it as it was: its step fails by that,
/// though its command passed. The pass, when there is one, stands: it is true of the commit,
/// and what is wrong is the machine, which the step's cause says and no later run hides.
fn returned(record: &mut StepRecord) {
    let not_returned: Vec<String> = record
        .output
        .get("borrows")
        .and_then(|borrows| borrows["not_returned"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|why| why.as_str().map(str::to_owned))
        .collect();
    if not_returned.is_empty() || !record.state.is_success() {
        return;
    }
    record.state = State::Failed;
    record.cause = Some(Cause {
        code: "service_not_returned".into(),
        summary: format!(
            "{} passed, and a service it borrowed is not as it was: {}",
            record.step,
            not_returned.join("; ")
        ),
        details: json!({ "not_returned": not_returned }),
        see: vec![],
    });
}

/// Every recheck recorded in the state folder, counted.
pub fn tally(state: &Path) -> Tally {
    let mut all = Tally::default();
    let Ok(keys) = fs::read_dir(state.join("rechecks")) else {
        return all;
    };
    for key in keys.flatten() {
        let Ok(runs) = fs::read_dir(key.path()) else { continue };
        for run in runs.flatten() {
            let read = fs::read(run.path())
                .ok()
                .and_then(|bytes| provable_records::decode::<Recheck>(&bytes).ok());
            if let Some(recheck) = read {
                all.rechecked += 1;
                all.contradicted += usize::from(!recheck.agreed);
                all.outputs_differed += usize::from(recheck.outputs_agreed == Some(false));
            }
        }
    }
    all
}

/// A run's id: its start to the millisecond and the process id, `20261123T101500123Z-4242`.
/// Two runs in one process within one millisecond would share it, so the second waits for
/// the next millisecond.
pub(crate) fn run_id(now: SystemTime) -> String {
    static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut now = now;
    loop {
        // 2026-11-23T10:15:00.123Z -> 20261123T101500123Z.
        let compact: String = timestamp(now).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        let id = format!("{compact}-{}", std::process::id());
        if id > *last {
            last.clone_from(&id);
            return id;
        }
        std::thread::sleep(Duration::from_millis(1));
        now = SystemTime::now();
    }
}

pub(crate) fn cause(
    code: &str,
    summary: impl Into<String>,
    details: serde_json::Value,
    see: Vec<String>,
) -> Option<Cause> {
    Some(Cause {
        code: code.into(),
        summary: summary.into(),
        details,
        see,
    })
}

/// What a tool says when a name does not resolve or an address does not answer.
const NETWORK_FAILURES: &[&str] = &[
    "could not resolve host",
    "couldn't resolve host",
    "failed to lookup address",
    "name or service not known",
    "nodename nor servname provided",
    "temporary failure in name resolution",
    "network is unreachable",
    "couldn't connect to server",
    "failed to connect to",
    "getaddrinfo",
];

/// The first lines of a log, three at most, that say a network was reached for and did not
/// answer.
fn reached_for_a_network(log: &Path) -> Vec<String> {
    let text = fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    text.lines()
        .filter(|line| {
            let lower = line.to_lowercase();
            NETWORK_FAILURES.iter().any(|said| lower.contains(said))
        })
        .take(3)
        .map(|line| line.trim().chars().take(300).collect())
        .collect()
}

/// What a tool says of a path it could not use: not there, when it read or started what is
/// hidden; refused, when it wrote there.
const READ_FAILURES: &[&str] = &[
    "operation not permitted",
    "permission denied",
    "no such file or directory",
];

/// The first lines of a log, three at most, that say a path under `home` could not be read,
/// where that path is in none of the check's `own` folders.
fn reached_into_home(log: &Path, home: &Path, own: &[PathBuf]) -> Vec<String> {
    let text = fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let home = format!("{}/", home.display());
    let own: Vec<String> = own
        .iter()
        .map(|folder| {
            folder
                .canonicalize()
                .unwrap_or_else(|_| folder.clone())
                .display()
                .to_string()
        })
        .collect();
    text.lines()
        .filter(|line| {
            let lower = line.to_lowercase();
            READ_FAILURES.iter().any(|said| lower.contains(said))
                && line
                    .match_indices(&home)
                    .any(|(at, _)| !own.iter().any(|folder| line[at..].starts_with(folder.as_str())))
        })
        .take(3)
        .map(|line| line.trim().chars().take(300).collect())
        .collect()
}

/// The first lines of a log, three at most, that say a path was not there, where this
/// machine has it, a check is not shown it (`confine::shows`), and it is in none of the
/// check's `own` folders.
fn reached_for_the_machine(log: &Path, own: &[PathBuf]) -> Vec<String> {
    let text = fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let unshown = |path: &str| {
        let path = Path::new(path);
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        path.parent().is_some()
            && !crate::confine::shows(path)
            && !["/dev", "/proc"].iter().any(|own| path.starts_with(own))
            && !own.iter().any(|own| path.starts_with(own) || resolved.starts_with(own))
            && path.exists()
    };
    text.lines()
        .filter(|line| {
            line.to_lowercase().contains("no such file or directory")
                && line
                    .split(|c: char| c.is_whitespace() || "'\"`‘’“”:,;()".contains(c))
                    .any(|word| word.starts_with('/') && unshown(word))
        })
        .take(3)
        .map(|line| line.trim().chars().take(300).collect())
        .collect()
}

/// What a step's command said of its tests, for the cause of a step that did not pass: the
/// tests that failed and the ones that started and never finished, as details and as
/// words. None when it said nothing of any, or none failed and all finished.
fn tests_said(run_dir: &Path, check: &str) -> Option<(serde_json::Value, String)> {
    let said = crate::events::read(&crate::events::file(run_dir, check)).ok()?;
    let tests = crate::events::tests(&said)?;
    let unfinished: Vec<&String> = tests.running.iter().map(|(test, _)| test).collect();
    if tests.failed.is_empty() && unfinished.is_empty() {
        return None;
    }
    let some = |names: &[&String]| {
        let named: Vec<&str> = names.iter().take(3).map(|name| name.as_str()).collect();
        match names.len().saturating_sub(3) {
            0 => named.join(", "),
            more => format!("{} and {more} more", named.join(", ")),
        }
    };
    let mut words = vec![];
    if !tests.failed.is_empty() {
        let failed: Vec<&String> = tests.failed.iter().collect();
        words.push(format!("{} tests failed: {}", failed.len(), some(&failed)));
    }
    if !unfinished.is_empty() {
        words.push(format!(
            "{} tests did not finish: {}",
            unfinished.len(),
            some(&unfinished)
        ));
    }
    Some((
        json!({ "failed": tests.failed, "unfinished": unfinished }),
        words.join("; "),
    ))
}

/// The last `lines` lines of a log, for a failed check's cause.
fn tail(path: &Path, lines: usize) -> Vec<String> {
    let text = fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

pub fn check(nix: &dyn Nix, options: &Options) -> Result<Report, String> {
    check_ahead(nix, options, Manner::default())
}

/// The time a recheck behind another run has.
#[derive(Clone, Copy)]
pub(crate) struct Within<'a> {
    /// The seconds left before it stops starting checks, asked whenever one would start.
    /// A recheck gives the time on the machine's clock; a test gives the time it means, so
    /// that what it shows does not depend on how busy the machine is.
    pub left: &'a (dyn Fn() -> f64 + Sync),
    /// Whether a check may start that is not expected to end by then: one such check, the
    /// last thing a recheck does, so that a check longer than any recheck's time is still
    /// tried, and never ahead of the ones that fit.
    pub overrun: bool,
}

/// How long the step that made a pass took, from its record's phases; none when the record
/// is not here (a pass another machine shared).
fn took(store: &dyn Store, step_record: &str) -> Option<f64> {
    let bytes = store.read(&Name::new(step_record).ok()?).ok()??;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let phases = record["output"]["phases"].as_array()?;
    Some(phases.iter().filter_map(|phase| phase["seconds"].as_f64()).sum())
}

/// [`check`], and with `until`, as a recheck behind another run does it: only a check that
/// has a pass runs, to try the pass, and none starts once the time is up. `observer` is
/// asked to watch it ([`check_observed`]).
pub(crate) fn check_within(
    nix: &dyn Nix,
    options: &Options,
    until: Option<Within>,
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    // The run says that it is beginning before it evaluates the flake, which is where a
    // run's first seconds go: a reader waiting for it finds it then, and how long each
    // beginning took is recorded. And why it ended, when it ends with no report.
    let manner = Manner {
        until,
        observer,
        ..Default::default()
    };
    check_run(nix, options, manner)
}

/// How a run is made, beside what it is asked for ([`Options`]).
#[derive(Clone, Copy, Default)]
struct Manner<'a> {
    until: Option<Within<'a>>,
    /// Who watches what the run's processes do.
    observer: Option<&'a provable_observation::observer::Asked>,
    /// The checks whose outputs the run is to leave in the store; the checks named, when
    /// nothing says.
    kept: Option<&'a [String]>,
}

/// [`check`], with an observer of the machine's asked to watch what the run's processes do
/// (see `observe`): each step that runs a command then says what was observed of it, or why
/// nothing was.
pub fn check_observed(
    nix: &dyn Nix,
    options: &Options,
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    let manner = Manner {
        observer,
        ..Default::default()
    };
    check_ahead(nix, options, manner)
}

/// [`check_observed`], of the checks a target requires (`options.only`). A target requires
/// that they passed, so only the outputs its channel offers (`offered`) are made again for
/// being gone; the others' are when a check that may run consumes them.
pub fn check_required(
    nix: &dyn Nix,
    options: &Options,
    offered: &[String],
    observer: Option<&provable_observation::observer::Asked>,
) -> Result<Report, String> {
    let manner = Manner {
        observer,
        kept: Some(offered),
        ..Default::default()
    };
    check_ahead(nix, options, manner)
}

/// A run somebody waits for. A recheck running behind an earlier run of this checkout gives
/// way: it works in the same folders, and what this run is asked for is not to wait on it.
fn check_ahead(nix: &dyn Nix, options: &Options, manner: Manner) -> Result<Report, String> {
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    if let Some(waited) = crate::recheck::give_way(&options.cache.root, &flake) {
        eprintln!("provable prove: a recheck was running behind an earlier run; stopped it ({waited:.1}s)");
    }
    check_run(nix, options, manner)
}

fn check_run(nix: &dyn Nix, options: &Options, manner: Manner) -> Result<Report, String> {
    let (state, run) = crate::sample::begin(&options.state)?;
    // The store, held shared from before the flake is evaluated (which writes derivations
    // nothing roots) until every output is held: no collection runs meanwhile.
    let store = held_store(
        nix.store(),
        &options.cache.root,
        &format!("run {run} in {}", roots::named(&options.flake)),
    );
    let mut publishing = None;
    let collected = store.as_ref().and_then(|store| store.waited);
    let report = check_begun(nix, options, manner, (&state, &run), collected, &mut publishing);
    if let Err(why) = &report {
        crate::sample::stopped(&state, &run, why);
    }
    // The machine's status says the run ended, and what it found: after the one that said
    // it began, so that is never the last word.
    if let Some(publishing) = publishing {
        let _ = publishing.join();
    }
    drop(store);
    publish_status(&options.cache.root, &state);
    let_old_runs_go(&state);
    report
}

/// Let go of what old runs printed (`old_runs`), after a run. It fails nothing.
pub(crate) fn let_old_runs_go(state: &Path) {
    match crate::old_runs::bound(state, SystemTime::now()) {
        Ok(went) if went.is_empty() => {}
        Ok(went) => eprintln!(
            "provable: the logs and events of {} old runs were let go; each run's removed.json says why",
            went.len()
        ),
        Err(why) => eprintln!("provable: what old runs printed was not let go: {why}"),
    }
}

/// The store `store` held shared for a run whose cache folder is `cache`
/// (`roots::store`, `collect::lock_folder`), or none when the folder of its lock cannot
/// hold it (one that cannot be made, say): the run goes on, said on standard error, as it
/// would with no lock to keep.
pub(crate) fn held_store(store: &str, cache: &Path, holder: &str) -> Option<roots::Store> {
    let folder = crate::collect::lock_folder(store, cache);
    roots::store(&folder, holder)
        .inspect_err(|error| {
            eprintln!(
                "provable: the store's lock under {} was not taken: {error}",
                folder.display()
            )
        })
        .ok()
}

/// Publish the machine's status (`provable status`, `<cache>/status.json`). It fails
/// nothing: one not written is said on standard error, unless the cache folder is not
/// there to write to.
pub fn publish_status(cache: &Path, state: &Path) {
    if !cache.exists() {
        return;
    }
    if let Err(why) = crate::status::publish(cache, state) {
        eprintln!("provable: the machine's status was not published: {why}");
    }
}

/// The run named by its state folder and name, once it has begun and holds the store.
/// `collected` is how long it waited for a collection to let it.
fn check_begun(
    nix: &dyn Nix,
    options: &Options,
    manner: Manner,
    (state, run): (&Path, &str),
    collected: Option<f64>,
    publishing: &mut Option<std::thread::JoinHandle<()>>,
) -> Result<Report, String> {
    let Manner { until, observer, kept } = manner;
    let (state, run) = (state.to_path_buf(), run.to_owned());
    let evaluation = Instant::now();
    let system = nix.system()?;
    // What the run is of, taken once, now: everything it evaluates is of this commit, so
    // nothing the checkout does from here reaches it (docs/design.md, A run's subject). A
    // folder in no Git repository is evaluated as it is.
    let subject = nix.subject(&options.flake, &options.of)?;
    let left_out = subject
        .as_ref()
        .map(|subject| crate::subject::left_out(&options.flake, subject))
        .unwrap_or_default();
    let mut specs = match &subject {
        Some(subject) => nix.checks_of(subject, &system)?,
        None => nix.checks(&options.flake, &system)?,
    };
    let homes_reference = match &subject {
        Some(subject) => subject.reference.clone(),
        None => nix.resolve(&options.flake)?.reference,
    };
    // Only some of a check's tests, where asked and the check says how it is told which: by
    // its name or a member's (`tests.<item>`). A check that does not say runs them all.
    for spec in specs.iter_mut().filter(|spec| spec.select_tests.is_some()) {
        let member = format!("{}.", spec.name);
        if let Some((_, tests)) = options
            .select
            .iter()
            .find(|(name, _)| **name == spec.name || name.starts_with(&member))
        {
            spec.selected = tests.clone();
        }
    }
    // What the passes are of, from the subject that was evaluated and nothing read since:
    // evidence for explain, never part of a key. A snapshot is of its parent, changed.
    let source = subject.as_ref().map(|subject| Source {
        revision: match subject.is_commit() {
            true => subject.commit.clone(),
            false => subject.parent.clone().unwrap_or_else(|| subject.commit.clone()),
        },
        dirty: !subject.is_commit(),
    });
    let provable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("provable's own executable cannot be named: {e}"))?
        .display()
        .to_string();
    let evaluated = evaluation.elapsed().as_secs_f64();
    // Roots are named by the flake's absolute path, so a relative --flake names the same ones.
    let flake_dir = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    // Every declared check, for telling a family's member from a check of the same name.
    let declared = specs.clone();
    // The members named of each family that is not named whole.
    let mut chosen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // The checks named whole: naming one asks for its outputs, unless the run was told
    // which to keep.
    let mut asked: Vec<String> = vec![];
    if !options.only.is_empty() {
        let unknown: Vec<_> = options.only.iter().filter(|n| named(&specs, n).is_none()).collect();
        if !unknown.is_empty() {
            let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
            return Err(format!("no check named {unknown:?}; the flake declares {known:?}"));
        }
        let mut wanted: Vec<String> = vec![];
        let mut whole: Vec<String> = vec![];
        for name in &options.only {
            let (spec, item) = named(&specs, name).expect("known");
            match item {
                Some(item) => chosen.entry(spec.name.clone()).or_default().push(item.to_owned()),
                None => whole.push(spec.name.clone()),
            }
            if !wanted.contains(&spec.name) {
                wanted.push(spec.name.clone());
            }
        }
        chosen.retain(|family, _| !whole.contains(family));
        asked = whole;
        // A named check needs the outputs it consumes, so the checks that make them run
        // (or are reused) with it.
        let mut next = 0;
        while let Some(name) = wanted.get(next).cloned() {
            for producer in specs.iter().filter(|s| s.name == name).flat_map(before) {
                if !wanted.contains(producer) {
                    wanted.push(producer.clone());
                }
            }
            next += 1;
        }
        specs.retain(|s| wanted.contains(&s.name));
    } else {
        // A check that runs of itself (`on.every`) runs when it is due or named, and one
        // that runs only when named (`on.named`) when named: neither in a run of every
        // check, unless a check that does run follows it.
        let mut wanted: Vec<String> = specs.iter().filter(|s| !s.on.apart()).map(|s| s.name.clone()).collect();
        let mut next = 0;
        while let Some(name) = wanted.get(next).cloned() {
            for producer in specs.iter().filter(|s| s.name == name).flat_map(before) {
                if !wanted.contains(producer) {
                    wanted.push(producer.clone());
                }
            }
            next += 1;
        }
        specs.retain(|s| wanted.contains(&s.name));
    }
    // Every check after the checks whose outputs it consumes; of the rest, what observes
    // what the commit's claims predict first (its named tests, its metrics), then what
    // failed last, then the quickest, by what earlier runs here recorded.
    let names: Vec<String> = specs.iter().map(|spec| spec.name.clone()).collect();
    let mut ranked = ranks(&state, &names);
    let claimed: Vec<String> = match &source {
        Some(source) if !source.dirty => {
            let message =
                crate::red::git(&flake_dir, &[], &["log", "-1", "--format=%B", &source.revision]).unwrap_or_default();
            let claims = crate::claims::claims(&message);
            // A test by each of its words (a trailer may name its file too); a metric by its
            // name, its way (`down`, `up`) no part of it.
            let tests = claims.tests.iter().flat_map(|test| test.split_whitespace());
            let metrics = claims
                .metrics
                .iter()
                .filter_map(|metric| metric.split_whitespace().next());
            tests.chain(metrics).map(str::to_owned).collect()
        }
        _ => vec![],
    };
    let mut predicted = predicting(&state, &names, &claimed);
    // And what those follow, so nothing holds them back.
    let mut next: Vec<String> = predicted.iter().cloned().collect();
    while let Some(name) = next.pop() {
        for producer in specs.iter().filter(|s| s.name == name).flat_map(before) {
            if predicted.insert(producer.clone()) {
                next.push(producer.clone());
            }
        }
    }
    for name in &predicted {
        ranked.entry(name.clone()).or_default().predicted = true;
    }
    let specs: Vec<Spec> = order_by(&specs, &ranked)?
        .into_iter()
        .map(|index| specs[index].clone())
        .collect();
    // A check's name is one record-name segment, so it names files and never a path.
    for spec in &specs {
        if spec.name.contains('/') || Name::new(&spec.name).is_err() || spec.command.is_empty() {
            return Err(format!(
                "check {:?}: a name is ASCII letters, digits, '.', '_' and '-', not starting with '.', \
                 and a command has a program",
                spec.name
            ));
        }
    }

    crate::passes::settle(&state)?;
    let store = Records::new(&state, &options.cache.root);
    let run_dir = state.join("runs").join(&run);
    // Before anything names the run, so nothing can take the folder before it is held.
    let _folder =
        scratch::RunFolder::hold(&run).map_err(|error| format!("{}: {error}", scratch::run_folder(&run).display()))?;
    // The run says what it is before any step, so a reader that started it can find it while
    // it runs, before any step has a log (`provable sample`).
    let begun = runs::RunRecord {
        run: run.clone(),
        pid: std::process::id(),
        started: provable_steps::timestamp(SystemTime::now()),
        command: crate::sample::made(),
        checks: specs.iter().map(|s| s.name.clone()).collect(),
        subject: subject.clone(),
    };
    let begun_name = Name::new(format!("runs/{run}/run.json")).map_err(|e| e.to_string())?;
    provable_records::create(&store, &begun_name, &begun).map_err(|e| format!("{begun_name}: {e}"))?;
    // What the checks read is in the store because the evaluation copied it there, and
    // nothing holds it: held from here to the run's end, whatever collects. Inputs that a
    // derivation makes are not there yet, and are built as their check starts. A run whose
    // root cannot be made goes on, said, as one whose store lock cannot be taken does.
    let reads: BTreeSet<&String> = specs
        .iter()
        .map(|spec| &spec.inputs)
        .filter(|inputs| Path::new(inputs).starts_with(nix.store()) && Path::new(inputs).exists())
        .collect();
    let _reads = roots::hold_run(
        nix,
        &options.cache.root,
        &run,
        &reads.into_iter().cloned().collect::<Vec<_>>(),
    )
    .inspect_err(|why| eprintln!("provable: what this run reads is not held from a garbage collection: {why}"));
    // The machine's status says the run is going on: published beside the run, so that
    // its first step waits for none of it.
    {
        let (cache, state) = (options.cache.root.clone(), state.clone());
        *publishing = Some(std::thread::spawn(move || publish_status(&cache, &state)));
    }

    // The machine's observer, when the run was given one: started before any step, held
    // to the run's end. One that cannot watch does not stop the run; each step says why
    // it was not observed.
    let observing = observer.map(|asked| {
        let started = provable_observation::observer::Observer::start(asked, &run_dir, &{
            // The folders the run's steps make programs in: the run's scratch, and the
            // cache with their build folders and outputs.
            [scratch::run_folder(&run), options.cache.root.clone()]
        })
        .map_err(|why| format!("{asked}: {why}"));
        match &started {
            Ok(observer) => eprintln!(
                "provable prove: observed by {} {} (ready in {:.1}s)",
                observer.name, observer.version, observer.ready_seconds
            ),
            Err(why) => eprintln!("provable prove: not observed: {why}"),
        }
        started
    });

    // A run that makes or reads outputs lets go of the ones a check held before, which
    // another run in this checkout may be reading: one such run at a time, held to the end.
    let waited = match specs
        .iter()
        .any(|s| s.outputs.is_some() || producers(s).next().is_some())
    {
        false => None,
        // A cache that cannot hold the lock cannot hold outputs either: each step says so.
        true => Some(roots::run_lock(&options.cache.root, &flake_dir, &run).map_err(|e| e.to_string())),
    };

    // The checks whose outputs are to be here when the run ends, whatever reads them.
    let offered = kept.unwrap_or(&asked);
    // What each check that passed in this run made, for the checks that consume it.
    let mut made: BTreeMap<String, Made> = BTreeMap::new();
    // The checks every step of which passed in this run, for the checks that need them.
    let mut passed: BTreeSet<String> = BTreeSet::new();
    let mut outcomes = Vec::new();
    let mut now = Tally::default();
    // Whether the flake's checks run only under provable's own confinement: asked once,
    // and only where a check would run under less.
    // Whether the flake asks for provable's own confinement: asked of the run's subject, and
    // only when a step needs the answer.
    let confined_only = (homes_reference.clone(), std::sync::OnceLock::new());
    let mut position = 0;
    // How many steps run at once. A run its observer watches runs one at a time, since the
    // observer says what a step's processes did by when they did it; so does a recheck,
    // which spends a time it is given check by check.
    let alone = observing.is_some() || until.is_some();
    let capacity = if alone { 1 } else { options.jobs.max(1) };
    // The steps known so far, in the order they may start: a check's steps are known once
    // every check it follows has ended, since a family's members are what its producer made.
    let mut queued: Vec<Queued> = vec![];
    let mut expanded: BTreeSet<String> = BTreeSet::new();
    // Each check whose steps have all ended, and of each check how many of its steps have
    // ended and whether all passed.
    let mut complete: BTreeSet<String> = BTreeSet::new();
    let mut counted: BTreeMap<String, (usize, usize, bool)> = BTreeMap::new();
    let mut ended_steps: BTreeSet<String> = BTreeSet::new();
    let mut running: Vec<usize> = vec![];
    let (sender, receiver) = std::sync::mpsc::channel::<Ran>();
    std::thread::scope(|scope| -> Result<(), String> {
        let mut handles = BTreeMap::new();
        loop {
            // Every check whose steps can be known now: each check it follows has ended.
            while let Some(family) = specs
                .iter()
                .find(|family| !expanded.contains(&family.name) && before(family).all(|p| complete.contains(p)))
            {
                expanded.insert(family.name.clone());
                let steps = steps_of(family, &made, &passed, &store, &declared, &chosen);
                counted.insert(family.name.clone(), (steps.len(), 0, true));
                if steps.is_empty() {
                    complete.insert(family.name.clone());
                    passed.insert(family.name.clone());
                }
                let rank = specs
                    .iter()
                    .position(|spec| spec.name == family.name)
                    .unwrap_or(usize::MAX);
                for (member, (spec, given)) in steps.into_iter().enumerate() {
                    queued.push(Queued {
                        priority: (rank, member),
                        task: crate::schedule::Task {
                            name: spec.name.clone(),
                            follows: vec![],
                            holds: holds(&spec),
                            // An exclusive check runs with no other step of this run beside
                            // it; the machine's lock keeps every other run's steps out.
                            alone: spec.alone,
                        },
                        family: family.name.clone(),
                        spec,
                        given: Some(given),
                        known: Instant::now(),
                        waited: vec![],
                    });
                }
            }
            let tasks: Vec<crate::schedule::Task> = queued.iter().map(|queued| queued.task.clone()).collect();
            // The scheduler takes steps in priority order: the order the checks run in, and a
            // family's members in theirs, whenever each became known.
            let mut ranked: Vec<usize> = (0..queued.len()).collect();
            ranked.sort_by_key(|index| queued[*index].priority);
            let in_rank: Vec<crate::schedule::Task> = ranked.iter().map(|index| tasks[*index].clone()).collect();
            let running_ranked: Vec<usize> = running
                .iter()
                .filter_map(|index| ranked.iter().position(|ranked| ranked == index))
                .collect();
            let (start, waits) = crate::schedule::next(&in_rank, &ended_steps, &running_ranked, capacity);
            let start: Vec<usize> = start.into_iter().map(|at| ranked[at]).collect();
            let waits = waits.into_iter().map(|(at, wait)| (ranked[at], wait));
            for (index, wait) in waits {
                if !queued[index].waited.contains(&wait) {
                    queued[index].waited.push(wait);
                }
            }
            for index in start {
                running.push(index);
                let queued = &mut queued[index];
                let spec = queued.spec.clone();
                let given = queued.given.take().expect("a step starts once");
                let family_name = queued.family.clone();
                position += 1;
                let record_name = Name::new(format!("runs/{run}/steps/{position:02}_{}.json", spec.name))
                    .map_err(|e| format!("check {:?}: {e}", spec.name))?;
                // The scratch folder an earlier failure of this check kept is of no use once
                // the check is looked at again; and one whose check has not run for its time
                // to live goes too. So a check keeps at most one, its latest failure's.
                let kept = scratch::kept(&options.cache.root, &flake_dir, &spec.name);
                let mut scratched = serde_json::Map::new();
                if !options.interrupted.load(Ordering::SeqCst) {
                    match scratch::forget(&kept) {
                        Ok(None) => {}
                        Ok(Some(removed)) => drop(scratched.insert("removed".into(), removed.into())),
                        Err(error) => drop(scratched.insert("remove_error".into(), error.to_string().into())),
                    }
                    match scratch::expire(&options.cache.root, SystemTime::now()) {
                        Ok(expired) if expired.is_empty() => {}
                        Ok(expired) => drop(scratched.insert("expired".into(), json!(expired))),
                        Err(error) => drop(scratched.insert("expire_error".into(), error.to_string().into())),
                    }
                }
                let scheduled = json!({
                    "waited_seconds": queued.known.elapsed().as_secs_f64(),
                    "waited_for": queued.waited,
                    "beside": running_names(&tasks, &running, index),
                    "capacity": capacity,
                });
                // Asked of the checks named, when any is: one that runs only to give a named
                // check its outputs is not tried again for that.
                let rechecks = |name: &String| {
                    options.recheck && (options.only.is_empty() || asked.contains(name) || chosen.contains_key(name))
                };
                let recheck = rechecks(&family_name);
                // Whether it runs although it has a pass, when that pass's outputs are gone.
                // Asked now that what it consumes is known: before that, a check behind one
                // that had to run could not be told from one that must run too. Behind another
                // run none is made again: that is not what the run is for.
                let demanded = spec.outputs.is_some()
                    && until.is_none()
                    && demanded(nix, &store, &specs, &system, offered, &complete, &rechecks).contains(&spec.name);
                let sender = sender.clone();
                let (store, confined_only, flake_dir, run, run_dir, system, source, provable) = (
                    &store,
                    &confined_only,
                    &flake_dir,
                    &run,
                    &run_dir,
                    &system,
                    &source,
                    &provable,
                );
                let handle = scope.spawn(move || {
                    let started = Instant::now();
                    let mut phases = Phases::default();
                    let record = one(
                        nix,
                        store,
                        &options.cache,
                        &options.interrupted,
                        recheck,
                        until,
                        confined_only,
                        flake_dir,
                        &check_root(&options.cache.root, flake_dir, &family_name),
                        &outputs_root(&options.cache.root, flake_dir, &spec.name),
                        demanded,
                        run,
                        run_dir,
                        system,
                        source.as_ref(),
                        provable,
                        position,
                        &spec,
                        given,
                        &record_name,
                        &mut phases,
                    );
                    // A step that ended is always said, so the run does not wait for it.
                    let _ = sender.send(Ran {
                        index,
                        record,
                        record_name,
                        phases,
                        scratched,
                        scheduled,
                        kept,
                        started,
                    });
                });
                handles.insert(index, handle);
            }
            if running.is_empty() {
                // Nothing runs and nothing could start: every step has ended.
                break;
            }
            // The next step to end. A step's thread that ended without saying so panicked:
            // its panic is the run's, rather than a wait that never ends.
            let ran = loop {
                match receiver.recv_timeout(Duration::from_millis(200)) {
                    Ok(ran) => break ran,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        let finished: Vec<usize> = handles
                            .iter()
                            .filter(|(_, handle)| handle.is_finished())
                            .map(|(index, _)| *index)
                            .collect();
                        // One that ended and said so is joined here and read from the
                        // channel next.
                        for index in finished {
                            if let Some(handle) = handles.remove(&index)
                                && let Err(panic) = handle.join()
                            {
                                std::panic::resume_unwind(panic);
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("the run's steps stopped saying what became of them".into());
                    }
                }
            };
            handles.remove(&ran.index);
            let Ran {
                index,
                mut record,
                record_name,
                phases,
                mut scratched,
                scheduled,
                kept,
                started,
            } = ran;
            running.retain(|running| *running != index);
            let spec = queued[index].spec.clone();
            let family_name = queued[index].family.clone();
            ended_steps.insert(spec.name.clone());
            // What the machine's observer saw of the step's command, when the run has one:
            // the files its processes opened outside the step's own folders and the store.
            // A step whose command did not run was not there to observe.
            let mut read_by_observer = None;
            if let (Some(observing), Some(process)) = (&observing, record.processes.first()) {
                let said = match (observing, crate::sample::millis(&process.started)) {
                    (Ok(observer), Some(started)) => {
                        let ended = process
                            .ended
                            .as_deref()
                            .and_then(crate::sample::millis)
                            .unwrap_or(started);
                        let own = [
                            scratch_folder(&run, &spec.name),
                            options.cache.root.clone(),
                            PathBuf::from(nix.store()),
                        ]
                        .map(|folder| folder.canonicalize().unwrap_or(folder));
                        // The folder the command worked in, as the system names it.
                        let worked = PathBuf::from(&process.directory);
                        let worked = worked.canonicalize().unwrap_or(worked);
                        // What the step's confinement hid: a read there that failed is one
                        // it refused. All but what is named.
                        let hidden = match record.output.get("reads").and_then(|reads| reads.as_str()) {
                            Some("named") => Some(PathBuf::from("/")),
                            _ => None,
                        };
                        match observer.step(started, ended, &own, Some(&worked), hidden.as_deref()) {
                            Ok((observed, within)) => {
                                // What the step read of its inputs, as the observer saw
                                // it, in place of what access times showed: kept for the
                                // check's next run to predict from (`reads`).
                                if let Some(within) = within {
                                    let passed = process.exit_code == Some(0);
                                    read_by_observer = Some((within, observed.covers.clone(), passed));
                                }
                                serde_json::to_value(observed).unwrap_or_default()
                            }
                            Err(why) => json!({ "not_observed": why }),
                        }
                    }
                    (Ok(_), None) => json!({ "not_observed": "the step does not say when its command started" }),
                    (Err(why), _) => json!({ "not_observed": why }),
                };
                record.output.insert("observed".into(), said);
            }
            if let Some((within, covers, passed)) = read_by_observer {
                observed_reads(&store, &run, &spec, &mut record, within, &covers, passed);
            }
            // A pass run again: whether it ended as the pass says is recorded, and a failure
            // under the same key is said as what it is.
            if let Err(error) = rechecked(&store, &run, &mut record, &mut now) {
                record.output.insert("recheck_error".into(), error.into());
            }
            returned(&mut record);
            if record.state.is_success()
                && let Some(outputs) = record.output.get("outputs")
                && let (Some(path), Some(manifest)) = (outputs["path"].as_str(), outputs["manifest"].as_str())
            {
                made.insert(
                    spec.name.clone(),
                    Made {
                        consumed: Consumed {
                            check: spec.name.clone(),
                            path: path.into(),
                            manifest: manifest.into(),
                        },
                        step: record_name.to_string(),
                    },
                );
            }
            // What the step left of its scratch folder is kept, and named so that it can be
            // removed later.
            let folder = scratch_folder(&run, &spec.name);
            if folder.exists() {
                scratched.insert("kept".into(), folder.display().to_string().into());
                if let Err(error) = scratch::remember(&kept, &folder) {
                    scratched.insert("unnamed".into(), error.to_string().into());
                }
            }
            if !scratched.is_empty() {
                record.output.insert("scratch".into(), scratched.into());
            }
            record
                .output
                .insert("phases".into(), serde_json::to_value(&phases).expect("plain data"));
            // What it waited for before it started, and what ran beside it.
            record.output.insert("scheduled".into(), scheduled);
            // A check that runs of itself says how often, so when it is next due can be
            // judged from its records alone (`provable status`).
            if let Some(every) = spec.on.every {
                record.output.insert("on".into(), json!({ "every": every }));
            } else if spec.on.named {
                record.output.insert("on".into(), json!({ "named": true }));
            }
            // Once for the run, before any step; each step names it so a record read alone shows it.
            record.output.insert("evaluation_seconds".into(), evaluated.into());
            if let Some(seconds) = collected {
                record
                    .output
                    .insert("waited_for_collection_seconds".into(), seconds.into());
            }
            // How long the run waited for another run in this checkout, when it did.
            match &waited {
                Some(Ok((_, Some(seconds)))) => {
                    record.output.insert("waited_for_run_seconds".into(), (*seconds).into());
                }
                Some(Err(error)) => {
                    record.output.insert("run_lock_error".into(), error.clone().into());
                }
                _ => {}
            }
            // The step's end, among its events before its record: a reader that sees the
            // record has seen the event. Every step says it, whether or not anything ran.
            let ended = json!({
                "kind": "step",
                "check": spec.name,
                "phase": "ended",
                "state": record.state,
                "seconds": started.elapsed().as_secs_f64(),
            });
            if let Err(error) = crate::events::say(&run_dir, &spec.name, ended) {
                record.output.insert("event_error".into(), error.to_string().into());
            }
            // The numbers its command sent, kept when its events are gone; before its record
            // too, for the same reason.
            if !record.processes.is_empty()
                && let Err(error) = crate::measured::keep(&state, &record)
            {
                record.output.insert("measurement_error".into(), error.into());
            }
            let bytes = record.encode().map_err(|e| format!("check {}: {e}", spec.name))?;
            store
                .create(&record_name, &bytes)
                .map_err(|e| format!("check {}: {e}", spec.name))?;
            let (total, ended, all_passed) = counted.get_mut(&family_name).expect("a known check");
            *ended += 1;
            *all_passed &= record.state.is_success();
            if *ended == *total {
                complete.insert(family_name.clone());
                if *all_passed {
                    passed.insert(family_name.clone());
                }
            }
            outcomes.push(Outcome {
                name: spec.name.clone(),
                record,
                record_name,
                seconds: started.elapsed().as_secs_f64(),
            });
        }
        Ok(())
    })?;
    // The observer's lease ends with the run: it stops watching and says its last.
    if let Some(Ok(observer)) = observing
        && !observer.end()
    {
        eprintln!("provable prove: the observer ended without its last line; what it wrote is kept as it is");
    }
    // A measurement read at a commit may be what its claims waited for.
    let claims = source
        .as_ref()
        .filter(|source| !source.dirty)
        .and_then(|source| crate::claims::judge_again(&options.state, &options.flake, &source.revision));
    Ok(Report {
        claims,
        subject,
        run,
        run_dir,
        system,
        outcomes,
        left_out,
        interrupted: options.interrupted.load(Ordering::SeqCst),
        evaluated: Some(evaluated),
        rechecked: options.recheck.then(|| (now, tally(&state))),
    })
}

#[allow(clippy::too_many_arguments)]
fn one(
    nix: &dyn Nix,
    store: &Records,
    cache: &CacheConfig,
    interrupted: &AtomicBool,
    recheck: bool,
    until: Option<Within>,
    confined_only: &(String, std::sync::OnceLock<bool>),
    flake: &Path,
    root: &Path,
    outputs_root: &Path,
    demanded: bool,
    run: &str,
    run_dir: &Path,
    system: &str,
    source: Option<&Source>,
    provable: &str,
    position: u32,
    spec: &Spec,
    given: Given,
    record_name: &Name,
    phases: &mut Phases,
) -> StepRecord {
    let mut record = StepRecord {
        run: run.into(),
        position,
        step: spec.name.clone(),
        attempt: 1,
        // What it declares of the world: the machine itself, a network, or a time after which
        // its answer is due again.
        kind: match spec.host || spec.network || spec.on.every.is_some() {
            true => Kind::Observation,
            false => Kind::Computation,
        },
        acts_as: ActsAs::Nobody,
        state: State::Failed,
        cause: None,
        key: None,
        reused_from: None,
        output: Default::default(),
        processes: vec![],
        trust: vec![],
        started: Some(timestamp(SystemTime::now())),
        ended: None,
    };
    let finish = |mut record: StepRecord, state: State, cause: Option<Cause>| {
        record.state = state;
        record.cause = cause;
        record.ended = Some(timestamp(SystemTime::now()));
        record
    };

    if interrupted.load(Ordering::SeqCst) {
        let summary = format!("{} did not start: the run was interrupted", spec.name);
        return finish(
            record,
            State::NotStarted,
            cause("interrupted", summary, json!({}), vec![]),
        );
    }
    // A check runs only on outputs its producers made or held in this run.
    let (consumed, member) = match given {
        Ok(given) => given,
        Err((state, refused)) => {
            return finish(
                record,
                state,
                cause(refused.code, refused.summary, refused.details, vec![]),
            );
        }
    };
    if let Some(member) = &member {
        let Item {
            variable,
            check,
            name,
            manifest,
        } = &member.item;
        let named = json!({
            "variable": variable, "check": check, "name": name, "manifest": manifest,
            "from": member.from, "step": member.step,
        });
        record.output.insert("item".into(), named);
    }
    if !consumed.is_empty() {
        let named: BTreeMap<&String, serde_json::Value> = consumed
            .iter()
            .map(|(variable, made)| {
                let Consumed { check, path, manifest } = &made.consumed;
                let named = json!({ "check": check, "path": path, "manifest": manifest, "step": made.step });
                (variable, named)
            })
            .collect();
        record.output.insert("consumes".into(), json!(named));
    }
    let consumed: BTreeMap<String, Consumed> = consumed
        .into_iter()
        .map(|(variable, made)| (variable, made.consumed))
        .collect();
    // The check's root folder is used now, reused or not, so what it holds outlives it by
    // its time to live; roots unused for theirs are let go.
    let mut held = json!({ "root": root.display().to_string() });
    if let Err(error) = mark_used(root) {
        held["error"] = error.to_string().into();
    }
    // And the one that holds what its variables name, a member's its own.
    if !spec.env.is_empty()
        && let Err(error) = mark_used(&check_root(&cache.root, flake, &spec.name))
    {
        held["error"] = error.to_string().into();
    }
    match expire(nix, &cache.root, SystemTime::now()) {
        Ok(expired) if expired.is_empty() => {}
        Ok(expired) => held["expired"] = json!(expired),
        Err(error) => held["expire_error"] = error.to_string().into(),
    }
    record.output.insert("roots".into(), held);
    if let Some(source) = source {
        record
            .output
            .insert("source".into(), serde_json::to_value(source).expect("plain data"));
    }
    let key_inputs = key_inputs(spec, system, consumed.clone(), member.as_ref().map(|m| m.item.clone()));
    if !key_inputs.selected.is_empty() {
        record.output.insert("selected".into(), json!(key_inputs.selected));
    }
    let looked_up = Instant::now();
    let key = match key_inputs.key(nix.store()) {
        Ok(key) => key,
        Err(error) => {
            let summary = format!("{} cannot be keyed: {error}", spec.name);
            return finish(
                record,
                State::Failed,
                cause("unkeyable_check", summary, json!({}), vec![]),
            );
        }
    };
    record.key = Some(key.to_string());

    let mut turn: Option<roots::KeyTurn> = None;
    let mut looked = Some(looked_up);
    let said = |record: &mut StepRecord, reuse: &Reuse| {
        record
            .output
            .insert("reuse".into(), serde_json::to_value(reuse).expect("plain data"));
        record.output.insert("reuse_summary".into(), reuse.summary().into());
    };
    // A pass is looked for, and when none stands the key's turn is taken and it is looked
    // for again: another run may have made one since, or while this one waited for it to.
    // With the turn held no other step runs what this one is about to.
    let (remake, earlier_run, earlier_outputs, contradicted, updated, again) = loop {
        let found = match find_pass(store, &key) {
            Ok(found) => found,
            Err(error) => {
                let summary = format!("the pass stored under {key} cannot be read: {error}");
                return finish(
                    record,
                    State::Failed,
                    cause("passes_unreadable", summary, json!({}), vec![]),
                );
            }
        };
        if let Some(looked_up) = looked.take() {
            phases.0.push(Phase {
                phase: "key",
                seconds: looked_up.elapsed().as_secs_f64(),
            });
        }
        // A stored pass whose outputs the store no longer has, and that are needed: the check
        // runs to make them.
        let mut remake: Option<(String, Outputs)> = None;
        // A check that runs every time reads what its key does not hold, so its pass is never
        // taken for it here; the gate, which runs nothing, still reads it.
        // Nor is a pass taken when the run was asked to run it again, or when the newest run
        // under the same key failed.
        let earlier_run = found.as_ref().map(|found| found.run.clone());
        let earlier_step = found.as_ref().map(|found| found.step_record.clone());
        let earlier_outputs = found.as_ref().and_then(|found| found.outputs.clone());
        // The newest run under the key decides: a pass whose latest run failed is not
        // taken, and one that has passed since is.
        let contradicted = earlier_run
            .as_ref()
            .and_then(|_| observed(store, &key.to_string()).newest_failed);
        // Behind another run a check runs again because it is asked to, and for nothing else.
        let updated = found
            .as_ref()
            .filter(|_| until.is_none())
            .and_then(|found| system_updated(nix, store, spec, found));
        let again = !spec.always && earlier_run.is_some() && (recheck || contradicted.is_some() || updated.is_some());
        // Behind another run nothing runs for the first time, and nothing starts late: what such
        // a run is for is trying passes, in the time it was given.
        if let Some(within) = until {
            let left = (within.left)();
            let expected = earlier_step.as_deref().and_then(|step| took(store, step));
            let why = match (&earlier_run, expected) {
                (None, _) => Some(("has no pass to try again".to_owned(), json!({}))),
                (Some(_), _) if !recheck => None,
                (Some(_), _) if left <= 0.0 => Some((
                    "was not tried again: the time given to rechecks was used".to_owned(),
                    json!({}),
                )),
                (Some(_), Some(expected)) if !within.overrun && expected > left => Some((
                    format!("was not tried again yet: it took {expected:.0}s when it passed, and {left:.0}s were left"),
                    json!({ "expected_seconds": expected }),
                )),
                _ => None,
            };
            if let Some((why, details)) = why {
                let summary = format!("{} {why}", spec.name);
                return finish(
                    record,
                    State::NotStarted,
                    cause("not_rechecked", summary, details, vec![]),
                );
            }
        }
        if let Some(found) = found.filter(|_| !spec.always && !again) {
            let pass = pass_name(&key).to_string();
            // A pass's outputs are held when the store has them, since they are what the check
            // would have made.
            let gone = match &found.outputs {
                None => false,
                Some(outputs) => {
                    let root = outputs_root;
                    match phases.time("outputs", || hold_outputs(nix, root, &outputs.path)) {
                        Ok(released) => {
                            record
                                .output
                                .insert("outputs".into(), outputs_held(outputs, root, released));
                            false
                        }
                        Err(OutputsError::Gone) => true,
                        Err(OutputsError::Unrooted(error)) => {
                            let refused = outputs_unrooted(&spec.name, &outputs.path, root, error);
                            return finish(
                                record,
                                State::Failed,
                                cause(refused.code, refused.summary, refused.details, vec![]),
                            );
                        }
                    }
                }
            };
            match found.outputs {
                Some(outputs) if gone && demanded => remake = Some((pass, outputs)),
                outputs => {
                    // Gone and not needed: the pass stands, and names what it made. A check that
                    // consumes them is keyed by that name, and its own pass needs no bytes.
                    if let Some(outputs) = outputs.filter(|_| gone) {
                        let named = json!({ "path": outputs.path, "manifest": outputs.manifest, "held": false });
                        record.output.insert("outputs".into(), named);
                    }
                    // That nothing will run here, and where its evidence is, said as an event:
                    // a reader of this step is told at once, and is not left to take a step that
                    // ended with nothing in it for one that ran and said nothing.
                    let mut reused = json!({
                        "kind": "reused",
                        "check": spec.name,
                        "pass": pass,
                        "run": found.run,
                    });
                    // Its run is recorded where it was made.
                    if let Some(state) = crate::passes::found_in(store, &key.to_string()) {
                        reused["found_in"] = state.clone().into();
                        record.output.insert("found_in".into(), state.into());
                    }
                    if let Err(error) = crate::events::say(run_dir, &spec.name, reused) {
                        record.output.insert("event_error".into(), error.to_string().into());
                    }
                    said(
                        &mut record,
                        &Reuse::Hit {
                            pass: pass.clone(),
                            run: found.run,
                        },
                    );
                    record.reused_from = Some(pass);
                    return finish(record, State::Reused, None);
                }
            }
        }
        // One that runs whatever passes there are has none to wait for.
        if turn.is_some() || spec.always || recheck {
            break (remake, earlier_run, earlier_outputs, contradicted, updated, again);
        }
        let asked = Instant::now();
        let purpose = format!("check {} in run {run}", spec.name);
        let mut waiting = |holder: Option<&provable_effect::service::Holder>| {
            let who = holder.map_or("another run".to_owned(), |holder| {
                format!("{} (process {})", holder.purpose, holder.pid)
            });
            eprintln!(
                "provable: {} waits for {who}, which runs the same check of the same inputs",
                spec.name
            );
            let event = json!({ "kind": "wait", "check": spec.name, "for": "pass", "holder": holder });
            let _ = crate::events::say(run_dir, &spec.name, event);
        };
        // One turn for the machine: what another checkout's run is about to pass is found here.
        match roots::key_turn(&cache.root, &key.to_string(), &purpose, &mut waiting, interrupted) {
            Ok(Some(taken)) => {
                if let Some(waited) = taken.waited {
                    phases.0.push(Phase {
                        phase: "turn",
                        seconds: asked.elapsed().as_secs_f64(),
                    });
                    let waited = json!({ "waited_seconds": waited, "waited_for": taken.holder });
                    record.output.insert("turn".into(), waited);
                }
                turn = Some(taken);
            }
            Ok(None) => {
                let summary = format!(
                    "{} did not start: the run was interrupted while it waited for another run of the same check",
                    spec.name
                );
                return finish(
                    record,
                    State::NotStarted,
                    cause("interrupted", summary, json!({}), vec![]),
                );
            }
            // Where the turn cannot be taken the check runs as it would, and says that
            // another run may be doing the same.
            Err(error) => {
                record
                    .output
                    .insert("turn".into(), json!({ "untaken": error.to_string() }));
                break (remake, earlier_run, earlier_outputs, contradicted, updated, again);
            }
        }
    };

    // The check will run. Its inputs are built first, since they may be a derivation's
    // output; their manifest is what explain compares now and what the pass will record.
    // What the store gains from here on is observed, phase by phase (`output.store`).
    let mut gained = StoreWatch::start(nix);
    let realised = realise(nix, spec, phases);
    gained.mark(nix, "realise", &mut record);
    if let Err(refused) = realised {
        let (state, cause) = not_begun(&spec.name, refused, interrupted.load(Ordering::SeqCst));
        return finish(record, state, cause);
    }
    let manifest = match phases.time("manifest", || Manifest::of(Path::new(&spec.inputs))) {
        Ok(manifest) => manifest,
        Err(error) => {
            let summary = format!("the inputs of {} cannot be read: {error}", spec.name);
            return finish(
                record,
                State::Failed,
                cause("inputs_unreadable", summary, json!({ "inputs": spec.inputs }), vec![]),
            );
        }
    };
    let reuse = match &remake {
        // Nothing the key binds changed, so there is nothing to compare.
        Some((pass, outputs)) => Reuse::OutputsGone {
            pass: pass.clone(),
            outputs: outputs.path.clone(),
        },
        None if spec.always => Reuse::Always,
        None if again => {
            let pass = pass_name(&key).to_string();
            let run = earlier_run.clone().unwrap_or_default();
            match (&contradicted, updated) {
                (Some(by), _) => Reuse::Contradicted {
                    pass,
                    run,
                    by: by.clone(),
                },
                (None, Some((was, now))) => Reuse::SystemUpdated { pass, run, was, now },
                (None, None) => Reuse::Recheck { pass, run },
            }
        }
        None => match phases.time("explain", || explain(store, &key_inputs, &manifest)) {
            Ok(reuse) => reuse,
            Err(error) => {
                let summary = format!("the stored passes of {} cannot be read: {error}", spec.name);
                return finish(
                    record,
                    State::Failed,
                    cause("passes_unreadable", summary, json!({}), vec![]),
                );
            }
        },
    };
    said(&mut record, &reuse);
    // A key moved only by files the pass it is compared with never read: the step is
    // predicted to end as that pass did, said before it runs (`reads`).
    if let Some(predicted) = crate::reads::predicted(store.root(), &spec.name, &reuse) {
        record
            .output
            .insert("predicted".into(), serde_json::to_value(predicted).expect("plain data"));
    }

    // What it reads must be there: a producer whose pass stood without its outputs was not
    // expected to be needed.
    if let Some((variable, gone)) = consumed
        .iter()
        .find(|(_, consumed)| fs::symlink_metadata(&consumed.path).is_err())
    {
        let summary = format!(
            "{}: {variable}, the outputs of {}, is no longer in the store; run `provable prove {}` to make them",
            spec.name, gone.check, gone.check
        );
        let details = json!({ "variable": variable, "check": gone.check, "outputs": gone.path });
        // Behind another run nothing is made for a pass to be tried again.
        let (state, code) = match until {
            Some(_) => (State::NotStarted, "not_rechecked"),
            None => (State::Failed, "consumed_gone"),
        };
        return finish(record, state, cause(code, summary, details, vec![]));
    }
    if let Some(shell) = &spec.shell {
        record.output.insert("shell".into(), shell.path.clone().into());
    }
    // Scratch space outside any source tree, so nothing the check runs finds the user's
    // repository by walking up from it. Kept when the check fails, removed when it passes.
    let scratch = scratch_folder(run, &spec.name);
    let mut prepared = match prepare(
        nix,
        spec,
        &spec.command,
        &consumed,
        member.as_ref(),
        &scratch,
        cache,
        flake,
        root,
        phases,
    ) {
        Ok(prepared) => prepared,
        Err(refused) => {
            let (state, cause) = not_begun(&spec.name, refused, interrupted.load(Ordering::SeqCst));
            return finish(record, state, cause);
        }
    };
    // What a host check was given of the machine: evidence, since the key holds only that
    // it is a host check.
    if spec.host {
        let given = json!({ "home": prepared.environment.get("HOME"), "path": prepared.environment.get("PATH") });
        record.output.insert("host".into(), given);
    }
    // What kept the command to its own folders: provable, the sandbox provable runs in, or
    // on a system without confinement, nothing.
    if let Some(by) = prepared.confinement.by() {
        record.output.insert("confined".into(), json!(by));
    }
    // A flake may say its checks run only under provable's own confinement. Where provable
    // cannot give it (inside a sandbox that forbids another, or built without the means),
    // such a check does not run: a pass made there would say less than every other pass of
    // the check, under the same key, and could not be made again. Asked of the flake only
    // here, where the answer matters.
    if let Some(by @ ("inherited" | "none")) = prepared.confinement.by()
        && *confined_only.1.get_or_init(|| {
            nix.homes(&confined_only.0)
                .map(|declared| declared.require_confined)
                .unwrap_or(false)
        })
    {
        let here = match &prepared.confinement {
            Confinement::Inherited { why } => {
                format!("provable runs inside a sandbox that does not let it apply its own ({why})")
            }
            _ => "this provable was built without the means to confine a check".to_owned(),
        };
        let summary = format!(
            "{} did not run: this flake's checks run only under provable's own confinement \
             (provable.requireConfined), and {here}; run provable prove outside that sandbox",
            spec.name
        );
        return finish(
            record,
            State::Failed,
            cause("not_confined", summary, json!({ "confined": by }), vec![]),
        );
    }
    // And its network: cut, declared by the check, or open because nothing here cuts it.
    if let Some(network) = prepared.confinement.network(spec.network) {
        record.output.insert("network".into(), json!(network));
    }
    // And the graphics processors it was given, for a check that declares it uses one:
    // which one a pass was made on is in no key, so the pass says.
    if spec.gpu && !spec.host {
        record.output.insert(
            "gpu".into(),
            json!({
                "devices": crate::confine::gpus(Path::new(crate::confine::RENDER_NODES)),
                // Where its shaders are kept between runs, where it has a cache of its own.
                "shader_cache": crate::confine::shader_cache(root)
                    .map(|(_, folder)| folder)
                    .filter(|folder| folder.join(crate::confine::SHADER_CACHES[0]).is_dir()),
            }),
        );
    }
    // And what it could read of the home folder of whoever runs provable: nothing but its
    // own folders, or everything because nothing here hid it.
    if let Some(reads) = prepared.confinement.reads() {
        record.output.insert("reads".into(), json!(reads));
    }
    // The machine, held shared by every step whose command runs, and alone by an exclusive
    // one, from here to the end of the step: an exclusive check's command runs with no other
    // step's of provable's on this machine. What it waited for is said, and an exclusive one
    // says so.
    let holder = format!("run {run}, check {}, in {}", spec.name, roots::named(flake));
    let asked = Instant::now();
    match roots::machine(&cache.root, spec.alone, &holder, Some(interrupted)) {
        Ok(machine) => {
            if machine.exclusive || machine.waited.is_some() {
                // A phase where it counts: an exclusive check's, or one that waited for one.
                phases.0.push(Phase {
                    phase: "machine",
                    seconds: asked.elapsed().as_secs_f64(),
                });
                record.output.insert(
                    "machine".into(),
                    json!({
                        "exclusive": machine.exclusive,
                        "waited_seconds": machine.waited,
                        "waited_for": machine.waited_for,
                    }),
                );
            }
            prepared.machine = Some(machine);
        }
        Err(roots::ExclusiveError::Interrupted(_)) => {
            let summary = format!(
                "{} did not start: the run was interrupted while it waited for the machine",
                spec.name
            );
            return finish(
                record,
                State::NotStarted,
                cause("interrupted", summary, json!({ "machine": spec.alone }), vec![]),
            );
        }
        // Where the cache folder cannot hold the lock, a step that need not be alone runs as
        // it would and says the machine was not held; an exclusive one cannot, and fails.
        Err(roots::ExclusiveError::Io(_, error)) if !spec.alone => {
            record
                .output
                .insert("machine".into(), json!({ "unheld": error.to_string() }));
        }
        Err(roots::ExclusiveError::Name(_) | roots::ExclusiveError::Io(..)) => {
            let summary = format!(
                "{}: the machine's lock under {} could not be taken, so it cannot have the machine to itself",
                spec.name,
                cache.root.display()
            );
            return finish(
                record,
                State::Failed,
                cause(
                    "machine_lock_failed",
                    summary,
                    json!({ "exclusive": spec.alone }),
                    vec![],
                ),
            );
        }
    }
    // The machine-wide locks it names, held from here to the end of the step. Waiting for
    // one is no part of the command's time, so none of its timeout.
    if !spec.exclusive.is_empty() {
        match phases.time("exclusive", || {
            roots::exclusive(&cache.root, &spec.exclusive, &holder, Some(interrupted))
        }) {
            Ok(held) => {
                let taken: Vec<_> = held
                    .iter()
                    .map(|lock| json!({ "name": lock.name, "waited_seconds": lock.waited, "holder": lock.holder }))
                    .collect();
                record.output.insert("exclusive".into(), json!(taken));
                prepared.exclusive = held;
            }
            Err(roots::ExclusiveError::Interrupted(name)) => {
                let summary = format!(
                    "{} did not start: the run was interrupted while it waited for the lock {name:?}",
                    spec.name
                );
                return finish(
                    record,
                    State::NotStarted,
                    cause("interrupted", summary, json!({ "exclusive": name }), vec![]),
                );
            }
            Err(roots::ExclusiveError::Name(name)) => {
                let summary = format!(
                    "{}: {name:?} cannot name a lock; a name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
                    spec.name
                );
                return finish(
                    record,
                    State::Failed,
                    cause(
                        "exclusive_refused",
                        summary,
                        json!({ "exclusive": spec.exclusive }),
                        vec![],
                    ),
                );
            }
            Err(roots::ExclusiveError::Io(name, error)) => {
                let summary = format!(
                    "{}: the lock {name:?} under {} could not be taken: {error}",
                    spec.name,
                    cache.root.display()
                );
                return finish(
                    record,
                    State::Failed,
                    cause("exclusive_failed", summary, json!({ "exclusive": name }), vec![]),
                );
            }
        }
    }
    let log_relative = format!("logs/{}.log", spec.name);
    let log_path = run_dir.join(&log_relative);
    let limits = Limits {
        timeout: spec.timeout.map(Duration::from_secs),
        ..Limits::default()
    };
    // The services of the machine it holds while its command runs: each is taken in its
    // turn, asked its health, and stopped when the check wants it stopped. What is wrong
    // with one before the command is the machine's, not the commit's: the check does not
    // start, and says so.
    let mut borrowed: Vec<provable_effect::service::Borrowed> = vec![];
    let mut held = vec![];
    for (name, mode) in &spec.borrows {
        let how = match mode.as_str() {
            "stopped" => provable_effect::service::Mode::Stopped,
            "running" => provable_effect::service::Mode::Running,
            other => {
                let summary = format!(
                    "{}: borrows.{name} is {other:?}; a service is borrowed \"stopped\" or \"running\"",
                    spec.name
                );
                return finish(
                    record,
                    State::Failed,
                    cause("borrows_refused", summary, json!({ "borrows": spec.borrows }), vec![]),
                );
            }
        };
        // A wait for the service's turn is said among the step's events while it lasts,
        // with who holds it, before the command starts (time to explain, case 29).
        let purpose = format!("check {} in run {run}", spec.name);
        let mut waiting = |holder: Option<&provable_effect::service::Holder>| {
            let event = json!({
                "kind": "wait",
                "check": spec.name,
                "for": "service",
                "service": name,
                "holder": holder,
            });
            let _ = crate::events::say(run_dir, &spec.name, event);
        };
        match phases.time("borrow", || {
            provable_effect::service::borrow(name, how, &purpose, &mut waiting)
        }) {
            Ok(service) => {
                held.push(json!({ "service": name, "mode": mode, "here": service.here() }));
                borrowed.push(service);
            }
            Err(why) => {
                // What was taken before it is given back.
                for earlier in borrowed.drain(..).rev() {
                    let _ = earlier.give_back();
                }
                let summary = format!("{} did not start: {why}", spec.name);
                return finish(
                    record,
                    State::NotStarted,
                    cause("service_not_ready", summary, json!({ "service": name }), vec![]),
                );
            }
        }
    }
    // Its shell and copies are made by now: what that fetched or built.
    gained.mark(nix, "prepare", &mut record);
    // Which of its inputs the command reads is watched from here, and asked the moment it
    // has ended, before anything of provable's reads the folder (`reads`).
    // Not of a check that keeps a cache between runs: a command that finds its work done
    // there (a build that is up to date) reads less than it depends on, so what it read
    // says nothing of what it needs.
    let watching = phases.time("watch", || match spec.cache.is_empty() {
        true => crate::reads::Watch::begin(&prepared.directory, &manifest),
        false => Err(crate::reads::KEEPS_A_CACHE.to_owned()),
    });
    let (process, supervised, quiet, wrote) =
        phases.time("command", || launch(spec, &prepared, &log_path, limits, interrupted));
    match watching.map(crate::reads::Watch::end) {
        Ok(seen) => {
            record.output.insert(
                "inputs_read".into(),
                json!({ "files": seen.files, "read": seen.read.len() }),
            );
            // Kept for the next run of the check to predict from, when the command ended
            // well: only a pass is compared with.
            if process.exit_code == Some(0) {
                let pass = pass_name(&key).to_string();
                let basis = crate::reads::BASIS;
                if let Err(error) = crate::reads::keep(store.root(), &spec.name, &pass, run, &seen, basis) {
                    record.output.insert("inputs_read_error".into(), error.into());
                }
            }
        }
        Err(why) => drop(record.output.insert("inputs_read".into(), json!({ "unobserved": why }))),
    }
    gained.mark(nix, "command", &mut record);
    // What a check predicted to write nothing to its standard error wrote there.
    if let Some(wrote) = wrote {
        record
            .output
            .insert("stderr".into(), serde_json::to_value(wrote).expect("plain data"));
    }
    // The longest the command went without adding to its log: what a later run's silence
    // is compared with (docs/design.md, Sampling a run, the wake policy).
    if let Some(quiet) = quiet {
        record.output.insert("quiet_seconds".into(), quiet.into());
    }
    // What the command left is looked through for marked data (src/marks.rs): strings
    // planted where nothing a flake declares should consume them. The record says what was
    // scanned and what was in it, whatever became of the command; nothing is refused for it.
    let scanned = phases.time("marks", || {
        let events = log_path
            .parent()
            .and_then(Path::parent)
            .map(|run_dir| crate::events::file(run_dir, &spec.name));
        let mut files = vec![("log", log_path.as_path())];
        if let Some(events) = &events {
            files.push(("events", events));
        }
        let mut scanned = crate::marks::scan(&files);
        // And what it left in its outputs folder, for a check that declares one: a marker
        // there is in what the check made, and goes wherever that does.
        if let Some(outputs) = prepared.outputs.as_deref().filter(|outputs| outputs.is_dir()) {
            crate::marks::scan_folder(&mut scanned, "outputs", outputs);
        }
        scanned
    });
    record
        .output
        .insert("marks".into(), serde_json::to_value(&scanned).unwrap_or_default());
    // Given back whatever became of the command, in the reverse of the order taken: started
    // again when it was stopped, and asked its health. A service that is not as it was is
    // said in the step, which the run then fails by (see `returned`).
    if !held.is_empty() {
        let not_returned: Vec<String> = phases.time("return", || {
            borrowed
                .into_iter()
                .rev()
                .filter_map(|service| service.give_back().err())
                .collect()
        });
        record
            .output
            .insert("borrows".into(), json!({ "held": held, "not_returned": not_returned }));
    }
    if let Some(kept) = &prepared.kept {
        let mut used = json!({
            "slot": kept.slot.dir.display().to_string(),
            "synced": kept.synced,
            "budget": cache.budget(),
            "slot_limit": cache.slot_limit,
        });
        if let Some(bytes) = kept.slot.reset {
            used["reset"] = json!({ "bytes": bytes, "why": "the slot held more than its limit" });
        }
        match phases.time("measure", || kept.slot.measure()) {
            Ok(bytes) => used["bytes"] = bytes.into(),
            Err(error) => used["measure_error"] = error.to_string().into(),
        }
        match phases.time("evict", || {
            evict(cache, &kept.slot.dir, roots::outputs_bytes(&cache.root))
        }) {
            Ok(evicted) if evicted.is_empty() => {}
            Ok(evicted) => used["evicted"] = json!(evicted),
            Err(error) => used["evict_error"] = error.to_string().into(),
        }
        record.output.insert("cache".into(), used);
    }
    drop(prepared.kept);
    let exit_code = process.exit_code;
    let signal = process.signal;
    record.processes.push(process);
    let supervision = match supervised {
        Ok(supervision) => supervision,
        Err(error) => {
            let summary = format!("{} could not be started: {error}", spec.name);
            return finish(
                record,
                State::Failed,
                cause("launch_failed", summary, json!({}), vec![]),
            );
        }
    };
    record.output.insert(
        "supervision".into(),
        serde_json::to_value(&supervision).expect("plain data"),
    );
    // What its processes used of the machine (docs/design.md, What a step used).
    record
        .output
        .insert("usage".into(), crate::usage::recorded(supervision.usage.as_ref()));
    record.output.insert(
        "ran_on".into(),
        json!({
            "system": system,
            "version": nix.system_version(),
            "processor": provable_supervise::processor(),
        }),
    );
    // What it said it found, whatever comes of the step: a measurement that failed or
    // could not observe now says why in its numbers as much as one that passed.
    if spec.summary.is_some() {
        match summary_of(&scratch.join(SUMMARY_FILE)) {
            Some(Ok(line)) => drop(record.output.insert("summary".into(), line.into())),
            Some(Err(withheld)) => drop(record.output.insert("summary_withheld".into(), withheld.into())),
            None => {}
        }
    }
    // What the command said of its tests before it ended or was stopped: which failed, and
    // which had started and never finished.
    let tests = tests_said(run_dir, &spec.name);
    let and_tests = tests.as_ref().map(|(_, said)| format!("; {said}")).unwrap_or_default();
    let stopped = |code: &str, why: String| {
        let summary = format!("{} {why}{and_tests}; see {log_relative}", spec.name);
        let mut details = json!({
            "group": supervision.group,
            "signals": supervision.signals,
            "timeout": spec.timeout,
            "log_tail": tail(&log_path, 20),
            "scratch": scratch.display().to_string(),
        });
        if let Some((tests, _)) = &tests {
            details["tests"] = tests.clone();
        }
        cause(code, summary, details, vec![log_relative.clone()])
    };
    if !supervision.gone {
        let why = format!(
            "left processes in group {} that could not be stopped",
            supervision.group
        );
        return finish(record, State::Uncertain, stopped("not_stopped", why));
    }
    match supervision.reason {
        Reason::Exited => {}
        Reason::TimedOut => {
            let why = format!("ran past its timeout of {}s and was stopped", spec.timeout.unwrap_or(0));
            return finish(record, State::Failed, stopped("timed_out", why));
        }
        Reason::Interrupted => {
            return finish(record, State::Failed, stopped("interrupted", "was interrupted".into()));
        }
    }
    // The command said it could not observe now, by the exit code it declared for that: what
    // it was to observe is not observed, which is neither a pass nor a failure.
    if let Some(code) = spec.not_now.filter(|code| exit_code == Some(*code)) {
        let summary = format!(
            "{} could not observe now (exit code {code}, its `notNow`); it is due again at the next look; see {log_relative}",
            spec.name
        );
        let details = json!({
            "exit_code": code,
            "log_tail": tail(&log_path, 20),
        });
        let _ = fs::remove_dir_all(&scratch);
        return finish(
            record,
            State::NotStarted,
            cause("not_now", summary, details, vec![log_relative]),
        );
    }
    if exit_code == Some(0) {
        // What it generated must be what is committed: the files at the same places in its
        // inputs, which the key holds.
        if let Some(folder) = &prepared.generated {
            match generated(&spec.name, folder, Path::new(&spec.inputs), &manifest) {
                Ok(files) => drop(record.output.insert("generated".into(), json!({ "files": files }))),
                Err(mut refused) => {
                    refused.details["scratch"] = scratch.display().to_string().into();
                    return finish(
                        record,
                        State::Failed,
                        cause(refused.code, refused.summary, refused.details, vec![]),
                    );
                }
            }
        }
        // What the command left in its outputs folder goes to the store, held, before the
        // scratch folder that holds it is removed and before the pass that names it.
        let outputs = match &prepared.outputs {
            None => None,
            Some(folder) => {
                let root = outputs_root;
                // A run that only tries a pass again leaves the pass's outputs as they are.
                let keep = earlier_outputs.as_ref().filter(|_| again);
                match phases.time("outputs", || store_outputs(nix, store, &spec.name, folder, root, keep)) {
                    Ok((outputs, released, set_aside)) => {
                        let mut held = outputs_held(&outputs, root, released);
                        let pass = pass_name(&key).to_string();
                        match (&set_aside, &earlier_outputs) {
                            // Made again and not the same: the pass's are kept, and the
                            // record says what the run made instead.
                            (Some(made), _) => held["made_again"] = differs(store, &pass, &outputs, made),
                            // Made under a key whose pass names others, which are gone or
                            // which this check replaces every run: what the pass's outputs
                            // are from now on is recorded, since the pass itself is not
                            // rewritten.
                            (None, Some(earlier)) if earlier.path != outputs.path => {
                                let remade = Remade {
                                    key: key.clone(),
                                    run: run.into(),
                                    at: timestamp(SystemTime::now()),
                                    outputs: outputs.clone(),
                                };
                                match record_remade(store, &remade) {
                                    Ok(name) => {
                                        held["remade"] = json!({ "record": name.to_string(), "earlier": earlier.path })
                                    }
                                    Err(error) => {
                                        let summary = format!(
                                            "{} passed but its outputs, which are not the ones its pass names, could not be recorded: {error}",
                                            spec.name
                                        );
                                        return finish(
                                            record,
                                            State::Failed,
                                            cause("pass_not_stored", summary, json!({}), vec![]),
                                        );
                                    }
                                }
                            }
                            _ => {}
                        }
                        // Outputs count toward the cache budget with the slots, and go
                        // first: other checks' least recently used, never these.
                        let over = (crate::cache::held(cache) + roots::outputs_bytes(&cache.root))
                            .saturating_sub(cache.budget());
                        match roots::evict_outputs(nix, &cache.root, root, over) {
                            Ok(evicted) if evicted.is_empty() => {}
                            Ok(evicted) => held["evicted"] = json!(evicted),
                            Err(error) => held["evict_error"] = error.to_string().into(),
                        }
                        // The pass under this key is kept as it is, so the record says when
                        // the outputs made now are not the ones it names.
                        if let Some((pass, earlier)) = &remake
                            && earlier.path != outputs.path
                        {
                            held["differs_from_pass"] = differs(store, pass, earlier, &outputs);
                        }
                        record.output.insert("outputs".into(), held);
                        Some(outputs)
                    }
                    Err(mut refused) => {
                        refused.details["scratch"] = scratch.display().to_string().into();
                        return finish(
                            record,
                            State::Failed,
                            cause(refused.code, refused.summary, refused.details, vec![]),
                        );
                    }
                }
            }
        };
        // Scratch only; what is worth keeping is in the log, the record and the store.
        let _ = fs::remove_dir_all(&scratch);
        // The manifest is stored before the pass that names it, so a pass never names a
        // manifest that is not there.
        let stored = record_manifest(store, &manifest).and_then(|inputs_manifest| {
            record_pass(
                store,
                &Pass {
                    key,
                    key_inputs,
                    run: run.into(),
                    step_record: record_name.to_string(),
                    at: timestamp(SystemTime::now()),
                    inputs_manifest: inputs_manifest.to_string(),
                    outputs,
                    source: source.cloned(),
                    provable: provable.into(),
                    confined: prepared.confinement.by().map(str::to_owned),
                    network: prepared.confinement.network(spec.network).map(str::to_owned),
                    marks: Some(scanned.clone()),
                    tests: Some(
                        log_path
                            .parent()
                            .and_then(Path::parent)
                            .and_then(|run_dir| fs::read_to_string(crate::events::file(run_dir, &spec.name)).ok())
                            .map(|events| crate::events::outcomes(&events))
                            .unwrap_or_default(),
                    ),
                    system_version: nix.system_version(),
                },
            )
        });
        if let Err(error) = stored {
            let summary = format!("{} passed but its pass was not stored: {error}", spec.name);
            return finish(
                record,
                State::Failed,
                cause("pass_not_stored", summary, json!({}), vec![]),
            );
        }
        return finish(record, State::Succeeded, None);
    }
    let ended = match (exit_code, signal) {
        (Some(code), _) => format!("exit code {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        _ => "an unknown status".into(),
    };
    // A check whose network provable cut, and whose log says it reached for one: said in
    // the summary, since the log's own line names a host and not why it did not answer.
    let reached = match prepared.confinement.network(spec.network) {
        Some("cut") => reached_for_a_network(&log_path),
        _ => vec![],
    };
    // And one that saw only what provable names of the machine, whose log says a path in the
    // home folder could not be read: the tool's line names the path and not that provable
    // hid it.
    let named = prepared.confinement.reads() == Some("named");
    let hid = match &prepared.home {
        Some(home) if named && reached.is_empty() => reached_into_home(&log_path, home, &prepared.own),
        _ => vec![],
    };
    // Or that a path elsewhere was not there, which is: the reader would find it, and
    // wonder.
    let unshown = match named && reached.is_empty() && hid.is_empty() {
        true => reached_for_the_machine(&log_path, &prepared.own),
        false => vec![],
    };
    let summary = if !hid.is_empty() {
        format!(
            "{} ended with {ended}, and its log says it could not read a path in the home folder, of which a \
             check reads only its own folders (what is there is in no key; a check that needs the machine as it \
             is declares `host = true`): {}; see {log_relative}",
            spec.name, hid[0]
        )
    } else if !unshown.is_empty() {
        format!(
            "{} ended with {ended}, and its log says it did not find a path that this machine has and a check \
             is not shown (what is there is in no key; a check that needs the machine as it is declares \
             `host = true`): {}; see {log_relative}",
            spec.name, unshown[0]
        )
    } else if reached.is_empty() {
        format!("{} ended with {ended}{and_tests}; see {log_relative}", spec.name)
    } else {
        format!(
            "{} ended with {ended}, and its log says it reached for a network, which is cut for a check that \
             does not declare one (`network = true`): {}; see {log_relative}",
            spec.name, reached[0]
        )
    };
    let mut details = json!({
        "exit_code": exit_code,
        "signal": signal,
        "log_tail": tail(&log_path, 20),
        "scratch": scratch.display().to_string(),
    });
    if !reached.is_empty() {
        details["network_refused"] = json!(reached);
    }
    if !hid.is_empty() {
        details["home_refused"] = json!(hid);
    }
    if !unshown.is_empty() {
        details["not_shown"] = json!(unshown);
    }
    if let Some((tests, _)) = &tests {
        details["tests"] = tests.clone();
    }
    finish(
        record,
        State::Failed,
        cause("check_failed", summary, details, vec![log_relative]),
    )
}

/// The file in a step's scratch folder that its `summary` variable names.
const SUMMARY_FILE: &str = "summary.txt";
/// The file of the tests a run asked for, in the step's scratch folder (`selectTests`).
const SELECTED_FILE: &str = "selected_tests.txt";
/// The most of a summary that is kept, in bytes.
pub const SUMMARY_BYTES: usize = 200;

/// The first line of the summary file at `file`, without control characters and cut to
/// [`SUMMARY_BYTES`] at a character's end; or, when it holds marked data, why it is not
/// kept. None when there is no file or no line.
fn summary_of(file: &Path) -> Option<Result<String, String>> {
    use std::io::Read as _;
    let mut bytes = vec![];
    fs::File::open(file).ok()?.take(4096).read_to_end(&mut bytes).ok()?;
    if !crate::marks::find(&bytes).is_empty() {
        return Some(Err("it holds marked data".into()));
    }
    let text = String::from_utf8_lossy(&bytes);
    let line: String = text.lines().next()?.chars().filter(|c| !c.is_control()).collect();
    let line = line.trim();
    let mut end = line.len().min(SUMMARY_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (!line.is_empty()).then(|| Ok(line[..end].to_owned()))
}

/// The most a generated or committed file may hold for its differing lines to be shown.
const DIFF_BYTES: u64 = 64 << 10;
/// The most differing lines shown for one file.
const DIFF_LINES: usize = 20;

/// The lines `committed` has and `made` has not, each after `-`, then the lines `made` has
/// and `committed` has not, each after `+`: enough to see what a small text file's change
/// is. Nothing for a file that is large or not text.
fn differing_lines(committed: &Path, made: &Path) -> Option<Vec<String>> {
    let text = |path: &Path| {
        let small = fs::metadata(path).is_ok_and(|meta| meta.len() <= DIFF_BYTES);
        match fs::read(path) {
            Ok(bytes) if small => String::from_utf8(bytes).ok(),
            // A file that is not committed has no lines.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
            _ => None,
        }
    };
    let (old, new) = (text(committed)?, text(made)?);
    let only = |sign: char, from: &str, other: &str| -> Vec<String> {
        let other: BTreeSet<&str> = other.lines().collect();
        from.lines()
            .filter(|line| !other.contains(line))
            .map(|line| format!("{sign}{line}"))
            .collect()
    };
    let mut lines = only('-', &old, &new);
    lines.extend(only('+', &new, &old));
    lines.truncate(DIFF_LINES);
    Some(lines)
}

/// The files the command of `name` left in `folder`, its generated files, by path relative
/// to it, when each equals the committed file at the same path in `inputs` (whose manifest
/// is `committed`). Otherwise why not: it generated nothing, or something that is not a
/// file, or files that differ, each named with its differing lines.
fn generated(name: &str, folder: &Path, inputs: &Path, committed: &Manifest) -> Result<Vec<String>, Refused> {
    use provable_judgement::Entry;
    let made = Manifest::of(folder).map_err(|error| Refused {
        code: "generated_unreadable",
        summary: format!("{name} passed but what it generated could not be read: {error}"),
        details: json!({ "generated": folder.display().to_string() }),
    })?;
    let mut files = vec![];
    let mut differs = vec![];
    for (path, entry) in &made.entries {
        let sha256 = match entry {
            Entry::Directory => continue,
            Entry::File { sha256, .. } => sha256,
            Entry::Link { .. } => {
                return Err(Refused {
                    code: "generated_refused",
                    summary: format!("{name} generated {path}, a symbolic link; it generates files"),
                    details: json!({ "path": path }),
                });
            }
        };
        files.push(path.clone());
        let same = matches!(committed.entries.get(path), Some(Entry::File { sha256: held, .. }) if held == sha256);
        if !same {
            let mut file = json!({ "path": path, "committed": committed.entries.contains_key(path) });
            if let Some(lines) = differing_lines(&inputs.join(path), &folder.join(path)) {
                file["lines"] = json!(lines);
            }
            differs.push(file);
        }
    }
    if files.is_empty() {
        return Err(Refused {
            code: "generated_nothing",
            summary: format!("{name} passed but generated no file, so it showed nothing to be up to date"),
            details: json!({ "generated": folder.display().to_string() }),
        });
    }
    if differs.is_empty() {
        return Ok(files);
    }
    // For a person: each file, and the first lines that differ.
    let shown: Vec<String> = differs
        .iter()
        .take(3)
        .map(|file| {
            let lines: Vec<&str> = file["lines"]
                .as_array()
                .map(|lines| lines.iter().filter_map(|line| line.as_str()).take(4).collect())
                .unwrap_or_default();
            let path = file["path"].as_str().unwrap_or_default();
            match (file["committed"].as_bool(), lines.is_empty()) {
                (Some(false), _) => format!("{path} is not in its inputs"),
                (_, true) => path.to_owned(),
                (_, false) => format!("{path}: {}", lines.join(" ")),
            }
        })
        .collect();
    let more = if differs.len() > shown.len() { "; ..." } else { "" };
    Err(Refused {
        code: "generated_differs",
        summary: format!(
            "{name}: what is committed is not what it generates ({}{more}); run `provable update {name}`",
            shown.join("; ")
        ),
        details: json!({ "files": differs }),
    })
}

/// The scratch folder of the step `name` of `run`, under the system's temporary folder.
fn scratch_folder(run: &str, name: &str) -> PathBuf {
    scratch::run_folder(run).join(name)
}

/// What `spec`'s key binds on `system`, given the outputs it consumes and, for a member of a
/// family (whose `spec` has the member's name), its item.
pub fn key_inputs(spec: &Spec, system: &str, consumes: BTreeMap<String, Consumed>, item: Option<Item>) -> KeyInputs {
    KeyInputs {
        check: spec.name.clone(),
        system: system.into(),
        command: spec.command.clone(),
        inputs: spec.inputs.clone(),
        shell: spec.shell.as_ref().map(|s| s.path.clone()),
        env: spec.env.clone(),
        outputs: spec.outputs.clone(),
        consumes,
        copies: {
            let mut copies = spec.copies.clone();
            copies.sort();
            copies.dedup();
            copies
        },
        item,
        generates: spec.generates.clone(),
        host: spec.host,
        network: spec.network,
        gpu: spec.gpu,
        borrows: spec.borrows.clone(),
        selected: spec.selected.clone(),
        runner: runner(system, spec.host),
    }
}

/// What a step record says of outputs it holds: their store path, their manifest, the root
/// folder that keeps them from collection, and the outputs that root let go for them.
fn outputs_held(outputs: &Outputs, root: &Path, released: Option<Released>) -> serde_json::Value {
    let mut held = json!({
        "path": outputs.path,
        "manifest": outputs.manifest,
        "root": root.display().to_string(),
    });
    if let Some(released) = released {
        held["released"] = serde_json::to_value(released).expect("plain data");
    }
    held
}

/// For a confined check whose `pass` is found on a machine with a version of the system it
/// has not passed on: the version the pass was made on, when it says, and the machine's. A
/// host check asks more of the machine than a version says, and says so by being one.
fn system_updated(nix: &dyn Nix, store: &Records, spec: &Spec, pass: &Pass) -> Option<(Option<String>, String)> {
    if spec.host {
        return None;
    }
    let now = nix.system_version()?;
    if pass.system_version.as_ref() == Some(&now) || store.passed_on(&pass.key.to_string(), &now) {
        return None;
    }
    Some((pass.system_version.clone(), now))
}

/// The checks that have a pass whose outputs the store no longer has and that must make
/// them again: one named on the command line (`asked`), and one whose outputs a check that
/// may run consumes. Read from records and the store, as they are when it is asked. A check
/// may run when it or a member of it has no pass or one that is not taken (its newest run
/// failed, it has not passed on the system's version, or `rechecks` says that it is to be
/// tried again), when a check it consumes from may run (its outputs are then not known yet),
/// or when it is itself to make its outputs again. One of `ended` ran in this run or was
/// reused, and does not run again. `specs` are in an [`order`].
fn demanded(
    nix: &dyn Nix,
    store: &Records,
    specs: &[Spec],
    system: &str,
    asked: &[String],
    ended: &BTreeSet<String>,
    rechecks: &dyn Fn(&String) -> bool,
) -> BTreeSet<String> {
    let nix_store = nix.store();
    let (mut may_run, mut gone) = (BTreeSet::new(), BTreeSet::new());
    for spec in specs {
        let over = ended.contains(&spec.name);
        // The pass under a key, when it is one that would be taken.
        let taken = |key: &provable_judgement::Key| {
            let pass = find_pass(store, key).ok()??;
            let stands = observed(store, &key.to_string()).newest_failed.is_none()
                && system_updated(nix, store, spec, &pass).is_none();
            (over || stands).then_some(pass)
        };
        let stands = || -> Option<bool> {
            if !over && (spec.always || rechecks(&spec.name)) {
                return None;
            }
            let consumed = consumed_from_passes(store, nix_store, specs, system, spec).ok()?;
            if spec.each.is_empty() {
                let key = key_inputs(spec, system, consumed, None).key(nix_store).ok()?;
                let outputs = taken(&key)?.outputs;
                return Some(outputs.is_some_and(|outputs| fs::symlink_metadata(outputs.path).is_err()));
            }
            // Nothing consumes a member's outputs, so none is ever needed again.
            for member in members_from_passes(store, nix_store, specs, system, spec).ok()? {
                let unit = member_spec(spec, &member);
                let key = key_inputs(&unit, system, consumed.clone(), Some(member.item))
                    .key(nix_store)
                    .ok()?;
                taken(&key)?;
            }
            Some(false)
        };
        match stands() {
            _ if producers(spec).any(|producer| may_run.contains(producer)) => may_run.insert(&spec.name),
            None => may_run.insert(&spec.name),
            Some(true) => gone.insert(&spec.name),
            Some(false) => false,
        };
    }
    let mut demanded: BTreeSet<String> = asked.iter().filter(|name| gone.contains(name)).cloned().collect();
    loop {
        let before = demanded.len();
        for spec in specs {
            let runs = may_run.contains(&spec.name)
                || demanded.contains(&spec.name)
                || producers(spec).any(|producer| demanded.contains(producer));
            if runs {
                demanded.extend(producers(spec).filter(|producer| gone.contains(producer)).cloned());
            }
        }
        if demanded.len() == before {
            return demanded;
        }
    }
}

fn outputs_unrooted(name: &str, path: &str, root: &Path, error: String) -> Refused {
    Refused {
        code: "outputs_unrooted",
        summary: format!(
            "the outputs of {name} could not be held from garbage collection under {}",
            root.display()
        ),
        details: json!({ "error": error, "outputs": path, "root": root.display().to_string() }),
    }
}

/// Add `folder`, which a passing check's command filled, to the Nix store, hold it by
/// `root`, and store its manifest. Nothing here is skipped when it fails: outputs that are
/// not in the store, held and described make no pass.
fn store_outputs(
    nix: &dyn Nix,
    store: &Records,
    name: &str,
    folder: &Path,
    root: &Path,
    keep: Option<&Outputs>,
) -> Result<(Outputs, Option<Released>, Option<Outputs>), Refused> {
    let shown = folder.display().to_string();
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Err(Refused {
            code: "outputs_missing",
            summary: format!("{name} passed but left no folder at {shown}, where its outputs go"),
            details: json!({ "outputs": shown }),
        });
    }
    let path = nix
        .add_to_store(&format!("{name}-outputs"), folder)
        .map_err(|error| Refused {
            code: "outputs_not_stored",
            summary: format!("{name} passed but its outputs could not be added to the Nix store"),
            details: json!({ "error": error, "outputs": shown }),
        })?;
    let unreadable = |path: &str, error: String| Refused {
        code: "outputs_unreadable",
        summary: format!("{name} passed but the manifest of its outputs could not be stored: {error}"),
        details: json!({ "outputs": path }),
    };
    // Outputs to keep that the store still has, and that these are not: they stay held, and
    // what was made now is named and left for the store to collect.
    if let Some(kept) = keep.filter(|kept| kept.path != path && Path::new(&kept.path).exists()) {
        let manifest = Manifest::of(Path::new(&path))
            .map_err(|error| error.to_string())
            .and_then(|manifest| record_manifest(store, &manifest).map_err(|error| error.to_string()))
            .map_err(|error| unreadable(&path, error))?;
        let made = Outputs {
            path,
            manifest: manifest.to_string(),
        };
        return Ok((kept.clone(), None, Some(made)));
    }
    let released = hold_outputs(nix, root, &path).map_err(|error| {
        let error = match error {
            OutputsError::Gone => "the store no longer has them".into(),
            OutputsError::Unrooted(error) => error,
        };
        outputs_unrooted(name, &path, root, error)
    })?;
    let manifest = Manifest::of(Path::new(&path))
        .map_err(|error| error.to_string())
        .and_then(|manifest| record_manifest(store, &manifest).map_err(|error| error.to_string()))
        .map_err(|error| Refused {
            code: "outputs_unreadable",
            summary: format!("{name} passed but the manifest of its outputs could not be stored: {error}"),
            details: json!({ "outputs": path }),
        })?;
    let outputs = Outputs {
        path,
        manifest: manifest.to_string(),
    };
    Ok((outputs, released, None))
}

/// How outputs made now differ from the ones `pass` names: the earlier store path, and the
/// files that differ, from the two manifests.
fn differs(store: &Records, pass: &str, earlier: &Outputs, now: &Outputs) -> serde_json::Value {
    let mut differs = json!({ "pass": pass, "path": earlier.path });
    let files = read_manifest(store, &earlier.manifest)
        .and_then(|old| read_manifest(store, &now.manifest).map(|new| compare(&old, &new)));
    match files {
        Ok(files) => differs["files"] = serde_json::to_value(files).expect("plain data"),
        Err(error) => differs["files_error"] = error.to_string().into(),
    }
    differs
}

/// What a check runs: its program found, its environment, its scratch folder, and its
/// working directory: a writable copy of its inputs in the scratch folder, or the kept tree
/// of its slot when it declares caches.
#[derive(Debug)]
pub struct Prepared {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub scratch: PathBuf,
    pub directory: PathBuf,
    /// The slot, locked until this is dropped, and what syncing its tree did.
    pub kept: Option<Kept>,
    /// The empty folder the command fills, for a check that declares `outputs`.
    pub outputs: Option<PathBuf>,
    /// The empty folder the command fills with generated files, for a check that declares
    /// `generates`.
    pub generated: Option<PathBuf>,
    /// What confines the command: where it may write, and whom it may signal.
    pub confinement: Confinement,
    /// The home folder of whoever runs provable, by its resolved path.
    pub home: Option<PathBuf>,
    /// The check's own folders: all it may write, and what it is shown beside the store.
    pub own: Vec<PathBuf>,
    /// The machine-wide locks held until this is dropped, taken once it is prepared.
    pub exclusive: Vec<roots::Exclusive>,
    /// The machine, held shared, or alone for an exclusive check, until this is dropped.
    pub machine: Option<roots::Machine>,
}

#[derive(Debug)]
pub struct Kept {
    pub slot: Slot,
    pub synced: crate::cache::Synced,
}

/// The `PATH` of a host check: where a system keeps its own tools. On Linux that includes
/// the folder a system that keeps nothing in `/usr/bin` links its tools into.
#[cfg(not(target_os = "linux"))]
pub const HOST_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[cfg(target_os = "linux")]
pub const HOST_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin:/run/current-system/sw/bin";

/// What a check may not name as a cache: what provable itself sets.
/// What a check's command is given when its shell does not say: the time zone, the locale
/// and where OpenSSL reads its settings. Unset, a program takes each from the machine (its
/// zone file, its locale files, `openssl.cnf` under a prefix of the machine's), which is an
/// answer no key holds: two machines with one key could end a check differently. An
/// observer saw checks read each of the three.
pub const PINNED: &[(&str, &str)] = &[("TZ", "UTC"), ("LC_ALL", "C.UTF-8"), ("OPENSSL_CONF", "/dev/null")];

const RESERVED: &[&str] = &["HOME", "TMPDIR", "PATH", "NIX_BUILD_TOP", provable_events::VARIABLE];

/// Whether provable may set `variable` to a folder it keeps: an upper-case name that is not
/// one provable itself sets.
pub fn settable(variable: &str) -> bool {
    variable.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && variable
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&variable)
}

/// Why a check could not be prepared: a cause code, a summary and details.
#[derive(Debug)]
pub struct Refused {
    pub code: &'static str,
    pub summary: String,
    pub details: serde_json::Value,
}

/// How the step `name` ends when `refused` kept its command from starting. In a run that was
/// `interrupted` that says nothing of the commit, since what stopped the run stops what it
/// was building too: the step did not start, and what was refused is kept as
/// `details.stopped`.
fn not_begun(name: &str, refused: Refused, interrupted: bool) -> (State, Option<Cause>) {
    let Refused { code, summary, details } = refused;
    if !interrupted {
        return (State::Failed, cause(code, summary, details, vec![]));
    }
    let stopped = json!({ "stopped": { "code": code, "summary": summary, "details": details } });
    let summary = format!("{name} did not start: the run was interrupted while what it needs was made");
    (State::NotStarted, cause("interrupted", summary, stopped, vec![]))
}

/// When `error`, reading `from` (in a store path), was that the store path is gone: what
/// let it go, as a clause for the step's summary and as `details.gone` (the `path`, and each
/// release of it the roots folder under `cache` recorded, `released`). A path gone that no
/// root of provable's on this machine released was deleted by something else.
fn vanished(store: &str, cache: &Path, from: &str, error: &std::io::Error) -> Option<(String, serde_json::Value)> {
    if error.kind() != std::io::ErrorKind::NotFound {
        return None;
    }
    let name = Path::new(from).strip_prefix(store).ok()?.components().next()?;
    gone(cache, &Path::new(store).join(name))
}

/// When the store no longer has `path`: what let it go, as [`vanished`] says it.
fn gone(cache: &Path, path: &Path) -> Option<(String, serde_json::Value)> {
    if path.exists() {
        return None;
    }
    let path = path.display().to_string();
    let releases = roots::releases_of(cache, &path);
    let collections = crate::collect::collections_of(cache, &path);
    let mut said = match releases.last() {
        Some(release) => format!(
            "; the store no longer has {path}, which process {} ({}) released at {} ({})",
            release["pid"],
            release["command"].as_str().unwrap_or("?"),
            release["at"].as_str().unwrap_or("?"),
            release["why"].as_str().unwrap_or("?"),
        ),
        None if collections.is_empty() => format!(
            "; the store no longer has {path}, and no root of provable's on this machine released it, so something else deleted it"
        ),
        None => format!("; the store no longer has {path}"),
    };
    // A collection deletes what nothing roots: what provable never rooted, or let go.
    if let Some(collected) = collections.last() {
        said.push_str(&format!(
            ", and provable's garbage collection at {} (process {}) deleted it",
            collected["at"].as_str().unwrap_or("?"),
            collected["pid"],
        ));
    }
    Some((
        said,
        json!({ "path": path, "released": releases, "collected": collections }),
    ))
}

/// What starts the name of the links, in a check's root folder, to what its `env` names.
const ENV_LINK: &str = "env-";

/// The paths of `store` that `values` name, each once and whole: `<store>/<name>` of
/// `<store>/<name>/bin/tool`.
fn store_paths<'a>(values: impl Iterator<Item = &'a String>, store: &str) -> Vec<String> {
    let folder = format!("{store}/");
    let mut found = BTreeSet::new();
    for value in values {
        for (at, _) in value.match_indices(&folder) {
            let name: String = value[at + folder.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "+-._?=".contains(*c))
                .collect();
            if !name.is_empty() {
                found.insert(format!("{folder}{name}"));
            }
        }
    }
    found.into_iter().collect()
}

/// Build or substitute what `spec` names: its inputs, the programs of its command and what
/// its variables name.
pub fn realise(nix: &dyn Nix, spec: &Spec, phases: &mut Phases) -> Result<(), Refused> {
    phases
        .time("realise", || nix.realise(&spec.realise))
        .map_err(|error| Refused {
            code: "realise_failed",
            summary: format!("what {} runs could not be built", spec.name),
            details: json!({ "error": error, "realise": spec.realise }),
        })
}

/// Take `spec`'s shell's variables, find `command`'s program and copy the inputs into
/// `scratch`, which must not exist yet. What the spec names is already built ([`realise`]).
/// `flake` is the checkout the check runs from, which its kept slot belongs to.
/// Each variable of `consumed` is set to the store path of those outputs, and a member's
/// variable to a copy of its item, alone in a folder of the scratch folder.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    nix: &dyn Nix,
    spec: &Spec,
    command: &[String],
    consumed: &BTreeMap<String, Consumed>,
    member: Option<&Member>,
    scratch: &Path,
    cache: &CacheConfig,
    flake: &Path,
    root: &Path,
    phases: &mut Phases,
) -> Result<Prepared, Refused> {
    let name = &spec.name;
    let refused = |code, summary: String, details| Refused { code, summary, details };
    for variable in &spec.cache {
        if !settable(variable) {
            return Err(refused(
                "cache_refused",
                format!(
                    "{name}: {variable:?} cannot be a cache; a cache is an upper-case variable provable does not set"
                ),
                json!({ "cache": spec.cache }),
            ));
        }
    }
    if let Some(slot) = &spec.cache_slot
        && (spec.cache.is_empty() || slot.contains('/') || Name::new(slot).is_err())
    {
        return Err(refused(
            "cache_refused",
            format!(
                "{name}: the cache slot {slot:?} is not usable; it names a folder (ASCII letters, digits, \
                 '.', '_' and '-') and needs a cache"
            ),
            json!({ "cache_slot": slot, "cache": spec.cache }),
        ));
    }
    if let Some(variable) = &spec.outputs
        && (!settable(variable) || spec.cache.contains(variable))
    {
        return Err(refused(
            "outputs_refused",
            format!(
                "{name}: {variable:?} cannot name its outputs; outputs is one upper-case variable that \
                 provable does not set and that is not one of its caches"
            ),
            json!({ "outputs": variable, "cache": spec.cache }),
        ));
    }
    for variable in consumed.keys() {
        if !settable(variable) || spec.cache.contains(variable) || spec.outputs.as_ref() == Some(variable) {
            return Err(refused(
                "consumes_refused",
                format!(
                    "{name}: {variable:?} cannot name outputs it consumes; each is an upper-case variable that \
                     provable does not set and that is neither one of its caches nor its outputs"
                ),
                json!({ "consumes": spec.consumes, "cache": spec.cache, "outputs": spec.outputs }),
            ));
        }
    }
    if let Some(variable) = member.map(|m| &m.item.variable)
        && (!settable(variable)
            || spec.cache.contains(variable)
            || spec.outputs.as_ref() == Some(variable)
            || consumed.contains_key(variable))
    {
        return Err(refused(
            "each_refused",
            format!(
                "{name}: {variable:?} cannot name its item; it is an upper-case variable that provable does \
                 not set and that is none of its caches, its outputs or the outputs it consumes"
            ),
            json!({ "each": spec.each, "consumes": spec.consumes, "cache": spec.cache, "outputs": spec.outputs }),
        ));
    }
    if let Some(variable) = spec.copies.iter().find(|variable| !consumed.contains_key(*variable)) {
        return Err(refused(
            "consumes_refused",
            format!("{name}: {variable:?} is in `copies` and is not a variable of its `consumes`"),
            json!({ "copies": spec.copies, "consumes": spec.consumes }),
        ));
    }
    if let Some(variable) = &spec.summary
        && (!settable(variable)
            || spec.cache.contains(variable)
            || spec.outputs.as_ref() == Some(variable)
            || spec.generates.as_ref() == Some(variable)
            || consumed.contains_key(variable)
            || member.is_some_and(|m| &m.item.variable == variable))
    {
        return Err(refused(
            "summary_refused",
            format!(
                "{name}: {variable:?} cannot name the file of its summary; it is an upper-case variable that \
                 provable does not set and that the check uses for nothing else"
            ),
            json!({ "summary": variable }),
        ));
    }
    if let Some(variable) = &spec.select_tests
        && (!settable(variable)
            || spec.summary.as_ref() == Some(variable)
            || spec.cache.contains(variable)
            || spec.outputs.as_ref() == Some(variable)
            || spec.generates.as_ref() == Some(variable)
            || consumed.contains_key(variable)
            || member.is_some_and(|m| &m.item.variable == variable))
    {
        return Err(refused(
            "select_tests_refused",
            format!(
                "{name}: {variable:?} cannot name the file of the tests to run; it is an upper-case variable \
                 that provable does not set and that the check uses for nothing else"
            ),
            json!({ "select_tests": variable }),
        ));
    }
    if let Some(variable) = &spec.generates
        && (!settable(variable)
            || spec.cache.contains(variable)
            || spec.outputs.as_ref() == Some(variable)
            || consumed.contains_key(variable)
            || member.is_some_and(|m| &m.item.variable == variable))
    {
        return Err(refused(
            "generates_refused",
            format!(
                "{name}: {variable:?} cannot name what it generates; it is an upper-case variable that \
                 provable does not set and that the check uses for nothing else"
            ),
            json!({ "generates": variable }),
        ));
    }
    // A variable has one value: nothing the check declares takes another's place.
    let taken = |variable: &String| {
        spec.cache.contains(variable)
            || [&spec.outputs, &spec.generates, &spec.summary, &spec.select_tests]
                .into_iter()
                .any(|named| named.as_ref() == Some(variable))
            || consumed.contains_key(variable)
            || member.is_some_and(|m| &m.item.variable == variable)
    };
    if let Some(variable) = spec.env.keys().find(|variable| !settable(variable) || taken(variable)) {
        return Err(refused(
            "env_refused",
            format!(
                "{name}: {variable:?} cannot be one of its variables (`env`); each is an upper-case name that \
                 provable does not set and that the check uses for nothing else"
            ),
            json!({ "variable": variable }),
        ));
    }
    // A host check and a shell are two answers to where tools come from.
    let host_home = match (spec.host, &spec.shell, std::env::var("HOME")) {
        (false, _, _) => None,
        (true, None, Ok(home)) if !home.is_empty() => Some(home),
        (true, shell, _) => {
            let why = if shell.is_some() {
                "a host check takes its tools from the machine and declares no shell"
            } else {
                "a host check is given the caller's home folder, and HOME is not set"
            };
            return Err(refused(
                "host_refused",
                format!("{name}: {why}"),
                json!({ "host": true }),
            ));
        }
    };
    let shell = match &spec.shell {
        None => None,
        Some(shell) => {
            let json = phases
                .time("shell", || roots::rooted_dev_env(nix, shell, root, &[]))
                .map_err(|error| match error {
                    roots::DevEnvError::Unrooted(error) => refused(
                        "shell_unrooted",
                        format!(
                            "the shell of {name} could not be held from garbage collection under {}",
                            root.display()
                        ),
                        json!({ "error": error, "shell": shell.path, "root": root.display().to_string() }),
                    ),
                    // A shell whose derivation the store no longer has says what let it go.
                    roots::DevEnvError::Unreadable(error) => match gone(&cache.root, Path::new(&shell.drv)) {
                        Some((said, gone)) => refused(
                            "shell_unreadable",
                            format!("the shell of {name} could not be read{said}"),
                            json!({ "error": error, "shell": shell.path, "gone": gone }),
                        ),
                        None => refused(
                            "shell_unreadable",
                            format!("the shell of {name} could not be read"),
                            json!({ "error": error, "shell": shell.path }),
                        ),
                    },
                })?;
            match ShellEnv::from_dev_env(&json) {
                Ok(env) => Some(env),
                Err(error @ ShellError::Hook(_)) => {
                    let ShellError::Hook(hook) = &error else { unreachable!() };
                    return Err(refused(
                        "shell_hook_refused",
                        format!("{name}: {error}"),
                        json!({ "shell": shell.path, "shell_hook": hook }),
                    ));
                }
                Err(error) => {
                    return Err(refused(
                        "shell_unreadable",
                        format!("{name}: {error}"),
                        json!({ "shell": shell.path }),
                    ));
                }
            }
        }
    };

    // Nor the shell's: a value declared in both would be one of them unsaid.
    if let Some(variable) = shell
        .as_ref()
        .and_then(|shell| spec.env.keys().find(|variable| shell.variables.contains_key(*variable)))
    {
        return Err(refused(
            "env_refused",
            format!("{name}: {variable:?} is one of its variables (`env`) and its shell sets it too; declare it once"),
            json!({ "variable": variable, "shell": spec.shell.as_ref().map(|s| &s.path) }),
        ));
    }
    // What they name in the store is held from collection, as a shell holds what it names,
    // in a root folder of the member's own: it goes when the member is no longer proven.
    let named = store_paths(spec.env.values(), nix.store());
    if !named.is_empty() {
        let folder = check_root(&cache.root, flake, name);
        let link = format!("{ENV_LINK}{}", roots::digest(&named.join("\n")));
        phases
            .time("env", || roots::hold(nix, &folder, ENV_LINK, &link, &named))
            .map_err(|error| {
                refused(
                    "env_unrooted",
                    format!(
                        "what the variables of {name} name could not be held from garbage collection under {}",
                        folder.display()
                    ),
                    json!({ "error": error, "paths": named, "root": folder.display().to_string() }),
                )
            })?;
    }

    let (program, arguments) = command.split_first().expect("a command has a program");
    let program = match &shell {
        Some(env) if !program.contains('/') => match env.find(program) {
            Some(found) if found.starts_with(nix.store()) => found.display().to_string(),
            found => {
                let summary = match found {
                    Some(found) => format!("{name}: {program} is {}, outside the store", found.display()),
                    None => format!("{name}: {program} is not on the shell's PATH"),
                };
                return Err(refused("program_not_found", summary, json!({ "program": program })));
            }
        },
        _ => program.clone(),
    };

    let tmp = scratch.join("tmp");
    (|| -> std::io::Result<()> {
        fs::create_dir_all(scratch.parent().expect("a scratch folder has a parent"))?;
        fs::create_dir(scratch)?;
        fs::create_dir(&tmp)?;
        match spec.host {
            true => Ok(()),
            false => crate::confine::give(&scratch.join("given")),
        }
    })()
    .map_err(|error| {
        refused(
            "scratch_failed",
            format!(
                "{name}: the scratch folder {} could not be made: {error}",
                scratch.display()
            ),
            json!({ "scratch": scratch.display().to_string() }),
        )
    })?;

    let mut environment = shell.map(|s| s.variables).unwrap_or_default();
    environment.extend(spec.env.clone());
    let (directory, kept) = if spec.cache.is_empty() {
        let directory = scratch.join("inputs");
        phases
            .time("copy", || copy_writable(Path::new(&spec.inputs), &directory))
            .map_err(|error| {
                refused(
                    "scratch_failed",
                    format!(
                        "{name}: the inputs could not be copied to {}: {error}",
                        directory.display()
                    ),
                    json!({ "scratch": scratch.display().to_string() }),
                )
            })?;
        (directory, None)
    } else {
        let shell_path = spec.shell.as_ref().map(|s| s.path.as_str());
        let kept = (|| -> std::io::Result<(PathBuf, Kept)> {
            // Opening waits for the slot's lock, so a wait shows here.
            let slot = phases.time("slot", || {
                Slot::open(cache, spec.cache_slot.as_deref().unwrap_or(name), shell_path, flake)
            })?;
            for variable in &spec.cache {
                environment.insert(variable.clone(), slot.cache(variable)?.display().to_string());
            }
            let synced = phases.time("sync", || sync_tree(Path::new(&spec.inputs), &slot.tree()))?;
            Ok((slot.tree(), Kept { slot, synced }))
        })()
        .map_err(|error| {
            refused(
                "cache_failed",
                format!(
                    "{name}: its kept folders under {} could not be used: {error}",
                    cache.root.display()
                ),
                json!({ "cache_root": cache.root.display().to_string() }),
            )
        })?;
        (kept.0, Some(kept.1))
    };
    // Always a new, empty folder, outside the working directory: nothing of an earlier run
    // or of the inputs is in it, so what the pass records is what this command made.
    let outputs = match &spec.outputs {
        None => None,
        Some(variable) => {
            let folder = scratch.join("outputs");
            fs::create_dir(&folder).map_err(|error| {
                refused(
                    "scratch_failed",
                    format!(
                        "{name}: the outputs folder {} could not be made: {error}",
                        folder.display()
                    ),
                    json!({ "scratch": scratch.display().to_string() }),
                )
            })?;
            environment.insert(variable.clone(), folder.display().to_string());
            Some(folder)
        }
    };
    // Where it may say what it found in a line, read after its command whatever the outcome.
    if let Some(variable) = &spec.summary {
        environment.insert(variable.clone(), scratch.join(SUMMARY_FILE).display().to_string());
    }
    // Only some tests: named one to a line, in a file beside the inputs' copy. Unset when
    // all are to run, so a command tells the two apart by the variable alone.
    if let Some(variable) = spec.select_tests.as_ref().filter(|_| !spec.selected.is_empty()) {
        let file = scratch.join(SELECTED_FILE);
        let mut names = spec.selected.join("\n");
        names.push('\n');
        fs::write(&file, names).map_err(|error| {
            refused(
                "scratch_failed",
                format!(
                    "{name}: the file {} of the tests to run could not be written: {error}",
                    file.display()
                ),
                json!({ "scratch": scratch.display().to_string() }),
            )
        })?;
        environment.insert(variable.clone(), file.display().to_string());
    }
    // What it generates goes to an empty folder of its own, at the places the committed
    // files have in the inputs.
    let generated = match &spec.generates {
        None => None,
        Some(variable) => {
            let folder = scratch.join("generated");
            fs::create_dir(&folder).map_err(|error| {
                refused(
                    "scratch_failed",
                    format!(
                        "{name}: the folder {} for what it generates could not be made: {error}",
                        folder.display()
                    ),
                    json!({ "scratch": scratch.display().to_string() }),
                )
            })?;
            environment.insert(variable.clone(), folder.display().to_string());
            Some(folder)
        }
    };
    // In the store, so read-only: a consumer cannot change what another consumer reads. A
    // command that writes beside what it reads asks for a copy of its own, in `copies`.
    for (variable, consumed) in consumed {
        if !spec.copies.contains(variable) {
            environment.insert(variable.clone(), consumed.path.clone());
            continue;
        }
        let folder = scratch.join("consumed");
        let copy = folder.join(variable);
        phases
            .time("copy_consumed", || {
                fs::create_dir_all(&folder)?;
                copy_writable(Path::new(&consumed.path), &copy)
            })
            .map_err(|error| {
                let mut details = json!({ "from": consumed.path, "scratch": scratch.display().to_string() });
                let mut summary = format!(
                    "{name}: {variable}, the outputs of {}, could not be copied to {}: {error}",
                    consumed.check,
                    copy.display()
                );
                if let Some((said, gone)) = vanished(nix.store(), &cache.root, &consumed.path, &error) {
                    summary.push_str(&said);
                    details["gone"] = gone;
                }
                refused("scratch_failed", summary, details)
            })?;
        environment.insert(variable.clone(), copy.display().to_string());
    }
    // A copy holding the item and nothing else of the outputs it came from, so the member
    // reads what its key binds and no other item.
    if let Some(member) = member {
        let folder = scratch.join("item");
        let item = folder.join(&member.item.name);
        phases
            .time("item", || {
                fs::create_dir(&folder)?;
                copy_writable(Path::new(&member.from), &item)
            })
            .map_err(|error| {
                let mut details = json!({ "from": member.from, "scratch": scratch.display().to_string() });
                let mut summary = format!("{name}: its item could not be copied from {}: {error}", member.from);
                if let Some((said, gone)) = vanished(nix.store(), &cache.root, &member.from, &error) {
                    summary.push_str(&said);
                    details["gone"] = gone;
                }
                refused("item_unreadable", summary, details)
            })?;
        environment.insert(member.item.variable.clone(), item.display().to_string());
    }
    environment.insert("HOME".into(), scratch.display().to_string());
    environment.insert("TMPDIR".into(), tmp.display().to_string());
    // What a program otherwise asks the machine, which no key holds: each is the same on
    // every machine unless the check's shell says its own. A host check is the machine's.
    if !spec.host {
        for (variable, value) in PINNED {
            environment.entry((*variable).into()).or_insert((*value).into());
        }
    }
    // Where the command says what changes while it runs: a file of its own to add events
    // to, which is there whoever runs the command, and followed when a step does.
    let channel = crate::events::open(scratch).map_err(|error| {
        refused(
            "scratch_unwritable",
            format!(
                "{name}: its event channel could not be made in {}: {error}",
                scratch.display()
            ),
            json!({ "scratch": scratch.display().to_string() }),
        )
    })?;
    environment.insert(provable_events::VARIABLE.into(), channel.display().to_string());
    // A host check uses the machine's own tools, which find a user's settings and
    // credentials through the home folder: the caller's, and the system's `PATH`.
    if let Some(home) = host_home {
        environment.insert("HOME".into(), home);
        environment.insert("PATH".into(), HOST_PATH.into());
    }
    // A shell's compiler wrappers expect the build folder `nix develop` provides (Linux's
    // gcc wrapper fails without it): the check's own temporary folder.
    if spec.shell.is_some() {
        environment.insert("NIX_BUILD_TOP".into(), tmp.display().to_string());
    }
    // Its scratch folder holds its home, its temporary folder, its inputs, what it makes and
    // its copies; its slot holds its kept tree and caches. It may write nowhere else.
    let mut writable = vec![scratch.to_path_buf()];
    writable.extend(kept.iter().map(|kept| kept.slot.dir.clone()));
    // A check that declares a graphics processor has a shader cache of its own, kept with
    // its root: Metal's folders under a per-user cache folder named for it, the only part
    // of that folder it may write (docs/design.md, A graphics processor's shader cache).
    if spec.gpu
        && !spec.host
        && let Some((suffix, folder)) = crate::confine::shader_cache(root)
    {
        let made = crate::roots::mark_used(root).and_then(|()| {
            crate::confine::SHADER_CACHES
                .iter()
                .try_for_each(|cache| fs::create_dir_all(folder.join(cache)))
        });
        // One that cannot be made is no reason not to run: its shaders are compiled again.
        if made.is_ok() {
            environment.insert(crate::confine::USER_DIR_SUFFIX.into(), suffix);
            writable.extend(crate::confine::SHADER_CACHES.iter().map(|cache| folder.join(cache)));
        }
    }
    // And of the machine it reads only what `confine` names: the rest is in no key. The
    // store is read wherever it is.
    let store = PathBuf::from(nix.store());
    let readable = std::slice::from_ref(&store);
    let given = scratch.join("given");
    let confinement = Confinement::of(spec.host, &writable, spec.network, spec.gpu, readable, Some(&given));
    if let Some(config) = confinement.nix_config(environment.get(crate::confine::NIX_CONFIG).map(String::as_str)) {
        environment.insert(crate::confine::NIX_CONFIG.into(), config);
    }
    // None where it is `/`, which every path is in.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home
        .and_then(|home| home.canonicalize().ok())
        .filter(|home| home.parent().is_some());
    Ok(Prepared {
        confinement,
        home,
        own: writable,
        exclusive: vec![],
        machine: None,
        program,
        arguments: arguments.to_vec(),
        environment,
        scratch: scratch.to_path_buf(),
        directory,
        kept,
        outputs,
        generated,
    })
}

/// Copy `from` (a file, a symbolic link or a directory) to `to`, which must not exist, so
/// that its owner may write everything copied. Symbolic links are copied as links.
fn copy_writable(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(from)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if kind.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_writable(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, fs::Permissions::from_mode(meta.permissions().mode() | 0o700))
    } else {
        fs::copy(from, to)?;
        fs::set_permissions(to, fs::Permissions::from_mode(meta.permissions().mode() | 0o600))
    }
}

/// Run the check's command and record its process. The error, if any, is why it never ran.
fn launch(
    spec: &Spec,
    prepared: &Prepared,
    log_path: &Path,
    limits: Limits,
    interrupted: &AtomicBool,
) -> (
    Process,
    Result<Supervision, String>,
    Option<f64>,
    Option<crate::stderr::Wrote>,
) {
    let mut process = Process {
        program: prepared.program.clone(),
        arguments: prepared.arguments.clone(),
        directory: prepared.directory.display().to_string(),
        started: timestamp(SystemTime::now()),
        ended: None,
        exit_code: None,
        signal: None,
        logs: vec![log_path.display().to_string()],
    };
    let mut quiet = None;
    let mut wrote = None;
    let result = (|| -> std::io::Result<Supervision> {
        let log = log_begun(log_path, spec)?;
        if spec.silent && spec.detached {
            return Err(std::io::Error::other(
                "a detached check's output is written by the machine's service manager, so it cannot be silent",
            ));
        }
        // The step's own events (docs/design.md, Sampling a run): its start here, its end
        // when its record is written. An event says when, so a reader knows how long the
        // command has run.
        let run_dir = log_path.parent().and_then(Path::parent).expect("<run>/logs/<name>.log");
        crate::events::say(
            run_dir,
            &spec.name,
            json!({ "kind": "step", "check": spec.name, "phase": "started" }),
        )?;
        let mut command = prepared
            .confinement
            .seeing(log_path)
            .command(&prepared.program, &prepared.arguments);
        command
            .current_dir(&prepared.directory)
            .env_clear()
            .envs(&prepared.environment)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?);
        // A check predicted to write nothing to its standard error is given a pipe for it:
        // what comes through is copied to the log and counted (`stderr`).
        let copying = match spec.silent {
            true => {
                let (pipe, copying) = crate::stderr::copy(log)?;
                command.stderr(pipe);
                Some(copying)
            }
            false => {
                command.stderr(log);
                None
            }
        };
        let watching = Quiet::watch(log_path);
        let mut history = crate::usage::History::begin(run_dir, &spec.name);
        // What the command sends on its channel is recorded among the step's events as it
        // arrives, and all of it before the step says its end.
        let following = crate::events::Follow::start(&crate::events::channel(&prepared.scratch), run_dir, &spec.name)?;
        let supervised = if spec.detached {
            // Started by the machine's service manager, apart from provable's processes;
            // only a host check may be.
            if !spec.host {
                Err(std::io::Error::other(
                    "a detached check is started by the machine's service manager and so is a host check: give it host = true",
                ))
            } else {
                drop(command);
                let run = run_dir.file_name().and_then(|run| run.to_str()).unwrap_or_default();
                let job = crate::detached::Job {
                    label: format!("provable.check.{run}.{}", spec.name),
                    program: &prepared.program,
                    arguments: &prepared.arguments,
                    directory: &prepared.directory,
                    environment: &prepared.environment,
                    log: log_path,
                    scratch: &prepared.scratch.join(".provable").join("detached"),
                };
                crate::detached::run(&job, limits, interrupted, &mut |used| history.told(used))
            }
        } else {
            provable_supervise::run_telling(command, limits, interrupted, &mut |used| history.told(used))
        };
        following.finish();
        quiet = Some(watching.longest());
        wrote = copying.and_then(crate::stderr::Copy::finish);
        supervised
    })();
    process.ended = Some(timestamp(SystemTime::now()));
    match result {
        Ok(supervision) => {
            process.exit_code = supervision.status.and_then(|s| s.code());
            process.signal = supervision.status.and_then(|s| s.signal());
            (process, Ok(supervision), quiet, wrote)
        }
        Err(error) => (process, Err(error.to_string()), quiet, wrote),
    }
}

/// The longest a command goes without adding to its log, measured while it runs: the log's
/// size is looked at a few times a second, by its metadata, and never read. The command is
/// given the file itself, so this is the only place its silences can be timed.
pub(crate) struct Quiet {
    stop: std::sync::mpsc::Sender<()>,
    watcher: std::thread::JoinHandle<Duration>,
}

impl Quiet {
    /// How often the log's size is looked at.
    const EVERY: Duration = Duration::from_millis(250);

    pub(crate) fn watch(log: &Path) -> Quiet {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let log = log.to_path_buf();
        let watcher = std::thread::spawn(move || {
            let size = || fs::metadata(&log).map(|meta| meta.len()).unwrap_or(0);
            let (mut held, mut since, mut longest) = (size(), Instant::now(), Duration::ZERO);
            loop {
                // Told to stop, or whoever would tell is gone: the last stretch counts too.
                let over = !matches!(
                    stopped.recv_timeout(Self::EVERY),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                );
                let now = size();
                if now != held || over {
                    longest = longest.max(since.elapsed());
                    (held, since) = (now, Instant::now());
                }
                if over {
                    return longest;
                }
            }
        });
        Quiet { stop, watcher }
    }

    /// Stop watching: the longest stretch, in seconds.
    pub(crate) fn longest(self) -> f64 {
        let _ = self.stop.send(());
        self.watcher.join().map(|longest| longest.as_secs_f64()).unwrap_or(0.0)
    }
}

/// The step's log, open to add to: made with its header line when it does not exist yet.
fn log_begun(log_path: &Path, spec: &Spec) -> std::io::Result<File> {
    fs::create_dir_all(log_path.parent().expect("logs/<name>.log"))?;
    let mut log = fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    if log.metadata()?.len() == 0 {
        writeln!(log, "# provable prove {}: {:?}", spec.name, spec.command)?;
    }
    Ok(log)
}

/// What a check that passed made, as the checks that consume it take it.
#[derive(Debug, Clone)]
struct Made {
    consumed: Consumed,
    /// The step record that passed or reused it, so a consumer's record leads to it.
    step: String,
}

/// What a step is given: the outputs it consumes, by variable, and for a member of a family
/// its item; or why it cannot run, and the state that leaves it in.
type Given = Result<(Vec<(String, Made)>, Option<Member>), (State, Refused)>;

/// A step known to the run, started or not.
struct Queued {
    /// Its place among the steps: its check's in the run's order, then its own in the check.
    priority: (usize, usize),
    task: crate::schedule::Task,
    /// The check it is a step of.
    family: String,
    spec: Spec,
    /// Taken when it starts.
    given: Option<Given>,
    /// When it became known, and every reason it was given to wait since.
    known: Instant,
    waited: Vec<crate::schedule::Wait>,
}

/// A step that ended, as its thread hands it back.
struct Ran {
    index: usize,
    record: StepRecord,
    record_name: Name,
    phases: Phases,
    scratched: serde_json::Map<String, serde_json::Value>,
    scheduled: serde_json::Value,
    kept: PathBuf,
    started: Instant,
}

/// What a step holds alone while it runs: each machine-wide lock it names, each service it
/// borrows, and its cache slot, which checks that keep folders share by name.
fn holds(spec: &Spec) -> Vec<String> {
    let mut held: Vec<String> = spec.exclusive.iter().map(|name| format!("exclusive:{name}")).collect();
    held.extend(spec.borrows.keys().map(|name| format!("service:{name}")));
    if !spec.cache.is_empty() {
        held.push(format!("slot:{}", spec.cache_slot.as_deref().unwrap_or(&spec.name)));
    }
    held
}

/// The names of the steps running beside the one at `index`.
fn running_names(tasks: &[crate::schedule::Task], running: &[usize], index: usize) -> Vec<String> {
    running
        .iter()
        .filter(|other| **other != index)
        .map(|other| tasks[*other].name.clone())
        .collect()
}

/// The steps `family` stands for, once every check it follows has ended: itself, or one for
/// each item of the outputs its family is made from. A check that cannot start is one step
/// that says why; so is a family whose items cannot be known.
fn steps_of(
    family: &Spec,
    made: &BTreeMap<String, Made>,
    passed: &BTreeSet<String>,
    store: &dyn Store,
    declared: &[Spec],
    chosen: &BTreeMap<String, Vec<String>>,
) -> Vec<(Spec, Given)> {
    let not_passed = |producer: &String| {
        let summary = format!(
            "{} did not start: {producer}, whose outputs it consumes, did not pass",
            family.name
        );
        let details = json!({ "producer": producer });
        (
            State::NotStarted,
            Refused {
                code: "producer_not_passed",
                summary,
                details,
            },
        )
    };
    // The outputs this check consumes, or the first producer that has none to give.
    let consumed: Result<Vec<(String, Made)>, (State, Refused)> = family
        .consumes
        .iter()
        .map(|(variable, producer)| match made.get(producer) {
            Some(made) => Ok((variable.clone(), made.clone())),
            None => Err(not_passed(producer)),
        })
        .collect();
    // A check it needs that did not pass in this run: it does not start, pass stored or
    // not, since what that check stands for does not hold now.
    let consumed = match family.needs.iter().find(|need| !passed.contains(*need)) {
        None => consumed,
        Some(need) => {
            let summary = format!("{} did not start: {need}, which it needs, did not pass", family.name);
            Err((
                State::NotStarted,
                Refused {
                    code: "needed_not_passed",
                    summary,
                    details: json!({ "needs": need }),
                },
            ))
        }
    };
    let alone = |given: Given| vec![(family.clone(), given)];
    match (family.each.values().next(), consumed) {
        (None, consumed) => alone(consumed.map(|consumed| (consumed, None))),
        (Some(_), Err(refused)) => alone(Err(refused)),
        (Some(producer), Ok(consumed)) => match made.get(producer) {
            None => alone(Err(not_passed(producer))),
            Some(produced) => match members(store, declared, family, &produced.consumed) {
                Err(refused) => alone(Err((State::Failed, refused))),
                Ok(mut found) => {
                    let absent: Vec<&String> = chosen
                        .get(&family.name)
                        .into_iter()
                        .flatten()
                        .filter(|item| !found.iter().any(|m| &&m.item.name == item))
                        .collect();
                    if absent.is_empty() {
                        if let Some(chosen) = chosen.get(&family.name) {
                            found.retain(|m| chosen.contains(&m.item.name));
                        }
                        found
                            .into_iter()
                            .map(|mut member| {
                                member.step = Some(produced.step.clone());
                                (member_spec(family, &member), Ok((consumed.clone(), Some(member))))
                            })
                            .collect()
                    } else {
                        let items: Vec<&String> = found.iter().map(|m| &m.item.name).collect();
                        let summary = format!(
                            "{} has no item {absent:?}: the outputs of {producer} hold {items:?}",
                            family.name
                        );
                        let details = json!({ "absent": absent, "items": items, "outputs": produced.consumed.path });
                        alone(Err((
                            State::Failed,
                            Refused {
                                code: "no_such_item",
                                summary,
                                details,
                            },
                        )))
                    }
                }
            },
        },
    }
}

/// One member of a family: an item of a producer's outputs, and where it is.
#[derive(Debug, Clone)]
pub struct Member {
    pub item: Item,
    /// The item in the store, inside the producer's outputs.
    pub from: String,
    /// The producer's step in this run, when a run found the member.
    pub step: Option<String>,
}

/// The checks whose outputs `spec` reads, whole or by item.
fn producers(spec: &Spec) -> impl Iterator<Item = &String> {
    spec.consumes.values().chain(spec.each.values())
}

/// The checks that run before `spec`: those whose outputs it reads and those it needs.
fn before(spec: &Spec) -> impl Iterator<Item = &String> {
    producers(spec).chain(spec.needs.iter())
}

/// The check a name given on the command line means, and for `<family>.<item>` the item:
/// a declared check's own name first, else the longest family name the name starts with.
pub fn named<'a, 'b>(specs: &'a [Spec], name: &'b str) -> Option<(&'a Spec, Option<&'b str>)> {
    if let Some(spec) = specs.iter().find(|s| s.name == name) {
        return Some((spec, None));
    }
    specs
        .iter()
        .filter(|s| !s.each.is_empty())
        .filter_map(|s| {
            let item = name.strip_prefix(&s.name)?.strip_prefix('.')?;
            (!item.is_empty()).then_some((s, Some(item)))
        })
        .max_by_key(|(s, _)| s.name.len())
}

/// `family` as the one member `member`: the same check under the member's name,
/// `<family>.<item>`, with the variables declared for that member beside the family's. Every
/// reader of a member (a run, the gate, `provable run`) takes it from here.
pub fn member_spec(family: &Spec, member: &Member) -> Spec {
    let mut spec = Spec {
        name: format!("{}.{}", family.name, member.item.name),
        ..family.clone()
    };
    if let Some(own) = spec.members.remove(&member.item.name) {
        spec.env.extend(own.env);
        spec.realise.extend(own.realise);
    }
    spec.members.clear();
    spec
}

/// The members of `family`, from the manifest of `produced`, the outputs of the check its
/// `each` names: one for each entry at the top of those outputs, in name order. Each item's
/// own manifest is stored, since a member's key names it. Outputs with no entry, an entry
/// whose name cannot name a step, and a member named as a declared check is are refused.
pub fn members(
    store: &dyn Store,
    declared: &[Spec],
    family: &Spec,
    produced: &Consumed,
) -> Result<Vec<Member>, Refused> {
    let (variable, producer) = family.each.iter().next().expect("a family has each");
    let name = &family.name;
    let unreadable = |error: provable_records::Error| Refused {
        code: "passes_unreadable",
        summary: format!(
            "the manifest of the outputs of {producer}, whose items {name} runs on, cannot be read: {error}"
        ),
        details: json!({ "manifest": produced.manifest }),
    };
    let manifest = read_manifest(store, &produced.manifest).map_err(unreadable)?;
    let items = manifest.top();
    if items.is_empty() {
        return Err(Refused {
            code: "no_items",
            summary: format!("{name} has no members: the outputs of {producer} hold nothing"),
            details: json!({ "outputs": produced.path }),
        });
    }
    // A declaration for no member would be read by nobody: a name misspelt, or an item gone.
    let nobody: Vec<&String> = family.members.keys().filter(|item| !items.contains(item)).collect();
    if !nobody.is_empty() {
        return Err(Refused {
            code: "no_such_item",
            summary: format!(
                "{name} declares `members` {nobody:?}, which are no items of the outputs of {producer}; they hold {items:?}"
            ),
            details: json!({ "absent": nobody, "items": items, "outputs": produced.path }),
        });
    }
    for (item, own) in &family.members {
        if let Some(variable) = own.env.keys().find(|variable| family.env.contains_key(*variable)) {
            return Err(Refused {
                code: "env_refused",
                summary: format!(
                    "{name}: {variable:?} is declared for the whole family and for its member {item:?}; declare it once"
                ),
                details: json!({ "variable": variable, "item": item }),
            });
        }
    }
    let mut found = vec![];
    for item in items {
        let member = format!("{name}.{item}");
        let why = if Name::new(&item).is_err() {
            Some("an item's name is ASCII letters, digits, '.', '_' and '-', not starting with '.'")
        } else if declared.iter().any(|s| s.name == member) {
            Some("a check of that name is declared")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(Refused {
                code: "item_refused",
                summary: format!(
                    "{name}: the item {item:?} of the outputs of {producer} cannot be the step {member:?}; {why}"
                ),
                details: json!({ "item": item, "outputs": produced.path }),
            });
        }
        let own = manifest.under(&item).expect("an entry at the top");
        found.push(Member {
            item: Item {
                variable: variable.clone(),
                check: producer.clone(),
                manifest: record_manifest(store, &own).map_err(unreadable)?.to_string(),
                name: item.clone(),
            },
            from: format!("{}/{item}", produced.path),
            step: None,
        });
    }
    Ok(found)
}

/// What a check's recorded runs say, for choosing which of the checks that may run next runs
/// first: whether it failed in the newest run that ran it, and how long its command (all its
/// members' commands, for a family) took there; none where no run here ran it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rank {
    /// It observes what the commit's claims predict (`predicting`), or a check that does
    /// follows it: it goes first, so a claim that misses is said first.
    pub predicted: bool,
    pub failed: bool,
    pub seconds: Option<f64>,
}

/// Of the checks named in `names` (a family by its own name), those whose newest
/// [`RANK_RUNS`] runs in `state` observed one of what is `claimed`: a test of that name (its
/// full name, or one that ends `::name` or `$name`), or a metric of that name; and a check
/// named itself, as a metric's claim may name the check that sends it.
pub fn predicting(state: &Path, names: &[String], claimed: &[String]) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = names
        .iter()
        .filter(|name| claimed.iter().any(|o| runs::is_of(o, name)))
        .cloned()
        .collect();
    if claimed.is_empty() {
        return found;
    }
    let matches = |seen: &str| {
        claimed.iter().any(|o| {
            // A metric's claim may be `<check>.<metric>`: its metric's part is the name.
            let o = o.rsplit('.').next().unwrap_or(o);
            seen == o || seen.ends_with(&format!("::{o}")) || seen.ends_with(&format!("${o}"))
        })
    };
    for run in runs::newest(state).unwrap_or_default().iter().take(RANK_RUNS) {
        for step in run.begun().unwrap_or_default() {
            let Some(name) = names
                .iter()
                .filter(|name| runs::is_of(&step, name))
                .max_by_key(|name| name.len())
            else {
                continue;
            };
            if found.contains(name) {
                continue;
            }
            let observed = fs::read_to_string(run.events(&step))
                .unwrap_or_default()
                .lines()
                .any(|line| {
                    serde_json::from_str::<serde_json::Value>(line).is_ok_and(|sent| {
                        let event = &sent["event"];
                        let kind = event["kind"].as_str();
                        (kind == Some("test") || crate::measured::is_reading(kind))
                            && event["name"].as_str().is_some_and(matches)
                    })
                });
            if observed {
                found.insert(name.clone());
            }
        }
    }
    found
}

/// How many of the newest runs `ranks` reads.
pub const RANK_RUNS: usize = 20;

/// Seconds under which a check, or the work after it, counts as quick when checks are
/// ordered: none of them goes before another for it.
pub const QUICK: f64 = 10.0;

/// The rank of each check named in `names` (a family by its own name), from the newest
/// `RANK_RUNS` runs in `state` that ran it. A run that reused it says nothing of it.
pub fn ranks(state: &Path, names: &[String]) -> BTreeMap<String, Rank> {
    // The check a step is of: its own name, or the longest family it is a member of.
    let of = |step: &str| {
        names
            .iter()
            .filter(|name| runs::is_of(step, name))
            .max_by_key(|name| name.len())
            .cloned()
    };
    let mut found: BTreeMap<String, Rank> = BTreeMap::new();
    for run in runs::newest(state).unwrap_or_default().iter().take(RANK_RUNS) {
        let mut here: BTreeMap<String, Rank> = BTreeMap::new();
        for step in run.steps().unwrap_or_default() {
            let Some(name) = of(&step.step) else { continue };
            let Ok(step) = step.read() else { continue };
            let command = step.command_seconds();
            if command.is_none() && step.state != State::Failed {
                continue;
            }
            let rank = here.entry(name).or_default();
            rank.failed |= step.state == State::Failed;
            if let Some(seconds) = command {
                rank.seconds = Some(rank.seconds.unwrap_or(0.0) + seconds);
            }
        }
        for (name, rank) in here {
            found.entry(name).or_insert(rank);
        }
        if found.len() == names.len() {
            break;
        }
    }
    found
}

/// The order `specs` run in: every check after the checks whose outputs it consumes, and by
/// name otherwise. An error names a check that consumes from no declared check, from a
/// check that declares no outputs, from a family, or from itself through any number of
/// others; or a check whose `each` names more than one variable.
pub fn order(specs: &[Spec]) -> Result<Vec<usize>, String> {
    order_by(specs, &BTreeMap::new())
}

/// The order `specs` run in, as `order`, but of the checks that may run next, the one
/// `ranks` says failed in its newest run first, so that what failed is known again soonest;
/// then the one with the most work behind it, by the longest chain of checks that follow it
/// as their runs here took, so that what waits on it starts sooner; then the quickest, so
/// that most is known soonest; then by name. All by whole seconds. A check no run here ran
/// is taken as quick: nothing says it is not.
pub fn order_by(specs: &[Spec], ranks: &BTreeMap<String, Rank>) -> Result<Vec<usize>, String> {
    for spec in specs {
        if spec.each.len() > 1 {
            return Err(format!(
                "check {:?} names {} variables in `each`; a family is made from one check's outputs",
                spec.name,
                spec.each.len()
            ));
        }
        if spec.each.is_empty() && !spec.members.is_empty() {
            return Err(format!(
                "check {:?} declares `members` and is no family; a family declares `each`",
                spec.name
            ));
        }
        if let Some(need) = spec.needs.iter().find(|need| !specs.iter().any(|s| &&s.name == need)) {
            let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
            return Err(format!(
                "check {:?} needs {need:?}, which is not declared; the flake declares {known:?}",
                spec.name
            ));
        }
        for producer in producers(spec) {
            match specs.iter().find(|s| &s.name == producer) {
                None => {
                    let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which is not declared; the flake \
                         declares {known:?}",
                        spec.name
                    ));
                }
                Some(found) if found.outputs.is_none() => {
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which declares no outputs",
                        spec.name
                    ));
                }
                Some(found) if !found.each.is_empty() => {
                    return Err(format!(
                        "check {:?} consumes the outputs of {producer:?}, which is a family: each member has \
                         outputs of its own, and consuming them is not supported",
                        spec.name
                    ));
                }
                Some(_) => {}
            }
        }
    }
    let rank = |index: usize| ranks.get(&specs[index].name).copied().unwrap_or_default();
    let seconds = |index: usize| rank(index).seconds.unwrap_or(0.0);
    // By whole seconds, and under `QUICK` as none: checks that quick keep their order by
    // name, so the order does not turn on how a machine's timing happened to fall, and the
    // order of checks that long makes little difference to when anything is known.
    let whole = |seconds: f64| if seconds < QUICK { 0.0 } else { seconds.floor() };
    // First by name alone, which finds a circle; then, read from the last check back, how
    // long the longest chain of checks that follow each one took when they last ran.
    let by_name = place(specs, &|a, b| a.cmp(&b))?;
    let mut behind = vec![0.0_f64; specs.len()];
    for index in by_name.iter().rev() {
        behind[*index] = (0..specs.len())
            .filter(|follower| before(&specs[*follower]).any(|name| name == &specs[*index].name))
            .map(|follower| seconds(follower) + behind[follower])
            .fold(0.0, f64::max);
    }
    place(specs, &|a, b| {
        let (ra, rb) = (rank(a), rank(b));
        rb.predicted
            .cmp(&ra.predicted)
            .then_with(|| rb.failed.cmp(&ra.failed))
            .then_with(|| whole(behind[b]).total_cmp(&whole(behind[a])))
            .then_with(|| whole(seconds(a)).total_cmp(&whole(seconds(b))))
            .then_with(|| a.cmp(&b))
    })
}

/// `specs` in order, each after the checks it follows, taking next of those that may run
/// the least by `first`.
fn place(specs: &[Spec], first: &dyn Fn(usize, usize) -> std::cmp::Ordering) -> Result<Vec<usize>, String> {
    let mut placed: Vec<usize> = vec![];
    while placed.len() < specs.len() {
        let ready = (0..specs.len())
            .filter(|index| {
                !placed.contains(index)
                    && before(&specs[*index]).all(|producer| placed.iter().any(|p| &specs[*p].name == producer))
            })
            .min_by(|a, b| first(*a, *b));
        match ready {
            Some(index) => placed.push(index),
            None => {
                let stuck: Vec<_> = (0..specs.len())
                    .filter(|index| !placed.contains(index))
                    .map(|index| specs[index].name.as_str())
                    .collect();
                return Err(format!(
                    "checks {stuck:?} consume each other's outputs in a circle, so none can run first"
                ));
            }
        }
    }
    Ok(placed)
}

/// The outputs `spec` consumes, read from its producers' stored passes: each producer's key
/// as the flake now gives it, the pass under that key, and the outputs that pass names.
/// Nothing runs. The error says which producer has no such pass. `specs` must be in an
/// [`order`], so no check consumes its own outputs.
pub fn consumed_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<BTreeMap<String, Consumed>, String> {
    let mut consumed = BTreeMap::new();
    for (variable, producer) in &spec.consumes {
        let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
        consumed.insert(variable.clone(), produced);
    }
    Ok(consumed)
}

/// The outputs of `producer`, which `consumer` reads, from its stored pass as the flake now
/// gives it. A family has no one pass, so it is never a producer ([`order`] refuses it).
fn produced_from_pass(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    consumer: &str,
    producer: &str,
) -> Result<Consumed, String> {
    let whose = format!("{producer}, whose outputs {consumer} consumes,");
    let declared = specs
        .iter()
        .find(|s| s.name == producer)
        .ok_or(format!("{whose} is not declared"))?;
    let theirs = consumed_from_passes(store, nix_store, specs, system, declared)?;
    let key = key_inputs(declared, system, theirs, None)
        .key(nix_store)
        .map_err(|error| format!("{whose} cannot be keyed: {error}"))?;
    let outputs = find_pass(store, &key)
        .map_err(|error| format!("the pass of {whose} cannot be read: {error}"))?
        .ok_or(format!("{whose} has no pass as it is now"))?
        .outputs
        .ok_or(format!("{whose} has a pass that names no outputs"))?;
    Ok(Consumed {
        check: producer.into(),
        path: outputs.path,
        manifest: outputs.manifest,
    })
}

/// The members of the family `spec`, read from its producer's stored pass: the pass names
/// the outputs, whose manifest lists the items. Nothing runs.
pub fn members_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<Vec<Member>, String> {
    let producer = spec
        .each
        .values()
        .next()
        .ok_or(format!("{} is not a family", spec.name))?;
    let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
    members(store, specs, spec, &produced).map_err(|refused| refused.summary)
}
