//! The folders a check keeps between its runs, and how long.

use super::*;

/// A check that declares a cache runs in its kept tree with its kept folder, both surviving
/// a pass; the cache is not part of the key; a second holder of a slot waits; the budget
/// evicts the least recently used slot, never one in use, and the record names it.
#[test]
fn a_cached_check_keeps_its_tree_and_folder_and_the_budget_evicts_old_slots() {
    use crate::cache::Slot;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let (src1, src2) = (store.path().join("src-1"), store.path().join("src-2"));
    for (src, b) in [(&src1, "one"), (&src2, "two")] {
        fs::create_dir(src).unwrap();
        fs::write(src.join("a.txt"), "same").unwrap();
        fs::write(src.join("b.txt"), b).unwrap();
    }
    // Counts its runs in the kept folder, and leaves a file in the tree the sync removes.
    let program = acts(
        store.path(),
        "build",
        &[
            "file left.txt absent",
            "append $BUILD_CACHE/runs x",
            "write left.txt left",
            "file a.txt exists",
        ],
    );
    let cached = |name: &str, src: &Path| Spec {
        cache: vec!["BUILD_CACHE".into()],
        ..spec(name, &program, src)
    };
    let nix = FakeNix::new(store.path(), vec![cached("unit", &src1)]);
    let mut options = Options {
        cache: cache_in(cache_root.path()),
        ..plain_options(state.path())
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    let record = &first.outcomes[0].record;
    let slot = PathBuf::from(record.output["cache"]["slot"].as_str().unwrap());
    // One slot for the check, its shell and the checkout it ran from.
    let here = PathBuf::from(".").canonicalize().unwrap();
    assert_eq!(slot, Slot::folder(&options.cache, "unit", None, &here));
    assert_eq!(
        fs::read_to_string(slot.join("checkout")).unwrap(),
        here.to_str().unwrap()
    );
    let elsewhere = Slot::folder(&options.cache, "unit", None, Path::new("/another/checkout"));
    assert_ne!(slot, elsewhere);
    assert_eq!(PathBuf::from(&record.processes[0].directory), slot.join("tree"));
    // Each part of the step is timed, in the order it ran, and the run's evaluation is named.
    assert_eq!(
        phase_names(record),
        [
            "key", "realise", "manifest", "explain", "slot", "sync", "watch", "command", "marks", "measure", "evict"
        ]
    );
    assert!(record.output["evaluation_seconds"].as_f64().unwrap() >= 0.0);
    assert!(first.evaluated.is_some());
    let a_time = mtime(&slot.join("tree/a.txt"));

    // New inputs miss; the kept folder carries over, the unchanged file keeps its time.
    *nix.specs.borrow_mut() = vec![cached("unit", &src2)];
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), [("unit".into(), State::Succeeded)], "{second:#?}");
    assert_eq!(second.outcomes[0].record.output["cache"]["synced"]["written"], 1);
    assert_eq!(
        fs::read_to_string(slot.join("cache/BUILD_CACHE/runs")).unwrap(),
        "x\nx\n"
    );
    assert_eq!(mtime(&slot.join("tree/a.txt")), a_time);

    // The cache is not a key field: the same check without one is reused.
    *nix.specs.borrow_mut() = vec![spec("unit", &program, &src2)];
    assert_eq!(
        states(&check(&nix, &options).unwrap()),
        [("unit".into(), State::Reused)]
    );

    // A second holder waits for the first: it has the slot only after the first let it go.
    let held = Slot::open(&options.cache, "unit", None, &here).unwrap();
    let (config, checkout) = (options.cache.clone(), here.clone());
    let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let second = {
        let released = released.clone();
        std::thread::spawn(move || {
            let slot = Slot::open(&config, "unit", None, &checkout).unwrap();
            let after = released.load(std::sync::atomic::Ordering::SeqCst);
            drop(slot);
            after
        })
    };
    // Long enough that a second holder that did not wait would have the slot by now.
    std::thread::sleep(std::time::Duration::from_millis(300));
    released.store(true, std::sync::atomic::Ordering::SeqCst);
    drop(held);
    assert!(
        second.join().unwrap(),
        "the second holder had the slot while the first held it"
    );

    // Over budget: another check's run evicts the older slot, not a busy one, not its own.
    let busy = Slot::open(&options.cache, "busy", None, &here).unwrap();
    fs::write(busy.dir.join("cache/big"), vec![0u8; 4096]).unwrap();
    options.cache.budget = Some(1);
    *nix.specs.borrow_mut() = vec![cached("other", &src1)];
    let third = check(&nix, &options).unwrap();
    let evicted = third.outcomes[0].record.output["cache"]["evicted"].as_array().unwrap();
    assert_eq!(evicted.len(), 1, "{evicted:?}");
    assert_eq!(evicted[0]["slot"], slot.to_str().unwrap());
    assert!(!slot.exists() && busy.dir.exists());
    assert!(Slot::folder(&options.cache, "other", None, &here).exists());

    // A variable provable sets itself cannot be a cache.
    *nix.specs.borrow_mut() = vec![Spec {
        cache: vec!["HOME".into()],
        ..spec("bad", &program, &src1)
    }];
    let refused = check(&nix, &options).unwrap();
    assert_eq!(refused.outcomes[0].record.cause.as_ref().unwrap().code, "cache_refused");
}

