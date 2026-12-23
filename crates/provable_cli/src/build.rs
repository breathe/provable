//! `provable prove --builds`: the flake's declared build entries, built from content alone, pushed to
//! its binary cache and read back, with a lock when the snapshot is exactly a commit.
//!
//! An entry's output paths are its key and the binary cache is where its evidence lives: an
//! entry whose outputs the cache already holds, signed, is `Reused` with nothing built.
//! Otherwise it is built, pushed with the signing key and read back once. An entry that
//! reads the flake's revision or time (its derivation differs when the same source is given
//! another) is refused, so a commit that changes nothing rebuilds nothing.

use crate::check::{Outcome, Phases, Report, cause};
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
    /// The binary cache for this run, over the flake's.
    pub cache: CacheOverride,
    /// The cache folder whose `roots/` hold the newest lock's outputs from garbage
    /// collection; none held when unset.
    pub roots: Option<PathBuf>,
    /// What the build is of (docs/design.md, A run's subject): a lock is written only for a
    /// commit of the repository's history, never a snapshot.
    pub of: crate::subject::Of,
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
    // The run says that it began before it evaluates the flake, as a check's does: what a
    // build takes is counted from what was asked for.
    let (state, run) = crate::sample::begin_as(&options.state, "build")?;
    let built = build_begun(nix, options, &state, run.clone());
    if let Err(why) = &built {
        crate::sample::stopped(&state, &run, why);
    }
    crate::check::let_old_runs_go(&state);
    built
}

