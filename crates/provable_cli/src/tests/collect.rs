//! When a machine's store and binary cache are collected (`crate::collect`).

use super::*;

/// Nix's own store is one for the machine, and is collected only with the lock every run
/// holds, under the machine's cache folder: a collection asked for with another folder is
/// refused, and inside a step of provable's (which has a home and cache of its own) one is
/// never made. A real turn of a gate inside provable's own tests, which runs what is due in
/// a fresh cache folder, once collected the machine's store beside the run, and deleted a
/// shell's derivation two of its tests then read (time_to_explain.md, case 47).
#[test]
fn the_machines_store_is_collected_only_with_the_machines_cache_folder() {
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let elsewhere = tempfile::tempdir().unwrap();
    let refused = crate::collect::look(&nix, elsewhere.path(), true).unwrap_err();
    match std::env::var_os(provable_events::VARIABLE) {
        Some(_) => assert!(refused.contains("is a step of provable's"), "{refused}"),
        None => assert!(
            refused.ends_with(&format!("{} is another", elsewhere.path().display())),
            "{refused}"
        ),
    }
    // Nothing was let go or written there.
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

/// And every run holds that lock, whichever cache folder it was given: one that held its own
/// folder's was not seen by a collection, which deleted a derivation the run had evaluated
/// and was about to build. A run on a store of its own holds the lock in its folder.
#[test]
fn a_run_given_another_cache_folder_holds_the_machines_store() {
    let elsewhere = tempfile::tempdir().unwrap();
    let machine = crate::cache::CacheConfig::default_root().unwrap();
    let holder = format!("run of a test, process {}", std::process::id());
    let holds = |cache: &Path| {
        let held = crate::roots::store_held(cache);
        held.iter().any(|who| who.starts_with(&holder))
    };
    for (store, folder, other) in [
        ("/nix/store", machine.as_path(), elsewhere.path()),
        ("/a/store/of/its/own", elsewhere.path(), machine.as_path()),
    ] {
        let _held = crate::check::held_store(store, elsewhere.path(), &holder).unwrap();
        assert!(holds(folder) && !holds(other), "{store}");
    }
}

/// A binary cache keeps what a gate's holds file names and everything that references,
/// and a collection deletes the rest once it is older than the grace: a record before its
/// archive, each deletion a line. Until holds files have been seen for as long as one
/// lapses, it deletes nothing and says what it would have; with no holds file, or one it
/// cannot read, it deletes nothing; and a holds file not written for that long holds
/// nothing.
#[test]
fn a_binary_cache_keeps_what_its_channels_hold_and_collects_the_rest() {
    use crate::holds::{GRACE, Holds, LAPSE, SCHEMA, collect, object};
    use std::time::{Duration, SystemTime};
    let cache = tempfile::tempdir().unwrap();
    let bucket = tempfile::tempdir().unwrap();
    let objects = crate::objects::Objects::Folder(bucket.path().into());
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 60 * 60);
    let hash = |letter: char| letter.to_string().repeat(32);
    // A path pushed `age` ago, referencing others: its record, and its archive.
    let push = |letter: char, references: &[char], age: Duration| {
        let refs: Vec<String> = references.iter().map(|r| format!("{}-dep", hash(*r))).collect();
        let narinfo = format!(
            "StorePath: /nix/store/{}-{letter}\nURL: nar/{}.nar\nCompression: none\nFileSize: 100\nReferences: {}\n",
            hash(letter),
            hash(letter),
            refs.join(" ")
        );
        for (name, text) in [
            (format!("{}.narinfo", hash(letter)), narinfo),
            (format!("nar/{}.nar", hash(letter)), "archive".into()),
        ] {
            let file = bucket.path().join(&name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, text).unwrap();
            fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(now - age)
                .unwrap();
        }
    };
    let holds = |paths: &[char], written: SystemTime| {
        let held = Holds {
            schema: SCHEMA.into(),
            repository: "git+https://example.invalid/app".into(),
            target: "main".into(),
            at: "c0ffee".into(),
            written: provable_steps::timestamp(written),
            paths: paths.iter().map(|p| format!("/nix/store/{}-{p}", hash(*p))).collect(),
        };
        let name = object(&held.repository, &held.target);
        objects
            .replace(&name, &serde_json::to_vec(&held).unwrap(), None)
            .unwrap();
    };
    let there = |letter: char| bucket.path().join(format!("{}.narinfo", hash(letter))).exists();
    // a is held and references b, which references c; d is old and held by nothing; e is
    // held by nothing and young.
    push('a', &['b'], 20 * day);
    push('b', &['c'], 20 * day);
    push('c', &[], 20 * day);
    push('d', &[], 20 * day);
    push('e', &[], day);

    // No holds file: nothing says what to keep, so nothing is deleted.
    let first = collect(cache.path(), "file:///bucket", &objects, None, now).unwrap();
    assert!(!first.deleting && first.holds_since.is_none());
    assert!(['a', 'b', 'c', 'd', 'e'].iter().all(|l| there(*l)));

    // Holds files seen for less than a lapse: what would go is said, and nothing goes.
    holds(&['a'], now);
    let second = collect(cache.path(), "file:///bucket", &objects, None, now).unwrap();
    assert_eq!(
        (second.held, second.young, second.collectable),
        (3, 1, 1),
        "{second:#?}"
    );
    assert!(!second.deleting && there('d'));

    // Once they have been seen that long: the old path nothing holds goes, its record and
    // its archive; what is held, and what it references, and what is young, stay.
    let later = now + LAPSE;
    holds(&['a'], later);
    let third = collect(cache.path(), "file:///bucket", &objects, None, later).unwrap();
    assert!(third.deleting && third.errors.is_empty(), "{third:#?}");
    assert_eq!(third.collectable, 2);
    assert!(!there('d') && !bucket.path().join(format!("nar/{}.nar", hash('d'))).exists());
    assert!(['a', 'b', 'c'].iter().all(|l| there(*l)));
    // e is past the grace by now, and held by nothing: gone too.
    assert!(later.duration_since(now - day).unwrap() > GRACE && !there('e'));
    let log = fs::read_to_string(crate::holds::folder(cache.path(), "file:///bucket").join("collected.jsonl")).unwrap();
    assert!(log.contains(&format!("/nix/store/{}-d", hash('d'))), "{log}");

    // A holds file that cannot be read: nothing is deleted.
    push('f', &[], 20 * day);
    fs::write(bucket.path().join("provable/holds/broken/main.json"), "not json").ok();
    fs::create_dir_all(bucket.path().join("provable/holds/broken")).unwrap();
    fs::write(bucket.path().join("provable/holds/broken/main.json"), "not json").unwrap();
    let fourth = collect(cache.path(), "file:///bucket", &objects, None, later).unwrap();
    assert!(
        !fourth.deleting && !fourth.errors.is_empty() && there('f'),
        "{fourth:#?}"
    );
    fs::remove_file(bucket.path().join("provable/holds/broken/main.json")).unwrap();

    // A holds file not written for a lapse holds nothing: what it named goes.
    let much_later = later + LAPSE + day;
    let fifth = collect(cache.path(), "file:///bucket", &objects, None, much_later).unwrap();
    assert!(fifth.holds[0].lapsed && fifth.deleting, "{fifth:#?}");
    assert!(!there('a') && !there('b') && !there('c') && !there('f'));
}

