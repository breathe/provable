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
        env: Default::default(),
        outputs: None,
        consumes: Default::default(),
        copies: vec![],
        item: None,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        borrows: Default::default(),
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
        tests: None,
        system_version: None,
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
            changed: vec!["inputs".to_owned()],
            files: Some(FileChanges {
                added: vec!["dir/d.rs".into()],
                removed: vec!["dir/c.rs".into()],
                changed: vec!["b.rs".into(), "x.sh".into()],
                omitted: 0,
            }),
            env: vec![],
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
    // So is each thing a check may be given: none moves a key without being named.
    type Moves = fn(&mut KeyInputs);
    let fields: [(&str, Moves); 5] = [
        ("env", |k| drop(k.env.insert("CORPUS".into(), "c".into()))),
        ("network", |k| k.network = true),
        ("gpu", |k| k.gpu = true),
        ("borrows", |k| drop(k.borrows.insert("app".into(), "stopped".into()))),
        ("selected", |k| k.selected = vec!["one".into()]),
    ];
    for (field, moves) in fields {
        let mut moved = inputs("unit", &[&program], old_src.to_str().unwrap());
        moves(&mut moved);
        let reuse = explain(&records, &moved, &old_manifest).unwrap();
        let Reuse::Miss { changed, .. } = &reuse else {
            panic!("a miss")
        };
        assert_eq!(changed, &[field]);
        if field == "env" {
            assert_eq!(
                reuse.summary(),
                "ran: env changed since 111111111111 with uncommitted changes; CORPUS is newly set, to c"
            );
        }
    }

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
        .replace("provable.pass.v13", "provable.pass.v9");
    assert!(old_schema.contains("provable.pass.v9"));
    // The three versions before this one differ only by what a pass may lack (its system's
    // version, how its tests ended, what was seen of marked data), and are still passes:
    // read, with that absent.
    for version in ["provable.pass.v10", "provable.pass.v11", "provable.pass.v12"] {
        let before = old_schema.replace("provable.pass.v9", version);
        let read: Pass = provable_records::decode(before.as_bytes()).unwrap();
        assert_eq!(
            (read.key.clone(), read.marks.clone(), read.tests.clone()),
            (older.key.clone(), None, None)
        );
    }
    assert!(provable_records::decode::<Pass>(old_schema.as_bytes()).is_err());
    // A pass of a schema before those, or of one a later provable writes, stops no check
    // from being explained; under the key that is asked for, it is said.
    let later = old_schema.replace("provable.pass.v9", "provable.pass.v9999");
    for (key, unread) in [("0", &old_schema), ("1", &later)] {
        let key = key.repeat(64);
        records
            .create(
                &provable_records::Name::new(format!("passes/{key}.json")).unwrap(),
                unread.as_bytes(),
            )
            .unwrap();
        let key: Key = serde_json::from_value(key.into()).unwrap();
        assert!(find_pass(&records, &key).is_err());
    }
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

/// The crates of provable a crate may depend on (docs/design.md, Crates): a rule of the
/// model is a fact about this table. A crate the table does not name is refused, so a new
/// one is given its place in the design first.
const MAY_DEPEND_ON: &[(&str, &[&str])] = &[
    ("provable-records", &[]),
    ("provable-events", &[]),
    ("provable-event-tools", &["provable-events"]),
    // It fills in what a step's record says a command used, as the record's own type.
    ("provable-supervise", &["provable-steps"]),
    ("provable-trust", &[]),
    ("provable-steps", &["provable-records"]),
    // Deciding runs nothing: records and what they mean, and nothing that starts a process,
    // opens a connection or holds a credential, here or in what it depends on.
    ("provable-judgement", &["provable-records", "provable-steps"]),
    // What reads the kernel does nothing else, and nothing below names it: a run reaches it
    // through its socket.
    ("provable-observe", &[]),
    ("provable-collector", &["provable-observe"]),
    // A computation has only what it declares: no `provable-trust`.
    (
        "provable-computation",
        &[
            "provable-records",
            "provable-events",
            "provable-steps",
            "provable-supervise",
            "provable-judgement",
        ],
    ),
    (
        "provable-observation",
        &[
            "provable-records",
            "provable-events",
            "provable-steps",
            "provable-supervise",
            "provable-judgement",
            "provable-trust",
            "provable-observe",
        ],
    ),
    (
        "provable-effect",
        &[
            "provable-records",
            "provable-events",
            "provable-steps",
            "provable-supervise",
            "provable-judgement",
            "provable-trust",
            // It looks at what it changes before and after, and a reading changes nothing.
            "provable-observation",
        ],
    ),
    (
        "provable-cli",
        &[
            "provable-records",
            "provable-events",
            "provable-steps",
            "provable-supervise",
            "provable-judgement",
            "provable-trust",
            "provable-observe",
            "provable-computation",
            "provable-observation",
            "provable-effect",
        ],
    ),
];

