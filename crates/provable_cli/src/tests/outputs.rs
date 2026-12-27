//! A check's outputs: kept, read by other checks, let go and made again; families.

use super::*;

/// A check that declares `outputs` fills an empty folder; a pass adds it to the store by its
/// content, holds it by a root of its own and names it. A hit holds the outputs again. They
/// are released and deleted after 7 days unused, or as soon as the check makes others, and
/// are made again only when asked for.
#[test]
fn a_checks_latest_outputs_are_held_and_the_ones_it_lets_go_are_deleted() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    // Everything a collection takes and the next run needs is made again, the same.
    let sources = || {
        let _ = fs::create_dir(&src);
        fs::write(src.join("a.txt"), "one\n").unwrap();
        // `same` makes the same outputs every time; `stamp` names its scratch folder in
        // them, which no two runs share.
        let same = acts(
            store.path(),
            "same",
            &[
                "file $OUT exists",
                "is $OUT $HOME/outputs",
                "take line a.txt",
                "write $OUT/copy.txt $line",
            ],
        );
        let stamp = acts(
            store.path(),
            "stamp",
            &["write $OUT/fixed.txt fixed", "write $OUT/where.txt $HOME"],
        );
        let producing = |name: &str, program: &str| Spec {
            outputs: Some("OUT".into()),
            ..spec(name, program, &src)
        };
        vec![producing("same", &same), producing("stamp", &stamp)]
    };
    let nix = FakeNix::new(store.path(), sources());
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let outputs =
        |report: &crate::report::Report, index: usize| report.outcomes[index].record.output["outputs"].clone();
    let path = |report: &crate::report::Report, index: usize| {
        PathBuf::from(
            outputs(report, index)["path"]
                .as_str()
                .expect("the step names its outputs"),
        )
    };

    // A pass: the folder is in the store under the check's name, held, and named by the
    // step and by the pass, with its manifest.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{first:#?}"
    );
    let made = path(&first, 0);
    assert!(made.starts_with(store.path()) && made.to_str().unwrap().ends_with("-same-outputs"));
    assert_eq!(fs::read_to_string(made.join("copy.txt")).unwrap(), "one\n");
    assert!(phase_names(&first.outcomes[0].record).contains(&"outputs".to_owned()));
    let key = first.outcomes[0].record.key.clone().unwrap();
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let root = crate::roots::outputs_root(cache.path(), &flake, "same");
    assert_eq!(outputs(&first, 0)["root"], root.display().to_string().as_str());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), made);
    let stored_pass = |key: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key}.json"))).unwrap()).unwrap()
    };
    let pass = stored_pass(&key);
    assert_eq!(pass["schema"], "provable.pass.v13");
    assert_eq!(pass["key_inputs"]["outputs"], "OUT");
    assert_eq!(pass["outputs"]["path"], made.to_str().unwrap());
    let manifest = fs::read_to_string(state.path().join(pass["outputs"]["manifest"].as_str().unwrap())).unwrap();
    assert!(manifest.contains("copy.txt"), "{manifest}");
    assert_eq!(pass["outputs"]["manifest"], outputs(&first, 0)["manifest"]);
    // The scratch folder, which held the outputs folder, is gone: the store has them.
    let scratch = PathBuf::from(&first.outcomes[0].record.processes[0].directory);
    assert!(!scratch.parent().unwrap().exists());

    // A collection leaves held outputs alone. A hit names the same outputs and marks them
    // used, without running anything.
    let stamped = path(&first, 1);
    let removed = collect(store.path(), cache.path());
    assert!(made.exists() && stamped.exists(), "{removed:?}");
    assert!(removed.contains(&"src".to_owned()), "{removed:?}");
    *nix.specs.borrow_mut() = sources();
    aged(&root, std::time::Duration::from_secs(6 * 24 * 60 * 60));
    let reused = check(&nix, &options).unwrap();
    assert_eq!(
        states(&reused),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{reused:#?}"
    );
    assert_eq!(path(&reused, 0), made);
    let since_use = fs::metadata(root.join("used"))
        .unwrap()
        .modified()
        .unwrap()
        .elapsed()
        .unwrap();
    assert!(since_use < std::time::Duration::from_secs(60), "{since_use:?}");

    // Unused for more than 7 days, the outputs are released and deleted from the store,
    // named by the step that let them go; a check's own root, unused as long, is not. The
    // passes stand without them: nothing consumes these outputs, so nothing makes them again.
    let week = crate::roots::OUTPUTS_TTL + std::time::Duration::from_secs(60);
    let check_root = crate::roots::check_root(cache.path(), &flake, "stamp");
    let stamp_root = crate::roots::outputs_root(cache.path(), &flake, "stamp");
    aged(&root, week);
    aged(&stamp_root, week);
    aged(&check_root, week);
    let released = check(&nix, &options).unwrap();
    assert_eq!(
        states(&released),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{released:#?}"
    );
    let expired = released.outcomes[0].record.output["roots"]["expired"].clone();
    assert_eq!(expired.as_array().unwrap().len(), 2, "{expired}");
    assert_eq!(expired[0]["root"], root.display().to_string().as_str());
    assert_eq!(expired[0]["unused_days"], 7);
    assert_eq!(
        expired[0]["released"],
        serde_json::json!({ "path": made.to_str().unwrap(), "deleted": true })
    );
    assert!(check_root.exists() && !root.exists());
    assert!(!made.exists() && !stamped.exists());
    assert_eq!(
        outputs(&released, 0),
        serde_json::json!({ "path": made.to_str().unwrap(), "manifest": pass["outputs"]["manifest"], "held": false })
    );

    // Named on the command line, a check makes the outputs of its pass again, and says why.
    // The same bytes give the same path, held again.
    let stamp_key = first.outcomes[1].record.key.clone().unwrap();
    let named = Options {
        only: vec!["same".into(), "stamp".into()],
        cache: options.cache.clone(),
        flake: options.flake.clone(),
        ..plain_options(&options.state)
    };
    let remade = check(&nix, &named).unwrap();
    assert_eq!(
        states(&remade),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{remade:#?}"
    );
    let same = &remade.outcomes[0].record;
    assert_eq!(same.key.as_deref(), Some(key.as_str()));
    assert_eq!(same.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(
        same.output["reuse_summary"],
        format!(
            "ran: the outputs of its pass are needed and are no longer in the store ({})",
            made.display()
        )
        .as_str()
    );
    assert_eq!(path(&remade, 0), made);
    assert!(made.join("copy.txt").exists() && same.output["outputs"].get("differs_from_pass").is_none());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), made);

    // Outputs that are not the same when made again: the step holds what it made and says
    // how it differs from what the pass names, file by file. The pass is kept as it was.
    let differs = outputs(&remade, 1)["differs_from_pass"].clone();
    assert_ne!(path(&remade, 1), stamped);
    assert!(path(&remade, 1).join("where.txt").exists());
    assert_eq!(differs["path"], stamped.to_str().unwrap());
    assert_eq!(differs["pass"], format!("passes/{stamp_key}.json").as_str());
    assert_eq!(
        differs["files"]["changed"],
        serde_json::json!(["where.txt"]),
        "{differs}"
    );
    assert_eq!(stored_pass(&stamp_key)["outputs"]["path"], stamped.to_str().unwrap());
    assert_eq!(fs::read_link(stamp_root.join("outputs")).unwrap(), path(&remade, 1));

    // The pass is not rewritten, so what its outputs are from now on is recorded beside
    // it. A later run reuses the pass with the outputs made again, which the store has:
    // a pass whose first outputs are gone is not left naming them for good.
    let now_named = path(&remade, 1);
    assert_eq!(outputs(&remade, 1)["remade"]["earlier"], stamped.to_str().unwrap());
    assert_eq!(
        outputs(&remade, 1)["remade"]["record"],
        format!("remade/{stamp_key}/{}.json", remade.run).as_str()
    );
    let after = check(&nix, &options).unwrap();
    assert_eq!(
        states(&after),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{after:#?}"
    );
    assert_eq!(path(&after, 1), now_named);
    assert!(outputs(&after, 1).get("held").is_none() && now_named.exists());

    // A recheck tries a pass again and leaves its outputs as they are: a check whose
    // outputs do not repeat passes again, what it made instead is named, and the count
    // says so. The outputs the pass names are still held.
    let again = check(
        &nix,
        &Options {
            cache: options.cache.clone(),
            flake: options.flake.clone(),
            recheck: true,
            ..plain_options(&options.state)
        },
    )
    .unwrap();
    assert_eq!(
        states(&again),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{again:#?}"
    );
    assert!(outputs(&again, 0).get("made_again").is_none());
    assert_eq!(again.outcomes[0].record.output["recheck"]["agreed"], true);
    assert_eq!(path(&again, 1), now_named);
    let instead = outputs(&again, 1)["made_again"].clone();
    assert_eq!(instead["path"], now_named.to_str().unwrap());
    assert_eq!(
        instead["files"]["changed"],
        serde_json::json!(["where.txt"]),
        "{instead}"
    );
    assert_eq!(fs::read_link(stamp_root.join("outputs")).unwrap(), now_named);
    assert!(now_named.join("where.txt").exists());
    let (this_run, _) = again.rechecked.unwrap();
    assert_eq!(
        (this_run.rechecked, this_run.contradicted, this_run.outputs_differed),
        (2, 0, 1)
    );
    assert_eq!(path(&check(&nix, &options).unwrap(), 1), now_named);

    // A check holds its latest outputs only: when it makes others, the ones it held are
    // let go and deleted at once, named by the step.
    let other = store.path().join("src2");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a.txt"), "two\n").unwrap();
    let mut moved = sources();
    moved[0].inputs = other.to_str().unwrap().into();
    *nix.specs.borrow_mut() = moved;
    let replaced = check(&nix, &options).unwrap();
    assert_eq!(
        states(&replaced)[0],
        ("same".into(), State::Succeeded),
        "{:#?}",
        replaced.outcomes[0]
    );
    let latest = path(&replaced, 0);
    assert_ne!(latest, made);
    assert_eq!(
        outputs(&replaced, 0)["released"],
        serde_json::json!({ "path": made.to_str().unwrap(), "deleted": true })
    );
    assert!(!made.exists() && latest.exists());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), latest);
    assert!(nix.deleted.borrow().contains(&made.to_str().unwrap().to_owned()));

    // Back at the earlier source, whose pass names outputs that are gone: the pass stands,
    // and the outputs held stay the latest made.
    *nix.specs.borrow_mut() = sources();
    let back = check(&nix, &options).unwrap();
    assert_eq!(states(&back)[0], ("same".into(), State::Reused));
    assert_eq!(outputs(&back, 0)["held"], false);
    assert!(latest.exists());
}

/// Outputs that cannot be stored and held make no pass, and say why: a folder the command
/// removed, a root that cannot be made, a variable provable sets itself or keeps as a cache.
/// A failed check adds nothing to the store. `provable run` gives the same empty folder.
#[test]
fn outputs_that_cannot_be_stored_and_held_make_no_pass() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let producing = |name: &str, steps: &[&str], variable: &str| Spec {
        outputs: Some(variable.into()),
        ..spec(name, &acts(store.path(), name, steps), &src)
    };
    let specs = vec![
        producing("a_removed", &["remove-folder $OUT"], "OUT"),
        producing("b_failed", &["write $OUT/half.txt half", "exit 1"], "OUT"),
        producing("c_home", &[], "HOME"),
        Spec {
            cache: vec!["KEPT".into()],
            ..producing("d_cache", &[], "KEPT")
        },
        producing("e_good", &["write $OUT/ok.txt ok"], "OUT"),
    ];
    let nix = FakeNix::new(store.path(), specs);
    let mut options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let in_store = || {
        let mut names: Vec<_> = fs::read_dir(store.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with("-outputs"))
            .collect();
        names.sort();
        names
    };

    let report = check(&nix, &options).unwrap();
    let causes: Vec<_> = report
        .outcomes
        .iter()
        .map(|o| o.record.cause.as_ref().map(|c| c.code.as_str()))
        .collect();
    assert_eq!(
        causes,
        [
            Some("outputs_missing"),
            Some("check_failed"),
            Some("outputs_refused"),
            Some("outputs_refused"),
            None
        ],
        "{report:#?}"
    );
    // The command passed, so only the cause says what is wrong and where to look.
    let removed = report.outcomes[0].record.cause.as_ref().unwrap();
    assert!(removed.summary.contains("left no folder at"), "{removed:?}");
    assert!(Path::new(removed.details["scratch"].as_str().unwrap()).is_dir());
    assert!(
        !state
            .path()
            .join(format!(
                "passes/{}.json",
                report.outcomes[0].record.key.as_ref().unwrap()
            ))
            .exists()
    );
    // Only the passing check's outputs reached the store.
    assert_eq!(in_store().len(), 1, "{:?}", in_store());
    assert!(in_store()[0].ends_with("-e_good-outputs"));

    // A root that cannot be made: the check ran and passed, and still has no pass.
    options.cache.root = no_cache().root;
    options.only = vec!["e_good".into()];
    options.state = tempfile::tempdir().unwrap().keep();
    let unrooted = check(&nix, &options).unwrap();
    let record = &unrooted.outcomes[0].record;
    let cause = record.cause.as_ref().unwrap();
    assert_eq!((record.state, cause.code.as_str()), (State::Failed, "outputs_unrooted"));
    assert!(
        cause.summary.contains(
            "could not be held from garbage collection under /nonexistent/provable-cache/roots/outputs-e_good-"
        ),
        "{cause:?}"
    );
    assert!(
        !options
            .state
            .join(format!("passes/{}.json", record.key.as_ref().unwrap()))
            .exists()
    );

    // `provable run` sets the same variable to an empty folder in the scratch it keeps.
    let prepared = prepare_run(
        &nix,
        &RunOptions {
            flake: PathBuf::from("."),
            check: "e_good".into(),
            command: vec![],
            state: state.path().into(),
            cache: cache_in(cache.path()),
        },
    )
    .unwrap();
    let folder = prepared.outputs.clone().unwrap();
    assert_eq!(prepared.environment["OUT"], folder.to_str().unwrap());
    assert_eq!(folder, prepared.scratch.join("outputs"));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    assert!(start(&prepared).unwrap().success());
    assert!(folder.join("ok.txt").exists());
    assert_eq!(in_store().len(), 1, "run adds nothing to the store");
    fs::remove_dir_all(prepared.scratch.parent().unwrap()).unwrap();
}

