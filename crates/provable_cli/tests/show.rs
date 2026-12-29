//! The `provable` command's `show`: one name for the reports that read a repository's
//! records. Each view is the command of that name, with its options.

use std::path::PathBuf;
use std::process::{Command, Output};

/// The built command: where nextest put it when the tests run from an archive, else where
/// Cargo built it.
fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

fn run(arguments: &[&str]) -> Output {
    Command::new(provable()).args(arguments).output().unwrap()
}

fn said(output: &Output) -> (String, String) {
    (
        String::from_utf8(output.stdout.clone()).unwrap(),
        String::from_utf8(output.stderr.clone()).unwrap(),
    )
}

#[test]
fn show_run_reads_old_steps_without_filling_gaps_from_the_checkout() {
    use serde_json::{Value, json};
    use std::fs;
    let state = tempfile::tempdir().unwrap();
    let root = state.path().to_str().unwrap();
    let ask = |id| run(&["show", "run", "--state", root, "--json", id]);
    assert_eq!(ask("missing").status.code(), Some(1));
    assert!(!state.path().join("runs").exists());
    for id in ["..", "a/b", "/tmp"] {
        assert_eq!(ask(id).status.code(), Some(2));
    }
    let run_dir = provable_steps::runs::Run::of(state.path(), "old");
    let (_open, _lock) = run_dir
        .place()
        .begin_locked(
            "check",
            "old",
            std::time::SystemTime::now(),
            provable_steps::runs::Making { attempt: None },
        )
        .unwrap();
    let folder = run_dir.folder;
    fs::create_dir(folder.join("steps")).unwrap();
    fs::create_dir(folder.join("events")).unwrap();
    let write = |file: &str, value: Value| fs::write(folder.join(file), value.to_string()).unwrap();
    write(
        "run.json",
        json!({"schema":"provable.run.v1","run":"old","pid":std::process::id(),"started":"then","command":"check","checks":["compile","tests"]}),
    );
    fs::write(folder.join("events/tests.slow.jsonl"), "").unwrap();
    let mut record = json!({"schema":"provable.step.v1","step":"compile","position":1,"attempt":1,
        "run":"old","kind":"build","acts_as":"nobody","state":"Reused","key":"key","reused_from":"passes/key.json",
        "output":{"reuse":{"outcome":"hit","run":"earlier","pass":"passes/key.json"},
        "supervision":{"reason":"exited","strays":true,"gone":true},"unrelated":"hidden"}});
    write("steps/01_compile.json", record.clone());
    write("steps/02_other.json", record.clone());
    record["schema"] = json!("provable.step.v999");
    write("steps/03_future.json", record);
    let read = || {
        let out = ask("old");
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let view = read();
    assert_eq!(view["schema"], "provable.run_shown.v1");
    assert_eq!(view["state"], "running");
    assert_eq!(view["command"], "check");
    assert!(view["subject"].is_null());
    let steps = &view["steps"];
    assert_eq!(steps[0]["state"], "Reused", "{view}");
    assert_eq!(steps[0]["output"]["reuse"]["run"], "earlier");
    assert_eq!(steps[0]["output"]["supervision"]["strays"], true);
    assert!(steps[0]["output"].get("unrelated").is_none());
    assert_eq!(steps[1]["record"], "unread");
    assert!(steps[2]["why"].as_str().unwrap().contains("v999"));
    assert_eq!(steps[3], json!({"step":"tests.slow","record":"pending"}));
    write(
        "ended.json",
        json!({"schema":"provable.attempt_end.v2","ended":"later","said":"","came":"reported"}),
    );
    assert_eq!(read()["state"], "ended");
    let out = run(&["show", "run", "old", "--state", root]);
    assert!(said(&out).0.contains("compile Reused passes/key.json"));

    // A run we cannot identify must not supply a partial answer.
    fs::create_dir(state.path().join("runs/future")).unwrap();
    fs::write(
        state.path().join("runs/future/began.json"),
        r#"{"schema":"provable.run.v999"}"#,
    )
    .unwrap();
    let future = ask("future");
    assert_eq!(future.status.code(), Some(2));
    assert!(future.stdout.is_empty());
    assert!(said(&future).1.contains("v999"));
}

#[test]
fn show_is_each_report_under_one_name() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path().to_str().unwrap();
    // A view is typed after `show` and nowhere else: one spelling for each.
    for (view, options) in [
        ("keys", vec!["--state", state, "--runs", "3"]),
        ("costs", vec!["--state", state, "--json"]),
    ] {
        let shown = run(&[&["show", view][..], &options[..]].concat());
        assert!(shown.status.success(), "{view}: {shown:?}");
        assert!(!said(&shown).0.is_empty(), "{view}");
        let bare = run(&[&[view][..], &options[..]].concat());
        assert_eq!(bare.status.code(), Some(2), "{view}: {bare:?}");
        let (_, error) = said(&bare);
        assert!(
            error.contains(&format!("unknown command {view:?}: it is provable show {view}")),
            "{error}"
        );
    }
    // A view's own wrong option is that view's to refuse, by its own name.
    let wrong = run(&["show", "keys", "--nothing"]);
    assert_eq!(wrong.status.code(), Some(2), "{wrong:?}");
    assert!(said(&wrong).1.contains("provable show keys: unexpected"), "{wrong:?}");
    // What is no view, and no view at all, are refused with the views there are.
    for arguments in [&["show", "check"][..], &["show"][..]] {
        let refused = run(arguments);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let (_, error) = said(&refused);
        assert!(
            error.contains("provable show: it shows one of due, taken, costs, keys, signal, evidence"),
            "{error}"
        );
        // And with the command's own lines of the usage text, not every command's.
        assert!(
            error.contains("provable show taken|costs|keys|signal|evidence"),
            "{error}"
        );
        assert!(!error.contains("provable machine gc"), "{error}");
    }
    // Asked for help, it says what a person types, and how to see every command.
    let (help, _) = said(&run(&["--help"]));
    assert!(
        help.starts_with("usage, what a person types:") && help.contains("provable --help all"),
        "{help}"
    );
    assert!(!help.contains("provable machine gc"), "{help}");
    // How takes ended is a view, and taking is a command of its own: neither is a job's.
    let (_, error) = said(&run(&["show", "taken"]));
    assert!(error.contains("provable show taken: it needs a flake input"), "{error}");
    assert!(error.contains("provable show taken [--json] INPUT"), "{error}");
    // Judging alone is `admit --only-judge`. The word it had is a turn of the repository's
    // gate now, which takes no target: one given is refused with what the command reads,
    // and nothing is judged.
    let old = run(&["gate", "main"]);
    assert_eq!(old.status.code(), Some(2), "{old:?}");
    assert!(
        said(&old).1.starts_with("provable gate: unexpected \"main\""),
        "{old:?}"
    );
    // A build is proved: the word it had is no command and no job's.
    let old = run(&["build"]);
    assert_eq!(old.status.code(), Some(2), "{old:?}");
    assert!(
        said(&old)
            .1
            .contains("unknown command \"build\": it is provable prove --builds"),
        "{old:?}"
    );
    for typed in [
        &["machine", "taken"][..],
        &["machine", "take"][..],
        &["machine", "prove"][..],
        &["machine", "gate"][..],
        &["machine", "build"][..],
    ] {
        let refused = run(typed);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let (_, error) = said(&refused);
        assert!(
            error.contains("provable machine: ") && error.contains("is not one of"),
            "{error}"
        );
    }
    // A machine's upkeep is typed after `machine` only: not bare, and not after `job`.
    for (typed, says) in [
        (&["gc"][..], "unknown command \"gc\": it is provable machine gc"),
        (
            &["hint", "drain"][..],
            "unknown command \"hint\": it is provable machine hint",
        ),
        (
            &["service"][..],
            "unknown command \"service\": it is provable machine service",
        ),
        (
            &["job", "gc"][..],
            "unknown command \"job\": a machine's upkeep is provable machine",
        ),
    ] {
        let refused = run(typed);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        assert!(said(&refused).1.contains(says), "{refused:?}");
    }
    // A deployment is verified: the word that had is no command.
    let refused = run(&["deploy", "qualify", "app"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    let says = "unknown provable deploy command \"qualify\": it is provable deploy verify";
    assert!(said(&refused).1.contains(says), "{refused:?}");
    let (_, error) = said(&run(&["take"]));
    assert!(error.contains("provable take "), "{error}");
    // The word `prove` had before it is no command.
    let old = run(&["check"]);
    assert_eq!(old.status.code(), Some(2), "{old:?}");
    assert!(said(&old).1.contains("unknown command \"check\""), "{old:?}");
    let (all, _) = said(&run(&["--help", "all"]));
    assert!(
        all.contains("provable prove --builds") && all.contains("provable machine hint drain"),
        "{all}"
    );
}

/// The rules for documents are printed whole and alone, so an agent reads nothing else with
/// them, and they are the same text the command's help describes it with.
#[test]
fn the_rules_for_documents_are_printed_alone() {
    let printed = run(&["guide", "docs"]);
    assert!(printed.status.success(), "{printed:?}");
    let (rules, problems) = said(&printed);
    assert_eq!(problems, "");
    for document in ["docs/design.md", "docs/status.md", "AGENTS.md"] {
        assert!(rules.contains(document), "{document}: {rules}");
    }
    assert!(!rules.contains("usage"), "{rules}");
    let (help, _) = said(&run(&["guide", "docs", "--help"]));
    assert_eq!(help, format!("usage:\n       provable guide docs\n\n{rules}"));
    for wrong in [&["guide"][..], &["guide", "code"][..], &["guide", "docs", "more"][..]] {
        let refused = run(wrong);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        assert!(said(&refused).1.contains("its one subject is docs"), "{refused:?}");
    }
}

/// Asked for help, every command says it on its standard output, succeeds and does nothing:
/// it is asked in an empty folder, with an empty home, and both stay so.
#[test]
fn every_commands_help_is_said_and_nothing_is_done() {
    let empty = tempfile::tempdir().unwrap();
    for (command, _) in provable_cli::help::COMMANDS {
        let words = command.split(' ').chain(["--help"]);
        let asked = Command::new(provable())
            .args(words)
            .current_dir(&empty)
            .env("HOME", empty.path())
            .env_remove("XDG_CACHE_HOME")
            .output()
            .unwrap();
        assert!(asked.status.success(), "{command}: {asked:?}");
        let (help, problems) = said(&asked);
        assert!(help.starts_with("usage:\n"), "{command}: {help}");
        assert_eq!(problems, "", "{command}");
        assert_eq!(empty.path().read_dir().unwrap().count(), 0, "{command} left something");
    }
}

/// The jobs of a machine take turns whatever each was started by, a service or a shell, so
/// its folder of turns is the same one whatever the environment says of folders.
#[test]
fn a_machines_turns_are_in_one_folder_whatever_the_environment() {
    let (home, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let lock = home.path().join(".local/state/provable-turns/job.lock");
    let ran = Command::new(provable())
        .args(["machine", "turn", "job", "--", "true"])
        .env("HOME", home.path())
        .env("XDG_STATE_HOME", other.path())
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    assert!(lock.is_file(), "{ran:?}");
    assert_eq!(other.path().read_dir().unwrap().count(), 0);
}

/// A reader that has read enough closes the pipe, and that changes nothing of what the
/// command does or how it ends.
#[test]
fn a_reader_that_stops_reading_is_no_failure() {
    let ends = |arguments: &[&str]| {
        let (unread, to) = std::io::pipe().unwrap();
        drop(unread);
        let mut command = Command::new(provable());
        command.args(arguments).stdout(to.try_clone().unwrap()).stderr(to);
        command.status().unwrap().code()
    };
    // What it says on standard output, and why it refuses on standard error.
    assert_eq!(ends(&["guide", "docs"]), Some(0));
    assert_eq!(ends(&["show", "nothing-of-this-name"]), Some(2));
}

/// Asked of no folder, `status` is of every repository that has run on the machine, from
/// whatever folder it is asked: another machine's is asked for from none of them.
#[test]
fn status_is_of_the_whole_machine_unless_a_folder_is_named() {
    let all = tempfile::tempdir().unwrap();
    let all = all.path().canonicalize().unwrap();
    let (cache, elsewhere) = (all.join("cache"), all.join("elsewhere"));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let folders = ["one", "two"].map(|name| all.join(name).display().to_string());
    for folder in &folders {
        let state = PathBuf::from(folder).join(".provable");
        std::fs::create_dir_all(&state).unwrap();
        provable_cli::status::publish(&cache, &state).unwrap();
    }
    let of = |named: &[&str]| -> Vec<String> {
        let output = Command::new(provable())
            .args(["status", "--json", "--cache", cache.to_str().unwrap()])
            .args(named)
            .current_dir(&elsewhere)
            .output()
            .unwrap();
        let status: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let repositories = status["repositories"].as_array().unwrap().iter();
        repositories
            .map(|one| one["folder"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(of(&[]), folders);
    assert_eq!(of(&[&folders[1]]), folders[1..]);
}