/// A manifest's package name and the crates of provable under `[dependencies]`, those for
/// one system (`[target.….dependencies]`) among them: what it is built from, not what its
/// tests use.
fn package_and_dependencies(manifest: &str) -> (String, Vec<String>) {
    let (mut section, mut package, mut dependencies) = (String::new(), String::new(), vec![]);
    for line in manifest.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            section = header.trim_end_matches(']').to_string();
        } else if section == "package" && line.starts_with("name") {
            package = line.split('"').nth(1).unwrap_or_default().to_string();
        } else if (section == "dependencies" || section.ends_with(".dependencies")) && line.starts_with("provable-") {
            let name = line.split(|c: char| c == '.' || c == '=' || c.is_whitespace()).next();
            dependencies.push(name.unwrap_or_default().to_string());
        }
    }
    (package, dependencies)
}

/// Each crate's manifest, as it was when this test was built: a test under `provable prove`
/// reads no source tree, so what it judges is compiled in.
const MANIFESTS: &[(&str, &str)] = &[
    ("crates/provable_cli", include_str!("../../provable_cli/Cargo.toml")),
    (
        "crates/provable_computation",
        include_str!("../../provable_computation/Cargo.toml"),
    ),
    (
        "crates/provable_effect",
        include_str!("../../provable_effect/Cargo.toml"),
    ),
    (
        "crates/provable_event_tools",
        include_str!("../../provable_event_tools/Cargo.toml"),
    ),
    (
        "crates/provable_events",
        include_str!("../../provable_events/Cargo.toml"),
    ),
    ("crates/provable_judgement", include_str!("../Cargo.toml")),
    (
        "crates/provable_observation",
        include_str!("../../provable_observation/Cargo.toml"),
    ),
    (
        "crates/provable_observe",
        include_str!("../../provable_observe/Cargo.toml"),
    ),
    (
        "crates/provable_collector",
        include_str!("../../provable_collector/Cargo.toml"),
    ),
    (
        "crates/provable_records",
        include_str!("../../provable_records/Cargo.toml"),
    ),
    ("crates/provable_steps", include_str!("../../provable_steps/Cargo.toml")),
    (
        "crates/provable_supervise",
        include_str!("../../provable_supervise/Cargo.toml"),
    ),
    ("crates/provable_trust", include_str!("../../provable_trust/Cargo.toml")),
];

#[test]
fn each_crate_depends_only_on_what_the_design_lets_its_kind() {
    // Every member of the workspace is judged: one added and not listed above fails here.
    let workspace = include_str!("../../../Cargo.toml");
    let members: Vec<&str> = workspace
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("\"crates/")?.strip_suffix("\","))
        .collect();
    assert!(members.len() >= 8, "{members:?}");
    for member in &members {
        assert!(
            MANIFESTS
                .iter()
                .any(|(folder, _)| folder.strip_prefix("crates/") == Some(member)),
            "crates/{member} is a member of the workspace this test does not read"
        );
    }

    for (_, text) in MANIFESTS {
        let (package, dependencies) = package_and_dependencies(text);
        let allowed = MAY_DEPEND_ON
            .iter()
            .find(|(name, _)| *name == package)
            .unwrap_or_else(|| panic!("{package} is not a crate docs/design.md, Crates, names"))
            .1;
        for dependency in &dependencies {
            assert!(
                allowed.contains(&dependency.as_str()),
                "{package} depends on {dependency}, which docs/design.md, Crates, does not let it"
            );
        }
    }

    // A parser is no part of the program with the privilege: what it is built from takes
    // nothing at all.
    assert!(!include_str!("../../provable_observe/Cargo.toml").contains("\n[dependencies]"));

    // The table's own reading of a manifest, on one that has what it must not count.
    let (package, dependencies) = package_and_dependencies(
        "[package]\nname = \"provable-x\"\n[dependencies]\nprovable-records.workspace = true\nserde = \"1\"\n\
         provable-trust = { path = \"../t\" }\n[dev-dependencies]\nprovable-supervise.workspace = true\n\
         [target.'cfg(target_os = \"linux\")'.dependencies]\nprovable-steps.workspace = true\n\
         [target.'cfg(target_os = \"linux\")'.dev-dependencies]\nprovable-events.workspace = true\n",
    );
    assert_eq!(package, "provable-x");
    assert_eq!(dependencies, ["provable-records", "provable-trust", "provable-steps"]);
}

