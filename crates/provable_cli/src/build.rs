//! `provable prove --builds`: the flake's declared build entries, built from content alone, pushed to
//! its binary cache and read back, with a lock when the snapshot is exactly a commit.
//!
//! An entry's output paths are its key and the binary cache is where its evidence lives: an
//! entry whose outputs the cache already holds, signed, is `Reused` with nothing built.
//! Otherwise it is built, pushed with the signing key and read back once. An entry that
//! reads the flake's revision or time (its derivation differs when the same source is given
//! another) is refused, so a commit that changes nothing rebuilds nothing.

use crate::binary_cache::{BinaryCache, CacheOverride};
use crate::nix::Nix;
use crate::phases::Phases;
use crate::report::{Outcome, Report};
use crate::step::Ended;
use provable_judgement::declared::{Builds, Entry};
use provable_records::{Created, DirectoryStore, Name, Schema, Store};
use provable_steps::runs::{OfAttempt, RunRecord};
use provable_steps::{ActsAs, Kind, State, StepRecord, timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub commit: String,
    pub system: String,
    /// The source's store path, which the commit's tree is.
    pub source: String,
    /// The cache the entries were first held in, as that run named it. It is no part of what
    /// is locked: another run may name the same cache otherwise, or use another.
    pub binary_cache: String,
    pub entries: BTreeMap<String, LockedEntry>,
}

impl Lock {
    /// What is locked, each fact by its name: all the lock holds but its cache.
    fn locked(&self) -> Vec<(String, &str)> {
        let mut facts = vec![
            ("commit".to_owned(), self.commit.as_str()),
            ("system".to_owned(), self.system.as_str()),
            ("source".to_owned(), self.source.as_str()),
        ];
        for (name, entry) in &self.entries {
            facts.push((format!("derivation of {name}"), &entry.drv));
            let outputs = entry.outputs.iter();
            facts.extend(outputs.map(|(output, path)| (format!("output {output} of {name}"), path.as_str())));
        }
        facts
    }

