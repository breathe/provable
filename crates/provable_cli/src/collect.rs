//! Garbage collection of the store, as a step of provable's (docs/design.md, Resources and
//! cleanup): what it deletes is what no root holds, and provable lets go of its roots by
//! rules (a newer pass replaces a check's outputs, a channel moves on, outputs over the
//! cache's budget are evicted, a root unused for its time to live expires), each written to
//! the roots folder's release log. So a collection is due when something was let go since
//! the last one, or when none has run here: a judgement over records, made again the same
//! from them. `provable prove --due` looks at each run, and `provable machine gc` collects when asked.
//!
//! A collection holds the store alone (`roots::collecting`), which every run of provable's
//! holds shared from what Nix makes until provable roots it, so it never deletes what a run
//! has made and not yet held. It waits for no run: one going on makes it not now, and the
//! next look tries again. Each collection writes a record (`<cache>/collections/`), and the
//! paths it deleted go to a log beside them (`collected.jsonl`, its older half cut past 32 MiB), so a path
//! that vanished can be said to have been collected, when and why.

use crate::nix::Nix;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

pub const SCHEMA: &str = "provable.collection.v1";
/// The folder, under the cache folder, of the collections' records and their log.
const FOLDER: &str = "collections";
/// The log, in that folder, of every path a collection deleted.
const COLLECTED: &str = "collected.jsonl";
/// The most [`COLLECTED`] holds: past it, its older half is cut. One collection can delete
/// thousands of paths (some 900 KiB of lines), so this keeps a few dozen such collections,
/// enough to say what took a path that vanished in the last weeks.
const COLLECTED_LIMIT: u64 = 32 << 20;

/// One collection, as it ended: `<cache>/collections/<started>-<pid>-<number>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Collection {
    pub schema: String,
    pub started: String,
    pub ended: String,
    pub seconds: f64,
    pub pid: u32,
    pub command: String,
    /// Why it ran: `asked` (`provable machine gc`), `released` (roots were let go since the last
    /// one) or `first` (none had run here).
    pub why: String,
    /// The releases since the last collection, as the release log has them.
    pub released: usize,
    /// When the newest release it covers was made: a later one makes the next one due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_through: Option<String>,
    /// The root folders let go, unused for their time to live, just before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expired: Vec<String>,
    /// How many store paths it deleted, and what Nix said of them.
    pub deleted: usize,
    pub said: String,
    /// Why Nix did not collect, when it did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The bytes free where the store is, before and after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_after: Option<u64>,
}

/// Why a collection is due, or that it is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Due {
    /// None has run here.
    First,
    /// Roots were let go since the last one: how many, and when the first was.
    Released { releases: usize, since: String },
    /// Nothing was let go since the last one, which ended then.
    Not { last: String },
}

/// When each release under `cache` was made, oldest first.
fn released_at(cache: &Path) -> Vec<String> {
    crate::roots::releases(cache)
        .iter()
        .filter_map(|release| release["at"].as_str().map(str::to_owned))
        .collect()
}

/// What a look at the store came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Looked {
    /// Nothing was due.
    NotDue {
        last: String,
    },
    /// It was due, and runs of provable's held the store: those, as each wrote itself.
    NotNow {
        due: Due,
        held_by: Vec<String>,
    },
    Collected(Box<Collection>),
}

fn folder(cache: &Path) -> PathBuf {
    cache.join(FOLDER)
}

/// The newest collection recorded under `cache`.
pub fn last(cache: &Path) -> Option<Collection> {
    let mut names: Vec<String> = fs::read_dir(folder(cache))
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".json"))
        .collect();
    names.sort();
    names
        .iter()
        .rev()
        .find_map(|name| serde_json::from_slice(&fs::read(folder(cache).join(name)).ok()?).ok())
}

/// Whether a collection is due under `cache`, from the newest collection and the release
/// log alone: due when the log has a release newer than the newest it covered.
pub fn due(cache: &Path) -> Due {
    let Some(last) = last(cache) else {
        return Due::First;
    };
    let since: Vec<String> = released_at(cache)
        .into_iter()
        .filter(|at| last.released_through.as_ref().is_none_or(|through| at > through))
        .collect();
    match since.first() {
        Some(first) => Due::Released {
            releases: since.len(),
            since: first.clone(),
        },
        None => Due::Not { last: last.ended },
    }
}