/// Real Nix: a flake check's outputs are added to the store by content, held by a root Nix
/// reports and reused; outputs the check lets go are deleted from the store, and made again,
/// at the same path, when the check is named.
#[test]
fn real_nix_stores_holds_and_remakes_a_checks_outputs() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    // Unique to this run, so the outputs are in no store before it.
    let value = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "write $OUT/value.txt $value" "fill $OUT/empty 0" ];
      inputs = ./src;
      outputs = "OUT";
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(states(&first), [("answer".into(), State::Succeeded)], "{first:#?}");
    let made = first.outcomes[0].record.output["outputs"].clone();
    let path = PathBuf::from(made["path"].as_str().unwrap());
    assert!(path.starts_with("/nix/store") && path.to_str().unwrap().ends_with("-answer-outputs"));
    assert_eq!(
        fs::read_to_string(path.join("value.txt")).unwrap(),
        format!("{value}\n")
    );
    let root = PathBuf::from(made["root"].as_str().unwrap());
    let link = format!("{}/outputs -> ", root.file_name().unwrap().to_str().unwrap());
    assert!(gc_roots(&path).contains(&link), "{}", gc_roots(&path));

    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second), [("answer".into(), State::Reused)], "{second:#?}");
    assert_eq!(second.outcomes[0].record.output["outputs"]["path"], made["path"]);

    // Nix refuses to delete outputs a root holds.
    assert_eq!(NixCli.delete(path.to_str().unwrap()), Ok(false));
    assert!(path.exists());

    // Other outputs: the root holds them, and the earlier ones are deleted from the store.
    fs::write(flake.path().join("src/value.txt"), format!("{value} again\n")).unwrap();
    let third = check(&NixCli, &options).unwrap();
    assert_eq!(states(&third), [("answer".into(), State::Succeeded)], "{third:#?}");
    let latest = third.outcomes[0].record.output["outputs"].clone();
    assert_ne!(latest["path"], made["path"]);
    assert_eq!(
        latest["released"],
        serde_json::json!({ "path": made["path"], "deleted": true })
    );
    assert!(!path.exists());

    // Back at the earlier source: its pass stands though its outputs are gone, and the
    // latest outputs stay held.
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    let fourth = check(&NixCli, &options).unwrap();
    assert_eq!(states(&fourth), [("answer".into(), State::Reused)], "{fourth:#?}");
    assert_eq!(
        fourth.outcomes[0].record.output["outputs"],
        serde_json::json!({ "path": made["path"], "manifest": made["manifest"], "held": false })
    );
    assert!(Path::new(latest["path"].as_str().unwrap()).exists());

    // The same selection can be a target requirement or an explicit request for outputs.
    let named = Options {
        only: vec!["answer".into()],
        flake: options.flake.clone(),
        cache: options.cache.clone(),
        ..plain_options(&options.state)
    };
    let required = crate::check::check_required(&NixCli, &named, &[], None).unwrap();
    assert_eq!(states(&required), [("answer".into(), State::Reused)], "{required:#?}");
    assert!(!path.exists());

    // Named, it makes them again, at the same path.
    let fifth = check(&NixCli, &named).unwrap();
    assert_eq!(states(&fifth), [("answer".into(), State::Succeeded)], "{fifth:#?}");
    let record = &fifth.outcomes[0].record;
    assert_eq!(record.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(record.output["outputs"]["path"], made["path"]);
    assert_eq!(record.output["outputs"]["released"]["path"], latest["path"]);
    assert!(record.output["outputs"].get("differs_from_pass").is_none() && path.join("empty").exists());
    // Let go of what this test made.
    fs::remove_dir_all(&root).unwrap();
}