/// A garbage collection is due when none has run here, or when a root was let go since the
/// newest: a judgement over the records alone. It never runs while a run of provable's
/// holds the store, and waits for none: it says which runs held it, and the next look
/// collects. Each collection leaves a record, and the paths it deleted a line each.
#[test]
fn a_collection_is_due_once_roots_are_let_go_and_never_runs_while_a_run_holds_the_store() {
    use crate::collect::{Due, Looked, due, look};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    let roots = cache.path().join("roots");
    let made = |name: &str| {
        let path = store.path().join(name);
        fs::write(&path, name).unwrap();
        path
    };
    let kept = made("kept");
    crate::roots::hold(&nix, &roots.join("held"), "link", "link", &[kept.display().to_string()]).unwrap();
    let junk = made("junk");

    // None has run here: one is due, and collects what no root holds.
    assert_eq!(due(cache.path()), Due::First);
    let Looked::Collected(first) = look(&nix, cache.path(), false).unwrap() else {
        panic!("the first look collects")
    };
    assert_eq!(
        (first.why.as_str(), first.deleted, first.error.clone()),
        ("first", 1, None)
    );
    assert!(!junk.exists() && kept.exists());
    assert_eq!(crate::collect::last(cache.path()).as_ref(), Some(&*first));
    assert_eq!(
        crate::collect::collections_of(cache.path(), &junk.display().to_string()).len(),
        1
    );

    // Nothing let go since: not due, and nothing is deleted.
    let stray = made("stray");
    assert!(matches!(
        look(&nix, cache.path(), false).unwrap(),
        Looked::NotDue { .. }
    ));
    assert!(stray.exists());

    // A root let go: due.
    let replaced = made("replaced");
    crate::roots::release(&nix, &roots, &replaced, "replaced");
    assert!(matches!(due(cache.path()), Due::Released { releases: 1, .. }));

    // A run holds the store: not now, saying which, and nothing is deleted.
    let run = crate::roots::store(cache.path(), "run r1 in /repo").unwrap();
    match look(&nix, cache.path(), false).unwrap() {
        Looked::NotNow { due, held_by } => {
            assert!(matches!(due, Due::Released { releases: 1, .. }));
            assert_eq!(held_by.len(), 1, "{held_by:?}");
            assert!(held_by[0].starts_with("run r1 in /repo, since 20"), "{held_by:?}");
        }
        other => panic!("a held store is not collected: {other:?}"),
    }
    assert!(stray.exists());

    // While a collection holds it, a run waits for it to end before it begins.
    drop(run);
    let collecting = crate::roots::collecting(cache.path(), "a collection").unwrap().unwrap();
    let began = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waiting = {
        let (cache, began) = (cache.path().to_path_buf(), began.clone());
        std::thread::spawn(move || {
            let held = crate::roots::store(&cache, "run r2 in /repo").unwrap();
            began.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(held);
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        !began.load(std::sync::atomic::Ordering::SeqCst),
        "a run began during a collection"
    );
    drop(collecting);
    waiting.join().unwrap();
    assert!(began.load(std::sync::atomic::Ordering::SeqCst));

    // The next look collects, for the release, and the release is then covered.
    let Looked::Collected(second) = look(&nix, cache.path(), false).unwrap() else {
        panic!("a released root makes the next look collect")
    };
    assert_eq!(
        (second.why.as_str(), second.released, second.deleted),
        ("released", 1, 1)
    );
    assert!(!stray.exists() && kept.exists());
    assert!(matches!(due(cache.path()), Due::Not { .. }));

    // Asked for (`provable machine gc`), it collects though nothing is due.
    let Looked::Collected(asked) = look(&nix, cache.path(), true).unwrap() else {
        panic!("asked, it collects")
    };
    assert_eq!((asked.why.as_str(), asked.deleted), ("asked", 0));
    // One after another in one process, some in one millisecond: each has a record of its
    // own, written create-only.
    for _ in 0..20 {
        assert!(matches!(look(&nix, cache.path(), true).unwrap(), Looked::Collected(_)));
    }
    let records = fs::read_dir(cache.path().join("collections"))
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_str().unwrap().ends_with(".json"))
        .count();
    assert_eq!(records, 23);
}

/// A `provable prove --due` look is three steps of the scheduler: the checks that are due, the
/// readings a claim lacks on a parent's code, then the store's collection, which follows
/// them. A collection that does something is a step of a run in the repository's state
/// folder, `gc`, whose record says what it did and what the store registered and removed
/// while it ran; one held off by another run is `NotStarted`, saying which; a look that
/// found nothing to collect leaves no run.
#[test]
fn a_due_look_collects_the_store_as_a_step_after_its_checks() {
    use crate::collect::Looked as Collection;
    use crate::due::{Due, look};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            on: provable_judgement::declared::On {
                every: Some(3600),
                ..Default::default()
            },
            ..spec("hourly", &pass, &src)
        }],
    );
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    let options = Options {
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        ..plain_options(state.path())
    };
    // Each gc step recorded in the state folder, oldest first.
    let gc_steps = || -> Vec<serde_json::Value> {
        let mut runs: Vec<PathBuf> = fs::read_dir(state.path().join("runs"))
            .unwrap()
            .flatten()
            .map(|run| run.path())
            .collect();
        runs.sort();
        runs.iter()
            .filter_map(|run| fs::read(run.join("steps/01_gc.json")).ok())
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .collect()
    };

    // The check is due, and no collection has run here: both, the collection after.
    let first = look(&nix, &options);
    assert!(matches!(first.checks, Ok(Due::Ran(_))));
    assert!(first.readings.is_empty());
    assert!(matches!(first.collection, Some(Ok(Collection::Collected(_)))));
    let steps = gc_steps();
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (steps[0]["state"].as_str(), steps[0]["kind"].as_str()),
        (Some("Succeeded"), Some("effect"))
    );
    assert_eq!(steps[0]["output"]["collection"]["why"], "first");
    assert!(steps[0]["output"]["store"]["collect"].is_object(), "{}", steps[0]);

    // Nothing due, nothing let go: no run for it.
    let second = look(&nix, &options);
    assert!(matches!(second.checks, Ok(Due::Nothing(_))));
    assert!(matches!(second.collection, Some(Ok(Collection::NotDue { .. }))));
    assert_eq!(gc_steps().len(), 1);

    // A root let go while another run holds the store: the step did not start, and says
    // which run held it.
    let gone = store.path().join("gone");
    fs::write(&gone, "x").unwrap();
    crate::roots::release(&nix, &cache.path().join("roots"), &gone, "replaced");
    let held = crate::roots::store(cache.path(), "run r9 in /elsewhere").unwrap();
    let third = look(&nix, &options);
    assert!(matches!(third.collection, Some(Ok(Collection::NotNow { .. }))));
    drop(held);
    let steps = gc_steps();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1]["state"], "NotStarted");
    assert_eq!(steps[1]["cause"]["code"], "store_held");
    let held_by = steps[1]["output"]["held_by"][0]
        .as_str()
        .unwrap()
        .split(", since ")
        .next();
    assert_eq!(
        (held_by, steps[1]["output"]["held_by"].as_array().unwrap().len()),
        (Some("run r9 in /elsewhere"), 1)
    );
}