/// The bytes free to an unprivileged writer where `path` is.
fn free(path: &str) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    Some(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// The cache folder whose lock the store `store` is held by, for a run whose own is
/// `cache`. Nix's own store (`/nix/store`) is one for the whole machine, so its lock is in
/// the machine's cache folder, whichever folder a run was given (`--cache`): a run that held
/// another would not be seen by a collection, which would delete what it had made and not
/// yet held. A store of a test's own has its lock in the folder it is used with.
pub fn lock_folder(store: &str, cache: &Path) -> PathBuf {
    crate::cache::CacheConfig::default_root()
        .filter(|_| store == "/nix/store")
        .unwrap_or_else(|| cache.to_path_buf())
}

/// Whether this process may collect the store `nix` names with the lock under `cache`. The
/// machine's store has its lock in the machine's cache folder (`lock_folder`), and what a
/// collection reads beside it, what was let go and what is held, is of the folder it was
/// given. So the machine's store is collected only with the machine's cache folder, and
/// never from inside a step of provable's (`PROVABLE_EVENTS` is set), whose home and cache
/// folders are its own. A store of a test's own is any folder's to collect.
fn may_collect(nix: &dyn Nix, cache: &Path) -> Result<(), String> {
    if nix.store() != "/nix/store" {
        return Ok(());
    }
    if std::env::var_os(provable_events::VARIABLE).is_some() {
        return Err(format!(
            "this is a step of provable's ({} is set), whose cache folder is its own: the machine's store is collected between runs, not inside one",
            provable_events::VARIABLE
        ));
    }
    let same = |a: &Path, b: &Path| {
        a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
            || a == b
    };
    match crate::cache::CacheConfig::default_root() {
        Some(machine) if same(&machine, cache) => Ok(()),
        machine => Err(format!(
            "the machine's store is collected with the lock every run holds, under the machine's cache folder ({}); {} is another",
            machine.map_or_else(
                || "none: neither XDG_CACHE_HOME nor HOME is set".into(),
                |m| m.display().to_string()
            ),
            cache.display()
        )),
    }
}

/// Look at the store under `cache`: let go of roots unused for their time to live, then
/// collect if that or an earlier release made a collection due, or when `asked`, unless a
/// run of provable's holds the store.
pub fn look(nix: &dyn Nix, cache: &Path, asked: bool) -> Result<Looked, String> {
    may_collect(nix, cache)?;
    let io = |error: std::io::Error| format!("{}: {error}", cache.display());
    let expired = crate::roots::expire(nix, cache, SystemTime::now()).map_err(io)?;
    let due = due(cache);
    if let (Due::Not { last }, false) = (&due, asked) {
        return Ok(Looked::NotDue { last: last.clone() });
    }
    let command = std::env::args().collect::<Vec<_>>().join(" ");
    let held = match crate::roots::collecting(cache, &format!("garbage collection by {command}")).map_err(io)? {
        Ok(held) => held,
        Err(held_by) => return Ok(Looked::NotNow { due, held_by }),
    };
    // What the log has now is what this collection covers; a release made while it runs is
    // newer, and makes the next one due.
    let released_through = released_at(cache).into_iter().max();
    let began = Instant::now();
    let started = provable_steps::timestamp(SystemTime::now());
    let free_before = free(nix.store());
    let collected = nix.collect_garbage();
    let free_after = free(nix.store());
    let ended = provable_steps::timestamp(SystemTime::now());
    drop(held);
    let (released, why) = match &due {
        Due::Released { releases, .. } => (*releases, if asked { "asked" } else { "released" }),
        Due::First => (0, if asked { "asked" } else { "first" }),
        Due::Not { .. } => (0, "asked"),
    };
    let garbage = collected.as_ref().cloned().unwrap_or_default();
    let collection = Collection {
        schema: SCHEMA.into(),
        started: started.clone(),
        ended,
        seconds: began.elapsed().as_secs_f64(),
        pid: std::process::id(),
        command,
        why: why.into(),
        released,
        released_through,
        expired: expired.iter().map(|expired| expired.root.clone()).collect(),
        deleted: garbage.deleted.len(),
        said: garbage.said.clone(),
        error: collected.err(),
        free_before,
        free_after,
    };
    // The paths first, so a record never names a collection whose paths are not said.
    for path in &garbage.deleted {
        let line = serde_json::json!({ "at": started, "pid": collection.pid, "path": path });
        crate::roots::note(&folder(cache).join(COLLECTED), &line.to_string(), COLLECTED_LIMIT).map_err(io)?;
    }
    // Numbered within the process: two of one process can begin in one millisecond, and a
    // record is written create-only.
    static RECORDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let number = RECORDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let file = folder(cache).join(format!("{started}-{}-{number:06}.json", collection.pid));
    let json = serde_json::to_vec_pretty(&collection).expect("plain data");
    fs::File::create_new(&file)
        .and_then(|mut written| std::io::Write::write_all(&mut written, &json))
        .map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(Looked::Collected(Box::new(collection)))
}

/// [`look`], as a step of a run in `state` (the repository whose `provable prove --due` look made
/// it): when it collected, failed, or could not run now, a run of one step, `gc`
/// (`provable.step`), whose output holds the collection (`collection`), or the runs that
/// held the store (`held_by`), and what the store registered and removed while it ran
/// (`store`), as a check's step says it. A look that found nothing due leaves no run.
pub fn step(nix: &dyn Nix, cache: &Path, state: &Path, asked: bool) -> Result<Looked, String> {
    use provable_steps::{ActsAs, Cause, Kind, State, StepRecord};
    let mut record = StepRecord {
        run: String::new(),
        position: 1,
        step: "gc".into(),
        attempt: 1,
        kind: Kind::Effect,
        acts_as: ActsAs::Nobody,
        state: State::Succeeded,
        cause: None,
        key: None,
        reused_from: None,
        output: Default::default(),
        processes: vec![],
        trust: vec![],
        started: Some(provable_steps::timestamp(SystemTime::now())),
        ended: None,
    };
    let mut watch = crate::check::StoreWatch::start(nix);
    let looked = look(nix, cache, asked)?;
    let cause = |code: &str, summary: String| Cause {
        code: code.into(),
        summary,
        details: serde_json::Value::Null,
        see: vec![],
    };
    match &looked {
        Looked::NotDue { .. } => return Ok(looked),
        Looked::NotNow { held_by, .. } => {
            record.state = State::NotStarted;
            record.cause = Some(cause(
                "store_held",
                format!(
                    "the store's collection did not start: runs held it ({})",
                    held_by.join("; ")
                ),
            ));
            record.output.insert("held_by".into(), serde_json::json!(held_by));
        }
        Looked::Collected(collection) => {
            if let Some(error) = &collection.error {
                record.state = State::Failed;
                record.cause = Some(cause(
                    "collection_failed",
                    format!("the store was not collected: {error}"),
                ));
            }
            record.output.insert(
                "collection".into(),
                serde_json::to_value(collection).expect("plain data"),
            );
        }
    }
    watch.mark(nix, "collect", &mut record);
    record.ended = Some(provable_steps::timestamp(SystemTime::now()));
    let (state, run) = crate::sample::begin(state)?;
    record.run = run.clone();
    let name = provable_records::Name::new(format!("runs/{run}/steps/01_gc.json")).map_err(|e| e.to_string())?;
    provable_records::create(&provable_records::DirectoryStore::new(&state), &name, &record)
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(looked)
}

/// Each collection under `cache` that deleted `path`, oldest first: when it began and
/// which process ran it.
pub fn collections_of(cache: &Path, path: &str) -> Vec<serde_json::Value> {
    fs::read_to_string(folder(cache).join(COLLECTED))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|collected| collected["path"] == path)
        .collect()
}