    /// The first fact that is not the same in `there`, the lock already recorded.
    fn differs(&self, there: &Lock) -> Option<String> {
        let (now, before) = (self.locked(), there.locked());
        let of = |facts: &[(String, &str)], name: &str| {
            let found = facts.iter().find(|(named, _)| named == name);
            found.map_or("absent".to_owned(), |(_, fact)| (*fact).to_owned())
        };
        let mut names = before.iter().chain(&now).map(|(name, _)| name);
        let name = names.find(|name| of(&now, name) != of(&before, name))?;
        Some(format!(
            "the {name} is {} there and {} now",
            of(&before, name),
            of(&now, name)
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    build_for(nix, options, None)
}

/// [`build`], as a part of `attempt`, when it is of one.
pub fn build_for(nix: &dyn Nix, options: &BuildOptions, attempt: Option<&OfAttempt>) -> Result<BuildReport, String> {
    // The run says that it began before it evaluates the flake, as a check's does: what a
    // build takes is counted from what was asked for.
    let (state, going) = provable_observation::sample::begin_as(&options.state, "build", attempt)?;
    let built = build_begun(nix, options, &state, going.run.id.clone());
    going.end(&built);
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
        entries,
    } = nix.builds(&reference, &system)?;
    // A snapshot's commit is a way of handing Nix a tree, not a commit anyone made.
    let (revision, dirty_revision) = match &subject {
        Some(snapshot) if !snapshot.is_commit() => (None, Some(snapshot.said())),
        _ => (revision, dirty_revision),
    };
    let applied = options.cache.apply(binary_cache)?;
    let mut cache = applied.cache;
    // The key that signs what is pushed is the flake's signing authority, as this machine has
    // it (sealed, kept by a vault, or in a file): had for this run and gone with it. A key is
    // never given another way, so each signature has a name and a route.
    if let Some(authority) = &applied.sign_authority {
        cache.signs = options.cache.acquire(authority).map(Some);
    }
    let entries = asked_for(entries, &options.only)?;
    let evaluated = evaluation.elapsed().as_secs_f64();
    let store = DirectoryStore::new(state);

    // The run says what it is before any step, as a check's does, so a reader finds it
    // while it runs (`provable sample`): an entry's step is read as a check's is.
    let names = entries.iter().map(|entry| entry.name.clone()).collect();
    RunRecord::begin(&store, &run, SystemTime::now(), "build", names, subject.as_ref())?;

    let run_dir = state.join("runs").join(&run);
    // Links holding what is built until it is pushed; removed when the run ends.
    let links = std::env::temp_dir().join(format!("provable-{run}")).join("build");
    fs::create_dir_all(&links).map_err(|e| format!("{}: {e}", links.display()))?;
    let waited = held.as_ref().and_then(|store| store.waited);
    let mut outcomes = vec![];
    for (index, entry) in entries.iter().enumerate() {
        let making = Making {
            nix,
            cache: &cache,
            links: &links,
            run_dir: &run_dir,
            run: &run,
            machine: options.roots.as_deref(),
            entry,
            outputs: entry.outputs.values().cloned().collect(),
        };
        outcomes.push(making.recorded(&store, index as u32 + 1, evaluated, waited)?);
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
    let lock = match &revision {
        None => LockOutcome::NotACommit { dirty_revision },
        Some(_) if !report.all_passed() || !options.only.is_empty() => LockOutcome::Incomplete,
        Some(commit) => write_lock(&store, commit, &system, &source, &cache.url, &entries)?,
    };
    // The newest lock's outputs are held, replacing the previous lock's, so a garbage
    // collection leaves what the lock names.
    let held = match (&lock, &options.roots, &revision) {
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

/// The entries of `only`, or all of them when it names none, each with a name a record can
/// have.
fn asked_for(mut entries: Vec<Entry>, only: &[String]) -> Result<Vec<Entry>, String> {
    let known: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
    let unknown: Vec<_> = only.iter().filter(|name| !known.contains(&name.as_str())).collect();
    if !unknown.is_empty() {
        return Err(format!(
            "no build entry named {unknown:?}; the flake declares {known:?}"
        ));
    }
    entries.retain(|entry| only.is_empty() || only.contains(&entry.name));
    let unnamed = |entry: &&Entry| entry.name.contains('/') || Name::new(&entry.name).is_err();
    match entries.iter().find(unnamed) {
        Some(entry) => Err(format!(
            "build entry {:?}: a name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
            entry.name
        )),
        None => Ok(entries),
    }
}

impl Making<'_> {
    /// Take the entry's step, the run's `position`th, and record it: with where its time went,
    /// whatever became of it, and the run's own before any step.
    fn recorded(
        &self,
        store: &DirectoryStore,
        position: u32,
        evaluated: f64,
        waited: Option<f64>,
    ) -> Result<Outcome, String> {
        let started = Instant::now();
        let name = &self.entry.name;
        let wrong = |error: String| format!("build {name}: {error}");
        let record_name = Name::new(format!("runs/{}/steps/{position:02}_{name}.json", self.run))
            .map_err(|e| wrong(e.to_string()))?;
        let said = |event: serde_json::Value| {
            let _ = crate::events::say(self.run_dir, name, event);
        };
        said(json!({ "kind": "step", "check": name, "phase": "started" }));
        let mut phases = Phases::default();
        let mut record = self.step(position, &mut phases);
        record.observe("phases", json!(&phases));
        record.observe("evaluation_seconds", evaluated);
        if let Some(seconds) = waited {
            record.observe("waited_for_collection_seconds", seconds);
        }
        // The step's end, among its events before its record, as a check's.
        said(json!({
            "kind": "step",
            "check": name,
            "phase": "ended",
            "state": record.state,
            "seconds": started.elapsed().as_secs_f64(),
        }));
        let bytes = record.encode().map_err(|e| wrong(e.to_string()))?;
        store.create(&record_name, &bytes).map_err(|e| wrong(e.to_string()))?;
        Ok(Outcome {
            name: name.clone(),
            record,
            record_name,
            seconds: started.elapsed().as_secs_f64(),
        })
    }
}

/// Write the lock of `entries` for `commit` and `system`, or confirm one of the same paths;
/// one of other paths already there is a conflict, never overwritten.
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
        Err(provable_records::Error::Conflict { .. }) => {
            let there: Lock = provable_records::read(store, &name)
                .map_err(|error| format!("{name}: {error}"))?
                .ok_or_else(|| format!("{name} was there a moment ago and is gone"))?;
            Ok(match lock.differs(&there) {
                None => LockOutcome::Confirmed(name),
                Some(how) => {
                    LockOutcome::Conflict(format!("{name} already holds another lock for commit {commit}: {how}"))
                }
            })
        }
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// An entry to have in the binary cache: there already, or built, pushed and read back.
struct Making<'a> {
    nix: &'a dyn Nix,
    cache: &'a BinaryCache,
    links: &'a Path,
    run_dir: &'a Path,
    run: &'a str,
    /// The cache folder whose machine lock a build holds shared while Nix builds, so that an
    /// exclusive check elsewhere does not run beside it; none where no cache folder is given.
    machine: Option<&'a Path>,
    entry: &'a Entry,
    outputs: Vec<String>,
}

impl Making<'_> {
    /// The entry's step. `phases` is told how long each part takes, by the names a check's
    /// have where they are the same thing: `command` is Nix building, and `exclusive` the
    /// wait for the machine.
    fn step(&self, position: u32, phases: &mut Phases) -> StepRecord {
        let entry = self.entry;
        let mut record = StepRecord {
            run: self.run.into(),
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
        record.observe("drv", entry.drv.clone());
        record.observe("outputs", json!(entry.outputs));
        record.observe("binary_cache", self.cache.url.clone());
        match self.make(&mut record, phases) {
            Ok(state) => record.state = state,
            Err(ended) => (record.state, record.cause) = (ended.state, ended.cause),
        }
        record.ended = Some(timestamp(SystemTime::now()));
        record
    }

    fn make(&self, record: &mut StepRecord, phases: &mut Phases) -> Result<State, Ended> {
        let (name, entry) = (&self.entry.name, self.entry);
        if entry.drv != entry.drv_without_revision {
            let summary = format!(
                "{name} reads the flake's revision or time, so every commit would rebuild it; \
                 take what needs the commit from the lock instead"
            );
            let details = json!({ "drv": entry.drv, "drv_with_another_revision": entry.drv_without_revision });
            return Err(Ended::failed("reads_revision", summary, details));
        }
        if let Some(reads) = &self.cache.reads {
            record.trust.push(reads.used());
        }
        if self.is_there(record, phases)? {
            return Ok(State::Reused);
        }
        let may_not = |what: &str, refusal: &String| {
            let summary = format!("{name} is not in the binary cache, and this machine may not {what} it");
            Ended::failed("no_authority", summary, json!({ "refusal": refusal }))
        };
        let signs = self.cache.signs.as_ref().map_err(|refusal| may_not("sign", refusal))?;
        let signs = signs.as_ref().ok_or_else(|| {
            let summary = format!(
                "{name} is not in the binary cache, and nothing signs it: the flake names no provable.binaryCache.signAuthority, the authority whose key this machine would sign with"
            );
            Ended::failed("no_signing_key", summary, json!({}))
        })?;
        // What it signs with is said too: which records stand on which algorithm is then
        // answered from the records.
        record.trust.push(format!("{}, signing with ed25519", signs.used()));
        self.build(record, phases)?;
        let writes = self.cache.writes.as_ref().map_err(|refusal| may_not("push", refusal))?;
        if let Some(writes) = writes {
            record.trust.push(writes.used());
        }
        self.push(&signs.file, writes.as_ref(), record, phases)?;
        Ok(State::Succeeded)
    }

    /// Say what became of a part, among the step's events as it happens.
    fn say(&self, phase: &str, more: Value) {
        let mut event = json!({ "kind": "build", "entry": self.entry.name, "phase": phase });
        if let (Some(event), Some(more)) = (event.as_object_mut(), more.as_object()) {
            event.extend(more.clone());
        }
        let _ = crate::events::say(self.run_dir, &self.entry.name, event);
    }

    /// Whether the cache's copy is wholly there and signed as declared.
    fn read_back(&self, phases: &mut Phases) -> Result<(), String> {
        let (nix, cache) = (self.nix, self.cache);
        phases.time("read_back", || {
            nix.read_back(&cache.url, &cache.public_keys, &self.outputs, cache.reads.as_ref())
        })
    }

    /// Whether the cache has it, present and signed: the cache's answer is the evidence, and
    /// nothing is built.
    fn is_there(&self, record: &mut StepRecord, phases: &mut Phases) -> Result<bool, Ended> {
        let (name, cache) = (&self.entry.name, self.cache);
        let asked = phases.time("ask_cache", || {
            self.nix.cache_missing(&cache.url, &self.outputs, cache.reads.as_ref())
        });
        let missing = asked.map_err(|error| {
            let summary = format!("the binary cache {} could not be asked for {name}", cache.url);
            Ended::failed("cache_unreadable", summary, json!({ "error": error }))
        })?;
        self.say(
            "cache_asked",
            json!({ "binary_cache": cache.url, "missing": missing.len() }),
        );
        if !missing.is_empty() {
            record.observe("missing", json!(missing));
            return Ok(false);
        }
        // Present but not wholly there or not signed as declared: push it again.
        if let Err(error) = self.read_back(phases) {
            record.observe("read_back_before_push", error);
            return Ok(false);
        }
        record.observe("read_back", "verified");
        // What a reused build stands on is the cache that holds it, signed.
        record.reused_from = Some(cache.url.clone());
        // Nothing is built in this run: said at once, as a reused check says it.
        let reused = json!({ "kind": "reused", "check": name, "from": cache.url });
        let _ = crate::events::say(self.run_dir, name, reused);
        Ok(true)
    }

    fn build(&self, record: &mut StepRecord, phases: &mut Phases) -> Result<(), Ended> {
        let (nix, name) = (self.nix, &self.entry.name);
        let installables = vec![format!("{}^*", self.entry.drv)];
        // The step's log is what the builders print and what Nix says of the build, as it is
        // said; which derivation is built where, and what is fetched instead, are events.
        let log_path = crate::events::log(self.run_dir, name);
        let mut log = fs::create_dir_all(log_path.parent().expect("logs/<entry>.log"))
            .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&log_path))
            .ok();
        let mut building = |said: provable_observation::building::Building| match said {
            provable_observation::building::Building::Line(line) => {
                if let Some(log) = &mut log {
                    let _ = writeln!(log, "{line}");
                }
            }
            provable_observation::building::Building::Built(built) => {
                self.say("building", json!({ "drv": built.drv, "machine": built.machine }))
            }
            provable_observation::building::Building::Substituted(substituted) => self.say(
                "fetching",
                json!({ "path": substituted.path, "from": substituted.from }),
            ),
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
        // What the build would download is fetched before the machine is held: a fetch uses
        // the network and none of the machine, and an exclusive check must not wait for one. A
        // fetch that fails here is left to the build, which says why.
        let fetching = Instant::now();
        match phases.time("fetch", || nix.fetch_first(&installables)) {
            Ok(fetched) if !fetched.is_empty() => {
                let fetched = json!({ "derivations": fetched, "seconds": fetching.elapsed().as_secs_f64() });
                record.observe("fetched_first", fetched);
            }
            Ok(_) => {}
            Err(why) => record.observe("fetched_first", json!({ "not": why })),
        }
        let held = self.hold_machine(record, phases);
        let watching = crate::command::Quiet::watch(&log_path);
        let began = Instant::now();
        let built = phases.time("command", || {
            nix.build(&installables, &self.links.join(name), &mut building)
        });
        drop(held);
        // The longest Nix went without adding to the log: what a later build's silence is
        // compared with by a sample that waits.
        record.observe("quiet_seconds", watching.longest());
        process.ended = Some(timestamp(SystemTime::now()));
        process.exit_code = Some(if built.is_ok() { 0 } else { 1 });
        record.processes.push(process);
        self.say(
            "built",
            json!({ "ok": built.is_ok(), "seconds": began.elapsed().as_secs_f64() }),
        );
        let log = built.map_err(|error| {
            let summary = format!("{name} could not be built");
            Ended::failed("build_failed", summary, json!({ "error": error }))
        })?;
        // Which machine built each derivation, and what was fetched instead.
        record.observe("built", json!(log.built));
        record.observe("substituted", json!(log.substituted));
        Ok(())
    }

    /// The machine, held shared while Nix builds: an exclusive check waits for the build, and
    /// a build waits for an exclusive check.
    fn hold_machine(&self, record: &mut StepRecord, phases: &mut Phases) -> Option<crate::roots::Machine> {
        let root = self.machine?;
        let holder = format!("run {}, build {}", self.run, self.entry.name);
        match phases.time("exclusive", || crate::roots::machine(root, false, &holder, None)) {
            Ok(machine) => {
                if machine.waited.is_some() {
                    let waited = json!({
                        "exclusive": false,
                        "waited_seconds": machine.waited,
                        "waited_for": machine.waited_for,
                    });
                    record.observe("machine", waited);
                }
                Some(machine)
            }
            Err(crate::roots::ExclusiveError::Io(_, error)) => {
                record.observe("machine", json!({ "unheld": error.to_string() }));
                None
            }
            Err(_) => None,
        }
    }

    /// Push it, signed by `key`, and read it back.
    fn push(
        &self,
        key: &Path,
        writes: Option<&provable_trust::Acquired>,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<(), Ended> {
        let (nix, name, cache) = (self.nix, &self.entry.name, self.cache);
        let began = Instant::now();
        // An entry the flake says does not compress is written as it is: Nix compresses what
        // it pushes on one processor, and gigabytes that will not shrink take as long as any.
        let as_it_is = cache.uncompressed.contains(name);
        let to = match as_it_is {
            true => crate::binary_cache::uncompressed(&cache.url),
            false => cache.url.clone(),
        };
        let to = crate::binary_cache::in_parts(&to);
        let pushed = phases.time("push", || nix.push(&to, key, &self.outputs, writes));
        if let Err(error) = &pushed {
            // What Nix said of a push that failed is the step's log too: the log is where a
            // step's failure is read, and a push says nothing there otherwise.
            let log = crate::events::log(self.run_dir, name);
            if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(log) {
                let _ = writeln!(log, "push to {}: {error}", cache.url);
            }
        }
        self.say(
            "pushed",
            json!({
                "ok": pushed.is_ok(),
                "binary_cache": cache.url,
                "compressed": !as_it_is,
                "seconds": began.elapsed().as_secs_f64(),
            }),
        );
        pushed.map_err(|error| {
            let summary = format!("{name} could not be pushed to {}", cache.url);
            Ended::failed("push_failed", summary, json!({ "error": error }))
        })?;
        record.observe("pushed", true);
        if let Err(first) = self.read_back(phases) {
            // A push writes only what the cache lacks. A path of the closure that another
            // writer put there has that writer's signatures, not this key's: this key signs
            // the closure where it lies, and it is read back once more.
            let signed = phases.time("sign", || nix.sign(&cache.url, key, &self.outputs, writes));
            record.observe("read_back_after_push", first.clone());
            signed.clone().and_then(|()| self.read_back(phases)).map_err(|error| {
                let summary = format!(
                    "{name} was pushed to {} but could not be read back, also after signing what the cache already held of it",
                    cache.url
                );
                let details = json!({ "error": error, "before_signing": first, "signing": signed.err() });
                Ended::failed("read_back_failed", summary, details)
            })?;
            record.observe("signed_in_place", true);
        }
        record.observe("read_back", "verified");
        Ok(())
    }
}
