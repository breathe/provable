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
fn show_is_each_report_under_one_name() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path().to_str().unwrap();
    // A view is the command of its name: the same words, the same exit, for the same options.
    for (view, options) in [
        ("keys", vec!["--state", state, "--runs", "3"]),
        ("costs", vec!["--state", state, "--json"]),
    ] {
        let shown = run(&[&["show", view][..], &options[..]].concat());
        let plain = run(&[&[view][..], &options[..]].concat());
        assert!(shown.status.success(), "{view}: {shown:?}");
        assert_eq!(said(&shown), said(&plain), "{view}");
        assert!(!said(&shown).0.is_empty(), "{view}");
    }
    // A view's own wrong option is that view's to refuse, by its own name.
    let wrong = run(&["show", "keys", "--nothing"]);
    assert_eq!(wrong.status.code(), Some(2), "{wrong:?}");
    assert!(said(&wrong).1.contains("provable keys: unexpected"), "{wrong:?}");
    // What is no view, and no view at all, are refused with the views there are.
    for arguments in [&["show", "check"][..], &["show"][..]] {
        let refused = run(arguments);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let (_, error) = said(&refused);
        assert!(
            error.contains("provable show: it shows one of costs, keys, signal, evidence"),
            "{error}"
        );
        // And with the command's own lines of the usage text, not every command's.
        assert!(error.contains("provable show costs|keys|signal|evidence"), "{error}");
        assert!(!error.contains("provable job gate"), "{error}");
    }
    // Asked for help, it says what a person types, and how to see every command.
    let (_, help) = said(&run(&["--help"]));
    assert!(
        help.starts_with("usage, what a person types:") && help.contains("provable --help all"),
        "{help}"
    );
    assert!(!help.contains("provable job gate"), "{help}");
    // A job's command is read under the word and by its bare name alike, and the word
    // takes no other command.
    for typed in [&["job", "taken"][..], &["taken"][..]] {
        let (_, error) = said(&run(typed));
        assert!(error.contains("provable taken: it needs a flake input"), "{error}");
        assert!(error.contains("provable job taken [--json] INPUT"), "{error}");
    }
    let refused = run(&["job", "check"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        said(&refused).1.contains("provable job: \"check\" is not one of"),
        "{refused:?}"
    );
    let (_, all) = said(&run(&["--help", "all"]));
    assert!(
        all.contains("provable job gate") && all.contains("provable job hint drain"),
        "{all}"
    );
}