/// Deciding runs nothing: no source of this crate names the standard library's ways to
/// start a process or open a connection. Its tests are not its source.
#[test]
fn nothing_here_starts_a_process_or_opens_a_connection() {
    let sources = [
        ("lib.rs", include_str!("lib.rs")),
        ("admission.rs", include_str!("admission.rs")),
        ("chosen.rs", include_str!("chosen.rs")),
        ("claims.rs", include_str!("claims.rs")),
        ("declared.rs", include_str!("declared.rs")),
        ("deploying.rs", include_str!("deploying.rs")),
        ("ending.rs", include_str!("ending.rs")),
        ("explain.rs", include_str!("explain.rs")),
        ("keying.rs", include_str!("keying.rs")),
        ("manifest.rs", include_str!("manifest.rs")),
        ("metrics.rs", include_str!("metrics.rs")),
        ("moving.rs", include_str!("moving.rs")),
        ("order.rs", include_str!("order.rs")),
        ("recheck.rs", include_str!("recheck.rs")),
        ("schedule.rs", include_str!("schedule.rs")),
        ("slower.rs", include_str!("slower.rs")),
        ("standing.rs", include_str!("standing.rs")),
        ("stopping.rs", include_str!("stopping.rs")),
        ("taking.rs", include_str!("taking.rs")),
        ("target.rs", include_str!("target.rs")),
    ];
    // Every module the crate declares is read: one added and not listed above fails here.
    let declared = sources[0]
        .1
        .lines()
        .filter(|line| line.starts_with("mod ") || line.starts_with("pub mod "))
        .count();
    assert_eq!(
        declared,
        sources.len(),
        "lib.rs declares {declared} modules, with its tests"
    );
    for (name, text) in sources {
        for forbidden in [
            "std::process",
            "process::Command",
            "std::net",
            "TcpStream",
            "UdpSocket",
            "UnixStream",
        ] {
            assert!(!text.contains(forbidden), "{name} names {forbidden}");
        }
    }
}

/// A service may be stopped only when its command said so, or it declares none: every other
/// status, and no answer at all, is a refusal, and only 75 is one to ask again. A version
/// that is healthy is never stopped to go back.
#[test]
fn a_service_may_be_stopped_only_when_that_was_answered() {
    let may = |answer| judge_stop("app", answer).map(|may| may.service().to_owned());
    assert_eq!(may(Answer::NoneDeclared), Ok("app".into()));
    for status in 0..=255 {
        let judged = may(Answer::Ended {
            program: "asks".into(),
            status,
            said: "busy".into(),
        });
        match status {
            0 => assert_eq!(judged, Ok("app".into())),
            75 => assert_eq!(judged, Err(MayNotStop::NotNow("busy".into()))),
            _ => assert!(matches!(judged, Err(MayNotStop::Unknown(_))), "{status}: {judged:?}"),
        }
    }
    assert_eq!(
        may(Answer::None("it was killed".into())),
        Err(MayNotStop::Unknown("it was killed".into()))
    );
    assert!(judge_going_back("app", Err("no answer")).is_ok_and(|may| may.service() == "app"));
    assert!(matches!(judge_going_back("app", Ok(())), Err(MayNotStop::NotNow(_))));
}

/// A command passed only when it ended by itself with 0 and left nothing running, and 0 is not
/// what it declared for "not now": over every way it can end. One that left something running
/// or was stopped is never said to have failed by itself, nor to be asked again.
#[test]
fn a_command_passes_only_by_ending_itself_with_nothing_left() {
    for exit_code in [None, Some(0), Some(1), Some(75)] {
        for gone in [true, false] {
            for stopped in [None, Some(Stopped::TimedOut), Some(Stopped::Interrupted)] {
                for not_now in [None, Some(0), Some(75)] {
                    let ending = Ending {
                        exit_code,
                        gone,
                        stopped,
                    };
                    let by_itself = gone && stopped.is_none();
                    let came = judge_ending(ending, not_now);
                    let said = format!("{ending:?}, not now {not_now:?}: {came:?}");
                    let declared = exit_code.is_some() && exit_code == not_now;
                    let passes = by_itself && exit_code == Some(0) && !declared;
                    assert_eq!(matches!(came, CameTo::Passed(_)), passes, "{said}");
                    assert_eq!(matches!(came, CameTo::NotNow(_)), by_itself && declared, "{said}");
                    assert_eq!(came == CameTo::LeftRunning, !gone, "{said}");
                    assert_eq!(matches!(came, CameTo::Stopped(_)), gone && stopped.is_some(), "{said}");
                }
            }
        }
    }
}

