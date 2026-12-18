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
        outputs: None,
        consumes: Default::default(),
        copies: vec![],
        item: None,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        selected: vec![],
        runner: 1,
    }
}

fn pass(key_inputs: KeyInputs, store: &str, at: &str) -> Pass {
    Pass {
        key: key_inputs.key(store).unwrap(),
        key_inputs,
        run: "r".into(),
        step_record: "runs/r/steps/01_unit.json".into(),
        at: at.into(),
        inputs_manifest: format!("manifests/{}.json", "0".repeat(64)),
        outputs: None,
        source: None,
        provable: "/nix/store/eee-provable/bin/provable".into(),
        confined: None,
        network: None,
        marks: None,
    }
}

#[test]
fn the_key_moves_with_each_bound_field_and_only_store_paths_are_keyed() {
    let base = inputs("unit", &["/nix/store/aaa-run/bin/run", "--fast"], "/nix/store/bbb-src");
    let key = base.key(STORE).unwrap();
    assert_eq!(key.as_str().len(), 64);
    assert_eq!(base.key(STORE).unwrap(), key, "the same inputs give the same key");

    let mut moved = vec![];
    for change in 0..7 {
        let mut other = base.clone();
        match change {
            0 => other.check = "lint".into(),
            1 => other.system = "aarch64-darwin".into(),
            2 => other.command.push("--slow".into()),
            3 => other.inputs = "/nix/store/ccc-src".into(),
            4 => other.shell = Some("/nix/store/ddd-shell".into()),
            5 => other.outputs = Some("OUT".into()),
            _ => other.runner = 2,
        }
        moved.push(other.key(STORE).unwrap());
    }
    moved.push(key);
    moved.sort();
    moved.dedup();
    assert_eq!(moved.len(), 8, "each field moves the key");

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
fn a_miss_names_the_fields_that_moved_and_the_files_that_changed_from_records_alone() {
    // The "store" is a temporary directory, so input trees are real directories in it.
    let store_dir = tempfile::tempdir().unwrap();
    let store_root = store_dir.path().to_str().unwrap();
    let records = tempfile::tempdir().unwrap();
    let records = DirectoryStore::new(records.path());

    let old_src = store_dir.path().join("old-src");
    let new_src = store_dir.path().join("new-src");
    write(
        &old_src,
        &[("a.rs", "a"), ("b.rs", "b"), ("dir/c.rs", "c"), ("x.sh", "x")],
    );
    write(
        &new_src,
        &[("a.rs", "a"), ("b.rs", "B"), ("dir/d.rs", "d"), ("x.sh", "x")],
    );
    // A changed executable bit is a changed file.
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(new_src.join("x.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let program = format!("{store_root}/run/bin/t");
    let old_manifest = Manifest::of(&old_src).unwrap();
    let new_manifest = Manifest::of(&new_src).unwrap();
    let source = |revision: &str, dirty| Source {
        revision: revision.into(),
        dirty,
    };

    let now = inputs("unit", &[&program], new_src.to_str().unwrap());
    assert_eq!(explain(&records, &now, &new_manifest).unwrap(), Reuse::FirstRun);

    // Two earlier passes; the newer one is compared with. Both trees share one manifest
    // record, stored once.
    let manifest_name = record_manifest(&records, &old_manifest).unwrap();
    assert_eq!(record_manifest(&records, &old_manifest).unwrap(), manifest_name);
    let with = |mut p: Pass, s: Option<Source>| {
        p.inputs_manifest = manifest_name.to_string();
        p.source = s;
        p
    };
    let older = with(
        pass(
            inputs("unit", &[&program, "--old"], old_src.to_str().unwrap()),
            store_root,
            "2026-01-01T00:00:00.000Z",
        ),
        None,
    );
    let earlier_source = source("1111111111111111111111111111111111111111", true);
    let newer = with(
        pass(
            inputs("unit", &[&program], old_src.to_str().unwrap()),
            store_root,
            "2026-01-02T00:00:00.000Z",
        ),
        Some(earlier_source.clone()),
    );
    let other_check = with(
        pass(
            inputs("lint", &[&program], new_src.to_str().unwrap()),
            store_root,
            "2026-01-03T00:00:00.000Z",
        ),
        None,
    );
    for p in [&older, &newer, &other_check] {
        record_pass(&records, p).unwrap();
    }

    // The earlier tree is gone (collected, or the pass came from another machine): the
    // files are still named, from the manifests.
    fs::remove_dir_all(&old_src).unwrap();
    let reuse = explain(&records, &now, &new_manifest).unwrap();
    assert_eq!(
        reuse,
        Reuse::Miss {
            compared_with: pass_name(&newer.key).to_string(),
            changed: vec!["inputs"],
            files: Some(FileChanges {
                added: vec!["dir/d.rs".into()],
                removed: vec!["dir/c.rs".into()],
                changed: vec!["b.rs".into(), "x.sh".into()],
                omitted: 0,
            }),
            consumed: vec![],
            item: None,
            earlier_source: Some(earlier_source),
        }
    );
    assert_eq!(
        reuse.summary(),
        "ran: inputs changed since 111111111111 with uncommitted changes \
         (4 files: +dir/d.rs -dir/c.rs ~b.rs ~x.sh)"
    );

    // A changed command, system and runner are named.
    let mut moved = now.clone();
    moved.system = "aarch64-darwin".into();
    moved.command.push("--new".into());
    moved.runner = 2;
    let Reuse::Miss { changed, .. } = explain(&records, &moved, &new_manifest).unwrap() else {
        panic!("a miss")
    };
    assert_eq!(changed, ["system", "command", "inputs", "runner"]);

    // A changed shell is named, and a pass an earlier provable wrote (an older schema) is
    // neither an error nor compared with.
    let mut shelled = inputs("unit", &[&program], old_src.to_str().unwrap());
    shelled.shell = Some(format!("{store_root}/shell"));
    let Reuse::Miss { changed, .. } = explain(&records, &shelled, &old_manifest).unwrap() else {
        panic!("a miss")
    };
    assert_eq!(changed, ["shell"]);
    // Declaring outputs is a key field of its own.
    let mut producing = inputs("unit", &[&program], old_src.to_str().unwrap());
    producing.outputs = Some("OUT".into());
    let Reuse::Miss { changed, .. } = explain(&records, &producing, &old_manifest).unwrap() else {
        panic!("a miss")
    };
    assert_eq!(changed, ["outputs"]);

    // What a check consumes is a key field: the variable, the producer and its outputs. When
    // the outputs differ, their files are named from the two manifests.
    let consuming = |outputs: &str, manifest: &Manifest| {
        let mut key_inputs = inputs("link", &[&program], new_src.to_str().unwrap());
        key_inputs.consumes.insert(
            "OBJECTS".into(),
            Consumed {
                check: "compile".into(),
                path: format!("{store_root}/{outputs}"),
                manifest: record_manifest(&records, manifest).unwrap().to_string(),
            },
        );
        key_inputs
    };
    let before = consuming("old-compile-outputs", &old_manifest);
    let after = consuming("new-compile-outputs", &new_manifest);
    assert_ne!(before.key(store_root).unwrap(), after.key(store_root).unwrap());
    record_pass(&records, &pass(before.clone(), store_root, "2026-01-05T00:00:00.000Z")).unwrap();
    let reuse = explain(&records, &after, &new_manifest).unwrap();
    let Reuse::Miss { changed, consumed, .. } = &reuse else {
        panic!("a miss")
    };
    assert_eq!(changed, &["consumes"]);
    assert_eq!(
        consumed,
        &[ConsumedChange {
            variable: "OBJECTS".into(),
            check: "compile".into(),
            earlier: Some(format!("{store_root}/old-compile-outputs")),
            now: Some(format!("{store_root}/new-compile-outputs")),
            files: Some(FileChanges {
                added: vec!["dir/d.rs".into()],
                removed: vec!["dir/c.rs".into()],
                changed: vec!["b.rs".into(), "x.sh".into()],
                omitted: 0,
            }),
        }]
    );
    assert_eq!(
        reuse.summary(),
        "ran: consumes changed; OBJECTS, the outputs of compile (4 files: +dir/d.rs -dir/c.rs ~b.rs ~x.sh)"
    );
    let plain = inputs("link", &[&program], new_src.to_str().unwrap());
    assert_eq!(
        explain(&records, &plain, &new_manifest).unwrap().summary(),
        "ran: consumes changed; OBJECTS, the outputs of compile, is no longer consumed"
    );
    let mut outside = before.clone();
    outside.consumes.get_mut("OBJECTS").unwrap().path = "/home/me/outputs".into();
    assert!(outside.key(store_root).unwrap_err().0.contains("OBJECTS"));
    // A family member binds the content of its one item, by the item's own manifest: the same
    // item in other outputs gives the same key, and a changed one names its files.
    assert_eq!(old_manifest.top(), ["a.rs", "b.rs", "dir", "x.sh"]);
    assert_eq!(
        new_manifest.under("dir").unwrap(),
        Manifest::of(&new_src.join("dir")).unwrap()
    );
    assert_eq!(new_manifest.under("absent"), None);
    let member = |manifest: &Manifest| {
        let mut key_inputs = inputs("tests.dir", &[&program], new_src.to_str().unwrap());
        key_inputs.item = Some(Item {
            variable: "BINARY".into(),
            check: "compile".into(),
            name: "dir".into(),
            manifest: record_manifest(&records, &manifest.under("dir").unwrap())
                .unwrap()
                .to_string(),
        });
        key_inputs
    };
    let (before, after) = (member(&old_manifest), member(&new_manifest));
    assert_ne!(before.key(store_root).unwrap(), after.key(store_root).unwrap());
    record_pass(&records, &pass(before, store_root, "2026-01-06T00:00:00.000Z")).unwrap();
    let reuse = explain(&records, &after, &new_manifest).unwrap();
    let Reuse::Miss { changed, item, .. } = &reuse else {
        panic!("a miss")
    };
    assert_eq!(changed, &["item"]);
    assert_eq!(item.as_ref().unwrap().name, "dir");
    assert_eq!(
        reuse.summary(),
        "ran: item changed; BINARY, item dir of compile (2 files: +d.rs -c.rs)"
    );

    let old_schema = String::from_utf8(provable_records::encode(&older).unwrap())
        .unwrap()
        .replace("provable.pass.v11", "provable.pass.v9");
    assert!(old_schema.contains("provable.pass.v9"));
    // The version before this one differs only by what a pass may lack (what was seen of
    // marked data), and is still a pass: read, with that absent.
    let before = old_schema.replace("provable.pass.v9", "provable.pass.v10");
    let read: Pass = provable_records::decode(before.as_bytes()).unwrap();
    assert_eq!((read.key.clone(), read.marks.clone()), (older.key.clone(), None));
    assert!(provable_records::decode::<Pass>(old_schema.as_bytes()).is_err());
    records
        .create(
            &provable_records::Name::new(format!("verdicts/{}.json", "0".repeat(64))).unwrap(),
            old_schema.as_bytes(),
        )
        .unwrap();
    assert!(matches!(
        explain(&records, &shelled, &old_manifest).unwrap(),
        Reuse::Miss { .. }
    ));

    // A pass naming a manifest that is not stored is an error, not a quieter explanation.
    let lost = pass(
        inputs("gone", &[&program], old_src.to_str().unwrap()),
        store_root,
        "2026-01-04T00:00:00.000Z",
    );
    record_pass(&records, &lost).unwrap();
    let gone = inputs("gone", &[&program], new_src.to_str().unwrap());
    assert!(explain(&records, &gone, &new_manifest).is_err());
}
