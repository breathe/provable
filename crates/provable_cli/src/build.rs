//! `provable build`: the flake's declared build entries, built from content alone, pushed to
//! its binary cache and read back, with a lock when the snapshot is exactly a commit.
//!
//! An entry's output paths are its key and the binary cache is where its verdict lives: an
//! entry whose outputs the cache already holds, signed, is `Reused` with nothing built.
//! Otherwise it is built, pushed with the signing key and read back once. An entry that
//! reads the flake's revision or time (its derivation differs when the same source is given
//! another) is refused, so a commit that changes nothing rebuilds nothing.

use crate::check::{Outcome, Report, cause, run_id};
use crate::nix::{BinaryCache, Builds, CacheOverride, Entry, Nix};
use provable_records::{Created, DirectoryStore, Name, Schema, Store};
use provable_steps::{ActsAs, Kind, State, StepRecord, timestamp};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

pub struct BuildOptions {
    pub flake: PathBuf,
    /// Where step records and locks are kept.
    pub state: PathBuf,
    /// Only these entries; all when empty.
    pub only: Vec<String>,
    /// The secret key that signs what is pushed. Without it nothing can be pushed, and only
    /// entries the cache already holds succeed.
    pub signing_key: Option<PathBuf>,
    /// The binary cache for this run, over the flake's.
    pub cache: CacheOverride,
    /// The cache folder whose `roots/` hold the newest lock's outputs from garbage
    /// collection; none held when unset.
    pub roots: Option<PathBuf>,
}

/// For one commit and system, the exact store paths of every declared entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lock {
    pub commit: String,
    pub system: String,
    /// The source's store path, which the commit's tree is.
    pub source: String,
    pub binary_cache: String,
    pub entries: BTreeMap<String, LockedEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LockedEntry {
    pub drv: String,
    pub outputs: BTreeMap<String, String>,
}

impl Schema for Lock {
    const SCHEMA: &'static str = "provable.lock.v1";
}

/// What became of the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockOutcome {
    /// Written now.
    Written(Name),
    /// The same lock was there already.
    Confirmed(Name),
    /// The snapshot holds changes not committed: no commit to lock.
    NotACommit { dirty_revision: Option<String> },
    /// Some entry did not succeed, or only some entries were asked for.
    Incomplete,
    /// Another lock is recorded for this commit and system.
    Conflict(String),
}

#[derive(Debug)]
pub struct BuildReport {
    pub report: Report,
    pub lock: LockOutcome,
    /// The root folder holding the lock's outputs, or why they could not be held.
    pub held: Option<Result<PathBuf, String>>,
}