/// A check that declares `consumes` runs after the checks it names, with each variable set
/// to the store path of that check's outputs, which its key binds. So a producer that ran
/// again and made the same outputs leaves the consumer's pass standing, and outputs that
/// differ run it, naming the files. The gate and `provable run` read the producer's pass.
#[test]
fn a_check_consumes_another_checks_outputs_and_runs_again_only_when_they_differ() {
    use crate::gate::gate;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, a: &str, note: &str| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), a).unwrap();
        fs::write(src.join("note.txt"), note).unwrap();
        src
    };
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    // The producer's outputs hold a.txt alone, so note.txt changes its key and not what it makes.
    let compile = acts(
        store.path(),
        "compile",
        &["take line a.txt", "write $OUT/copy.txt $line"],
    );
    let link = acts(
        store.path(),
        "link",
        &["take line $OBJECTS/copy.txt", "say linked $line"],
    );
    // Named so that the consumer sorts first: it still runs second.
    let producer = |src: &Path| Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &compile, src)
    };
    let consumer = || Spec {
        consumes: [("OBJECTS".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_link", &link, &data)
    };
    let nix = FakeNix::new(store.path(), vec![consumer(), producer(&source("src1", "one\n", "x"))]);
    let mut options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let log = |report: &crate::report::Report, name: &str| {
        fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap()
    };

    // The producer first, then the consumer on what it made.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("z_compile".into(), State::Succeeded),
            ("a_link".into(), State::Succeeded)
        ],
        "{first:#?}"
    );
    assert!(log(&first, "a_link").contains("linked one"));
    let made = first.outcomes[0].record.output["outputs"].clone();
    let consumed = &first.outcomes[1].record.output["consumes"]["OBJECTS"];
    assert_eq!(consumed["check"], "z_compile");
    assert_eq!(
        (&consumed["path"], &consumed["manifest"]),
        (&made["path"], &made["manifest"])
    );
    assert_eq!(consumed["step"], first.outcomes[0].record_name.as_str());
    let key = first.outcomes[1].record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v13");
    assert_eq!(pass["key_inputs"]["consumes"]["OBJECTS"]["path"], made["path"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        [("z_compile".into(), State::Reused), ("a_link".into(), State::Reused)]
    );

    // The producer's inputs change and its outputs do not: it runs, the consumer does not.
    *nix.specs.borrow_mut() = vec![consumer(), producer(&source("src2", "one\n", "y"))];
    let third = check(&nix, &options).unwrap();
    assert_eq!(
        states(&third),
        [("z_compile".into(), State::Succeeded), ("a_link".into(), State::Reused)],
        "{third:#?}"
    );
    assert_eq!(third.outcomes[0].record.output["outputs"]["path"], made["path"]);
    assert_eq!(third.outcomes[1].record.key.as_deref(), Some(key.as_str()));
    // This run used today's producer and an earlier link result. Reading it still
    // distinguishes the two after the checkout changes.
    let view = crate::run_view::read(state.path(), &third.run).unwrap().unwrap();
    let shown = serde_json::to_value(view).unwrap();
    let link_step = &shown["steps"][1];
    assert_eq!(link_step["step"], "a_link");
    assert_eq!(
        link_step["output"]["consumes"]["OBJECTS"]["step"],
        third.outcomes[0].record_name.as_str()
    );
    assert_eq!(link_step["output"]["reuse"]["run"], first.run);
    assert_eq!(
        link_step["output"]["scheduled"],
        third.outcomes[1].record.output["scheduled"]
    );

    // The outputs differ: the consumer runs, and says which outputs and which files.
    let changed = vec![consumer(), producer(&source("src3", "two\n", "y"))];
    *nix.specs.borrow_mut() = changed.clone();
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(
        states(&fourth),
        [
            ("z_compile".into(), State::Succeeded),
            ("a_link".into(), State::Succeeded)
        ],
        "{fourth:#?}"
    );
    assert!(log(&fourth, "a_link").contains("linked two"));
    let record = &fourth.outcomes[1].record;
    assert_eq!(record.output["reuse"]["changed"], serde_json::json!(["consumes"]));
    let change = &record.output["reuse"]["consumed"][0];
    assert_eq!(change["earlier"], made["path"]);
    assert_eq!(change["now"], fourth.outcomes[0].record.output["outputs"]["path"]);
    assert_eq!(change["files"]["changed"], serde_json::json!(["copy.txt"]));
    assert_eq!(
        record.output["reuse_summary"],
        "ran: consumes changed; OBJECTS, the outputs of z_compile (1 file: ~copy.txt)"
    );

    // Naming the consumer alone brings its producer with it.
    options.only = vec!["a_link".into()];
    let named = check(&nix, &options).unwrap();
    assert_eq!(
        states(&named),
        [("z_compile".into(), State::Reused), ("a_link".into(), State::Reused)]
    );
    options.only = vec![];

    // The gate runs nothing: the consumer's key follows from the producer's pass.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["a_link".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = plain_gate_options(Path::new("."), state.path());
    let realised = nix.realised.borrow().len();
    let admitted = gate(&nix, &gate_options).unwrap();
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    assert_eq!(nix.realised.borrow().len(), realised, "the gate runs nothing");
    // And `provable run` gives the consumer the same outputs.
    let run = |nix: &FakeNix| {
        prepare_run(
            nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: "a_link".into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
    };
    let prepared = run(&nix).unwrap();
    assert_eq!(
        prepared.environment["OBJECTS"],
        fourth.outcomes[0].record.output["outputs"]["path"].as_str().unwrap()
    );
    fs::remove_dir_all(&prepared.scratch).unwrap();

    // A producer with no pass as it is now: the gate says so, and run says what to do.
    let failing = acts(store.path(), "failing", &["exit 1"]);
    let unmade = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &failing, &source("src4", "three\n", "y"))
    };
    *nix.specs.borrow_mut() = vec![consumer(), unmade];
    let refused = gate(&nix, &gate_options).unwrap();
    let requirement = &refused.admission.requirements[0];
    let why = requirement.why.clone().unwrap();
    assert!(
        !requirement.met && why.contains("z_compile, whose outputs a_link consumes, has no pass"),
        "{why}"
    );
    let error = run(&nix).unwrap_err();
    assert!(
        error.contains("has no pass") && error.contains("run `provable prove a_link` first"),
        "{error}"
    );

    // A producer that fails: the consumer does not start, and says whose outputs it lacks.
    let failed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&failed),
        [
            ("z_compile".into(), State::Failed),
            ("a_link".into(), State::NotStarted)
        ]
    );
    let cause = failed.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "producer_not_passed");
    assert_eq!(cause.details["producer"], "z_compile");
    assert!(!failed.all_passed());

    // Declarations that cannot be ordered are refused before anything runs.
    let declared = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        check(&nix, &options).unwrap_err()
    };
    let error = declared(vec![consumer()]);
    assert!(error.contains("\"z_compile\", which is not declared"), "{error}");
    let error = declared(vec![consumer(), spec("z_compile", &compile, &data)]);
    assert!(error.contains("declares no outputs"), "{error}");
    let circular = Spec {
        consumes: [("LINKED".to_owned(), "a_link".to_owned())].into(),
        ..producer(&data)
    };
    let error = declared(vec![
        Spec {
            outputs: Some("OUT".into()),
            ..consumer()
        },
        circular,
    ]);
    assert!(error.contains("in a circle"), "{error}");

    // A variable provable sets itself, or the check's own outputs, cannot name what it consumes.
    for (variable, outputs) in [("HOME", None), ("OUT", Some("OUT")), ("objects", None)] {
        *nix.specs.borrow_mut() = vec![
            Spec {
                consumes: [(variable.to_owned(), "z_compile".to_owned())].into(),
                outputs: outputs.map(str::to_owned),
                ..spec("a_link", &link, &data)
            },
            changed[1].clone(),
        ];
        let report = check(&nix, &options).unwrap();
        let cause = report.outcomes[1].record.cause.as_ref().expect(variable);
        assert_eq!(cause.code, "consumes_refused", "{variable}");
    }
}

/// Whether a check's outputs are needed is decided when what it consumes is known, not before
/// the run (docs/design.md, Checks keyed by what they consume). A check behind one that had to
/// run, and that made what it made before, is reused by its key: its missing outputs are made
/// again when it was named or a check with no pass reads them, and only then.
#[test]
fn missing_outputs_behind_a_check_that_ran_are_made_again_when_needed() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let folder = |name: &str, value: &str| {
        let folder = store.path().join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.txt"), value).unwrap();
        folder
    };
    let script = |name: &str, lines: &[&str]| acts(store.path(), name, lines);
    let core = script("core", &["write $OUT/core.txt the same"]);
    let app = script("app", &["take line $CORE/core.txt", "write $OUT/app.txt $line"]);
    let link = script("link", &["take line $APP/app.txt", "say linked $line"]);
    let data = folder("data", "x\n");
    // `core` makes the same whatever its source holds.
    let specs = |source: &Path, read_by_link: &Path, always: bool| {
        vec![
            Spec {
                outputs: Some("OUT".into()),
                always,
                ..spec("core", &core, source)
            },
            Spec {
                outputs: Some("OUT".into()),
                consumes: [("CORE".to_owned(), "core".to_owned())].into(),
                ..spec("app", &app, &data)
            },
            Spec {
                consumes: [("APP".to_owned(), "app".to_owned())].into(),
                ..spec("link", &link, read_by_link)
            },
        ]
    };
    let nix = FakeNix::new(store.path(), specs(&folder("one", "1\n"), &data, false));
    let run = |only: &[&str]| {
        let options = Options {
            only: only.iter().map(|name| (*name).to_owned()).collect(),
            cache: cache_in(cache.path()),
            ..plain_options(state.path())
        };
        let report = check(&nix, &options).unwrap();
        let made = report.outcomes[1].record.output["outputs"]["path"].as_str().unwrap();
        (states(&report), PathBuf::from(made))
    };
    let ended = |core: State, app: State, link: State| {
        vec![
            ("core".to_owned(), core),
            ("app".to_owned(), app),
            ("link".to_owned(), link),
        ]
    };
    let (_, made) = run(&[]);

    // Nothing needs them: `link` has a pass for what `app` makes.
    fs::remove_dir_all(&made).unwrap();
    *nix.specs.borrow_mut() = specs(&folder("two", "2\n"), &data, false);
    assert_eq!(run(&[]).0, ended(State::Succeeded, State::Reused, State::Reused));
    assert!(!made.exists());

    // `app` is named.
    *nix.specs.borrow_mut() = specs(&folder("three", "3\n"), &data, false);
    assert_eq!(
        run(&["app", "link"]).0,
        ended(State::Succeeded, State::Succeeded, State::Reused)
    );
    assert!(made.exists());

    // `link` has no pass, so it reads them.
    fs::remove_dir_all(&made).unwrap();
    let other = folder("other", "y\n");
    *nix.specs.borrow_mut() = specs(&folder("four", "4\n"), &other, false);
    assert_eq!(run(&[]).0, ended(State::Succeeded, State::Succeeded, State::Succeeded));
    assert!(made.exists());

    // The same behind a check that runs every time.
    fs::remove_dir_all(&made).unwrap();
    let five = folder("five", "5\n");
    *nix.specs.borrow_mut() = specs(&five, &other, true);
    assert_eq!(run(&[]).0, ended(State::Succeeded, State::Reused, State::Reused));
    assert!(!made.exists());
    assert_eq!(
        run(&["app", "link"]).0,
        ended(State::Succeeded, State::Succeeded, State::Reused)
    );
    assert!(made.exists());
}

/// A check that runs although it has a pass reads what it consumes, as one with no pass does:
/// so what is missing of it is made again, when the newest run under its key failed and when
/// the run was asked to try its pass again.
#[test]
fn missing_outputs_are_made_again_for_a_check_whose_pass_is_not_taken() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("a.txt"), "x\n").unwrap();
    let broken = store.path().join("broken");
    let app = acts(store.path(), "app", &["write $OUT/app.txt made"]);
    let link = acts(
        store.path(),
        "link",
        &["take line $APP/app.txt", &format!("file {} absent", broken.display())],
    );
    let specs = vec![
        Spec {
            outputs: Some("OUT".into()),
            ..spec("app", &app, &data)
        },
        Spec {
            consumes: [("APP".to_owned(), "app".to_owned())].into(),
            ..spec("link", &link, &data)
        },
    ];
    let nix = FakeNix::new(store.path(), specs);
    let options = |recheck: bool| Options {
        only: vec!["link".into()],
        cache: cache_in(cache.path()),
        recheck,
        ..plain_options(state.path())
    };
    let run = |recheck: bool| {
        let report = check(&nix, &options(recheck)).unwrap();
        let made = report.outcomes[0].record.output["outputs"]["path"].as_str().unwrap();
        (states(&report), PathBuf::from(made))
    };
    let ended = |app: State, link: State| vec![("app".to_owned(), app), ("link".to_owned(), link)];
    let (_, made) = run(false);

    // Its pass is contradicted, and then what it reads goes.
    fs::write(&broken, "").unwrap();
    assert_eq!(run(true).0, ended(State::Reused, State::Failed));
    fs::remove_file(&broken).unwrap();
    fs::remove_dir_all(&made).unwrap();
    assert_eq!(run(false).0, ended(State::Succeeded, State::Succeeded));
    assert!(made.exists());

    // The pass holds again, and is not to be taken.
    fs::remove_dir_all(&made).unwrap();
    assert_eq!(run(false).0, ended(State::Reused, State::Reused));
    assert!(!made.exists());
    // Behind another run it is not tried, and nothing is made for it: that is no failure.
    let within = crate::check::Within {
        left: &|| 1000.0,
        overrun: false,
    };
    let behind = crate::check::check_within(&nix, &options(true), Some(within)).unwrap();
    assert_eq!(states(&behind), ended(State::Reused, State::NotStarted));
    assert_eq!(behind.outcomes[1].record.cause.as_ref().unwrap().code, "not_rechecked");
    assert!(!made.exists());
    assert_eq!(run(true).0, ended(State::Succeeded, State::Succeeded));
    assert!(made.exists());
}

