//! `provable check`: run a flake's declared checks, each as one recorded step, reusing a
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
//! later hit holds those outputs again; when the store no longer has them, the check runs
//! to make them.
//!
//! A check that declares `consumes` reads other checks' outputs: it runs after them, each
//! variable set to the store path of the outputs it names, and those paths are part of its
//! key. A producer that ran again and made the same outputs leaves the consumer's pass
//! standing.

use crate::cache::{CacheConfig, Slot, evict, sync_tree};
use crate::nix::{Nix, Spec};
use crate::roots::{self, OutputsError, check_root, expire, hold_outputs, mark_used, outputs_root};
use crate::shell::{ShellEnv, ShellError};
use provable_records::{DirectoryStore, Name, Store};
use provable_steps::{ActsAs, Cause, Kind, Process, State, StepRecord, timestamp};
use provable_supervise::{Limits, Reason, Supervision};
use provable_verdict::{
    Consumed, KeyInputs, Manifest, Outputs, Pass, Reuse, Source, compare, explain, find_pass, pass_name, read_manifest,
    record_manifest, record_pass,
};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The runner contract, part of every check's key. Raise it when something a check can
/// observe changes: its environment, its working directory, how its program is found. A
/// pass made under another contract is then not reused.
pub const RUNNER: u32 = 1;

pub struct Options {
    pub flake: PathBuf,
    /// Where verdicts and runs are kept; `<flake>/.provable` by default.
    pub state: PathBuf,
    /// Only these checks; all when empty.
    pub only: Vec<String>,
    /// Where checks that declare caches keep them.
    pub cache: CacheConfig,
    /// Raised to stop the running check and start no other.
    pub interrupted: Arc<AtomicBool>,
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
}

impl Report {
    pub fn all_passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.record.state.is_success())
    }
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
    let evaluation = Instant::now();
    let system = nix.system()?;
    let mut specs = nix.checks(&options.flake, &system)?;
    // The commit the flake is at, read just after the evaluation: evidence for explain, never
    // part of a key.
    let resolved = nix.resolve(&options.flake)?;
    let source = resolved.head.map(|revision| Source {
        revision,
        dirty: resolved.dirty,
    });
    let provable = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("provable's own executable cannot be named: {e}"))?
        .display()
        .to_string();
    let evaluated = evaluation.elapsed().as_secs_f64();
    // Roots are named by the flake's absolute path, so a relative --flake names the same ones.
    let flake_dir = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    if !options.only.is_empty() {
        let unknown: Vec<_> = options
            .only
            .iter()
            .filter(|n| !specs.iter().any(|s| &&s.name == n))
            .collect();
        if !unknown.is_empty() {
            let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
            return Err(format!("no check named {unknown:?}; the flake declares {known:?}"));
        }
        // A named check needs the outputs it consumes, so the checks that make them run
        // (or are reused) with it.
        let mut wanted: Vec<String> = options.only.clone();
        let mut next = 0;
        while let Some(name) = wanted.get(next).cloned() {
            for producer in specs
                .iter()
                .filter(|s| s.name == name)
                .flat_map(|s| s.consumes.values())
            {
                if !wanted.contains(producer) {
                    wanted.push(producer.clone());
                }
            }
            next += 1;
        }
        specs.retain(|s| wanted.contains(&s.name));
    }
    // Every check after the checks whose outputs it consumes.
    let specs: Vec<Spec> = order(&specs)?.into_iter().map(|index| specs[index].clone()).collect();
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

    fs::create_dir_all(&options.state).map_err(|e| format!("{}: {e}", options.state.display()))?;
    // Absolute, so every path a check is given (HOME, TMPDIR, its scratch folder) still
    // names the same place after the check changes directory.
    let state = options
        .state
        .canonicalize()
        .map_err(|e| format!("{}: {e}", options.state.display()))?;
    // The state directory is never anyone's source.
    let ignore = state.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n").map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    let store = DirectoryStore::new(&state);
    let run = run_id(SystemTime::now());
    let run_dir = state.join("runs").join(&run);

    // What each check that passed in this run made, for the checks that consume it.
    let mut made: BTreeMap<String, Made> = BTreeMap::new();
    let mut outcomes = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        let started = Instant::now();
        let position = index as u32 + 1;
        // The outputs this check consumes, or the first producer that has none to give.
        let consumed: Result<Vec<(String, Made)>, String> = spec
            .consumes
            .iter()
            .map(|(variable, producer)| match made.get(producer) {
                Some(made) => Ok((variable.clone(), made.clone())),
                None => Err(producer.clone()),
            })
            .collect();
        let record_name = Name::new(format!("runs/{run}/steps/{position:02}_{}.json", spec.name))
            .map_err(|e| format!("check {:?}: {e}", spec.name))?;
        let mut phases = Phases::default();
        let mut record = one(
            nix,
            &store,
            &options.cache,
            &options.interrupted,
            &check_root(&options.cache.root, &flake_dir, &spec.name),
            &run,
            &run_dir,
            &system,
            source.as_ref(),
            &provable,
            position,
            spec,
            consumed,
            &record_name,
            &mut phases,
        );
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
        record
            .output
            .insert("phases".into(), serde_json::to_value(&phases).expect("plain data"));
        // Once for the run, before any step; each step names it so a record read alone shows it.
        record.output.insert("evaluation_seconds".into(), evaluated.into());
        let bytes = record.encode().map_err(|e| format!("check {}: {e}", spec.name))?;
        store
            .create(&record_name, &bytes)
            .map_err(|e| format!("check {}: {e}", spec.name))?;
        outcomes.push(Outcome {
            name: spec.name.clone(),
            record,
            record_name,
            seconds: started.elapsed().as_secs_f64(),
        });
    }
    Ok(Report {
        run,
        run_dir,
        system,
        outcomes,
        interrupted: options.interrupted.load(Ordering::SeqCst),
        evaluated: Some(evaluated),
    })
}