pub fn build(nix: &dyn Nix, options: &BuildOptions) -> Result<BuildReport, String> {
    let system = nix.system()?;
    let Builds {
        source,
        revision,
        dirty_revision,
        binary_cache,
        mut entries,
    } = nix.builds(&nix.resolve(&options.flake)?.reference, &system)?;
    let applied = options.cache.apply(binary_cache, nix)?;
    let mut cache = applied.cache;
    let signing_key = options.signing_key.clone().or(applied.signing_key);
    // With no key given for the run, the flake's signing authority, as this machine has it:
    // unsealed for this run and gone with it.
    if let (None, Some(authority)) = (&signing_key, &applied.sign_authority) {
        cache.signs = options.cache.acquire(authority).map(Some);
    }
    if !options.only.is_empty() {
        let unknown: Vec<_> = options
            .only
            .iter()
            .filter(|n| !entries.iter().any(|e| &&e.name == n))
            .collect();
        if !unknown.is_empty() {
            let known: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
            return Err(format!(
                "no build entry named {unknown:?}; the flake declares {known:?}"
            ));
        }
        entries.retain(|e| options.only.contains(&e.name));
    }
    for entry in &entries {
        if entry.name.contains('/') || Name::new(&entry.name).is_err() {
            return Err(format!(
                "build entry {:?}: a name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
                entry.name
            ));
        }
    }

    fs::create_dir_all(&options.state).map_err(|e| format!("{}: {e}", options.state.display()))?;
    let state = options
        .state
        .canonicalize()
        .map_err(|e| format!("{}: {e}", options.state.display()))?;
    let ignore = state.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n").map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    let store = DirectoryStore::new(&state);
    let run = run_id(SystemTime::now());
    let run_dir = state.join("runs").join(&run);
    // Links holding what is built until it is pushed; removed when the run ends.
    let links = std::env::temp_dir().join(format!("provable-{run}")).join("build");
    fs::create_dir_all(&links).map_err(|e| format!("{}: {e}", links.display()))?;

    let mut outcomes = vec![];
    for (index, entry) in entries.iter().enumerate() {
        let started = Instant::now();
        let position = index as u32 + 1;
        let record_name = Name::new(format!("runs/{run}/steps/{position:02}_{}.json", entry.name))
            .map_err(|e| format!("build entry {:?}: {e}", entry.name))?;
        let record = one(nix, &cache, signing_key.as_deref(), &links, &run, position, entry);
        let bytes = record.encode().map_err(|e| format!("build {}: {e}", entry.name))?;
        store
            .create(&record_name, &bytes)
            .map_err(|e| format!("build {}: {e}", entry.name))?;
        outcomes.push(Outcome {
            name: entry.name.clone(),
            record,
            record_name,
            seconds: started.elapsed().as_secs_f64(),
        });
    }
    let _ = fs::remove_dir_all(links.parent().expect("provable-<run>/build"));

    let report = Report {
        run,
        run_dir,
        system: system.clone(),
        outcomes,
        interrupted: false,
        evaluated: None,
    };
    let revision_for_roots = revision.clone();
    let lock = match revision {
        None => LockOutcome::NotACommit { dirty_revision },
        Some(_) if !report.all_passed() || !options.only.is_empty() => LockOutcome::Incomplete,
        Some(commit) => write_lock(&store, &commit, &system, &source, &cache.url, &entries)?,
    };
    // The newest lock's outputs are held, replacing the previous lock's, so a garbage
    // collection leaves what the lock names.
    let held = match (&lock, &options.roots, &revision_for_roots) {
        (LockOutcome::Written(_) | LockOutcome::Confirmed(_), Some(cache_root), Some(commit)) => {
            let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
            let dir = crate::roots::lock_root(cache_root, &flake, &system);
            let outputs: Vec<String> = entries.iter().flat_map(|e| e.outputs.values().cloned()).collect();
            Some(crate::roots::hold(nix, &dir, "lock-", &format!("lock-{commit}"), &outputs).map(|()| dir))
        }
        _ => None,
    };
    Ok(BuildReport { report, lock, held })
}