/// Real Nix: a flake's check consumes another's outputs by their store path, and a change
/// the producer's outputs do not carry reruns the producer and not the consumer.
#[test]
fn real_nix_a_check_consumes_outputs_and_is_reused_when_they_are_the_same() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::create_dir(flake.path().join("data")).unwrap();
    // Unique to this run, so the outputs are in no store before it.
    let value = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    fs::write(flake.path().join("src/note.txt"), "first\n").unwrap();
    fs::write(flake.path().join("data/expected.txt"), format!("{value}\n")).unwrap();
    // One program for the four commands, each told its steps in the flake:
    // - `link`: the outputs are in the store, so they cannot be written; the consumer reads
    //   them beside its own inputs.
    // - `pin`: a host check that generates a committed file.
    // - `tests`: a member is given a copy of its item, outside the store.
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      compile = {{
        command = [ ./tool "--steps" "take value value.txt" "write $OUT/value.txt $value" ];
        inputs = ./src;
        outputs = "OUT";
      }};
      link = {{
        command = [
          ./tool "--steps"
          "starts $OBJECTS /nix/store/ && ends $OBJECTS -compile-outputs || exit 3"
          "write $OBJECTS/written x && exit 4 || say it cannot be written"
          "take made $OBJECTS/value.txt" "take expected expected.txt" "is $made $expected"
        ];
        inputs = ./data;
        consumes = {{ OBJECTS = "compile"; }};
      }};
      tests = {{
        command = [
          ./tool "--steps"
          "starts $ITEM /nix/store/ && exit 5 || say it is a copy"
          "ends $ITEM /item/value.txt || exit 6"
          "take made $ITEM" "take expected expected.txt" "is $made $expected"
        ];
        inputs = ./data;
        each = {{ ITEM = "compile"; }};
        needs = [ "pin" ];
      }};
      pin = {{
        command = [ ./tool "--steps" "take line expected.txt" "write $GENERATED/expected.txt $line" ];
        inputs = ./data;
        generates = "GENERATED";
        always = true;
        host = true;
      }};
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("compile".into(), State::Succeeded),
            ("link".into(), State::Succeeded),
            ("pin".into(), State::Succeeded),
            ("tests.value.txt".into(), State::Succeeded)
        ],
        "{first:#?}"
    );
    let made = first.outcomes[0].record.output["outputs"]["path"].clone();
    assert_eq!(first.outcomes[1].record.output["consumes"]["OBJECTS"]["path"], made);

    // A file the outputs do not carry: the producer runs and makes the same store path.
    fs::write(flake.path().join("src/note.txt"), "second\n").unwrap();
    let second = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&second),
        [
            ("compile".into(), State::Succeeded),
            ("link".into(), State::Reused),
            ("pin".into(), State::Succeeded),
            ("tests.value.txt".into(), State::Reused)
        ],
        "{second:#?}"
    );
    assert_eq!(second.outcomes[0].record.output["outputs"]["path"], made);
    assert_eq!(
        second.outcomes[0].record.output["reuse"]["files"]["changed"],
        serde_json::json!(["note.txt"])
    );
    // Let go of what this test made.
    fs::remove_dir_all(first.outcomes[0].record.output["outputs"]["root"].as_str().unwrap()).unwrap();
}

/// Outputs a step reads that vanish from the store before it reads them: the step says the
/// store no longer has them, and whether a root of provable's let them go (which process,
/// when and why) or nothing of provable's did, so something else deleted them. Every
/// release a root makes is recorded in the roots folder for this.
#[test]
fn a_step_whose_input_vanished_says_whether_provable_released_it() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let test = acts(store.path(), "test", &["take line $BINARY", "say tested $line"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
                ..spec("a_tests", &test, &data)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, &src)
            },
        ],
    );
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("z_compile".to_owned(), State::Succeeded),
            ("a_tests.a".to_owned(), State::Succeeded)
        ]
    );
    let outputs = PathBuf::from(first.outcomes[0].record.output["outputs"]["path"].as_str().unwrap());
    let member = |report: &crate::report::Report| {
        let outcome = report.outcomes.iter().find(|o| o.name == "a_tests.a").unwrap();
        assert_eq!(outcome.record.state, State::Failed);
        outcome.record.cause.clone().unwrap()
    };

    // The member runs again (its command changed), and as it starts something other than
    // provable deletes the outputs it reads.
    let test = acts(store.path(), "test2", &["take line $BINARY", "say tested again $line"]);
    nix.specs.borrow_mut()[0] = Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &test, &data)
    };
    *nix.vanishes.borrow_mut() = Some((format!("{test}.drv^out"), outputs.clone()));
    let second = check(&nix, &options).unwrap();
    let cause = member(&second);
    assert_eq!(cause.code, "item_unreadable");
    assert!(
        cause.summary.ends_with(&format!(
            "the store no longer has {}, and no root of provable's on this machine released it, so something else deleted it",
            outputs.display()
        )),
        "{}",
        cause.summary
    );
    assert_eq!(cause.details["gone"]["released"], serde_json::json!([]));

    // A root of provable's let them go: the step names the process, when and why.
    crate::roots::release(&nix, &cache.path().join("roots"), &outputs, "evicted");
    let third = check(&nix, &options).unwrap();
    let cause = member(&third);
    let released = &cause.details["gone"]["released"];
    assert_eq!(released.as_array().unwrap().len(), 1, "{cause:?}");
    assert_eq!(released[0]["pid"], std::process::id());
    assert_eq!(released[0]["why"], "evicted");
    assert!(
        cause.summary.contains(&format!(
            "the store no longer has {}, which process {} (",
            outputs.display(),
            std::process::id()
        )) && cause.summary.ends_with("(evicted)"),
        "{}",
        cause.summary
    );
}

