use crate::check::{Options, check};
use crate::nix::{Nix, NixCli, Spec};
use provable_records::{DirectoryStore, Store};
use provable_steps::State;
use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A store that is a temporary directory and checks declared by the test. Realising records
/// what it was asked for and builds nothing.
struct FakeNix {
    store: String,
    specs: RefCell<Vec<Spec>>,
    realised: RefCell<Vec<String>>,
}

impl Nix for FakeNix {
    fn store(&self) -> &str {
        &self.store
    }
    fn system(&self) -> Result<String, String> {
        Ok("test-system".into())
    }
    fn checks(&self, _: &Path, _: &str) -> Result<Vec<Spec>, String> {
        Ok(self.specs.borrow().clone())
    }
    fn realise(&self, installables: &[String]) -> Result<(), String> {
        self.realised.borrow_mut().extend(installables.iter().cloned());
        Ok(())
    }
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path.to_str().unwrap().into()
}

fn spec(name: &str, program: &str, inputs: &Path) -> Spec {
    Spec {
        name: name.into(),
        command: vec![program.into()],
        inputs: inputs.to_str().unwrap().into(),
        realise: vec![format!("{program}.drv^out")],
    }
}

fn states(report: &crate::check::Report) -> Vec<(String, State)> {
    report
        .outcomes
        .iter()
        .map(|o| (o.name.clone(), o.record.state))
        .collect()
}

#[test]
fn a_pass_is_reused_a_failure_runs_again_and_a_changed_input_is_named() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src-1");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The passing check reads its inputs and its environment; the failing one says why.
    let pass = script(
        store.path(),
        "pass",
        r#"test -f "$PROVABLE_INPUTS/a.txt" && test "$PROVABLE_CHECK" = unit && test "$HOME" -ef . && test -z "$CARGO_MANIFEST_DIR" && echo ok"#,
    );
    let fail = script(store.path(), "fail", "echo broken 1>&2; exit 3");
    let nix = FakeNix {
        store: store.path().to_str().unwrap().into(),
        specs: RefCell::new(vec![spec("lint", &fail, &src), spec("unit", &pass, &src)]),
        realised: RefCell::new(vec![]),
    };
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
    };
    // The parent's environment is not passed to a check: the test runner sets this one here,
    // and the passing check requires it to be absent.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());

    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("lint".into(), State::Failed), ("unit".into(), State::Succeeded)]
    );
    assert!(!first.all_passed());
    let lint = &first.outcomes[0].record;
    let cause = lint.cause.as_ref().unwrap();
    assert_eq!(cause.code, "check_failed");
    assert_eq!(cause.details["exit_code"], 3);
    // A failed check's scratch is kept and named, outside the state directory; a pass's is gone.
    let kept = PathBuf::from(cause.details["work"].as_str().unwrap());
    assert!(kept.is_dir() && !kept.starts_with(state.path()), "{kept:?}");
    let passed_work = PathBuf::from(&first.outcomes[1].record.processes[0].directory);
    assert!(!passed_work.exists(), "{passed_work:?}");
    assert_eq!(cause.details["log_tail"].as_array().unwrap().last().unwrap(), "broken");
    assert_eq!(first.outcomes[1].record.output["reuse_summary"], "ran: no earlier pass");
    assert_eq!(first.outcomes[1].record.processes[0].exit_code, Some(0));
    assert_eq!(nix.realised.borrow().len(), 2, "both checks' programs were realised");

    // The records are in the store under the run.
    let records = DirectoryStore::new(state.path());
    let names = records
        .list(&provable_records::Name::new(format!("runs/{}/steps", first.run)).unwrap())
        .unwrap();
    assert_eq!(names.len(), 2);
    let stored: provable_steps::StepRecord = provable_records::read(&records, &names[1]).unwrap().unwrap();
    assert_eq!(stored, first.outcomes[1].record);

    // Again: the pass is reused without running or realising; the failure runs again.
    nix.realised.borrow_mut().clear();
    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        [("lint".into(), State::Failed), ("unit".into(), State::Reused)]
    );
    let unit = &second.outcomes[1].record;
    assert!(unit.processes.is_empty());
    assert_eq!(
        unit.reused_from.as_deref(),
        Some(format!("verdicts/{}.json", unit.key.as_ref().unwrap()).as_str())
    );
    assert_eq!(nix.realised.borrow().len(), 1, "only the failing check was realised");

    // New inputs: the pass misses, and the record names the inputs and the file.
    let src2 = store.path().join("src-2");
    fs::create_dir(&src2).unwrap();
    fs::write(src2.join("a.txt"), "two").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src2)];
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), [("unit".into(), State::Succeeded)]);
    assert_eq!(
        third.outcomes[0].record.output["reuse_summary"],
        "ran: inputs changed (1 file: ~a.txt)"
    );
}

#[test]
fn a_check_outside_the_store_fails_unkeyed_and_an_unknown_name_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let nix = FakeNix {
        store: store.path().to_str().unwrap().into(),
        specs: RefCell::new(vec![Spec {
            name: "unit".into(),
            command: vec!["/bin/sh".into(), "-c".into(), "true".into()],
            inputs: store.path().join("src").to_str().unwrap().into(),
            realise: vec![],
        }]),
        realised: RefCell::new(vec![]),
    };
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(report.outcomes[0].record.state, State::Failed);
    assert_eq!(
        report.outcomes[0].record.cause.as_ref().unwrap().code,
        "unkeyable_check"
    );

    options.only = vec!["nope".into()];
    assert!(check(&nix, &options).unwrap_err().contains("no check named"));
}

/// The whole path through the real `nix` command: a flake with no inputs declares a check
/// whose program and inputs are copied to the store at evaluation.
#[test]
fn real_nix_evaluates_runs_and_reuses_a_flake_check() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    script(
        flake.path(),
        "check.sh",
        r#"read value < "$PROVABLE_INPUTS/value.txt"; test "$value" = 42"#,
    );
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{ command = [ ./check.sh ]; inputs = ./src; }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        state: state.path().into(),
        only: vec![],
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(states(&first), [("answer".into(), State::Succeeded)], "{first:#?}");
    let command = &first.outcomes[0].record.processes[0].program;
    assert!(command.starts_with("/nix/store/"), "{command}");

    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second), [("answer".into(), State::Reused)]);
}

/// A relative state directory still gives a check absolute HOME and TMPDIR, which hold after
/// the check changes directory. (Found by running provable's own tests as a check.)
#[test]
fn a_check_gets_absolute_paths_from_a_relative_state_directory() {
    let store = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    // nextest runs each test in its own process, so changing directory touches no other test.
    std::env::set_current_dir(cwd.path()).unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let program = script(
        store.path(),
        "moves",
        r#"cd / && test -d "$HOME" && test -d "$TMPDIR" && case $TMPDIR in /*) ;; *) exit 9 ;; esac"#,
    );
    let nix = FakeNix {
        store: store.path().to_str().unwrap().into(),
        specs: RefCell::new(vec![spec("moves", &program, &src)]),
        realised: RefCell::new(vec![]),
    };
    let options = Options {
        flake: PathBuf::from("."),
        state: PathBuf::from("state"),
        only: vec![],
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("moves".into(), State::Succeeded)], "{report:#?}");
    assert!(report.run_dir.is_absolute());
}