/// Runs that wait out one collection all go on when it ends: each holds the store with the
/// others, and none waits for another of them to finish.
#[test]
fn runs_that_waited_for_one_collection_go_on_together() {
    let cache = tempfile::tempdir().unwrap();
    let collecting = crate::roots::collecting(cache.path(), "a collection").unwrap().unwrap();
    let (says, held) = std::sync::mpsc::channel();
    let runs: Vec<_> = (0..3)
        .map(|run| {
            let (cache, says) = (cache.path().to_path_buf(), says.clone());
            let (finish, finished) = std::sync::mpsc::channel::<()>();
            let run = std::thread::spawn(move || {
                let store = crate::roots::store(&cache, &format!("run r{run}")).unwrap();
                says.send(store.waited.is_some()).unwrap();
                // It keeps the store until every run has it.
                let _ = finished.recv();
            });
            (run, finish)
        })
        .collect();
    // Each is waiting by now, on a machine that is not very slow; one that is not yet asks
    // later and shares the store as well.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(held.try_recv().is_err(), "a run began during a collection");
    drop(collecting);
    for nth in 1..=runs.len() {
        held.recv_timeout(std::time::Duration::from_secs(30))
            .unwrap_or_else(|_| panic!("only {} runs hold the store", nth - 1));
    }
    for (run, finish) in runs {
        drop(finish);
        run.join().unwrap();
    }
}