/// Families reading folders inside one producer's outputs (`compile/fast`, `compile/slow`)
/// share items via internal relative links without copying them: each family runs only its
/// linked items, shared `members` reaches mixed, default-only, and apart-only items regardless
/// of which families are scheduled, stale or misplaced `members` names and empty folders fail,
/// editing one item leaves shared items reused, ordinary `each` does not follow internal links,
/// and the gate judges the families from the producer's manifest alone.
#[test]
fn families_read_folders_of_one_producers_outputs_via_internal_links() {
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::DeclaredMember;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let folder = store.path().join(name);
        fs::create_dir(&folder).unwrap();
        folder
    };
    let (src1, src2, data) = (folder("src1"), folder("src2"), folder("data"));
    for (dir, a_val) in [(&src1, "a-v1"), (&src2, "a-v2")] {
        fs::write(dir.join("a.txt"), a_val).unwrap();
        fs::write(dir.join("b.txt"), "b-v1").unwrap();
        fs::write(dir.join("c.txt"), "c-v1").unwrap();
    }

    let compile = acts(
        store.path(),
        "compile",
        &[
            "take a a.txt && write $OUT/a $a",
            "take b b.txt && write $OUT/b $b",
            "take c c.txt && write $OUT/c $c",
            "link ../a $OUT/fast/a",
            "link ../b $OUT/fast/b",
            "link ../b $OUT/slow/b",
            "link ../c $OUT/slow/c",
        ],
    );
    let test = acts(store.path(), "test", &["take v $ITEM && say $v $TAG"]);
    let producer = |src: &Path| Spec {
        outputs: Some("OUT".into()),
        ..spec("compile", &compile, src)
    };
    let member = |tag: &str, drv: &str| DeclaredMember {
        env: [("TAG".to_owned(), tag.to_owned())].into(),
        realise: vec![drv.to_owned()],
    };
    // Shared `members` passed to both families: `a` (fast-only), `b` (mixed), `c` (slow-only).
    let shared_members: std::collections::BTreeMap<String, DeclaredMember> = [
        ("a".to_owned(), member("only-fast", "a.drv^out")),
        ("b".to_owned(), member("mixed", "b.drv^out")),
        ("c".to_owned(), member("only-slow", "c.drv^out")),
    ]
    .into();
    let fast = Spec {
        each: [("ITEM".to_owned(), "compile/fast".to_owned())].into(),
        members: shared_members.clone(),
        ..spec("tests", &test, &data)
    };
    let slow = Spec {
        each: [("ITEM".to_owned(), "compile/slow".to_owned())].into(),
        members: shared_members.clone(),
        ..spec("tests-slow", &test, &data)
    };
    let nix = FakeNix::new(store.path(), vec![producer(&src1), fast.clone(), slow.clone()]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };

    let first = check(&nix, &options).unwrap();
    let mut ended = states(&first);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [
            ("compile".into(), State::Succeeded),
            ("tests-slow.b".into(), State::Succeeded),
            ("tests-slow.c".into(), State::Succeeded),
            ("tests.a".into(), State::Succeeded),
            ("tests.b".into(), State::Succeeded),
        ]
    );
    // Each member saw its own TAG across both families (mixed `b`, fast-only `a`, slow-only `c`).
    for (step, expected) in [
        ("tests.a", "a-v1 only-fast"),
        ("tests.b", "b-v1 mixed"),
        ("tests-slow.b", "b-v1 mixed"),
        ("tests-slow.c", "c-v1 only-slow"),
    ] {
        let log = fs::read_to_string(first.run_dir.join(format!("logs/{step}.log"))).unwrap();
        assert!(log.contains(expected), "{step}: {log}");
    }

    // Scheduling only one family (`tests-slow`) or one member (`tests-slow.c`) validates the
    // same regardless of which families were scheduled, and reuses passes cleanly.
    // Also verify `tests` alone never realises `c.drv^out` and `tests-slow` never realises `a.drv^out`.
    for only in [
        vec!["tests-slow".into()],
        vec!["tests-slow.c".into()],
        vec!["tests".into()],
    ] {
        let scoped = check(
            &nix,
            &Options {
                only,
                ..options.clone()
            },
        )
        .unwrap();
        assert!(scoped.all_passed(), "{scoped:#?}");
    }
    {
        let fresh_state = tempfile::tempdir().unwrap();
        nix.realised.borrow_mut().clear();
        let slow_only = check(
            &nix,
            &Options {
                state: fresh_state.path().into(),
                only: vec!["tests-slow".into()],
                ..options.clone()
            },
        )
        .unwrap();
        assert!(slow_only.all_passed(), "{slow_only:#?}");
        let realised = nix.realised.borrow().clone();
        assert!(realised.iter().any(|d| d == "c.drv^out"), "{realised:?}");
        assert!(!realised.iter().any(|d| d == "a.drv^out"), "{realised:?}");
    }

    // Changing only `a` (via a new store path `src2`) reruns `compile` and `tests.a`, leaving
    // `tests.b`, `tests-slow.b`, and `tests-slow.c` reused because their resolved item
    // manifests (`b` and `c`) are unchanged.
    *nix.specs.borrow_mut() = vec![producer(&src2), fast.clone(), slow.clone()];
    let second = check(&nix, &options).unwrap();
    let mut ended = states(&second);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [
            ("compile".into(), State::Succeeded),
            ("tests-slow.b".into(), State::Reused),
            ("tests-slow.c".into(), State::Reused),
            ("tests.a".into(), State::Succeeded),
            ("tests.b".into(), State::Reused),
        ]
    );

    // The gate judges both families (and a single family alone) from stored passes and
    // manifests alone, requiring only the members in each folder.
    let target = provable_judgement::declared::Target {
        checks: [(
            "test-system".into(),
            vec!["compile".into(), "tests".into(), "tests-slow".into()],
        )]
        .into(),
        ..Default::default()
    };
    let slow_only_target = provable_judgement::declared::Target {
        checks: [("test-system".into(), vec!["compile".into(), "tests-slow".into()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    nix.targets.borrow_mut().insert("slow".into(), slow_only_target);
    let gate_for = |target: &str| {
        gate(
            &nix,
            &GateOptions {
                target: target.into(),
                commit: Some("commit-1".into()),
                cache_root: cache.path().into(),
                publish: false,
                ..plain_gate_options(Path::new("."), state.path())
            },
        )
        .unwrap()
    };
    let judged = gate_for("main");
    assert!(judged.admission.admitted, "{:#?}", judged.admission);
    let required: Vec<&str> = judged.admission.requirements.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        required,
        ["compile", "tests.a", "tests.b", "tests-slow.b", "tests-slow.c"]
    );
    let judged_slow = gate_for("slow");
    assert!(judged_slow.admission.admitted, "{:#?}", judged_slow.admission);
    let slow_req: Vec<&str> = judged_slow
        .admission
        .requirements
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(slow_req, ["compile", "tests-slow.b", "tests-slow.c"]);

    // Stale member name (present in neither `fast` nor `slow`) is refused with `no_such_item`.
    let mut stale_members = shared_members.clone();
    stale_members.insert("stale".into(), member("gone", "stale.drv^out"));
    *nix.specs.borrow_mut() = vec![
        producer(&src2),
        Spec {
            members: stale_members.clone(),
            ..fast.clone()
        },
        Spec {
            members: stale_members,
            ..slow.clone()
        },
    ];
    let stale_run = check(&nix, &options).unwrap();
    let stale_step = stale_run.outcomes.iter().find(|o| o.name == "tests").unwrap();
    assert_eq!(stale_step.record.state, State::Failed);
    assert_eq!(
        stale_step.record.cause.as_ref().map(|c| c.code.as_str()),
        Some("no_such_item")
    );

    // Misplaced per-family member (`slow` alone declaring `a`, which is only in `fast` and
    // not in `fast.members`) is also refused with `no_such_item`.
    *nix.specs.borrow_mut() = vec![
        producer(&src2),
        Spec {
            members: Default::default(),
            ..fast.clone()
        },
        Spec {
            members: [("a".to_owned(), member("wrong-family", "a.drv^out"))].into(),
            ..slow.clone()
        },
    ];
    let misplaced = check(&nix, &options).unwrap();
    let misplaced_step = misplaced.outcomes.iter().find(|o| o.name == "tests-slow").unwrap();
    assert_eq!(misplaced_step.record.state, State::Failed);
    assert_eq!(
        misplaced_step.record.cause.as_ref().map(|c| c.code.as_str()),
        Some("no_such_item")
    );

    // An empty projection folder (`compile/absent`) is refused with `no_items`.
    let empty_fam = Spec {
        each: [("ITEM".to_owned(), "compile/absent".to_owned())].into(),
        ..spec("tests-empty", &test, &data)
    };
    *nix.specs.borrow_mut() = vec![producer(&src2), empty_fam];
    let empty_run = check(&nix, &options).unwrap();
    let empty_step = empty_run.outcomes.iter().find(|o| o.name == "tests-empty").unwrap();
    assert_eq!(empty_step.record.state, State::Failed);
    assert_eq!(
        empty_step.record.cause.as_ref().map(|c| c.code.as_str()),
        Some("no_items")
    );

    // Ordinary `each` (`compile`, without `/<folder>`) keeps top-level symbolic links as links
    // rather than dereferencing them to another item.
    let link_compile = acts(
        store.path(),
        "link_compile",
        &["write $OUT/real hello", "link real $OUT/alias"],
    );
    let link_producer = Spec {
        outputs: Some("OUT".into()),
        ..spec("link_compile", &link_compile, &src1)
    };
    let link_check = acts(store.path(), "link_check", &["say ok"]);
    let plain_family = Spec {
        each: [("ITEM".to_owned(), "link_compile".to_owned())].into(),
        ..spec("plain", &link_check, &data)
    };
    let plain_nix = FakeNix::new(store.path(), vec![link_producer, plain_family]);
    let plain_run = check(&plain_nix, &options).unwrap();
    assert!(plain_run.all_passed(), "{plain_run:#?}");
    let key_of = |name: &str| {
        plain_run
            .outcomes
            .iter()
            .find(|o| o.name == name)
            .unwrap()
            .record
            .key
            .clone()
    };
    assert_ne!(
        key_of("plain.alias"),
        key_of("plain.real"),
        "ordinary each must not collapse a top-level link into its target"
    );

    // Invalid folder paths in `each` are refused by `order`.
    for bad in ["compile/", "compile/..", "compile/a/../b", "compile//a"] {
        let broken = Spec {
            each: [("ITEM".to_owned(), bad.to_owned())].into(),
            ..spec("tests", &test, &data)
        };
        assert!(
            provable_judgement::order::order(&[producer(&src1), broken]).is_err(),
            "{bad}"
        );
    }
}

/// What one member of a family reads by name is declared for it alone (`members`): it runs
/// again when that changes and the others do not, only what a member that runs names is
/// fetched, and what it names is held from collection. A name the shell, provable or another
/// declaration sets, and a declaration for no member, are refused. The gate and
/// `provable run` take a member with the same variables.
#[test]
fn a_member_runs_again_for_its_own_variables_and_no_other_members() {
    use crate::gate::gate;
    use provable_judgement::declared::DeclaredMember;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let folder = |name: &str| {
        let folder = store.path().join(name);
        fs::create_dir(&folder).unwrap();
        folder
    };
    let (src, data) = (folder("src"), folder("data"));
    for item in ["a", "b"] {
        fs::write(src.join(format!("{item}.txt")), item).unwrap();
    }
    for dataset in ["small-1", "small-2", "large-1", "shared-1", "shared-2"] {
        fs::write(store.path().join(dataset), dataset).unwrap();
    }
    let path = |dataset: &str| store.path().join(dataset).to_str().unwrap().to_owned();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let test = acts(
        store.path(),
        "test",
        &["take read $WEIGHTS", "take common $SHARED", "say $MODE $read $common"],
    );
    let producer = Spec {
        outputs: Some("OUT".into()),
        ..spec("compile", &compile, &src)
    };
    // A member's datasets, each a path of its own to build or fetch.
    let member = |datasets: &[(&str, &str)]| DeclaredMember {
        env: datasets.iter().map(|(v, d)| ((*v).to_owned(), path(d))).collect(),
        realise: datasets.iter().map(|(_, d)| format!("{d}.drv^out")).collect(),
    };
    let family = |a: &[(&str, &str)], b: &[(&str, &str)]| Spec {
        each: [("BINARY".to_owned(), "compile".to_owned())].into(),
        env: [("MODE".to_owned(), "strict".to_owned())].into(),
        members: [("a".to_owned(), member(a)), ("b".to_owned(), member(b))].into(),
        ..spec("tests", &test, &data)
    };
    let small = |n: u32, shared: u32| {
        [
            ("WEIGHTS", format!("small-{n}")),
            ("SHARED", format!("shared-{shared}")),
        ]
    };
    let large = |shared: u32| {
        [
            ("WEIGHTS", "large-1".to_owned()),
            ("SHARED", format!("shared-{shared}")),
        ]
    };
    let declared = |n: u32, shared: u32| {
        let (a, b) = (small(n, shared), large(shared));
        let refs = |of: &[(&'static str, String); 2]| of.clone().map(|(v, d)| (v, d));
        let (a, b) = (refs(&a), refs(&b));
        family(
            &a.each_ref().map(|(v, d)| (*v, d.as_str())),
            &b.each_ref().map(|(v, d)| (*v, d.as_str())),
        )
    };
    let nix = FakeNix::new(store.path(), vec![producer.clone(), declared(1, 1)]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    // What a run of the family as declared did to each member, and what it fetched.
    let run = |family: Spec| {
        *nix.specs.borrow_mut() = vec![producer.clone(), family];
        nix.realised.borrow_mut().clear();
        let report = check(&nix, &options).unwrap();
        let fetched: Vec<String> = nix
            .realised
            .borrow()
            .iter()
            .filter(|d| d.contains("-"))
            .cloned()
            .collect();
        (report, fetched)
    };
    let ended = |report: &crate::report::Report| states(report)[1..].iter().map(|(_, s)| *s).collect::<Vec<_>>();
    let wants = |fetched: &[String], dataset: &str| fetched.iter().any(|d| d == &format!("{dataset}.drv^out"));

    let (first, _) = run(declared(1, 1));
    assert_eq!(ended(&first), [State::Succeeded, State::Succeeded], "{first:#?}");
    let said = |report: &crate::report::Report, member: &str| {
        fs::read_to_string(report.run_dir.join(format!("logs/{member}.log"))).unwrap()
    };
    assert!(said(&first, "tests.a").contains("strict small-1 shared-1"));
    assert!(said(&first, "tests.b").contains("strict large-1 shared-1"));

    // One member's dataset: that member runs, says which variable moved, and the other's
    // large one is not asked for.
    let (small_moved, fetched) = run(declared(2, 1));
    assert_eq!(
        ended(&small_moved),
        [State::Succeeded, State::Reused],
        "{small_moved:#?}"
    );
    assert_eq!(
        small_moved.outcomes[1].record.output["reuse_summary"],
        format!(
            "ran: env changed; WEIGHTS was {}, now {}",
            path("small-1"),
            path("small-2")
        )
    );
    assert!(wants(&fetched, "small-2") && !wants(&fetched, "large-1"), "{fetched:?}");
    // One both read: both run. And as it was before: both reused, nothing fetched.
    let (shared_moved, _) = run(declared(2, 2));
    assert_eq!(ended(&shared_moved), [State::Succeeded, State::Succeeded]);
    let (back, fetched) = run(declared(2, 1));
    assert_eq!(ended(&back), [State::Reused, State::Reused]);
    assert!(fetched.is_empty(), "{fetched:?}");

    // The gate finds the same keys and fetches nothing; `provable run` gives the same.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["tests".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let admitted = gate(&nix, &plain_gate_options(Path::new("."), state.path())).unwrap();
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    assert!(nix.realised.borrow().is_empty());
    let prepared = prepare_run(
        &nix,
        &RunOptions {
            flake: PathBuf::from("."),
            check: "tests.b".into(),
            command: vec![],
            state: state.path().into(),
            cache: options.cache.clone(),
        },
    )
    .unwrap();
    assert_eq!(prepared.environment["WEIGHTS"], path("large-1"));
    assert_eq!(prepared.environment["MODE"], "strict");
    fs::remove_dir_all(&prepared.scratch).unwrap();

    // Declarations that would be read by nobody, or be one of two values.
    let refused = |family: Spec, step: usize| {
        let (report, _) = run(family);
        let cause = report.outcomes[step].record.cause.clone().unwrap();
        (cause.code, cause.summary)
    };
    let mut misspelt = declared(2, 1);
    let own = misspelt.members.remove("b").unwrap();
    misspelt.members.insert("bb".into(), own);
    let (code, summary) = refused(misspelt, 1);
    assert_eq!(code, "no_such_item");
    assert!(
        summary.contains("[\"bb\"]") && summary.contains("[\"a\", \"b\"]"),
        "{summary}"
    );
    let mut twice = declared(2, 1);
    twice.env.insert("WEIGHTS".into(), path("small-1"));
    assert_eq!(refused(twice, 1).0, "env_refused");
    for variable in ["HOME", "BINARY", "lower"] {
        let mut taken = declared(2, 1);
        taken.env = [(variable.to_owned(), "x".to_owned())].into();
        let (code, summary) = refused(taken, 1);
        assert_eq!(code, "env_refused", "{variable}");
        assert!(summary.contains(variable), "{summary}");
    }
    nix.dev_envs
        .borrow_mut()
        .insert("shell.drv".into(), dev_env(&[("MODE", "loose")], ""));
    let mut in_shell = declared(2, 1);
    in_shell.shell = Some(ShellRef {
        path: path("shell"),
        drv: "shell.drv".into(),
    });
    let (code, summary) = refused(in_shell, 1);
    assert_eq!(code, "env_refused");
    assert!(summary.contains("its shell sets it too"), "{summary}");
    let mut no_family = declared(2, 1);
    no_family.each.clear();
    *nix.specs.borrow_mut() = vec![producer.clone(), no_family];
    assert!(check(&nix, &options).unwrap_err().contains("is no family"));

    // A dataset left out is absent: the test that needs it fails, and the other stands.
    let mut left_out = declared(2, 1);
    left_out.members.get_mut("b").unwrap().env.remove("WEIGHTS");
    let (short, _) = run(left_out);
    assert_eq!(ended(&short), [State::Reused, State::Failed], "{short:#?}");

    // Held: a collection takes the datasets no member last ran with, and leaves the rest.
    let (_, _) = run(declared(2, 2));
    let mut again = options.clone();
    again.recheck = true;
    assert!(check(&nix, &again).unwrap().all_passed());
    let gone = collect(store.path(), cache.path());
    for (dataset, kept) in [
        ("small-1", false),
        ("small-2", true),
        ("large-1", true),
        ("shared-1", false),
        ("shared-2", true),
    ] {
        assert_eq!(!gone.contains(&dataset.to_owned()), kept, "{dataset}: {gone:?}");
    }
}

/// A family: a check with `each` is one step for each item at the top of its producer's
/// outputs, named `<check>.<item>` and keyed by that item alone, so an item that did not
/// change keeps its pass when another did. The gate requires every member, from the
/// producer's pass, and `provable run` takes one member by name.
#[test]
fn a_family_is_one_step_for_each_item_and_each_runs_again_only_when_its_item_differs() {
    use crate::gate::gate;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, files: &[(&str, &str)]| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        for (file, text) in files {
            fs::write(src.join(file), text).unwrap();
        }
        src
    };
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    // Each .txt file becomes one item; note.md changes the producer's key and no item.
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    // A member reads its item, and says what else is in the folder that holds it.
    let test = acts(
        store.path(),
        "test",
        &[
            "take line $BINARY",
            "say tested $line",
            "parent beside $BINARY",
            "each $beside/* say sees $name",
        ],
    );
    // Named so that the family sorts first: it still runs second.
    let producer = |src: &Path| Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &compile, src)
    };
    let family = || Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &test, &data)
    };
    let both = [("a.txt", "one\n"), ("b.txt", "two\n"), ("note.md", "x")];
    let nix = FakeNix::new(store.path(), vec![family(), producer(&source("src1", &both))]);
    let mut options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let log = |report: &crate::report::Report, name: &str| {
        fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap()
    };
    let all = |compile: State, a: State, b: State| {
        vec![
            ("z_compile".to_owned(), compile),
            ("a_tests.a".to_owned(), a),
            ("a_tests.b".to_owned(), b),
        ]
    };

    // The producer, then one step for each item it made, each on its own item alone.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        all(State::Succeeded, State::Succeeded, State::Succeeded),
        "{first:#?}"
    );
    let seen = log(&first, "a_tests.a");
    assert!(
        seen.contains("tested one") && seen.contains("sees a") && !seen.contains("sees b"),
        "{seen}"
    );
    assert!(log(&first, "a_tests.b").contains("tested two"));
    let member = &first.outcomes[1];
    assert_eq!(
        member.record_name.as_str(),
        format!("runs/{}/steps/02_a_tests.a.json", first.run)
    );
    let item = &member.record.output["item"];
    assert_eq!(
        (&item["variable"], &item["check"], &item["name"]),
        (&"BINARY".into(), &"z_compile".into(), &"a".into())
    );
    assert_eq!(item["step"], first.outcomes[0].record_name.as_str());
    let key_a = member.record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key_a}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v13");
    assert_eq!(pass["key_inputs"]["check"], "a_tests.a");
    assert_eq!(pass["key_inputs"]["item"]["manifest"], item["manifest"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), all(State::Reused, State::Reused, State::Reused));

    // One item differs: the producer runs, that member runs and names the item, the other
    // keeps its pass though the outputs that hold its item are other outputs.
    let changed = [("a.txt", "one\n"), ("b.txt", "TWO\n"), ("note.md", "x")];
    *nix.specs.borrow_mut() = vec![family(), producer(&source("src2", &changed))];
    let third = check(&nix, &options).unwrap();
    assert_eq!(
        states(&third),
        all(State::Succeeded, State::Reused, State::Succeeded),
        "{third:#?}"
    );
    assert_ne!(
        third.outcomes[0].record.output["outputs"]["path"],
        first.outcomes[0].record.output["outputs"]["path"]
    );
    assert_eq!(third.outcomes[1].record.key.as_deref(), Some(key_a.as_str()));
    let record = &third.outcomes[2].record;
    assert_eq!(record.output["reuse"]["changed"], serde_json::json!(["item"]));
    assert_eq!(record.output["reuse"]["item"]["name"], "b");
    assert_eq!(
        record.output["reuse_summary"],
        "ran: item changed; BINARY, item b of z_compile (1 file: ~.)"
    );
    assert!(log(&third, "a_tests.b").contains("tested TWO"));

    // A new item is a new member, and the others keep their passes.
    let three = [
        ("a.txt", "one\n"),
        ("b.txt", "TWO\n"),
        ("c.txt", "three\n"),
        ("note.md", "x"),
    ];
    let grown = vec![family(), producer(&source("src3", &three))];
    *nix.specs.borrow_mut() = grown.clone();
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(
        states(&fourth),
        [
            ("z_compile".to_owned(), State::Succeeded),
            ("a_tests.a".to_owned(), State::Reused),
            ("a_tests.b".to_owned(), State::Reused),
            ("a_tests.c".to_owned(), State::Succeeded),
        ],
        "{fourth:#?}"
    );
    assert_eq!(
        fourth.outcomes[3].record.output["reuse_summary"],
        "ran: no earlier pass"
    );

    // One member by name brings the producer and no other member; the family's name is all
    // of them; an item the outputs do not hold is one failed step that lists them.
    options.only = vec!["a_tests.b".into()];
    let one = check(&nix, &options).unwrap();
    assert_eq!(
        states(&one),
        [
            ("z_compile".to_owned(), State::Reused),
            ("a_tests.b".to_owned(), State::Reused)
        ]
    );
    options.only = vec!["a_tests.b".into(), "a_tests".into()];
    assert_eq!(check(&nix, &options).unwrap().outcomes.len(), 4);
    options.only = vec!["a_tests.d".into()];
    let absent = check(&nix, &options).unwrap();
    assert_eq!(
        states(&absent),
        [
            ("z_compile".to_owned(), State::Reused),
            ("a_tests".to_owned(), State::Failed)
        ]
    );
    let cause = absent.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "no_such_item");
    assert_eq!(cause.details["items"], serde_json::json!(["a", "b", "c"]));
    options.only = vec![];

    // The gate runs nothing: the members are the items the producer's pass lists, and the
    // family is required member by member.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = provable_judgement::declared::Target {
        checks: [("test-system".to_owned(), vec!["a_tests".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = plain_gate_options(Path::new("."), state.path());
    let realised = nix.realised.borrow().len();
    let admitted = gate(&nix, &gate_options).unwrap();
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    let required: Vec<&str> = admitted
        .admission
        .requirements
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(required, ["a_tests.a", "a_tests.b", "a_tests.c"]);
    assert_eq!(nix.realised.borrow().len(), realised, "the gate runs nothing");

    // `provable run` takes one member, and gives it a copy of its item alone.
    let run = |nix: &FakeNix, check: &str| {
        prepare_run(
            nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: check.into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
    };
    let error = run(&nix, "a_tests").unwrap_err();
    assert!(
        error.contains("name one of [\"a_tests.a\", \"a_tests.b\", \"a_tests.c\"]"),
        "{error}"
    );
    let prepared = run(&nix, "a_tests.c").unwrap();
    let item = Path::new(&prepared.environment["BINARY"]);
    assert_eq!(fs::read_to_string(item).unwrap(), "three\n");
    assert_eq!(item, prepared.scratch.join("item/c"));
    fs::remove_dir_all(&prepared.scratch).unwrap();

    // A member with no pass: the gate names that member, and the others stand.
    let moved = [
        ("a.txt", "ONE\n"),
        ("b.txt", "TWO\n"),
        ("c.txt", "three\n"),
        ("note.md", "x"),
    ];
    let failing = acts(store.path(), "failing", &["take line $BINARY", "differs $line ONE"]);
    let fails_on_a = || Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &failing, &data)
    };
    *nix.specs.borrow_mut() = vec![fails_on_a(), producer(&source("src4", &moved))];
    let partly = check(&nix, &options).unwrap();
    assert_eq!(
        states(&partly)[1..],
        [
            ("a_tests.a".to_owned(), State::Failed),
            ("a_tests.b".to_owned(), State::Succeeded),
            ("a_tests.c".to_owned(), State::Succeeded),
        ],
        "{partly:#?}"
    );
    let refused = gate(&nix, &gate_options).unwrap();
    let met: Vec<(&str, bool)> = refused
        .admission
        .requirements
        .iter()
        .map(|r| (r.name.as_str(), r.met))
        .collect();
    assert_eq!(met, [("a_tests.a", false), ("a_tests.b", true), ("a_tests.c", true)]);
    assert!(!refused.admission.admitted);

    // A producer with no pass as it is now: the members cannot be known, and the gate says so.
    let broken = acts(store.path(), "broken", &["exit 1"]);
    let unmade = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &broken, &source("src5", &both))
    };
    *nix.specs.borrow_mut() = vec![family(), unmade];
    let refused = gate(&nix, &gate_options).unwrap();
    let requirement = &refused.admission.requirements[0];
    let why = requirement.why.clone().unwrap();
    assert_eq!(requirement.name, "a_tests");
    assert!(
        why.contains("z_compile, whose outputs a_tests consumes, has no pass"),
        "{why}"
    );
    // And when it fails, the family is one step that did not start.
    let failed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&failed),
        [
            ("z_compile".to_owned(), State::Failed),
            ("a_tests".to_owned(), State::NotStarted)
        ]
    );
    assert_eq!(
        failed.outcomes[1].record.cause.as_ref().unwrap().code,
        "producer_not_passed"
    );

    // Outputs that hold nothing, an item that cannot name a step, and a member named as a
    // declared check is: each is one failed step, never a family that passes with no member.
    let nothing = acts(store.path(), "nothing", &[]);
    let refusal = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        let report = check(&nix, &options).unwrap();
        let outcome = report
            .outcomes
            .iter()
            .find(|o| o.name == "a_tests")
            .expect("the family's step");
        assert_eq!(outcome.record.state, State::Failed);
        outcome.record.cause.clone().unwrap().code
    };
    let empty = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &nothing, &data)
    };
    assert_eq!(refusal(vec![family(), empty]), "no_items");
    let spaced = producer(&source("src6", &[("x y.txt", "one\n")]));
    assert_eq!(refusal(vec![family(), spaced]), "item_refused");
    let taken = spec("a_tests.a", &nothing, &data);
    assert_eq!(refusal(vec![family(), taken, grown[1].clone()]), "item_refused");

    // A variable provable sets itself cannot name the item.
    *nix.specs.borrow_mut() = vec![
        Spec {
            each: [("HOME".to_owned(), "z_compile".to_owned())].into(),
            ..spec("a_tests", &test, &data)
        },
        grown[1].clone(),
    ];
    let report = check(&nix, &options).unwrap();
    assert_eq!(report.outcomes[1].record.cause.as_ref().unwrap().code, "each_refused");

    // Declarations refused before anything runs: two variables, and consuming from a family.
    let declared = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        check(&nix, &options).unwrap_err()
    };
    let two = Spec {
        each: [
            ("A".to_owned(), "z_compile".to_owned()),
            ("B".to_owned(), "z_compile".to_owned()),
        ]
        .into(),
        ..family()
    };
    let error = declared(vec![two, grown[1].clone()]);
    assert!(error.contains("names 2 variables in `each`"), "{error}");
    let from_family = Spec {
        consumes: [("TESTED".to_owned(), "a_tests".to_owned())].into(),
        ..spec("b_report", &nothing, &data)
    };
    let producing_family = Spec {
        outputs: Some("RESULT".into()),
        ..family()
    };
    let error = declared(vec![producing_family, from_family, grown[1].clone()]);
    assert!(error.contains("which is a family"), "{error}");
}