/// What on this machine collects the store besides provable, as its files under `root`
/// (`/`) say: each a line for a person, naming the file and what to change.
pub fn outside_collectors(root: &Path) -> Vec<String> {
    let mut found = vec![];
    // Determinate's daemon collects of itself unless its configuration says otherwise.
    let determinate = [
        "Library/LaunchDaemons/systems.determinate.nix-daemon.plist",
        "usr/local/bin/determinate-nixd",
        "etc/determinate",
    ]
    .iter()
    .any(|file| root.join(file).exists());
    if determinate {
        let config = root.join("etc/determinate/config.json");
        let strategy = fs::read(&config)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|config| config["garbageCollector"]["strategy"].as_str().map(str::to_owned));
        if strategy.as_deref() != Some("disabled") {
            found.push(format!(
                "Determinate's daemon collects the store of itself ({} {}); set garbageCollector.strategy to \"disabled\" there",
                config.display(),
                match &strategy {
                    Some(strategy) => format!("says {strategy:?}"),
                    None => "does not say".into(),
                }
            ));
        }
    }
    // NixOS's `nix.gc.automatic` is a timer of systemd's.
    let timer = root.join("etc/systemd/system/nix-gc.timer");
    if timer.exists() {
        found.push(format!(
            "a timer collects the store ({}); set nix.gc.automatic to false",
            timer.display()
        ));
    }
    // Nix collects while it builds once free space falls below `min-free`.
    for file in ["etc/nix/nix.conf", "etc/nix/nix.custom.conf"] {
        let file = root.join(file);
        let text = fs::read_to_string(&file).unwrap_or_default();
        for line in text.lines() {
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if name.trim() == "min-free" && value != "0" && !value.is_empty() {
                found.push(format!(
                    "Nix collects while it builds when free space is under min-free = {value} ({}); set it to 0",
                    file.display()
                ));
            }
        }
    }
    found
}