/// The race of a collection against a run: what a run has made and not yet rooted is held
/// by the store's lock, which the run takes before it evaluates. A collection begun while
/// the run realises what it needs does not run, and names the run.
#[test]
fn a_collection_begun_during_a_run_waits_for_the_next_look() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            outputs: Some("OUT".into()),
            ..spec("compile", &compile, &src)
        }],
    );
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    *nix.collects_while_realising.borrow_mut() = Some(cache.path().into());
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("compile".to_owned(), State::Succeeded)]);
    let looked = nix.looked.borrow();
    match looked.as_slice() {
        [Ok(crate::collect::Looked::NotNow { held_by, .. })] => {
            assert_eq!(held_by.len(), 1, "{held_by:?}");
            assert!(
                held_by[0].starts_with("run ") && held_by[0].contains(" in /") && held_by[0].contains(", since "),
                "{held_by:?}"
            );
        }
        other => panic!("a collection during a run does not run: {other:?}"),
    }
    assert!(crate::collect::last(cache.path()).is_none());
    // Once the run has ended, its outputs are rooted and the store is free.
    assert!(crate::roots::store_held(cache.path()).is_empty());
    fs::remove_dir_all(report.outcomes[0].record.output["outputs"]["root"].as_str().unwrap()).unwrap();
}