/// A pass whose outputs the store no longer has stands as it is, and the checks that
/// consume those outputs are keyed by what the pass names. The producer makes them again
/// only when a check that reads them is to run or when an admitted target's channel offers
/// them (docs/design.md, Checks keyed by what they consume).
#[test]
fn outputs_that_are_gone_are_made_again_only_when_a_check_that_reads_them_runs() {
    use crate::admit::{AdmitOptions, Step};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, a: &str| {
        let src = store.path().join(name);
        let _ = fs::create_dir(&src);
        fs::write(src.join("a.txt"), a).unwrap();
        src
    };
    let data = |name: &str| {
        let dir = store.path().join(name);
        let _ = fs::create_dir(&dir);
        dir
    };
    let compile = acts(store.path(), "compile", &["take line a.txt", "write $OUT/copy $line"]);
    let link = acts(store.path(), "link", &["take line $OBJECTS/copy", "say linked $line"]);
    let test = acts(store.path(), "test", &["take line $BINARY", "say tested $line"]);
    let specs = |src: &Path, link_data: &str| {
        vec![
            Spec {
                consumes: [("OBJECTS".to_owned(), "z_compile".to_owned())].into(),
                ..spec("a_link", &link, &data(link_data))
            },
            Spec {
                each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
                ..spec("b_tests", &test, &data("data"))
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, src)
            },
        ]
    };
    let one = source("src1", "one\n");
    let nix = FakeNix::new(store.path(), specs(&one, "data"));
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let system = "test-system".to_owned();
    let required = provable_judgement::declared::Target {
        checks: [(
            system.clone(),
            vec!["z_compile".to_owned(), "a_link".to_owned(), "b_tests".to_owned()],
        )]
        .into(),
        ..Default::default()
    };
    let offering = provable_judgement::declared::Target {
        channel: [(
            system,
            [(
                "objects".to_owned(),
                provable_judgement::declared::Offered::Check("z_compile".into()),
            )]
            .into(),
        )]
        .into(),
        ..required.clone()
    };
    nix.targets.borrow_mut().insert("required".into(), required);
    nix.targets.borrow_mut().insert("offering".into(), offering);
    // The channel of `offering` is published, so into a repository of the test's own.
    let repo = tempfile::tempdir().unwrap();
    commits(repo.path(), &["one"]);
    let admit_target = |target: &str| {
        let (mut checked, mut admitted) = (vec![], None);
        let ended = admit(
            &nix,
            &AdmitOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: target.into(),
                cache: cache_in(cache.path()),
                binary_cache: Default::default(),
                wait: Default::default(),
                hints: vec![],
                interrupted: Default::default(),
                jobs: 1,
                observer: None,
                of: Default::default(),
            },
            &mut |step| match step {
                Step::Checked(report) => checked = states(report),
                Step::Gated(report) => admitted = Some(report.admission.admitted),
                Step::Built(_) | Step::OffLine { .. } => {}
            },
        );
        assert!(
            !matches!(
                ended,
                Err(_) | Ok(Came::ChecksFailed | Came::Interrupted | Came::Refused)
            ),
            "{ended:?}"
        );
        assert_eq!(admitted, Some(true));
        checked
    };
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let all = |compile: State, link: State, test: State| {
        vec![
            ("z_compile".to_owned(), compile),
            ("a_link".to_owned(), link),
            ("b_tests.copy".to_owned(), test),
        ]
    };
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        all(State::Succeeded, State::Succeeded, State::Succeeded),
        "{first:#?}"
    );
    let made = first.outcomes[0].record.output["outputs"]["path"]
        .as_str()
        .unwrap()
        .to_owned();

    // Other outputs replace the first, which are deleted.
    *nix.specs.borrow_mut() = specs(&source("src2", "two\n"), "data");
    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        all(State::Succeeded, State::Succeeded, State::Succeeded)
    );
    assert!(!Path::new(&made).exists());

    // Back at the first source: every pass stands, the consumers keyed by the outputs the
    // producer's pass names, and nothing runs to make them — including when a target admits.
    *nix.specs.borrow_mut() = specs(&one, "data");
    let realised = nix.realised.borrow().len();
    let back = check(&nix, &options).unwrap();
    assert_eq!(
        states(&back),
        all(State::Reused, State::Reused, State::Reused),
        "{back:#?}"
    );
    assert_eq!(back.outcomes[0].record.output["outputs"]["held"], false);
    assert_eq!(
        back.outcomes[1].record.output["consumes"]["OBJECTS"]["path"],
        made.as_str()
    );
    assert_eq!(nix.realised.borrow().len(), realised);
    assert!(!Path::new(&made).exists());
    assert_eq!(
        admit_target("required"),
        all(State::Reused, State::Reused, State::Reused)
    );
    assert!(!Path::new(&made).exists());

    // `provable run` needs the bytes, and says which check makes them.
    let error = prepare_run(
        &nix,
        &RunOptions {
            flake: PathBuf::from("."),
            check: "a_link".into(),
            command: vec![],
            state: state.path().into(),
            cache: options.cache.clone(),
        },
    )
    .unwrap_err();
    assert!(error.contains("run `provable prove z_compile` first"), "{error}");

    // A consumer that is to run needs them: the producer makes them first, and says why;
    // the member, whose pass stands, does not run.
    *nix.specs.borrow_mut() = specs(&one, "other-data");
    let needed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&needed),
        all(State::Succeeded, State::Succeeded, State::Reused),
        "{needed:#?}"
    );
    let producer = &needed.outcomes[0].record;
    assert_eq!(producer.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(producer.output["outputs"]["path"], made.as_str());
    assert!(Path::new(&made).exists());

    // The channel names their bytes: made again though every check has a pass.
    fs::remove_dir_all(&made).unwrap();
    assert_eq!(
        admit_target("offering"),
        all(State::Succeeded, State::Reused, State::Reused)
    );
    assert!(Path::new(&made).exists());
}