/// Write the lock of `entries` for `commit` and `system`, or confirm the same one; another
/// lock already there is a conflict, never overwritten.
pub fn write_lock(
    store: &dyn Store,
    commit: &str,
    system: &str,
    source: &str,
    binary_cache: &str,
    entries: &[Entry],
) -> Result<LockOutcome, String> {
    let lock = Lock {
        commit: commit.into(),
        system: system.into(),
        source: source.into(),
        binary_cache: binary_cache.into(),
        entries: entries
            .iter()
            .map(|e| {
                let locked = LockedEntry {
                    drv: e.drv.clone(),
                    outputs: e.outputs.clone(),
                };
                (e.name.clone(), locked)
            })
            .collect(),
    };
    let name = Name::new(format!("locks/{commit}/{system}.json")).map_err(|e| e.to_string())?;
    match provable_records::create(store, &name, &lock) {
        Ok(Created::New) => Ok(LockOutcome::Written(name)),
        Ok(Created::Confirmed) => Ok(LockOutcome::Confirmed(name)),
        Err(provable_records::Error::Conflict { .. }) => Ok(LockOutcome::Conflict(format!(
            "{name} already holds another lock for commit {commit}: the same commit evaluated to other paths"
        ))),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

fn one(
    nix: &dyn Nix,
    cache: &BinaryCache,
    signing_key: Option<&Path>,
    links: &Path,
    run: &str,
    position: u32,
    entry: &Entry,
) -> StepRecord {
    let mut record = StepRecord {
        run: run.into(),
        position,
        step: entry.name.clone(),
        attempt: 1,
        kind: Kind::Build,
        acts_as: ActsAs::Nobody,
        state: State::Failed,
        cause: None,
        // A build's key is its derivation: Nix names its outputs by it.
        key: Some(entry.drv.clone()),
        reused_from: None,
        output: Default::default(),
        processes: vec![],
        trust: vec![],
        started: Some(timestamp(SystemTime::now())),
        ended: None,
    };
    record.output.insert("drv".into(), entry.drv.clone().into());
    record.output.insert("outputs".into(), json!(entry.outputs));
    record.output.insert("binary_cache".into(), cache.url.clone().into());
    let finish = |mut record: StepRecord, state: State, cause| {
        record.state = state;
        record.cause = cause;
        record.ended = Some(timestamp(SystemTime::now()));
        record
    };
    let name = &entry.name;

    if entry.drv != entry.drv_without_revision {
        let summary = format!(
            "{name} reads the flake's revision or time, so every commit would rebuild it; \
             take what needs the commit from the lock instead"
        );
        let details = json!({ "drv": entry.drv, "drv_with_another_revision": entry.drv_without_revision });
        return finish(record, State::Failed, cause("reads_revision", summary, details, vec![]));
    }
    if let Some(reads) = &cache.reads {
        record.trust.push(reads.used());
    }
    let outputs: Vec<String> = entry.outputs.values().cloned().collect();

    // Present and signed: the cache's answer is the verdict, and nothing is built.
    let missing = match nix.cache_missing(&cache.url, &outputs, cache.reads.as_ref()) {
        Ok(missing) => missing,
        Err(error) => {
            let summary = format!("the binary cache {} could not be asked for {name}", cache.url);
            return finish(
                record,
                State::Failed,
                cause("cache_unreadable", summary, json!({ "error": error }), vec![]),
            );
        }
    };
    if missing.is_empty() {
        match nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref()) {
            Ok(()) => {
                record.output.insert("read_back".into(), "verified".into());
                // What a reused build stands on is the cache that holds it, signed.
                record.reused_from = Some(cache.url.clone());
                return finish(record, State::Reused, None);
            }
            // Present but not wholly there or not signed as declared: push it again.
            Err(error) => {
                record.output.insert("read_back_before_push".into(), error.into());
            }
        }
    } else {
        record.output.insert("missing".into(), json!(missing));
    }

    let signs = match &cache.signs {
        Ok(signs) => signs.as_ref(),
        Err(refusal) => {
            let summary = format!("{name} is not in the binary cache, and this machine may not sign it");
            return finish(
                record,
                State::Failed,
                cause("no_authority", summary, json!({ "refusal": refusal }), vec![]),
            );
        }
    };
    let Some(key) = signing_key.or(signs.map(|signs| signs.file.as_path())) else {
        let summary = format!(
            "{name} is not in the binary cache, and no key was given to sign it: --signing-key, or the flake's signAuthority"
        );
        return finish(
            record,
            State::Failed,
            cause("no_signing_key", summary, json!({}), vec![]),
        );
    };
    if let Some(signs) = signs {
        // What it signs with is said too: which records stand on which algorithm is then
        // answered from the records.
        record.trust.push(format!("{}, signing with ed25519", signs.used()));
    }
    let installables = vec![format!("{}^*", entry.drv)];
    match nix.build(&installables, &links.join(name)) {
        // Which machine built each derivation, and what was fetched instead.
        Ok(log) => {
            record.output.insert("built".into(), json!(log.built));
            record.output.insert("substituted".into(), json!(log.substituted));
        }
        Err(error) => {
            let summary = format!("{name} could not be built");
            return finish(
                record,
                State::Failed,
                cause("build_failed", summary, json!({ "error": error }), vec![]),
            );
        }
    }
    let writes = match &cache.writes {
        Ok(writes) => writes.as_ref(),
        Err(refusal) => {
            let summary = format!("{name} is not in the binary cache, and this machine may not push it");
            return finish(
                record,
                State::Failed,
                cause("no_authority", summary, json!({ "refusal": refusal }), vec![]),
            );
        }
    };
    if let Some(writes) = writes {
        record.trust.push(writes.used());
    }
    if let Err(error) = nix.push(&cache.url, key, &outputs, writes) {
        let summary = format!("{name} could not be pushed to {}", cache.url);
        return finish(
            record,
            State::Failed,
            cause("push_failed", summary, json!({ "error": error }), vec![]),
        );
    }
    record.output.insert("pushed".into(), true.into());
    if let Err(first) = nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref()) {
        // A push writes only what the cache lacks. A path of the closure that another
        // writer put there has that writer's signatures, not this key's: this key signs
        // the closure where it lies, and it is read back once more.
        let signed = nix.sign(&cache.url, key, &outputs, writes);
        record
            .output
            .insert("read_back_after_push".into(), first.clone().into());
        let again = signed
            .clone()
            .and_then(|()| nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref()));
        if let Err(error) = again {
            let summary = format!(
                "{name} was pushed to {} but could not be read back, also after signing what the cache already held of it",
                cache.url
            );
            let details = json!({ "error": error, "before_signing": first, "signing": signed.err() });
            return finish(
                record,
                State::Failed,
                cause("read_back_failed", summary, details, vec![]),
            );
        }
        record.output.insert("signed_in_place".into(), true.into());
    }
    record.output.insert("read_back".into(), "verified".into());
    finish(record, State::Succeeded, None)
}