/// What else collects the store is read from the machine's own files: Determinate's daemon
/// unless its configuration disables its collector, NixOS's timer, and Nix's `min-free`.
/// Each wants a person, and the status says so; a status made with no root reads none.
#[test]
fn status_names_what_else_collects_the_store() {
    use crate::collect::outside_collectors;
    let root = tempfile::tempdir().unwrap();
    let put = |file: &str, text: &str| {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());

    put("Library/LaunchDaemons/systems.determinate.nix-daemon.plist", "");
    let found = outside_collectors(root.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("Determinate's daemon collects the store of itself"),
        "{found:?}"
    );
    put(
        "etc/determinate/config.json",
        r#"{"garbageCollector":{"strategy":"automatic"}}"#,
    );
    assert!(outside_collectors(root.path())[0].contains("says \"automatic\""));
    put(
        "etc/determinate/config.json",
        r#"{"garbageCollector":{"strategy":"disabled"}}"#,
    );
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());

    put("etc/nix/nix.conf", "min-free = 0\nmax-jobs = 4\n");
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());
    put("etc/nix/nix.custom.conf", "min-free = 1G\n");
    put("etc/systemd/system/nix-gc.timer", "");
    let found = outside_collectors(root.path());
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("a timer collects the store"), "{found:?}");
    assert!(found[1].contains("min-free = 1G"), "{found:?}");

    let cache = tempfile::tempdir().unwrap();
    let now = 1_700_000_000_000;
    let status = crate::status::status_of(&[], Some(cache.path()), None, Some(root.path()), now);
    assert_eq!(status.level, crate::status::Level::Attention);
    assert_eq!(status.machine.outside_collectors, found);
    assert_eq!(status.reasons.len(), 2, "{:?}", status.reasons);
    let collection = status.machine.collection.as_ref().unwrap();
    assert_eq!(collection.due.as_deref(), Some("none has run here"));
    let said = crate::status::said(&status);
    assert!(
        said.contains(&"garbage collection: none yet; due: none has run here".to_owned()),
        "{said:?}"
    );
    let unread = crate::status::status_of(&[], Some(cache.path()), None, None, now);
    assert_eq!(unread.level, crate::status::Level::Ok);
}

/// What `nix store gc` says is read for the paths it deleted and its total; the links
/// folder's entries, and anything not a store path, are not paths.
#[test]
fn what_nix_says_of_a_collection_is_read_for_the_paths_it_deleted() {
    let said = "finding garbage collector roots...\ndeleting garbage...\n\
        deleting '/nix/store/aaa-one'\ndeleting '/nix/store/bbb-two.drv'\n\
        deleting '/nix/store/.links/xyz'\ndeleting '/nix/store/trash/ccc'\ndeleting unused links...\n\
        note: hard linking is currently saving 0.0 KiB\n2 store paths deleted, 1.5 MiB freed\n";
    let garbage = crate::nix::garbage("/nix/store", said);
    assert_eq!(garbage.deleted, ["/nix/store/aaa-one", "/nix/store/bbb-two.drv"]);
    assert_eq!(garbage.said, "2 store paths deleted, 1.5 MiB freed");
}

/// A run and a build that begin while a garbage collection holds the store wait for it, and
/// each step says for how long, apart from the evaluation, which had not begun.
#[test]
fn a_wait_for_a_collection_is_no_part_of_the_evaluation() {
    use crate::build::{BuildOptions, build};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &["say fine"]);
    let nix = FakeNix::new(store.path(), vec![spec("look", &tool, &src)]);
    // A collection that ends a while after the next run in the state folder has begun.
    let collecting = || {
        let held = crate::roots::collecting(cache.path(), "a collection").unwrap().unwrap();
        let runs = state.path().join("runs");
        let begun = move || fs::read_dir(&runs).map(|runs| runs.count()).unwrap_or(0);
        let before = begun();
        std::thread::spawn(move || {
            while begun() == before {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
            drop(held);
        })
    };
    let waited = |record: &provable_steps::StepRecord| {
        let said = |name: &str| record.output.get(name).and_then(serde_json::Value::as_f64);
        (
            said("waited_for_collection_seconds"),
            said("evaluation_seconds").unwrap(),
        )
    };

    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let collection = collecting();
    let report = check(&nix, &options).unwrap();
    collection.join().unwrap();
    let (collected, evaluated) = waited(&report.outcomes[0].record);
    assert!(collected.unwrap() > 0.0);
    assert!(evaluated < collected.unwrap(), "{evaluated} {collected:?}");
    // With no collection there is no wait to say.
    let report = check(&nix, &options).unwrap();
    assert_eq!(waited(&report.outcomes[0].record).0, None);

    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let collection = collecting();
    let built = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: signing(&key),
            roots: Some(cache.path().into()),
            of: Default::default(),
        },
    )
    .unwrap();
    collection.join().unwrap();
    let (collected, evaluated) = waited(&built.report.outcomes[0].record);
    assert!(collected.unwrap() > 0.0);
    assert!(evaluated < collected.unwrap(), "{evaluated} {collected:?}");
}