/// The newest run under a key decides, whatever came before it: over every sequence of up
/// to six runs, the pass is refused exactly when the last run failed, and the counts are
/// the sequence's own.
#[test]
fn the_newest_run_under_a_key_decides_over_every_short_history() {
    for length in 0..=6u32 {
        for history in 0..(1u32 << length) {
            let agreed: Vec<bool> = (0..length).map(|at| history & (1 << at) != 0).collect();
            let runs = agreed
                .iter()
                .enumerate()
                .map(|(at, agreed)| (format!("run{at}"), *agreed));
            let seen = since(runs);
            assert_eq!(seen.runs, agreed.len());
            assert_eq!(seen.failed, agreed.iter().filter(|agreed| !**agreed).count());
            let last_failed = agreed.last().is_some_and(|agreed| !agreed);
            assert_eq!(seen.newest_failed.is_some(), last_failed, "{agreed:?}");
            if last_failed {
                assert_eq!(seen.newest_failed, Some(format!("run{}", agreed.len() - 1)));
            }
        }
    }
}

/// What a found pass comes to, case by case: the same pass is refused when what another
/// machine saw of it cannot be read, when its newest run failed, and when the target takes
/// only confined passes and it was not; it is met otherwise, and says a failure it has
/// since passed as a debt.
#[test]
fn a_found_pass_is_met_unless_what_was_seen_since_or_how_it_was_made_says_otherwise() {
    let found_pass = pass(
        inputs("unit", &["/nix/store/aaa-tool/bin/t"], "/nix/store/bbb-src"),
        STORE,
        "t",
    );
    let key = found_pass.key.clone();
    let unmet = || Requirement {
        kind: "check".into(),
        system: "s".into(),
        name: "unit".into(),
        ..Default::default()
    };
    let none = Since::default();
    let here: std::collections::BTreeSet<String> = ["r1".to_string(), "r2".to_string()].into();
    fn of<'a>(
        key: &'a Key,
        pass: &'a Pass,
        since: &'a Since,
        here: &'a std::collections::BTreeSet<String>,
    ) -> Found<'a> {
        Found {
            check: "unit",
            key,
            pass,
            since,
            here,
            unseen: None,
            signed_by: None,
            shared_in: None,
            host: false,
            require_confined: false,
        }
    }
    let found = |seen| of(&key, &found_pass, seen, &here);
    // Met, standing on the pass by its name and run.
    let met = judge_pass(unmet(), &found(&none));
    assert!(met.met && met.why.is_none());
    assert_eq!(met.pass, Some(key.to_string()));
    assert_eq!(met.evidence, Some(format!("{} (run r)", pass_name(&key))));

    // Its newest run failed: refused, naming the run, here or on another machine.
    let failed_here = since([("r1".to_string(), true), ("r2".to_string(), false)].into_iter());
    let refused = judge_pass(unmet(), &found(&failed_here));
    assert!(!refused.met && refused.pass.is_none());
    let why = refused.why.unwrap();
    assert!(why.starts_with("its newest run under this key failed (run r2), after it passed in run r: 1 of 2 runs"));
    let failed_elsewhere = since([("r9".to_string(), false)].into_iter());
    let refused = judge_pass(
        unmet(),
        &Found {
            shared_in: Some("file:///cache"),
            ..found(&failed_elsewhere)
        },
    );
    assert!(
        refused
            .why
            .unwrap()
            .contains("(run r9, on another machine, which shared it in file:///cache)")
    );

    // It failed and has passed since: met, and the debt is said.
    let debt = since(
        [
            ("r1".to_string(), false),
            ("r2".to_string(), true),
            ("r9".to_string(), true),
        ]
        .into_iter(),
    );
    let met = judge_pass(unmet(), &found(&debt));
    assert!(met.met);
    assert!(
        met.evidence
            .unwrap()
            .ends_with("; of 3 runs under this key since (1 seen on another machine), 1 failed and the newest passed")
    );

    // What another machine saw cannot be read: refused before anything else is weighed.
    let refused = judge_pass(
        unmet(),
        &Found {
            unseen: Some("no such object"),
            ..found(&none)
        },
    );
    assert!(!refused.met);
    assert!(refused.why.unwrap().ends_with("cannot be read: no such object"));

    // A target that takes only confined passes refuses this one, which says nothing of how
    // it was confined, and takes a host check's, of which that is not asked.
    let confined = |host| {
        judge_pass(
            unmet(),
            &Found {
                require_confined: true,
                host,
                ..found(&none)
            },
        )
    };
    assert!(!confined(false).met);
    assert!(confined(false).why.unwrap().contains("nothing confined the check"));
    assert!(confined(true).met && confined(true).host);

    // Taken from another machine: the evidence says where, and by which key.
    let taken = judge_pass(
        unmet(),
        &Found {
            signed_by: Some("ABCDEFGHIJKLMNOP".into()),
            shared_in: Some("file:///cache"),
            ..found(&none)
        },
    );
    assert_eq!(taken.signed_by.as_deref(), Some("ABCDEFGHIJKLMNOP"));
    assert!(
        taken
            .evidence
            .unwrap()
            .ends_with("made on another machine: shared in file:///cache, signed by mldsa65 ABCDEFGHIJKL…")
    );
}