#[allow(clippy::too_many_arguments)]
fn one(
    nix: &dyn Nix,
    store: &DirectoryStore,
    cache: &CacheConfig,
    interrupted: &AtomicBool,
    root: &Path,
    run: &str,
    run_dir: &Path,
    system: &str,
    source: Option<&Source>,
    provable: &str,
    position: u32,
    spec: &Spec,
    consumed: Result<Vec<(String, Made)>, String>,
    record_name: &Name,
    phases: &mut Phases,
) -> StepRecord {
    let mut record = StepRecord {
        run: run.into(),
        position,
        step: spec.name.clone(),
        attempt: 1,
        kind: Kind::Test,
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
    let consumed = match consumed {
        Ok(consumed) => consumed,
        Err(producer) => {
            let summary = format!(
                "{} did not start: {producer}, whose outputs it consumes, did not pass",
                spec.name
            );
            return finish(
                record,
                State::NotStarted,
                cause("producer_not_passed", summary, json!({ "producer": producer }), vec![]),
            );
        }
    };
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
    match expire(&cache.root, SystemTime::now()) {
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
    let key_inputs = key_inputs(spec, system, consumed.clone());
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

    let found = match find_pass(store, &key) {
        Ok(found) => found,
        Err(error) => {
            let summary = format!("the pass stored under {key} cannot be read: {error}");
            return finish(
                record,
                State::Failed,
                cause("verdicts_unreadable", summary, json!({}), vec![]),
            );
        }
    };
    phases.0.push(Phase {
        phase: "key",
        seconds: looked_up.elapsed().as_secs_f64(),
    });
    let said = |record: &mut StepRecord, reuse: &Reuse| {
        record
            .output
            .insert("reuse".into(), serde_json::to_value(reuse).expect("plain data"));
        record.output.insert("reuse_summary".into(), reuse.summary().into());
    };
    // A stored pass whose outputs the store no longer has: the check runs to make them.
    let mut remake: Option<(String, Outputs)> = None;
    if let Some(found) = found {
        let pass = pass_name(&key).to_string();
        // A pass with outputs stands in for the check only with its outputs held, since
        // they are what the check would have made.
        let gone = match &found.outputs {
            None => false,
            Some(outputs) => {
                let root = outputs_root(&cache.root, &spec.name, key.as_str());
                match phases.time("outputs", || hold_outputs(nix, &root, &outputs.path)) {
                    Ok(()) => {
                        record.output.insert("outputs".into(), outputs_held(outputs, &root));
                        false
                    }
                    Err(OutputsError::Gone) => true,
                    Err(OutputsError::Unrooted(error)) => {
                        let refused = outputs_unrooted(&spec.name, &outputs.path, &root, error);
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
            Some(outputs) if gone => remake = Some((pass, outputs)),
            _ => {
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

    // The check will run. Its inputs are built first, since they may be a derivation's
    // output; their manifest is what explain compares now and what the pass will record.
    if let Err(refused) = realise(nix, spec, phases) {
        return finish(
            record,
            State::Failed,
            cause(refused.code, refused.summary, refused.details, vec![]),
        );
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
        None => match phases.time("explain", || explain(store, &key_inputs, &manifest)) {
            Ok(reuse) => reuse,
            Err(error) => {
                let summary = format!("the stored passes of {} cannot be read: {error}", spec.name);
                return finish(
                    record,
                    State::Failed,
                    cause("verdicts_unreadable", summary, json!({}), vec![]),
                );
            }
        },
    };
    said(&mut record, &reuse);

    if let Some(shell) = &spec.shell {
        record.output.insert("shell".into(), shell.path.clone().into());
    }
    // Scratch space outside any source tree, so nothing the check runs finds the user's
    // repository by walking up from it. Kept when the check fails, removed when it passes.
    let scratch = std::env::temp_dir().join(format!("provable-{run}")).join(&spec.name);
    let prepared = match prepare(nix, spec, &spec.command, &consumed, &scratch, cache, root, phases) {
        Ok(prepared) => prepared,
        Err(refused) => {
            return finish(
                record,
                State::Failed,
                cause(refused.code, refused.summary, refused.details, vec![]),
            );
        }
    };
    let log_relative = format!("logs/{}.log", spec.name);
    let log_path = run_dir.join(&log_relative);
    let limits = Limits {
        timeout: spec.timeout.map(Duration::from_secs),
        ..Limits::default()
    };
    let (process, supervised) = phases.time("command", || launch(spec, &prepared, &log_path, limits, interrupted));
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
        match phases.time("evict", || evict(cache, &kept.slot.dir)) {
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
    let stopped = |code: &str, why: String| {
        let summary = format!("{} {why}; see {log_relative}", spec.name);
        let details = json!({
            "group": supervision.group,
            "signals": supervision.signals,
            "timeout": spec.timeout,
            "log_tail": tail(&log_path, 20),
            "scratch": scratch.display().to_string(),
        });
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
    if exit_code == Some(0) {
        // What the command left in its outputs folder goes to the store, held, before the
        // scratch folder that holds it is removed and before the pass that names it.
        let outputs = match &prepared.outputs {
            None => None,
            Some(folder) => {
                let root = outputs_root(&cache.root, &spec.name, key.as_str());
                match phases.time("outputs", || store_outputs(nix, store, &spec.name, folder, &root)) {
                    Ok(outputs) => {
                        let mut held = outputs_held(&outputs, &root);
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
    let summary = format!("{} ended with {ended}; see {log_relative}", spec.name);
    let details = json!({
        "exit_code": exit_code,
        "signal": signal,
        "log_tail": tail(&log_path, 20),
        "scratch": scratch.display().to_string(),
    });
    finish(
        record,
        State::Failed,
        cause("check_failed", summary, details, vec![log_relative]),
    )
}

/// What `spec`'s key binds on `system`, given the outputs it consumes.
pub fn key_inputs(spec: &Spec, system: &str, consumes: BTreeMap<String, Consumed>) -> KeyInputs {
    KeyInputs {
        check: spec.name.clone(),
        system: system.into(),
        command: spec.command.clone(),
        inputs: spec.inputs.clone(),
        shell: spec.shell.as_ref().map(|s| s.path.clone()),
        outputs: spec.outputs.clone(),
        consumes,
        runner: RUNNER,
    }
}

/// What a step record says of outputs it holds: their store path, their manifest and the
/// root folder that keeps them from collection.
fn outputs_held(outputs: &Outputs, root: &Path) -> serde_json::Value {
    json!({
        "path": outputs.path,
        "manifest": outputs.manifest,
        "root": root.display().to_string(),
    })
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
    store: &DirectoryStore,
    name: &str,
    folder: &Path,
    root: &Path,
) -> Result<Outputs, Refused> {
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
    hold_outputs(nix, root, &path).map_err(|error| {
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
    Ok(Outputs {
        path,
        manifest: manifest.to_string(),
    })
}

/// How outputs made now differ from the ones `pass` names: the earlier store path, and the
/// files that differ, from the two manifests.
fn differs(store: &DirectoryStore, pass: &str, earlier: &Outputs, now: &Outputs) -> serde_json::Value {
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
}

#[derive(Debug)]
pub struct Kept {
    pub slot: Slot,
    pub synced: crate::cache::Synced,
}

/// What a check may not name as a cache: what provable itself sets.
const RESERVED: &[&str] = &["HOME", "TMPDIR", "PATH", "NIX_BUILD_TOP"];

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

/// Build or substitute what `spec` names: its inputs and the programs of its command.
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
/// Each variable of `consumed` is set to the store path of those outputs.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    nix: &dyn Nix,
    spec: &Spec,
    command: &[String],
    consumed: &BTreeMap<String, Consumed>,
    scratch: &Path,
    cache: &CacheConfig,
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
    let shell = match &spec.shell {
        None => None,
        Some(shell) => {
            let json = phases
                .time("shell", || roots::rooted_dev_env(nix, shell, root))
                .map_err(|error| match error {
                    roots::DevEnvError::Unrooted(error) => refused(
                        "shell_unrooted",
                        format!(
                            "the shell of {name} could not be held from garbage collection under {}",
                            root.display()
                        ),
                        json!({ "error": error, "shell": shell.path, "root": root.display().to_string() }),
                    ),
                    roots::DevEnvError::Unreadable(error) => refused(
                        "shell_unreadable",
                        format!("the shell of {name} could not be read"),
                        json!({ "error": error, "shell": shell.path }),
                    ),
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
        fs::create_dir(&tmp)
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
                Slot::open(cache, spec.cache_slot.as_deref().unwrap_or(name), shell_path)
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
    // In the store, so read-only: a consumer cannot change what another consumer reads.
    for (variable, consumed) in consumed {
        environment.insert(variable.clone(), consumed.path.clone());
    }
    environment.insert("HOME".into(), scratch.display().to_string());
    environment.insert("TMPDIR".into(), tmp.display().to_string());
    // A shell's compiler wrappers expect the build folder `nix develop` provides (Linux's
    // gcc wrapper fails without it): the check's own temporary folder.
    if spec.shell.is_some() {
        environment.insert("NIX_BUILD_TOP".into(), tmp.display().to_string());
    }
    Ok(Prepared {
        program,
        arguments: arguments.to_vec(),
        environment,
        scratch: scratch.to_path_buf(),
        directory,
        kept,
        outputs,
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
) -> (Process, Result<Supervision, String>) {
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
    let result = (|| -> std::io::Result<Supervision> {
        fs::create_dir_all(log_path.parent().expect("logs/<name>.log"))?;
        let mut log = File::create(log_path)?;
        writeln!(log, "# provable check {}: {:?}", spec.name, spec.command)?;
        let mut command = Command::new(&prepared.program);
        command
            .args(&prepared.arguments)
            .current_dir(&prepared.directory)
            .env_clear()
            .envs(&prepared.environment)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        provable_supervise::run(command, limits, interrupted)
    })();
    process.ended = Some(timestamp(SystemTime::now()));
    match result {
        Ok(supervision) => {
            process.exit_code = supervision.status.and_then(|s| s.code());
            process.signal = supervision.status.and_then(|s| s.signal());
            (process, Ok(supervision))
        }
        Err(error) => (process, Err(error.to_string())),
    }
}

/// What a check that passed made, as the checks that consume it take it.
#[derive(Debug, Clone)]
struct Made {
    consumed: Consumed,
    /// The step record that passed or reused it, so a consumer's record leads to it.
    step: String,
}

/// The order `specs` run in: every check after the checks whose outputs it consumes, and by
/// name otherwise. An error names a check that consumes from no declared check, from a
/// check that declares no outputs, or from itself through any number of others.
pub fn order(specs: &[Spec]) -> Result<Vec<usize>, String> {
    for spec in specs {
        for producer in spec.consumes.values() {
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
                Some(_) => {}
            }
        }
    }
    let mut placed: Vec<usize> = vec![];
    while placed.len() < specs.len() {
        let ready = (0..specs.len()).find(|index| {
            !placed.contains(index)
                && specs[*index]
                    .consumes
                    .values()
                    .all(|producer| placed.iter().any(|p| &specs[*p].name == producer))
        });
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
        let whose = format!("{producer}, whose outputs {} consumes,", spec.name);
        let declared = specs
            .iter()
            .find(|s| &s.name == producer)
            .ok_or(format!("{whose} is not declared"))?;
        let theirs = consumed_from_passes(store, nix_store, specs, system, declared)?;
        let key = key_inputs(declared, system, theirs)
            .key(nix_store)
            .map_err(|error| format!("{whose} cannot be keyed: {error}"))?;
        let outputs = find_pass(store, &key)
            .map_err(|error| format!("the pass of {whose} cannot be read: {error}"))?
            .ok_or(format!("{whose} has no pass as it is now"))?
            .outputs
            .ok_or(format!("{whose} has a pass that names no outputs"))?;
        consumed.insert(
            variable.clone(),
            Consumed {
                check: producer.clone(),
                path: outputs.path,
                manifest: outputs.manifest,
            },
        );
    }
    Ok(consumed)
}
