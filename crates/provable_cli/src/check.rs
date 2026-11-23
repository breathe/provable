//! `provable check`: run a flake's declared checks, each as one recorded step, reusing a
//! stored pass when the check's key has one.
//!
//! A check runs its command in a fresh work directory under the system's temporary
//! directory, never inside a source tree, with an empty environment except `HOME` and
//! `TMPDIR` (inside the work directory), `PROVABLE_INPUTS` (the inputs' store path) and
//! `PROVABLE_CHECK` (its name). Its standard output and error go to one log file under the
//! run's records. The work directory is removed when the check passes and kept, named in its
//! cause, when it fails.

use crate::nix::{Nix, Spec};
use provable_records::{DirectoryStore, Name, Store};
use provable_steps::{ActsAs, Cause, Kind, Process, State, StepRecord, timestamp};
use provable_verdict::{KeyInputs, Pass, Reuse, explain, find_pass, pass_name, record_pass};
use serde_json::json;
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime};

pub struct Options {
    pub flake: PathBuf,
    /// Where verdicts and runs are kept; `<flake>/.provable` by default.
    pub state: PathBuf,
    /// Only these checks; all when empty.
    pub only: Vec<String>,
}

/// What one check came to.
#[derive(Debug)]
pub struct Outcome {
    pub name: String,
    pub record: StepRecord,
    pub record_name: Name,
    pub seconds: f64,
}

#[derive(Debug)]
pub struct Report {
    pub run: String,
    pub run_dir: PathBuf,
    pub system: String,
    pub outcomes: Vec<Outcome>,
}

impl Report {
    pub fn all_passed(&self) -> bool {
        self.outcomes.iter().all(|o| o.record.state.is_success())
    }
}

fn run_id(now: SystemTime) -> String {
    // 2026-11-23T10:15:00.123Z -> 20261123T101500123Z, unique with the process id.
    let compact: String = timestamp(now).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("{compact}-{}", std::process::id())
}

fn cause(code: &str, summary: impl Into<String>, details: serde_json::Value, see: Vec<String>) -> Option<Cause> {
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
    let system = nix.system()?;
    let mut specs = nix.checks(&options.flake, &system)?;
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
        specs.retain(|s| options.only.contains(&s.name));
    }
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
    // Absolute, so every path a check is given (HOME, TMPDIR, its work directory) still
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

    let mut outcomes = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        let started = Instant::now();
        let position = index as u32 + 1;
        let record_name = Name::new(format!("runs/{run}/steps/{position:02}_{}.json", spec.name))
            .map_err(|e| format!("check {:?}: {e}", spec.name))?;
        let record = one(nix, &store, &run, &run_dir, &system, position, spec, &record_name);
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
    })
}

#[allow(clippy::too_many_arguments)]
fn one(
    nix: &dyn Nix,
    store: &DirectoryStore,
    run: &str,
    run_dir: &Path,
    system: &str,
    position: u32,
    spec: &Spec,
    record_name: &Name,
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

    let key_inputs = KeyInputs {
        check: spec.name.clone(),
        system: system.into(),
        command: spec.command.clone(),
        inputs: spec.inputs.clone(),
    };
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

    let reuse = match find_pass(store, &key) {
        Ok(Some(found)) => Reuse::Hit {
            pass: pass_name(&key).to_string(),
            run: found.run,
        },
        Ok(None) => match explain(store, &key_inputs) {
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
        Err(error) => {
            let summary = format!("the pass stored under {key} cannot be read: {error}");
            return finish(
                record,
                State::Failed,
                cause("verdicts_unreadable", summary, json!({}), vec![]),
            );
        }
    };
    record
        .output
        .insert("reuse".into(), serde_json::to_value(&reuse).expect("plain data"));
    record.output.insert("reuse_summary".into(), reuse.summary().into());
    if let Reuse::Hit { pass, .. } = &reuse {
        record.reused_from = Some(pass.clone());
        return finish(record, State::Reused, None);
    }

    if let Err(error) = nix.realise(&spec.realise) {
        let summary = format!("what {} runs could not be built", spec.name);
        return finish(
            record,
            State::Failed,
            cause(
                "realise_failed",
                summary,
                json!({ "error": error, "realise": spec.realise }),
                vec![],
            ),
        );
    }

    // Scratch space outside any source tree, so nothing the check runs finds the user's
    // repository by walking up from it. Kept when the check fails, removed when it passes.
    let work = std::env::temp_dir().join(format!("provable-{run}")).join(&spec.name);
    let log_relative = format!("logs/{}.log", spec.name);
    let log_path = run_dir.join(&log_relative);
    let (process, launch_error) = launch(spec, &work, &log_path);
    let exit_code = process.exit_code;
    let signal = process.signal;
    record.processes.push(process);
    if let Some(error) = launch_error {
        let summary = format!("{} could not be started: {error}", spec.name);
        return finish(
            record,
            State::Failed,
            cause("launch_failed", summary, json!({}), vec![]),
        );
    }
    if exit_code == Some(0) {
        // Scratch only; what is worth keeping is in the log and the record.
        let _ = fs::remove_dir_all(&work);
        let pass = Pass {
            key,
            key_inputs,
            run: run.into(),
            step_record: record_name.to_string(),
            at: timestamp(SystemTime::now()),
        };
        if let Err(error) = record_pass(store, &pass) {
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
        "work": work.display().to_string(),
    });
    finish(
        record,
        State::Failed,
        cause("check_failed", summary, details, vec![log_relative]),
    )
}

/// Run the check's command and record its process. The error, if any, is why it never ran.
fn launch(spec: &Spec, work: &Path, log_path: &Path) -> (Process, Option<String>) {
    let mut process = Process {
        program: spec.command[0].clone(),
        arguments: spec.command[1..].to_vec(),
        directory: work.display().to_string(),
        started: timestamp(SystemTime::now()),
        ended: None,
        exit_code: None,
        signal: None,
        logs: vec![log_path.display().to_string()],
    };
    let result = (|| -> std::io::Result<std::process::ExitStatus> {
        let tmp = work.join("tmp");
        fs::create_dir_all(&tmp)?;
        fs::create_dir_all(log_path.parent().expect("logs/<name>.log"))?;
        let mut log = File::create(log_path)?;
        writeln!(log, "# provable check {}: {:?}", spec.name, spec.command)?;
        let mut child = Command::new(&spec.command[0])
            .args(&spec.command[1..])
            .current_dir(work)
            .env_clear()
            .env("HOME", work)
            .env("TMPDIR", &tmp)
            .env("PROVABLE_INPUTS", &spec.inputs)
            .env("PROVABLE_CHECK", &spec.name)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .spawn()?;
        child.wait()
    })();
    process.ended = Some(timestamp(SystemTime::now()));
    match result {
        Ok(status) => {
            process.exit_code = status.code();
            process.signal = status.signal();
            (process, None)
        }
        Err(error) => (process, Some(error.to_string())),
    }
}