/// Why a requirement with no pass is not met depends on whose system the check is: of this
/// machine's, it never passed; of another's, none here says nothing of whether it passed
/// there, and the answer says where its passes would come from.
#[test]
fn a_missing_pass_is_explained_by_whose_system_the_check_is_of() {
    let key = inputs("unit", &["/nix/store/aaa-tool/bin/t"], "/nix/store/bbb-src")
        .key(STORE)
        .unwrap();
    let why = |system: &str, shared_in: Option<&str>, unshared: Option<&str>, explained: Result<Reuse, String>| {
        let missing = Missing {
            key: &key,
            explained,
            failed: false,
            system,
            local_system: "here",
            shared_in,
            unshared,
        };
        let judged = judge_missing(Requirement::default(), &missing);
        assert!(!judged.met);
        judged.why.unwrap()
    };
    assert_eq!(
        why("here", None, None, Ok(Reuse::FirstRun)),
        "no pass: it has never passed"
    );
    assert_eq!(
        why("here", Some("file:///c"), None, Ok(Reuse::FirstRun)),
        "no pass: it has never passed here, and none is shared in file:///c"
    );
    assert!(
        why("there", Some("file:///c"), None, Ok(Reuse::FirstRun))
            .starts_with("no pass here, and none shared in file:///c")
    );
    assert!(why("there", None, Some("refused"), Ok(Reuse::FirstRun)).ends_with("could not be read: refused"));
    assert!(why("there", None, None, Ok(Reuse::FirstRun)).ends_with("reads the passes in its own state folder only"));
    assert_eq!(
        why("here", None, None, Err("earlier passes unreadable: x".into())),
        format!("no pass under its key {key}; earlier passes unreadable: x")
    );
}

/// A required build is met only by the cache holding it: an entry the commit does not
/// declare, and one the cache lacks, are each not met and say which.
#[test]
fn a_required_build_is_met_only_by_what_the_cache_holds() {
    let keys = ["k1".to_string(), "k2".to_string()];
    let judge = |held: Option<&Result<(), String>>| judge_build("s", "app", "c0ffee", held, "file:///c", &keys);
    let held = judge(Some(&Ok(())));
    assert!(held.met && held.why.is_none());
    assert_eq!(
        held.evidence.as_deref(),
        Some("file:///c holds it, signed by one of k1, k2")
    );
    assert_eq!(
        (held.kind.as_str(), held.system.as_str(), held.name.as_str()),
        ("build", "s", "app")
    );
    let lacking = judge(Some(&Err("the cache lacks it".into())));
    assert!(!lacking.met && lacking.evidence.is_none());
    assert_eq!(lacking.why.as_deref(), Some("the cache lacks it"));
    let undeclared = judge(None);
    assert!(!undeclared.met);
    assert_eq!(
        undeclared.why.as_deref(),
        Some("no build entry \"app\" is declared for s at c0ffee")
    );
}

fn offer() -> Requirement {
    Requirement {
        kind: "channel".into(),
        system: "s".into(),
        name: "app".into(),
        ..Default::default()
    }
}