/// Nothing large accrues with each run: a failed check keeps one scratch folder, its latest
/// failure's, which its next step removes; a pass leaves none, nor its run's folder; a
/// scratch folder whose check never runs again goes after 7 days; and `provable run` keeps
/// one per check.
#[test]
fn a_check_keeps_one_scratch_folder_and_a_pass_keeps_none() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let failing = acts(store.path(), "failing", &["exit 1"]);
    let passing = acts(store.path(), "passing", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &failing, &src)]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let scratch = |report: &crate::report::Report| report.outcomes[0].record.output["scratch"].clone();
    let kept = |report: &crate::report::Report| PathBuf::from(scratch(report)["kept"].as_str().expect("a kept folder"));

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Failed)]);
    let one = kept(&first);
    assert!(one.join("inputs/a.txt").exists());
    assert_eq!(
        first.outcomes[0].record.cause.as_ref().unwrap().details["scratch"],
        one.to_str().unwrap()
    );

    // The next failure keeps its own and removes the earlier one, with its run's folder.
    let second = check(&nix, &options).unwrap();
    let two = kept(&second);
    assert_eq!(scratch(&second)["removed"], one.to_str().unwrap());
    assert!(!one.parent().unwrap().exists() && two.exists());

    // A pass removes it and keeps none: its run's folder is gone too.
    *nix.specs.borrow_mut() = vec![spec("unit", &passing, &src)];
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), [("unit".into(), State::Succeeded)]);
    assert_eq!(scratch(&third), serde_json::json!({ "removed": two.to_str().unwrap() }));
    assert!(!two.parent().unwrap().exists());
    let run_folder = std::env::temp_dir().join(format!("provable-{}", third.run));
    assert!(!run_folder.exists());
    assert!(fs::read_dir(cache.path().join("scratch")).unwrap().next().is_none());

    // A check that fails and never runs again: another check's step removes its scratch
    // folder once it is 7 days old.
    *nix.specs.borrow_mut() = vec![spec("gone", &failing, &src)];
    let left = kept(&check(&nix, &options).unwrap());
    let named = crate::scratch::kept(cache.path(), &PathBuf::from(".").canonicalize().unwrap(), "gone");
    assert_eq!(fs::read_to_string(&named).unwrap(), left.to_str().unwrap());
    File::options()
        .write(true)
        .open(&named)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - crate::scratch::TTL - std::time::Duration::from_secs(60))
        .unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &passing, &src)];
    let later = check(&nix, &options).unwrap();
    assert_eq!(
        scratch(&later)["expired"],
        serde_json::json!([{ "scratch": left.to_str().unwrap(), "unused_days": 7 }])
    );
    assert!(!left.exists() && !named.exists());

    // `provable run` keeps the scratch folder of its last run of a check, and no more.
    let run = || {
        prepare_run(
            &nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: "unit".into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
        .unwrap()
    };
    let earlier = run().scratch;
    let latest = run().scratch;
    assert!(!earlier.exists() && latest.exists());
    fs::remove_dir_all(latest.parent().unwrap()).unwrap();
}

