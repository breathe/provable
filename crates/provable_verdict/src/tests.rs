use crate::*;
use provable_records::DirectoryStore;
use std::fs;
use std::path::Path;

const STORE: &str = "/nix/store";

fn inputs(check: &str, command: &[&str], inputs: &str) -> KeyInputs {
    KeyInputs {
        check: check.into(),
        system: "x86_64-linux".into(),
        command: command.iter().map(|s| s.to_string()).collect(),
        inputs: inputs.into(),
        shell: None,
    }
}

fn pass(key_inputs: KeyInputs, store: &str, at: &str) -> Pass {
    Pass {
        key: key_inputs.key(store).unwrap(),
        key_inputs,
        run: "r".into(),
        step_record: "runs/r/steps/01_unit.json".into(),
        at: at.into(),
    }
}

#[test]
fn the_key_moves_with_each_bound_field_and_only_store_paths_are_keyed() {
    let base = inputs("unit", &["/nix/store/aaa-run/bin/run", "--fast"], "/nix/store/bbb-src");
    let key = base.key(STORE).unwrap();
    assert_eq!(key.as_str().len(), 64);
    assert_eq!(base.key(STORE).unwrap(), key, "the same inputs give the same key");

    let mut moved = vec![];
    for change in 0..5 {
        let mut other = base.clone();
        match change {
            0 => other.check = "lint".into(),
            1 => other.system = "aarch64-darwin".into(),
            2 => other.command.push("--slow".into()),
            3 => other.inputs = "/nix/store/ccc-src".into(),
            _ => other.shell = Some("/nix/store/ddd-shell".into()),
        }
        moved.push(other.key(STORE).unwrap());
    }
    moved.push(key);
    moved.sort();
    moved.dedup();
    assert_eq!(moved.len(), 6, "each field moves the key");

    // A bare program name is keyed only with a shell, and the shell must be in the store.
    let mut bare = inputs("unit", &["cargo", "test"], "/nix/store/bbb-src");
    assert!(bare.key(STORE).unwrap_err().0.contains("no shell"));
    bare.shell = Some("/nix/store/ddd-shell".into());
    assert!(bare.key(STORE).is_ok());
    bare.shell = Some("/home/me/shell".into());
    assert!(bare.key(STORE).unwrap_err().0.contains("shell"));
    bare.shell = Some("/nix/store/ddd-shell".into());
    bare.command[0] = "bin/cargo".into();
    assert!(bare.key(STORE).is_err(), "a relative path is not a bare name");

    for (command, input) in [
        (vec![], "/nix/store/bbb-src"),
        (vec!["/usr/bin/run"], "/nix/store/bbb-src"),
        (vec!["/nix/store/aaa-run/bin/run"], "/home/me/src"),
        (vec!["/nix/store/../etc/passwd"], "/nix/store/bbb-src"),
        (vec!["/nix/store/aaa"], "/nix/store/"),
    ] {
        assert!(
            inputs("unit", &command, input).key(STORE).is_err(),
            "{command:?} {input}"
        );
    }
}

#[test]
fn a_pass_is_found_by_its_key_and_the_first_pass_of_a_key_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = DirectoryStore::new(dir.path());
    let first = pass(
        inputs("unit", &["/nix/store/a/bin/t"], "/nix/store/s"),
        STORE,
        "2026-01-01T00:00:00.000Z",
    );
    assert_eq!(find_pass(&store, &first.key).unwrap(), None);
    assert_eq!(record_pass(&store, &first).unwrap(), Created::New);

    let mut again = first.clone();
    again.run = "r2".into();
    assert_eq!(record_pass(&store, &again).unwrap(), Created::Confirmed);
    assert_eq!(find_pass(&store, &first.key).unwrap(), Some(first));
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

#[test]
fn a_miss_names_the_fields_that_moved_and_the_files_that_changed() {
    // The "store" is a temporary directory, so input trees are real directories in it.
    let store_dir = tempfile::tempdir().unwrap();
    let store_root = store_dir.path().to_str().unwrap();
    let records = tempfile::tempdir().unwrap();
    let records = DirectoryStore::new(records.path());

    let old_src = store_dir.path().join("old-src");
    let new_src = store_dir.path().join("new-src");
    write(&old_src, &[("a.rs", "a"), ("b.rs", "b"), ("dir/c.rs", "c")]);
    write(&new_src, &[("a.rs", "a"), ("b.rs", "B"), ("dir/d.rs", "d")]);
    let program = format!("{store_root}/run/bin/t");

    let now = inputs("unit", &[&program], new_src.to_str().unwrap());
    assert_eq!(explain(&records, &now).unwrap(), Reuse::FirstRun);

    // Two earlier passes; the newer one is compared with.
    let older = pass(
        inputs("unit", &[&program, "--old"], old_src.to_str().unwrap()),
        store_root,
        "2026-01-01T00:00:00.000Z",
    );
    let newer = pass(
        inputs("unit", &[&program], old_src.to_str().unwrap()),
        store_root,
        "2026-01-02T00:00:00.000Z",
    );
    let other_check = pass(
        inputs("lint", &[&program], new_src.to_str().unwrap()),
        store_root,
        "2026-01-03T00:00:00.000Z",
    );
    for p in [&older, &newer, &other_check] {
        record_pass(&records, p).unwrap();
    }

    let reuse = explain(&records, &now).unwrap();
    assert_eq!(
        reuse,
        Reuse::Miss {
            compared_with: pass_name(&newer.key).to_string(),
            changed: vec!["inputs"],
            files: Some(FileChanges::Compared {
                added: vec!["dir/d.rs".into()],
                removed: vec!["dir/c.rs".into()],
                changed: vec!["b.rs".into()],
                omitted: 0,
            }),
        }
    );
    assert_eq!(
        reuse.summary(),
        "ran: inputs changed (3 files: +dir/d.rs -dir/c.rs ~b.rs)"
    );

    // A changed command and system are named; collected earlier inputs are said to be gone.
    fs::remove_dir_all(&old_src).unwrap();
    let mut moved = now.clone();
    moved.system = "aarch64-darwin".into();
    moved.command.push("--new".into());
    let Reuse::Miss { changed, files, .. } = explain(&records, &moved).unwrap() else {
        panic!("a miss")
    };
    assert_eq!(changed, ["system", "command", "inputs"]);
    assert!(matches!(files, Some(FileChanges::EarlierCollected { .. })));

    // A changed shell is named, and a pass an earlier provable wrote (an older schema) is
    // neither an error nor compared with.
    let mut shelled = inputs("unit", &[&program], old_src.to_str().unwrap());
    shelled.shell = Some(format!("{store_root}/shell"));
    let Reuse::Miss { changed, .. } = explain(&records, &shelled).unwrap() else {
        panic!("a miss")
    };
    assert_eq!(changed, ["shell"]);
    let old_schema = String::from_utf8(provable_records::encode(&older).unwrap())
        .unwrap()
        .replace("provable.pass.v2", "provable.pass.v1");
    records
        .create(
            &provable_records::Name::new(format!("verdicts/{}.json", "0".repeat(64))).unwrap(),
            old_schema.as_bytes(),
        )
        .unwrap();
    assert!(matches!(explain(&records, &shelled).unwrap(), Reuse::Miss { .. }));
}