/// A channel offers a check's outputs only when every fact holds: over every combination of
/// them, the offer is met exactly when the target requires the check, its pass names
/// outputs, they are in the store and they were hashed; and what is not met says why.
#[test]
fn a_check_s_outputs_are_offered_only_when_every_fact_holds() {
    let hashes = [
        None,
        Some(Ok("sha256-x".to_string())),
        Some(Err("no such path".to_string())),
    ];
    let passes = [
        None,
        Some(("passes/k.json", None)),
        Some(("passes/k.json", Some("/store/out"))),
    ];
    for required in [false, true] {
        for pass in passes {
            for in_store in [false, true] {
                for hashed in &hashes {
                    let judged = judge_check_offer(
                        offer(),
                        &CheckOffer {
                            check: "build",
                            system: "s",
                            required,
                            pass,
                            in_store,
                            hashed: hashed.as_ref(),
                        },
                    );
                    let all =
                        required && matches!(pass, Some((_, Some(_)))) && in_store && matches!(hashed, Some(Ok(_)));
                    assert_eq!(judged.met, all, "{judged:?}");
                    assert_eq!(judged.why.is_none(), all, "{judged:?}");
                    assert_eq!(judged.evidence.is_some(), all, "{judged:?}");
                    assert_eq!((judged.kind.as_str(), judged.name.as_str()), ("channel", "app"));
                }
            }
        }
    }
    let met = judge_check_offer(
        offer(),
        &CheckOffer {
            check: "build",
            system: "s",
            required: true,
            pass: Some(("passes/k.json", Some("/store/out"))),
            in_store: true,
            hashed: Some(&Ok("sha256-x".into())),
        },
    );
    assert_eq!(met.evidence.as_deref(), Some("/store/out (passes/k.json)"));
}

/// A channel offers a build entry the target requires and a cache holds, with an output
/// named `out`; for this machine's system the output must be here, and another system's is
/// offered on the cache's word.
#[test]
fn a_build_is_offered_from_the_cache_and_must_be_here_only_for_this_system() {
    let judge = |required: bool, held: Option<Result<HeldBuild, &str>>| {
        judge_build_offer(
            offer(),
            &BuildOffer {
                build: "app",
                system: "s",
                commit: "c0ffee",
                required,
                held,
            },
        )
    };
    let held = |out: Option<&'static str>, local: bool, in_store: bool| HeldBuild {
        out,
        cache: "file:///c",
        local,
        in_store,
    };
    for local in [false, true] {
        for in_store in [false, true] {
            let judged = judge(true, Some(Ok(held(Some("/store/app"), local, in_store))));
            assert_eq!(judged.met, !local || in_store, "{judged:?}");
        }
    }
    let here = judge(true, Some(Ok(held(Some("/store/app"), true, true))));
    assert_eq!(here.evidence.as_deref(), Some("/store/app (file:///c holds it)"));
    let away = judge(true, Some(Ok(held(Some("/store/app"), true, false))));
    assert!(away.why.unwrap().contains("nix copy --from file:///c /store/app"));
    assert!(
        judge(true, Some(Ok(held(None, true, true))))
            .why
            .unwrap()
            .ends_with("has no output named out")
    );
    assert_eq!(
        judge(true, Some(Err("the cache lacks it"))).why.as_deref(),
        Some("app, which it offers, is not held: the cache lacks it")
    );
    assert!(
        judge(true, None)
            .why
            .unwrap()
            .starts_with("no build entry \"app\" is declared for s at c0ffee")
    );
    // Not required: refused whatever is held.
    assert!(!judge(false, Some(Ok(held(Some("/store/app"), true, true)))).met);
}

/// A lock is met by the record that holds it, and not met by a contradiction, which it says.
#[test]
fn a_lock_is_met_by_its_record_and_refused_by_a_contradiction() {
    let written = judge_lock("s", Ok("locks/c/s.json"));
    assert!(written.met && written.why.is_none());
    assert_eq!(written.evidence.as_deref(), Some("locks/c/s.json"));
    let conflict = judge_lock("s", Err("another lock names other outputs"));
    assert!(!conflict.met && conflict.evidence.is_none());
    assert_eq!(conflict.why.as_deref(), Some("another lock names other outputs"));
    assert_eq!(
        (conflict.kind.as_str(), conflict.system.as_str(), conflict.name.as_str()),
        ("lock", "s", "lock")
    );
}