/// Outputs let go for the cache budget are never those of another checkout in which a run
/// is going on: that run holds them to read them (time to explain, case 38: a run in one
/// repository evicted what a run in another had made a moment before). Once that run has
/// ended, they go.
#[test]
fn outputs_of_a_checkout_whose_run_is_going_on_are_not_evicted_by_another() {
    use crate::locks::run_lock;
    use crate::roots::{evict_outputs, hold_outputs, outputs_root};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let made = |name: &str| {
        let path = store.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("made"), name).unwrap();
        path.display().to_string()
    };
    let (here, there) = (Path::new("/checkouts/here"), Path::new("/checkouts/there"));
    // Another checkout's run holds its compile's outputs, and is going on.
    let theirs = made("theirs-compile-outputs");
    let their_root = outputs_root(cache.path(), there, "compile");
    let (running, _) = run_lock(cache.path(), there, "run-there").unwrap();
    hold_outputs(&nix, &their_root, &theirs).unwrap();
    // This checkout's run makes outputs, and is over the budget by everything held.
    let ours = made("ours-compile-outputs");
    let our_root = outputs_root(cache.path(), here, "compile");
    hold_outputs(&nix, &our_root, &ours).unwrap();
    let evicted = evict_outputs(&nix, cache.path(), &our_root, u64::MAX).unwrap();
    assert!(evicted.is_empty(), "{evicted:?}");
    assert!(Path::new(&theirs).exists() && their_root.exists());
    // Their run ended: now they go.
    drop(running);
    let evicted = evict_outputs(&nix, cache.path(), &our_root, u64::MAX).unwrap();
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].released.path, theirs);
    assert!(!Path::new(&theirs).exists() && Path::new(&ours).exists());
}

/// The outputs checks hold count toward the cache budget: when it is passed, the least
/// recently used outputs of other checks are let go and deleted, never the ones just made,
/// and their passes stand.
#[test]
fn outputs_count_toward_the_cache_budget_and_the_least_recently_used_go_first() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/made 0123456789 $0"]);
    let producing = |name: &str| Spec {
        outputs: Some("OUT".into()),
        ..spec(name, &make, &src)
    };
    let nix = FakeNix::new(store.path(), vec![producing("a"), producing("b"), producing("c")]);
    // Room for two of the three outputs, which are the same size.
    let size = 11 + make.len() as u64 + 1;
    let options = Options {
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(2 * size),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let outputs = |index: usize| report.outcomes[index].record.output["outputs"].clone();
    let path = |index: usize| PathBuf::from(outputs(index)["path"].as_str().unwrap());
    assert_eq!(crate::roots::outputs_bytes(cache.path()), 2 * size);
    // The third pushed the first out; the second and third are held.
    let evicted = outputs(2)["evicted"].clone();
    assert_eq!(evicted.as_array().unwrap().len(), 1, "{evicted}");
    assert_eq!(evicted[0]["root"], outputs(0)["root"]);
    assert_eq!(evicted[0]["bytes"], size);
    assert_eq!(
        evicted[0]["released"],
        serde_json::json!({ "path": path(0).to_str().unwrap(), "deleted": true })
    );
    assert!(!path(0).exists() && path(1).exists() && path(2).exists());
    assert!(outputs(0).get("evicted").is_none() && outputs(1).get("evicted").is_none());

    // The pass whose outputs went stands.
    let again = check(&nix, &options).unwrap();
    assert_eq!(
        states(&again),
        [
            ("a".into(), State::Reused),
            ("b".into(), State::Reused),
            ("c".into(), State::Reused)
        ]
    );
    assert_eq!(again.outcomes[0].record.output["outputs"]["held"], false);
}

/// A consumer that writes beside what it reads names the variable in `copies`: it is given
/// a writable copy in its scratch folder, and the outputs in the store are left as they were.
#[test]
fn a_consumer_may_take_a_writable_copy_of_what_it_consumes() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let compile = acts(store.path(), "compile", &["take line a.txt", "write $OUT/copy $line"]);
    // Writes beside what it reads, which the store would refuse.
    let test = acts(
        store.path(),
        "test",
        &[
            "take line $BUILD/copy",
            "write $BUILD/result result $line",
            "say at $BUILD",
        ],
    );
    let specs = |copies: &[&str]| {
        vec![
            Spec {
                consumes: [("BUILD".to_owned(), "z_compile".to_owned())].into(),
                copies: copies.iter().map(|c| c.to_string()).collect(),
                ..spec("a_test", &test, &src)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, &src)
            },
        ]
    };
    let nix = FakeNix::new(store.path(), specs(&["BUILD"]));
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let consumer = &report.outcomes[1].record;
    let made = PathBuf::from(report.outcomes[0].record.output["outputs"]["path"].as_str().unwrap());
    // The record names the outputs consumed; the command was given a copy, and wrote to it.
    assert_eq!(consumer.output["consumes"]["BUILD"]["path"], made.to_str().unwrap());
    let log = fs::read_to_string(report.run_dir.join("logs/a_test.log")).unwrap();
    assert!(
        log.contains("/consumed/BUILD") && !log.contains(made.to_str().unwrap()),
        "{log}"
    );
    assert!(phase_names(consumer).contains(&"copy_consumed".to_owned()));
    assert!(!made.join("result").exists());
    let key = consumer.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("passes/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["key_inputs"]["copies"], serde_json::json!(["BUILD"]));

    // Taking a copy or not is a key field, and a variable it does not consume is refused.
    *nix.specs.borrow_mut() = specs(&[]);
    let plain = check(&nix, &options).unwrap();
    assert_eq!(
        plain.outcomes[1].record.output["reuse"]["changed"],
        serde_json::json!(["copies"])
    );
    *nix.specs.borrow_mut() = specs(&["OTHER"]);
    let cause = check(&nix, &options).unwrap().outcomes[1].record.cause.clone().unwrap();
    assert_eq!(cause.code, "consumes_refused");
}

/// A run whose checks make or read outputs holds its checkout's lock to its end: a second
/// such run in the checkout waits, says how long, and a run without outputs takes no lock.
#[test]
fn one_run_at_a_time_makes_or_reads_outputs_in_a_checkout() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/made.txt made"]);
    let plain = acts(store.path(), "plain", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                outputs: Some("OUT".into()),
                ..spec("make", &make, &src)
            },
            spec("plain", &plain, &src),
        ],
    );
    let options = |only: &[&str]| Options {
        only: only.iter().map(|name| name.to_string()).collect(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let locks = cache.path().join("locks");

    // A run of a check without outputs takes no lock.
    let report = check(&nix, &options(&["plain"])).unwrap();
    assert_eq!(states(&report), [("plain".into(), State::Succeeded)], "{report:#?}");
    assert!(!locks.exists());

    // Another run holds the checkout's lock until this one has begun (it writes that it
    // began just before it asks for the lock), and for a while more: so this one waits for
    // it, however slow the machine is, then runs.
    let (held, waited) = crate::locks::run_lock(cache.path(), &flake, "earlier").unwrap();
    assert_eq!(waited, None);
    let runs = state.path().join("runs");
    let begun = move || {
        fs::read_dir(&runs)
            .map(|runs| {
                runs.flatten()
                    .filter(|run| run.path().join("run.json").exists())
                    .count()
            })
            .unwrap_or(0)
    };
    let before = begun();
    let holder = std::thread::spawn(move || {
        while begun() == before {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        drop(held);
    });
    let report = check(&nix, &options(&["make"])).unwrap();
    holder.join().unwrap();
    assert_eq!(states(&report), [("make".into(), State::Succeeded)], "{report:#?}");
    let seconds = report.outcomes[0].record.output["waited_for_run_seconds"]
        .as_f64()
        .unwrap();
    // Not how long: a busy machine may take most of that second to go from saying that it
    // began to asking for the lock.
    assert!(seconds > 0.0, "{seconds}");
    // The lock names the run that held it last, and is free again.
    let named = fs::read_to_string(fs::read_dir(&locks).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert_eq!(named, format!("{} {}\n", report.run, std::process::id()));
    let report = check(&nix, &options(&["make"])).unwrap();
    assert_eq!(states(&report), [("make".into(), State::Reused)], "{report:#?}");
    assert!(!report.outcomes[0].record.output.contains_key("waited_for_run_seconds"));
}

/// A step that did not start because a check it consumes did not pass names that check, so
/// whoever reads the run goes to the failure and does not guess at it.
#[test]
fn a_run_shown_names_the_producer_a_step_was_left_without() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let source = store.path().join("source");
    fs::create_dir(&source).unwrap();
    let makes = Spec {
        outputs: Some("OUT".into()),
        ..spec("makes", &acts(store.path(), "fails", &["exit 1"]), &source)
    };
    let uses = Spec {
        consumes: [("MADE".to_owned(), "makes".to_owned())].into(),
        ..spec("uses", &acts(store.path(), "passes", &[]), &source)
    };
    let nix = FakeNix::new(store.path(), vec![makes, uses]);
    let ran = check(&nix, &plain_options(state.path())).unwrap();
    let view = crate::run_view::read(state.path(), &ran.run).unwrap().unwrap();
    let shown = serde_json::to_value(view).unwrap();
    let of = |step: usize| {
        let step = &shown["steps"][step];
        (
            step["step"].clone(),
            step["cause"].clone(),
            step.get("producer").cloned(),
        )
    };
    assert_eq!(of(0), ("makes".into(), "check_failed".into(), None));
    assert_eq!(
        of(1),
        ("uses".into(), "producer_not_passed".into(), Some("makes".into()))
    );
}