/// A pass holds nothing in the Nix store: its inputs may be collected, and a later miss still
/// names the files that changed, from the pass's manifest. A reuse keeps the check's root
/// folder in use, and roots unused past the TTL go, named in the step that removed them.
#[test]
fn a_pass_holds_no_store_paths_and_unused_roots_expire() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let inputs = |n: u32| {
        let dir = store.path().join(format!("src{n}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), n.to_string()).unwrap();
        dir
    };
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &inputs(1))]);
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let root = crate::roots::check_root(cache.path(), &PathBuf::from(".").canonicalize().unwrap(), "unit");
    let held = |report: &crate::report::Report| report.outcomes[0].record.output["roots"].clone();

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    assert_eq!(held(&first)["root"], root.display().to_string().as_str());
    let links: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(links, ["used"], "a pass holds no store path");

    // A root unused past the TTL is removed and named; one in use is kept even when its
    // last use was long ago, because using it marks it now.
    let long_ago = std::time::SystemTime::now() - crate::roots::TTL - std::time::Duration::from_secs(60);
    let stale = cache.path().join("roots/check-gone-0000");
    fs::create_dir_all(&stale).unwrap();
    let age = |dir: &Path| {
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("used"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap()
    };
    age(&stale);
    age(&root);
    fs::create_dir_all(cache.path().join("roots/not_ours")).unwrap();
    let reused = check(&nix, &options).unwrap();
    assert_eq!(states(&reused), [("unit".into(), State::Reused)]);
    let expired = held(&reused)["expired"].clone();
    assert_eq!(expired.as_array().unwrap().len(), 1, "{expired}");
    assert_eq!(expired[0]["root"], stale.display().to_string().as_str());
    assert!(!stale.exists());
    assert!(root.exists() && cache.path().join("roots/not_ours").exists());

    // A collection takes the passing inputs. New inputs then miss, and the files that
    // changed are still named, from the earlier pass's manifest.
    let removed = collect(store.path(), cache.path());
    assert!(removed.contains(&"src1".to_owned()), "{removed:?}");
    let pass = acts(store.path(), "pass", &[]);
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &inputs(2))];
    let after = check(&nix, &options).unwrap();
    assert_eq!(states(&after), [("unit".into(), State::Succeeded)], "{after:#?}");
    assert_eq!(
        after.outcomes[0].record.output["reuse_summary"],
        "ran: inputs changed (1 file: ~a.txt)"
    );
}

