//! The `provable` command's `gate`: one turn of a repository's gate, each part by the
//! command a person would type for it.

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

/// A turn takes each input named, then runs what is due, then admits what the branch
/// brings, in that order, and a part that cannot be done does not stop those after it: the
/// turn says which could not, and ends as the worst of them did. Here none can, since the
/// folder is no repository and its flake cannot be read, so each part is seen to have been
/// tried. Real Nix reads the flake, and says at once that it cannot.
#[test]
fn real_nix_a_turn_of_the_gate_tries_each_part_in_order_whatever_became_of_the_one_before() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("flake.nix"), "{ this is no flake\n").unwrap();
    let output = run(&[
        "gate",
        "--flake",
        folder.path().to_str().unwrap(),
        "--input",
        "dep",
        "--project",
        "dep",
        "--signed-by",
        "ssh-ed25519 AAAA",
        "--input",
        "other",
        "--channel",
        "release",
        "--project",
        "other",
    ]);
    let said = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{said}");
    let at = |part: &str| {
        said.find(&format!("provable gate: provable {part} could not be done"))
            .unwrap_or_else(|| panic!("{part} was not tried, or was done: {said}"))
    };
    let (dep, other, due, admit) = (at("take dep"), at("take other"), at("prove --due"), at("admit --due"));
    assert!(dep < other && other < due && due < admit, "{said}");
}

/// What is said of an input follows the input it is said of, and a word the command does
/// not know is refused before anything is tried.
#[test]
fn a_turn_of_the_gate_is_refused_when_what_it_is_told_cannot_be_read() {
    for (arguments, why) in [
        (
            &["gate", "--signed-by", "ssh-ed25519 AAAA"][..],
            "--signed-by says of an input, and follows --input",
        ),
        (
            &["gate", "--channel", "release"][..],
            "--channel says of an input, and follows --input",
        ),
        (
            &["gate", "--project", "dep"][..],
            "--project says of an input, and follows --input",
        ),
        (&["gate", "main"][..], "unexpected \"main\""),
        (&["gate", "--input"][..], "--input needs a value"),
        // An input is followed by its project's name, whichever of them leaves it out.
        (
            &[
                "gate",
                "--flake",
                "/nowhere",
                "--input",
                "dep",
                "--input",
                "other",
                "--project",
                "other",
            ][..],
            "--input dep needs --project",
        ),
    ] {
        let output = run(arguments);
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {said}");
        assert!(
            said.starts_with(&format!("provable gate: {why}")),
            "{arguments:?}: {said}"
        );
    }
}
