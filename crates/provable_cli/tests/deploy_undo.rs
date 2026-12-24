//! `provable deploy undo`: a deployment goes back to the last path that verified, and stays
//! there until another path is wanted.
//!
//! The command itself, with a home folder of the test's. The deploy command writes the path
//! it is given to a file, the place, and the verify command answers what the test says of
//! the path that is there.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

/// A machine with one deployment, `app`.
struct Machine {
    home: tempfile::TempDir,
}

impl Machine {
    fn new() -> Machine {
        let machine = Machine {
            home: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(machine.at("bad")).unwrap();
        machine.script("install", "echo \"$1\" > \"$here/place\"");
        machine.script("verify", "test ! -e \"$here/bad/$(basename \"$1\")\"");
        machine
    }

    fn at(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn script(&self, name: &str, does: &str) {
        let path = self.at(name);
        std::fs::write(&path, format!("#!/bin/sh\nhere=$(dirname \"$0\")\n{does}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    fn deploy(&self, arguments: &[&str]) -> Output {
        Command::new(provable())
            .arg("deploy")
            .args(arguments)
            .env("HOME", self.home.path())
            .env("USER", "someone")
            .output()
            .unwrap()
    }

    /// Say that `path`, of `commit`, is wanted, as a switch does.
    fn want(&self, path: &str, commit: &str) {
        let program = |name: &str| self.at(name).display().to_string();
        let output = self.deploy(&[
            "want",
            "app",
            "--target",
            "main",
            "--commit",
            commit,
            "--path",
            path,
            "--command",
            &program("install"),
            "--verify",
            &program("verify"),
        ]);
        assert!(output.status.success(), "{output:?}");
    }

    /// Want `path` and put it in place, where it verifies or does not.
    fn deploys(&self, path: &str, commit: &str, verifies: bool) {
        if !verifies {
            std::fs::write(self.at("bad").join(Path::new(path).file_name().unwrap()), "").unwrap();
        }
        self.want(path, commit);
        assert!(self.deploy(&["run", "app"]).status.success());
        assert_eq!(self.place(), path);
        assert_eq!(self.status()["verified"], verifies);
    }

    fn place(&self) -> String {
        std::fs::read_to_string(self.at("place")).unwrap().trim().to_owned()
    }

    fn status(&self) -> Value {
        serde_json::from_slice(&self.deploy(&["status", "app"]).stdout).unwrap()
    }

    fn undo(&self) -> Output {
        self.deploy(&["undo", "app"])
    }

    /// The undo is refused, saying `why`, and changes nothing.
    fn refuses(&self, why: &str) {
        let before = (self.status(), self.place());
        let output = self.undo();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(said.contains(why), "{said}");
        assert_eq!((self.status(), self.place()), before);
    }
}

#[test]
fn an_undone_deployment_stays_at_the_last_verified_path_until_another_is_wanted() {
    let machine = Machine::new();
    let never = machine.undo();
    assert_eq!(never.status.code(), Some(2), "{never:?}");
    assert!(
        String::from_utf8_lossy(&never.stderr).contains("nothing is wanted"),
        "{never:?}"
    );

    // The first path verified, but there is no other to go back to.
    machine.deploys("/paths/one", "1111", true);
    machine.refuses("no path to go back to");

    // Neither of the next two verifies: the undo goes past both, to the first.
    machine.deploys("/paths/two", "2222", false);
    machine.deploys("/paths/three", "3333", false);
    let undone = machine.undo();
    assert!(undone.status.success(), "{undone:?}");
    let said = String::from_utf8_lossy(&undone.stdout).into_owned();
    assert!(said.contains("back to /paths/one (1111)"), "{said}");
    assert_eq!(machine.place(), "/paths/one");
    let status = machine.status();
    assert_eq!(
        (&status["done"], &status["verified"], &status["wanted"]["path"]),
        (&true.into(), &true.into(), &"/paths/one".into())
    );
    assert_eq!(
        (&status["undone"]["instead_of"], &status["undone"]["by"]),
        (&"/paths/three".into(), &"someone".into())
    );
    machine.refuses("was undone already, by someone");

    // The channel still names the same path, which is said again at each look: it stays. A
    // later commit that brings the same path does not end the undo either.
    machine.want("/paths/three", "3333");
    machine.want("/paths/three", "4444");
    assert!(machine.deploy(&["run", "app", "--agent"]).status.success());
    assert_eq!(machine.place(), "/paths/one");

    // Another path is wanted: the undo is over, and is not in force again when the path it
    // was of is wanted later.
    machine.deploys("/paths/five", "5555", true);
    assert_eq!(machine.status()["undone"], Value::Null);
    std::fs::remove_file(machine.at("bad/three")).unwrap();
    machine.deploys("/paths/three", "6666", true);
    assert_eq!(machine.status()["undone"], Value::Null);

    // One that verified can be undone too: back to the one before it.
    assert!(machine.undo().status.success());
    assert_eq!(machine.place(), "/paths/five");
    let kept = std::fs::read_dir(machine.at(".local/state/provable-deploy/app/undos")).unwrap();
    assert_eq!(kept.count(), 2, "each undo is on record");
}

/// A path the store no longer has is not gone back to: the deployment stays as it is.
#[test]
fn an_undo_to_a_path_that_is_gone_is_refused() {
    let machine = Machine::new();
    let gone = "/nix/store/00000000000000000000000000000000-gone";
    machine.deploys(gone, "1111", true);
    machine.deploys("/paths/two", "2222", false);
    machine.refuses("no longer in this machine's store");
}