/// Checks that name the same cache slot share its kept folders, so one can build what the
/// next uses; a slot that names no folder, or a check with no cache, is refused.
#[test]
fn checks_naming_one_cache_slot_share_its_folders() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/artifact built"]);
    let use_it = acts(store.path(), "use", &["file $OUT/artifact holds built"]);
    let shared = |name: &str, program: &str, slot: Option<&str>| Spec {
        cache: vec!["OUT".into()],
        cache_slot: slot.map(str::to_owned),
        outputs: None,
        consumes: Default::default(),
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            shared("a_make", &make, Some("work")),
            shared("b_use", &use_it, Some("work")),
        ],
    );
    let options = Options {
        cache: cache_in(cache_root.path()),
        ..plain_options(state.path())
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(
        states(&report),
        [("a_make".into(), State::Succeeded), ("b_use".into(), State::Succeeded)],
        "{report:#?}"
    );
    let here = PathBuf::from(".").canonicalize().unwrap();
    let work = crate::cache::Slot::folder(&options.cache, "work", None, &here);
    assert!(work.join("cache/OUT/artifact").is_file());

    // Without the shared slot, the second check has its own empty folder and fails.
    *nix.specs.borrow_mut() = vec![shared("c_use", &use_it, None)];
    let alone = check(&nix, &options).unwrap();
    assert_eq!(states(&alone), [("c_use".into(), State::Failed)]);

    // A slot that names no folder, or a check with no cache, is refused before it runs.
    let mut bad = shared("d_bad", &make, Some("../escape"));
    let mut cacheless = shared("e_cacheless", &make, Some("work"));
    cacheless.cache = vec![];
    bad.name = "d_bad".into();
    *nix.specs.borrow_mut() = vec![bad, cacheless];
    let refused = check(&nix, &options).unwrap();
    let codes: Vec<_> = refused
        .outcomes
        .iter()
        .map(|o| o.record.cause.as_ref().unwrap().code.as_str())
        .collect();
    assert_eq!(codes, ["cache_refused", "cache_refused"]);
}

/// The cache folder is kept predictable: a slot unused for a week is removed whatever the
/// folder's size; a slot over its limit is emptied before its next run; each is recorded.
/// With no budget given, the budget is at most 20 GiB and a quarter of the free space.
#[test]
fn unused_slots_expire_and_a_slot_over_its_limit_is_emptied() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let inputs = |n: u32| {
        let dir = store.path().join(format!("src{n}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), n.to_string()).unwrap();
        dir
    };
    // Passes only in an empty kept folder, then fills it.
    let fill = acts(
        store.path(),
        "fill",
        &["file $OUT/artifact absent", "fill $OUT/artifact 100"],
    );
    let cached = |src: &Path| Spec {
        cache: vec!["OUT".into()],
        ..spec("unit", &fill, src)
    };
    let nix = FakeNix::new(store.path(), vec![cached(&inputs(1))]);
    let mut options = Options {
        cache: CacheConfig {
            root: cache_root.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        ..plain_options(state.path())
    };

    // A slot nobody has used for eight days goes, though the folder is far under budget.
    let old = cache_root.path().join("old-no_shell");
    fs::create_dir_all(old.join("cache")).unwrap();
    fs::write(old.join("lock"), "").unwrap();
    fs::write(old.join("used"), "long ago").unwrap();
    let eight_days = std::time::Duration::from_secs(8 * 24 * 60 * 60);
    File::options()
        .write(true)
        .open(old.join("used"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - eight_days)
        .unwrap();
    // A slot whose checkout is gone goes at once, however recently it was used: removing a
    // worktree frees its build folder.
    let worktree = tempfile::tempdir().unwrap();
    let orphan = crate::cache::Slot::open(&options.cache, "unit", None, worktree.path())
        .unwrap()
        .dir
        .clone();
    drop(worktree);
    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    let cache = &first.outcomes[0].record.output["cache"];
    assert_eq!(cache["evicted"][0]["reason"], "checkout_gone", "{cache}");
    assert_eq!(cache["evicted"][0]["slot"], orphan.display().to_string().as_str());
    assert_eq!(cache["evicted"][1]["reason"], "unused", "{cache}");
    assert_eq!(cache["evicted"][1]["slot"], old.display().to_string().as_str());
    assert!(!old.exists() && !orphan.exists());
    let budget = cache["budget"].as_u64().unwrap();
    assert!(budget > 0 && budget <= crate::cache::DEFAULT_BUDGET, "{budget}");

    // Within its limit the slot is kept, so the second run finds the artifact and fails.
    *nix.specs.borrow_mut() = vec![cached(&inputs(2))];
    let kept = check(&nix, &options).unwrap();
    assert_eq!(states(&kept), [("unit".into(), State::Failed)]);
    assert!(kept.outcomes[0].record.output["cache"].get("reset").is_none());

    // Over its limit it is emptied first, recorded, and the run starts clean.
    options.cache.slot_limit = 50;
    *nix.specs.borrow_mut() = vec![cached(&inputs(3))];
    let reset = check(&nix, &options).unwrap();
    assert_eq!(states(&reset), [("unit".into(), State::Succeeded)], "{reset:#?}");
    let cache = &reset.outcomes[0].record.output["cache"];
    assert!(cache["reset"]["bytes"].as_u64().unwrap() >= 100, "{cache}");
    assert_eq!(cache["slot_limit"], 50);
}