/// A commit's lock stands on its parent's when each entry new or replaced is endorsed by a
/// key the parent trusted, with a signature that verifies; a parent that trusts none lets
/// any lock stand; and an entry the parent has the same needs nothing.
#[test]
fn a_new_authority_needs_an_endorsement_the_parent_trusted_and_that_verifies() {
    let entry = |as_parent: bool, endorsement: Option<(&'static str, &'static str)>| LockedAuthority {
        name: "signer",
        as_parent,
        statement: b"statement".to_vec(),
        endorsement,
    };
    let good = |public: &str, statement: &[u8], signature: &str| {
        Ok(public == "root-public" && statement == b"statement" && signature == "good")
    };
    let trusted = [("root", "root-public")];
    let judge = |entries: &[LockedAuthority], endorsers: &[(&str, &str)]| endorsed(entries, endorsers, &good);
    // The first lock: nothing is trusted yet, so nothing is asked.
    assert_eq!(judge(&[entry(false, None)], &[]), Ok(None));
    // Unchanged since the parent: nothing is asked, endorsed or not.
    assert_eq!(judge(&[entry(true, None)], &trusted), Ok(None));
    assert_eq!(judge(&[entry(false, Some(("root", "good")))], &trusted), Ok(None));
    assert_eq!(
        judge(&[entry(false, None)], &trusted),
        Ok(Some("signer is new or replaced, and nothing endorsed it".into()))
    );
    assert_eq!(
        judge(&[entry(false, Some(("other", "good")))], &trusted),
        Ok(Some(
            "signer is endorsed by other, which the parent's lock does not trust to endorse".into()
        ))
    );
    assert_eq!(
        judge(&[entry(false, Some(("root", "bad")))], &trusted),
        Ok(Some("signer's endorsement by root does not verify".into()))
    );
    // One bad entry among good ones refuses the lock.
    assert!(
        judge(&[entry(true, None), entry(false, Some(("root", "bad")))], &trusted)
            .unwrap()
            .is_some()
    );
    // What could not be told is an error, and the requirement says it.
    let cannot = |_: &str, _: &[u8], _: &str| Err("no verifier".to_string());
    let failed = endorsed(&[entry(false, Some(("root", "good")))], &trusted, &cannot);
    assert_eq!(failed, Err("no verifier".into()));
    let unmet = judge_authorities("authorities.lock", failed);
    assert!(!unmet.met);
    assert_eq!(unmet.why.as_deref(), Some("no verifier"));
    assert!(judge_authorities("authorities.lock", Ok(None)).met);
}

/// What a target requires of claims, over every set of up to three claims' bearings:
/// `uncontradicted` is met exactly when none is not borne out, `borne_out` exactly when
/// every one is borne out, and what is not met names the first claim that falls short.
#[test]
fn claims_are_met_by_their_bearings_as_the_target_requires() {
    let bearings = [Bearing::BorneOut, Bearing::NotBorneOut, Bearing::Unobserved];
    let mut sets: Vec<Vec<Bearing>> = vec![vec![]];
    for length in 1..=3 {
        for index in 0..3usize.pow(length) {
            sets.push((0..length).map(|at| bearings[index / 3usize.pow(at) % 3]).collect());
        }
    }
    for set in sets {
        let names: Vec<String> = (0..set.len()).map(|at| format!("claim{at}")).collect();
        let claims: Vec<(&str, &str, Bearing)> = set
            .iter()
            .enumerate()
            .map(|(at, bearing)| (names[at].as_str(), "said", *bearing))
            .collect();
        let uncontradicted = judge_claims(ClaimsRequired::Uncontradicted, Ok(&claims));
        let first = set.iter().position(|bearing| *bearing == Bearing::NotBorneOut);
        assert_eq!(uncontradicted.met, first.is_none(), "{set:?}");
        assert_eq!(
            uncontradicted.why,
            first.map(|at| format!("claim{at}: said")),
            "{set:?}"
        );
        let borne_out = judge_claims(ClaimsRequired::BorneOut, Ok(&claims));
        let first = set.iter().position(|bearing| *bearing != Bearing::BorneOut);
        assert_eq!(borne_out.met, first.is_none(), "{set:?}");
        assert_eq!(borne_out.why, first.map(|at| format!("claim{at}: said")), "{set:?}");
        assert_eq!(
            (borne_out.kind.as_str(), borne_out.name.as_str()),
            ("claims", "borne_out")
        );
    }
    let unjudged = judge_claims(ClaimsRequired::Uncontradicted, Err("no parent"));
    assert!(!unjudged.met);
    assert_eq!(
        unjudged.why.as_deref(),
        Some("the claims could not be judged: no parent")
    );
    assert_eq!(unjudged.name, "uncontradicted");
}