fn build_begun(nix: &dyn Nix, options: &BuildOptions, state: &Path, run: String) -> Result<BuildReport, String> {
    // The store, held shared from the evaluation until the lock's outputs are held, where
    // they are: no collection runs meanwhile.
    let held = options.roots.as_deref().and_then(|cache| {
        crate::check::held_store(
            nix.store(),
            cache,
            &format!("build in {}", crate::roots::named(&options.flake)),
        )
    });
    let evaluation = Instant::now();
    let system = nix.system()?;
    // What the build is of, taken once: it is evaluated as that commit, and only a commit
    // of the repository's history may have a lock (docs/design.md, A run's subject).
    let subject = nix.subject(&options.flake, &options.of)?;
    let reference = match &subject {
        Some(subject) => subject.reference.clone(),
        None => nix.resolve(&options.flake)?.reference,
    };
    let Builds {
        source,
        revision,
        dirty_revision,
        binary_cache,
        mut entries,
    } = nix.builds(&reference, &system)?;
    // A snapshot's commit is a way of handing Nix a tree, not a commit anyone made.
    let (revision, dirty_revision) = match &subject {
        Some(snapshot) if !snapshot.is_commit() => (None, Some(snapshot.said())),
        _ => (revision, dirty_revision),
    };
    let applied = options.cache.apply(binary_cache, nix)?;
    let mut cache = applied.cache;
    // The key that signs what is pushed is the flake's signing authority, as this machine has
    // it (sealed, kept by a vault, or in a file): had for this run and gone with it. A key is
    // never given another way, so each signature has a name and a route.
    if let Some(authority) = &applied.sign_authority {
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

    let evaluated = evaluation.elapsed().as_secs_f64();
    let store = DirectoryStore::new(state);
    let run_dir = state.join("runs").join(&run);
    // Links holding what is built until it is pushed; removed when the run ends.
    let links = std::env::temp_dir().join(format!("provable-{run}")).join("build");
    fs::create_dir_all(&links).map_err(|e| format!("{}: {e}", links.display()))?;

    // The run says what it is before any step, as a check's does, so a reader finds it
    // while it runs (`provable sample`): an entry's step is read as a check's is.
    let begun = provable_steps::runs::RunRecord {
        run: run.clone(),
        pid: std::process::id(),
        started: timestamp(SystemTime::now()),
        command: "build".into(),
        checks: entries.iter().map(|entry| entry.name.clone()).collect(),
        subject: subject.clone(),
    };
    let begun_name = Name::new(format!("runs/{run}/run.json")).map_err(|e| e.to_string())?;
    provable_records::create(&store, &begun_name, &begun).map_err(|e| format!("{begun_name}: {e}"))?;

    let mut outcomes = vec![];
    for (index, entry) in entries.iter().enumerate() {
        let started = Instant::now();
        let position = index as u32 + 1;
        let record_name = Name::new(format!("runs/{run}/steps/{position:02}_{}.json", entry.name))
            .map_err(|e| format!("build entry {:?}: {e}", entry.name))?;
        let said = |event: serde_json::Value| {
            let _ = crate::events::say(&run_dir, &entry.name, event);
        };
        said(json!({ "kind": "step", "check": entry.name, "phase": "started" }));
        let mut phases = Phases::default();
        let machine = options.roots.as_deref();
        let mut record = one(nix, &cache, &links, &run_dir, position, entry, machine, &mut phases);
        // Where its time went, whatever became of it, and the run's own before any step.
        record
            .output
            .insert("phases".into(), serde_json::to_value(&phases).expect("plain data"));
        record.output.insert("evaluation_seconds".into(), evaluated.into());
        if let Some(seconds) = held.as_ref().and_then(|store| store.waited) {
            record
                .output
                .insert("waited_for_collection_seconds".into(), seconds.into());
        }
        // The step's end, among its events before its record, as a check's.
        said(json!({
            "kind": "step",
            "check": entry.name,
            "phase": "ended",
            "state": record.state,
            "seconds": started.elapsed().as_secs_f64(),
        }));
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
        evaluated: Some(evaluated),
        rechecked: None,
        claims: None,
        subject,
        left_out: vec![],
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

/// `machine` is the cache folder whose machine lock a build holds shared while Nix builds,
/// so that an exclusive check elsewhere does not run beside it; none where no cache folder is
/// given. `phases` is told how long each part takes, by the names a check's have where they
/// are the same thing: `command` is Nix building, and `exclusive` the wait for the machine.
#[allow(clippy::too_many_arguments)]
fn one(
    nix: &dyn Nix,
    cache: &BinaryCache,
    links: &Path,
    run_dir: &Path,
    position: u32,
    entry: &Entry,
    machine: Option<&Path>,
    phases: &mut Phases,
) -> StepRecord {
    let run = run_dir.file_name().and_then(|run| run.to_str()).unwrap_or_default();
    // What became of each part, among the step's events as it happens.
    let part = |phase: &str, more: serde_json::Value| {
        let mut event = json!({ "kind": "build", "entry": entry.name, "phase": phase });
        if let (Some(event), Some(more)) = (event.as_object_mut(), more.as_object()) {
            event.extend(more.clone());
        }
        let _ = crate::events::say(run_dir, &entry.name, event);
    };
    let mut record = StepRecord {
        run: run.into(),
        position,
        step: entry.name.clone(),
        attempt: 1,
        kind: Kind::Computation,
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

    // Present and signed: the cache's answer is the evidence, and nothing is built.
    let asked = phases.time("ask_cache", || {
        nix.cache_missing(&cache.url, &outputs, cache.reads.as_ref())
    });
    let missing = match asked {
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
    part(
        "cache_asked",
        json!({ "binary_cache": cache.url, "missing": missing.len() }),
    );
    if missing.is_empty() {
        let read = phases.time("read_back", || {
            nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref())
        });
        match read {
            Ok(()) => {
                record.output.insert("read_back".into(), "verified".into());
                // What a reused build stands on is the cache that holds it, signed.
                record.reused_from = Some(cache.url.clone());
                // Nothing is built in this run: said at once, as a reused check says it.
                let _ = crate::events::say(
                    run_dir,
                    name,
                    json!({ "kind": "reused", "check": name, "from": cache.url }),
                );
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
    let Some(key) = signs.map(|signs| signs.file.as_path()) else {
        let summary = format!(
            "{name} is not in the binary cache, and nothing signs it: the flake names no provable.binaryCache.signAuthority, the authority whose key this machine would sign with"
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
    // The step's log is what the builders print and what Nix says of the build, as it is
    // said; which derivation is built where, and what is fetched instead, are events.
    let log_path = crate::events::log(run_dir, name);
    let mut log = fs::create_dir_all(log_path.parent().expect("logs/<entry>.log"))
        .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&log_path))
        .ok();
    let mut building = |said: crate::nix::Building| {
        use std::io::Write as _;
        match said {
            crate::nix::Building::Line(line) => {
                if let Some(log) = &mut log {
                    let _ = writeln!(log, "{line}");
                }
            }
            crate::nix::Building::Built(built) => {
                part("building", json!({ "drv": built.drv, "machine": built.machine }))
            }
            crate::nix::Building::Substituted(substituted) => part(
                "fetching",
                json!({ "path": substituted.path, "from": substituted.from }),
            ),
        }
    };
    let mut process = provable_steps::Process {
        program: "nix".into(),
        arguments: ["build".to_owned()].into_iter().chain(installables.clone()).collect(),
        directory: String::new(),
        started: timestamp(SystemTime::now()),
        ended: None,
        exit_code: None,
        signal: None,
        logs: vec![log_path.display().to_string()],
    };
    // What the build would download is fetched before the machine is held: a fetch uses the
    // network and none of the machine, and an exclusive check must not wait for one. A fetch
    // that fails here is left to the build, which says why.
    let fetching = Instant::now();
    match phases.time("fetch", || nix.fetch_first(&installables)) {
        Ok(fetched) if !fetched.is_empty() => {
            record.output.insert(
                "fetched_first".into(),
                json!({ "derivations": fetched, "seconds": fetching.elapsed().as_secs_f64() }),
            );
        }
        Ok(_) => {}
        Err(why) => {
            record.output.insert("fetched_first".into(), json!({ "not": why }));
        }
    }
    // The machine, held shared while Nix builds: an exclusive check waits for the build, and a
    // build waits for an exclusive check.
    let held = machine.map(|root| {
        let holder = format!("run {run}, build {name}");
        phases.time("exclusive", || crate::roots::machine(root, false, &holder, None))
    });
    match &held {
        Some(Ok(machine)) if machine.waited.is_some() => {
            record.output.insert(
                "machine".into(),
                json!({ "exclusive": false, "waited_seconds": machine.waited, "waited_for": machine.waited_for }),
            );
        }
        Some(Err(crate::roots::ExclusiveError::Io(_, error))) => {
            record
                .output
                .insert("machine".into(), json!({ "unheld": error.to_string() }));
        }
        _ => {}
    }
    let watching = crate::check::Quiet::watch(&log_path);
    let began = Instant::now();
    let built = phases.time("command", || nix.build(&installables, &links.join(name), &mut building));
    drop(held);
    // The longest Nix went without adding to the log: what a later build's silence is
    // compared with by a sample that waits.
    record.output.insert("quiet_seconds".into(), watching.longest().into());
    process.ended = Some(timestamp(SystemTime::now()));
    process.exit_code = Some(if built.is_ok() { 0 } else { 1 });
    record.processes.push(process);
    part(
        "built",
        json!({ "ok": built.is_ok(), "seconds": began.elapsed().as_secs_f64() }),
    );
    match built {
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
    let began = Instant::now();
    // An entry the flake says does not compress is written as it is: Nix compresses what
    // it pushes on one processor, and gigabytes that will not shrink take as long as any.
    let as_it_is = cache.uncompressed.iter().any(|entry| entry == name);
    let to = match as_it_is {
        true => crate::nix::uncompressed(&cache.url),
        false => cache.url.clone(),
    };
    let to = crate::nix::in_parts(&to);
    let pushed = phases.time("push", || nix.push(&to, key, &outputs, writes));
    if let Err(error) = &pushed {
        // What Nix said of a push that failed is the step's log too: the log is where a
        // step's failure is read, and a push says nothing there otherwise.
        use std::io::Write as _;
        if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(log, "push to {}: {error}", cache.url);
        }
    }
    part(
        "pushed",
        json!({
            "ok": pushed.is_ok(),
            "binary_cache": cache.url,
            "compressed": !as_it_is,
            "seconds": began.elapsed().as_secs_f64(),
        }),
    );
    if let Err(error) = pushed {
        let summary = format!("{name} could not be pushed to {}", cache.url);
        return finish(
            record,
            State::Failed,
            cause("push_failed", summary, json!({ "error": error }), vec![]),
        );
    }
    record.output.insert("pushed".into(), true.into());
    let read = phases.time("read_back", || {
        nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref())
    });
    if let Err(first) = read {
        // A push writes only what the cache lacks. A path of the closure that another
        // writer put there has that writer's signatures, not this key's: this key signs
        // the closure where it lies, and it is read back once more.
        let signed = phases.time("sign", || nix.sign(&cache.url, key, &outputs, writes));
        record
            .output
            .insert("read_back_after_push".into(), first.clone().into());
        let again = signed.clone().and_then(|()| {
            phases.time("read_back", || {
                nix.read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref())
            })
        });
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