/// What a command generated is up to date only when it generated files, and each is
/// committed at its path with the same content. A link cannot be compared so, and is refused.
#[test]
fn what_is_generated_is_up_to_date_only_when_every_file_is_committed_as_it_is() {
    let file = |content: &str| Entry::File {
        sha256: provable_records::hash(content),
        executable: false,
    };
    let of = |entries: &[(&str, Entry)]| Manifest {
        entries: entries
            .iter()
            .map(|(path, entry)| (path.to_string(), entry.clone()))
            .collect(),
    };
    let committed = of(&[("a", file("one")), ("b", file("two")), ("unrelated", file("three"))]);
    let judged = |made: &[(&str, Entry)]| judge_generated(&of(made), &committed);
    let folder = (".", Entry::Directory);

    assert_eq!(
        judged(&[folder.clone(), ("a", file("one")), ("b", file("two"))]),
        Ok(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(judged(std::slice::from_ref(&folder)), Err(NotCommitted::Nothing));
    assert_eq!(
        judged(&[("a", file("other")), ("b", file("two")), ("new", file("one"))]),
        Err(NotCommitted::Differs(vec!["a".to_owned(), "new".to_owned()]))
    );
    let link = Entry::Link { target: "b".into() };
    assert_eq!(
        judged(&[("a", file("one")), ("b", link)]),
        Err(NotCommitted::Link("b".to_owned()))
    );
}

/// A family reading a folder inside a producer's outputs lists only entries directly under
/// that folder and follows relative symbolic links whose targets stay inside the outputs.
#[test]
fn manifest_children_and_internal_links_resolve_shared_items() {
    let file = |content: &str| Entry::File {
        sha256: provable_records::hash(content),
        executable: false,
    };
    let manifest = Manifest {
        entries: [
            (".", Entry::Directory),
            ("items", Entry::Directory),
            ("items/a", Entry::Directory),
            ("items/a/bin", file("bytes-a")),
            ("items/b", Entry::Directory),
            ("items/b/bin", file("bytes-b")),
            ("fast", Entry::Directory),
            (
                "fast/a",
                Entry::Link {
                    target: "../items/a".into(),
                },
            ),
            (
                "fast/b",
                Entry::Link {
                    target: "../items/b".into(),
                },
            ),
            ("slow", Entry::Directory),
            (
                "slow/b",
                Entry::Link {
                    target: "../items/b".into(),
                },
            ),
            ("slow/chain", Entry::Link { target: "b".into() }),
            (
                "slow/broken",
                Entry::Link {
                    target: "../items/missing".into(),
                },
            ),
            (
                "slow/loop_a",
                Entry::Link {
                    target: "loop_b".into(),
                },
            ),
            (
                "slow/loop_b",
                Entry::Link {
                    target: "loop_a".into(),
                },
            ),
            (
                "slow/outside",
                Entry::Link {
                    target: "../../elsewhere".into(),
                },
            ),
            (
                "slow/abs",
                Entry::Link {
                    target: "/nix/store/x".into(),
                },
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    };

    assert_eq!(manifest.children(None), ["fast", "items", "slow"]);
    assert_eq!(manifest.children(Some("fast")), ["a", "b"]);
    assert_eq!(
        manifest.children(Some("slow")),
        ["abs", "b", "broken", "chain", "loop_a", "loop_b", "outside"]
    );
    assert!(manifest.children(Some("absent")).is_empty());

    assert_eq!(manifest.resolve_internal("fast/a"), Ok("items/a".to_owned()));
    assert_eq!(manifest.resolve_internal("slow/b"), Ok("items/b".to_owned()));
    assert_eq!(manifest.resolve_internal("slow/chain"), Ok("items/b".to_owned()));
    assert_eq!(manifest.resolve_internal("items/a"), Ok("items/a".to_owned()));
    // External and absolute links are kept as-is.
    assert_eq!(manifest.resolve_internal("slow/outside"), Ok("slow/outside".to_owned()));
    assert_eq!(manifest.resolve_internal("slow/abs"), Ok("slow/abs".to_owned()));
    // Broken internal links and cycles are errors.
    assert!(manifest.resolve_internal("slow/broken").is_err());
    assert!(manifest.resolve_internal("slow/loop_a").is_err());
    // Following the link gives the item's own manifest, shared between `fast` and `slow`.
    let target = manifest.resolve_internal("slow/b").unwrap();
    assert_eq!(manifest.under(&target), manifest.under("items/b"));
}
