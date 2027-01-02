//! What `provable status` says of a machine and its repositories (`crate::status`).

use super::*;

/// `provable status` judges where each repository stands from its records alone: a check
/// whose newest outcome failed is failing; a take that was refused, a scheduled
/// check not passed for more than an interval past due, and a folder that is not there
/// want attention; a "not now" is no failure; what a take's own runs found is the take's,
/// not the branch's; and the machine's notes say who holds it.
#[test]
fn status_says_where_each_repository_stands_from_its_records() {
    use crate::status::{Kind, Level, status};

    let store = tempfile::tempdir().unwrap();
    let all = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let fail = acts(store.path(), "fail", &["fail 1 it broke"]);
    let asleep = acts(store.path(), "asleep", &["fail 75 the display sleeps"]);
    // Every check of `specs`, named, so that one that runs of itself runs too (as `due`
    // runs it).
    let run = |folder: &Path, specs: Vec<Spec>| {
        let only = specs.iter().map(|spec| spec.name.clone()).collect();
        let nix = FakeNix::new(store.path(), specs);
        check(
            &nix,
            &Options {
                only,
                ..plain_options(&folder.join(".provable"))
            },
        )
        .unwrap()
    };
    let always = |name: &str, program: &str| Spec {
        reuse: false,
        ..spec(name, program, &src)
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };

    // One repository: a check passes, another fails.
    let broken = all.path().join("broken");
    fs::create_dir(&broken).unwrap();
    run(&broken, vec![always("unit", &pass), always("lint", &fail)]);
    // Another: its check passed, and then failed in a take's run, which is not the branch.
    let taking = all.path().join("taking");
    fs::create_dir(&taking).unwrap();
    run(&taking, vec![always("unit", &pass)]);
    let took = run(&taking, vec![always("unit", &fail)]);
    let run_json = took.run_dir.join("run.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&run_json).unwrap()).unwrap();
    record["command"] = "take".into();
    fs::write(&run_json, serde_json::to_vec(&record).unwrap()).unwrap();
    // Its take was refused, and says what it brought.
    let work = provable_steps::take::Taking {
        span: Some(provable_steps::claims::Span {
            from: "a".repeat(40),
            to: "c".repeat(40),
            commits: vec![provable_steps::claims::Change {
                commit: "c".repeat(40),
                subject: "Hold the lock once".into(),
                claims: provable_steps::claims::claims("S\n\nChange: fix"),
            }],
            more: 0,
        }),
        ..take::taking(&"c".repeat(40))
    };
    let mut refused = provable_steps::take::Found::of(provable_steps::take::Came::Attempt(
        provable_steps::admission::Came::Refused,
    ));
    refused.run = Some(took.run.clone());
    let end = Some((refused, "with dep at cccccccccccc the gate did not admit the commit"));
    take::on_record(&taking.join(".provable"), ("dep", 0), work, end);
    // A third: a scheduled check that could not observe now, and has never passed.
    let measured = all.path().join("measured");
    fs::create_dir(&measured).unwrap();
    let hourly = |program: &str| Spec {
        on: provable_judgement::declared::On {
            every: Some(3600),
            ..Default::default()
        },
        not_now: Some(75),
        ..always("idle", program)
    };
    run(&measured, vec![hourly(&asleep)]);
    // A fourth, where nothing has run; and a fifth that is not there.
    let fresh = all.path().join("fresh");
    fs::create_dir(&fresh).unwrap();
    let missing = all.path().join("missing");
    // The machine: a step holds it, and a quiet check waits for it. Each lives: its note is
    // locked for as long as `_living` is.
    let cache = all.path().join("cache");
    let noted = |name: &str, holder: &str| {
        let note = cache.join("machine").join(name);
        fs::create_dir_all(note.parent().unwrap()).unwrap();
        let file = fs::File::create(&note).unwrap();
        file.lock().unwrap();
        fs::write(&note, holder).unwrap();
        file
    };
    let _living = [
        noted("held/1-0", "run r1 check compile in /a\n"),
        noted("waiting/1-1", "run r2 check idle in /b\n"),
    ];

    let folders = [
        broken.clone(),
        taking.clone(),
        measured.clone(),
        fresh.clone(),
        missing.clone(),
    ];
    let seen = status(&folders, Some(&cache), now());
    assert_eq!(seen.schema, "provable.status.v4");
    assert_eq!(seen.level, Level::Failing);
    let levels: Vec<Level> = seen.repositories.iter().map(|r| r.level).collect();
    assert_eq!(
        levels,
        [
            Level::Failing,
            Level::Attention,
            Level::Attention,
            Level::Ok,
            Level::Attention
        ]
    );
    let checks = |at: usize| -> Vec<(String, Level)> {
        seen.repositories[at]
            .checks
            .iter()
            .map(|c| (c.check.clone(), c.level))
            .collect()
    };
    assert_eq!(checks(0), [("lint".into(), Level::Failing), ("unit".into(), Level::Ok)]);
    let lint = &seen.repositories[0].checks[0];
    assert!(
        lint.why.as_deref().unwrap().contains("ended with exit code 1"),
        "{lint:?}"
    );
    // The take's failing run is not the branch's: the branch's check passed.
    assert_eq!(checks(1), [("unit".into(), Level::Ok)]);
    let take = &seen.repositories[1].takes[0];
    assert_eq!((take.level, take.ended.as_str()), (Level::Attention, "refused"));
    assert_eq!(take.brings.as_deref(), Some("1 commit, claiming fix"));
    // "Not now" is no failure; never having passed is what wants a look.
    let idle = &seen.repositories[2].checks[0];
    assert_eq!((idle.state.as_str(), idle.level), ("NotStarted", Level::Attention));
    assert_eq!(idle.cause.as_ref().unwrap().code, "not_now");
    assert_eq!(
        (idle.every, idle.why.as_deref()),
        (Some(3600), Some("never passed here"))
    );
    assert!(seen.repositories[3].checks.is_empty() && seen.repositories[3].unread.is_none());
    assert!(
        seen.repositories[4]
            .unread
            .as_deref()
            .unwrap()
            .contains("is not a folder")
    );
    assert_eq!(seen.machine.held, ["run r1 check compile in /a"]);
    assert_eq!(seen.machine.waiting, ["run r2 check idle in /b"]);
    // A quiet check that waits stops every step that starts after it: the status wants a
    // look for that alone, and says which check, what it stops and what it waits for.
    let stops = seen
        .reasons
        .iter()
        .find(|reason| reason.kind == Kind::ExclusiveWaiting)
        .unwrap_or_else(|| panic!("{:#?}", seen.reasons));
    assert!(
        stops
            .text
            .contains("every step that starts now waits behind it: run r2 check idle in /b")
            && stops.text.ends_with("it waits for run r1 check compile in /a"),
        "{stops:?}"
    );
    // Each reason says which kind of thing it is about, so a program matches no words.
    let kinds: Vec<Kind> = seen.reasons.iter().map(|reason| reason.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::ExclusiveWaiting,
            Kind::Check,
            Kind::Take,
            Kind::Check,
            Kind::Repository
        ],
        "{:#?}",
        seen.reasons
    );
    let lines = crate::status::said(&seen);
    let at = lines
        .iter()
        .position(|line| line.starts_with("attention: an exclusive check waits for the machine"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(lines[at + 1], "  it waits for: run r1 check compile in /a");

    // It passes: due again in an hour, and nothing wants a look there.
    run(&measured, vec![hourly(&pass)]);
    let seen = status(std::slice::from_ref(&measured), None, now());
    let idle = &seen.repositories[0].checks[0];
    assert_eq!(
        (idle.state.as_str(), idle.level, seen.level),
        ("Succeeded", Level::Ok, Level::Ok)
    );
    let due = idle.due_in_seconds.unwrap();
    assert!((3590..=3600).contains(&due), "{due}");
    // A record of a later form beside it is said to be unread, and wants no look.
    let later_form = measured.join(".provable/runs/20260101T000000000Z-1");
    fs::create_dir_all(&later_form).unwrap();
    fs::write(later_form.join("run.json"), r#"{"schema":"provable.run.v9"}"#).unwrap();
    let seen = status(std::slice::from_ref(&measured), None, now());
    assert_eq!((seen.level, seen.reasons.len()), (Level::Ok, 0));
    let lines = crate::status::said(&seen);
    assert!(
        lines
            .iter()
            .any(|line| line.contains("1 record could not be read") && line.contains("provable.run.v9")),
        "{lines:#?}"
    );
    fs::remove_dir_all(&later_form).unwrap();
    // Then it is not measured for two hours past its due time: it wants a look, though
    // every run of it said "not now".
    run(&measured, vec![hourly(&asleep)]);
    let later = now() + 3 * 3600 * 1000 + 60_000;
    let idle = &status(std::slice::from_ref(&measured), None, later).repositories[0].checks[0];
    assert_eq!((idle.state.as_str(), idle.level), ("NotStarted", Level::Attention));
    assert!(idle.why.as_deref().unwrap().starts_with("not passed since"), "{idle:?}");
    // The JSON a program reads names the same.
    let json = serde_json::to_value(status(&folders, Some(&cache), now())).unwrap();
    assert_eq!(json["repositories"][2]["checks"][0]["cause"]["code"], "not_now");
    assert_eq!(json["repositories"][1]["takes"][0]["brings"], "1 commit, claiming fix");
    // Why, in one line each, for whatever shows the level; each check's record is named.
    assert!(
        json["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason["kind"] == "check" && reason["text"].as_str().unwrap().starts_with("broken: lint ")),
        "{}",
        json["reasons"]
    );
    let lint = &json["repositories"][0]["checks"][0];
    assert!(Path::new(lint["record"].as_str().unwrap()).is_file(), "{lint}");
    assert!(json["repositories"][0]["updated_at"].is_string());

    // Failing twice in a row: failing since the first of the two; a pass ends that.
    let first_failure = lint["failing_since"].as_str().unwrap().to_owned();
    run(&broken, vec![always("unit", &pass), always("lint", &fail)]);
    let lint = &status(std::slice::from_ref(&broken), None, now()).repositories[0].checks[0];
    assert_eq!(lint.failing_since.as_deref(), Some(first_failure.as_str()));
    assert_ne!(lint.ended.as_deref(), Some(first_failure.as_str()));
    run(&broken, vec![always("lint", &pass)]);
    run(&broken, vec![always("lint", &fail)]);
    let lint = &status(std::slice::from_ref(&broken), None, now()).repositories[0].checks[0];
    assert_eq!(lint.failing_since, lint.ended);

    // Published: each repository a run happens in is named, and the machine's status is
    // written whole where a program watches for it.
    let published = all.path().join("published");
    fs::create_dir(&published).unwrap();
    for folder in [&broken, &measured] {
        crate::status::publish(&published, &folder.join(".provable")).unwrap();
    }
    let read = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(crate::status::file(&published)).unwrap()).unwrap()
    };
    let document = read();
    assert_eq!(document["schema"], "provable.status.v4");
    let named: Vec<&str> = document["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["folder"].as_str().unwrap())
        .collect();
    let canonical = |folder: &Path| folder.canonicalize().unwrap().display().to_string();
    let mut expected = vec![canonical(&broken), canonical(&measured)];
    expected.sort();
    assert_eq!(named, expected);
    // Nothing is left beside it.
    let beside: Vec<String> = fs::read_dir(&published)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    assert_eq!(beside.len(), 2, "{beside:?}");
    // A repository whose state folder is gone is dropped at the next publish.
    fs::remove_dir_all(measured.join(".provable")).unwrap();
    crate::status::publish(&published, &broken.join(".provable")).unwrap();
    assert_eq!(read()["repositories"].as_array().unwrap().len(), 1);
    // And a run with a cache folder publishes when it ends, of itself.
    let nix = FakeNix::new(store.path(), vec![always("unit", &pass)]);
    check(
        &nix,
        &Options {
            cache: CacheConfig {
                root: published.clone(),
                ..no_cache()
            },
            ..plain_options(&fresh.join(".provable"))
        },
    )
    .unwrap();
    let document = read();
    let fresh_status = document["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["folder"] == canonical(&fresh))
        .expect("the run's repository is named");
    assert_eq!(fresh_status["checks"][0]["state"], "Succeeded");
}

/// A check that declares `summary` may say what it found in a line: its first line is
/// recorded whatever the step's outcome, cut short and without control characters, never
/// when it holds marked data, and `provable status` shows it. The variable is one the check
/// uses for nothing else.
#[test]
fn a_check_says_what_it_found_in_a_line() {
    let store = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let long = format!("{}\u{1b}{}", "a".repeat(150), "b".repeat(150));
    let marker = provable_observation::marks::new().unwrap();
    let said = |name: &str, steps: &[&str]| Spec {
        reuse: false,
        summary: Some("SUMMARY".into()),
        not_now: Some(75),
        ..spec(name, &acts(store.path(), name, steps), &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            said("measured", &["write $SUMMARY 45.5 M instr/s · 1.02% CPU"]),
            said(
                "asleep",
                &["write $SUMMARY input 51 s ago", "fail 75 someone is using it"],
            ),
            said("long", &[&format!("write $SUMMARY {long}")]),
            said("marked", &[&format!("write $SUMMARY found {marker}")]),
            said("silent", &[]),
            Spec {
                generates: Some("SUMMARY".into()),
                ..said("clash", &[])
            },
        ],
    );
    let report = check(&nix, &plain_options(&repository.path().join(".provable"))).unwrap();
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    assert_eq!(record("measured").output["summary"], "45.5 M instr/s · 1.02% CPU");
    // Said too when it could not observe now.
    let asleep = record("asleep");
    assert_eq!(
        (asleep.state, &asleep.output["summary"]),
        (State::NotStarted, &serde_json::json!("input 51 s ago"))
    );
    let long_said = record("long").output["summary"].as_str().unwrap().to_owned();
    assert!(long_said.len() <= crate::step::SUMMARY_BYTES, "{long_said}");
    assert!(
        long_said.starts_with(&"a".repeat(150)) && !long_said.contains('\u{1b}'),
        "{long_said}"
    );
    let marked = record("marked");
    assert!(!marked.output.contains_key("summary"), "{:?}", marked.output);
    assert_eq!(marked.output["summary_withheld"], "it holds marked data");
    assert!(!record("silent").output.contains_key("summary"));
    let clash = record("clash");
    assert_eq!(clash.state, State::Failed);
    assert_eq!(clash.cause.as_ref().unwrap().code, "summary_refused");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let seen = crate::status::status(&[repository.path().to_path_buf()], None, now);
    let shown = |name: &str| {
        seen.repositories[0]
            .checks
            .iter()
            .find(|c| c.check == name)
            .unwrap()
            .summary
            .clone()
    };
    assert_eq!(shown("measured").as_deref(), Some("45.5 M instr/s · 1.02% CPU"));
    assert_eq!(shown("marked"), None);
}

/// `provable status` says what each target last admitted and which of the machine's
/// deployments run it. A deployment that asks a channel names no repository: it is of the
/// repository here that admitted the commit it wants, for the target it asks. One that
/// still wants an earlier admitted commit wants a look once the newer one is older than a
/// machine takes to ask; one that wants a commit no repository here admitted, or asks
/// another target, is listed as the machine's and judged for no target.
#[test]
fn status_finds_the_repository_of_a_deployment_that_asks_a_channel_by_what_it_admitted() {
    use crate::status::{BEHIND_SECONDS, Level, status_with};
    let all = tempfile::tempdir().unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let (earlier, newer) = ("1".repeat(40), "2".repeat(40));
    let now = std::time::SystemTime::now();
    let millis = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // The gate admitted both, the newer last.
    let admit = |commit: &str, at: std::time::SystemTime| {
        let when = provable_steps::timestamp(at);
        let run = when.replace([':', '.'], "");
        let folder = admitted(&repository.join(".provable"), commit, (&run, &when), vec![]);
        fs::File::open(&folder).unwrap().set_modified(at).unwrap();
    };
    let minute = std::time::Duration::from_secs(60);
    admit(&earlier, now - 60 * minute);
    admit(&newer, now - minute);
    // The machine's deployments, each asking a channel: one runs the newer, one still wants
    // the earlier, one wants a commit admitted elsewhere, and one asks another target.
    let root = all.path().join("provable-deploy");
    deploys(&root, "app", None, "main", &newer, "exit 0");
    deploys(&root, "app-phone", None, "main", &earlier, "exit 0");
    deploys(&root, "elsewhere", None, "main", &"e".repeat(40), "exit 0");
    deploys(&root, "preview", None, "preview", &newer, "exit 0");

    let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), millis(now));
    let names: Vec<(&str, &str, bool)> = seen
        .machine
        .deploying
        .iter()
        .map(|d| (d.name.as_str(), d.commit.as_str(), d.in_place))
        .collect();
    assert_eq!(
        names,
        [
            ("app", newer.as_str(), true),
            ("app-phone", earlier.as_str(), true),
            ("elsewhere", "e".repeat(40).as_str(), true),
            ("preview", newer.as_str(), true),
        ]
    );
    // What another machine reads of this one: each deployment's commit and whether it runs.
    let document = serde_json::to_value(&seen).unwrap();
    let said = &document["machine"]["deploying"][0];
    assert_eq!(
        (&said["name"], &said["target"], &said["commit"], &said["in_place"]),
        (
            &serde_json::json!("app"),
            &serde_json::json!("main"),
            &serde_json::json!(newer),
            &serde_json::json!(true)
        )
    );
    assert!(said.get("repository").is_none() && said["wanted"].is_string(), "{said}");
    let target = &seen.repositories[0].targets[0];
    assert_eq!(
        (target.target.as_str(), target.commit.as_str()),
        ("main", newer.as_str())
    );
    assert_eq!(target.deployed_by, ["app"]);
    assert_eq!(target.behind, ["app-phone"]);
    // Admitted a minute ago: the phone has time to move.
    assert_eq!((target.level, seen.level), (Level::Ok, Level::Ok));
    // Later than a machine takes to ask, it wants a look, and says which.
    let later = millis(now) + BEHIND_SECONDS * 1000;
    let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), later);
    let target = &seen.repositories[0].targets[0];
    assert_eq!((target.level, seen.level), (Level::Attention, Level::Attention));
    assert!(
        target
            .why
            .as_deref()
            .unwrap()
            .contains("app-phone still runs an earlier commit"),
        "{target:?}"
    );
    assert!(
        seen.reasons
            .iter()
            .any(|r| r.kind == crate::status::Kind::Target && r.text.starts_with("app: main ")),
        "{:?}",
        seen.reasons
    );
}

#[test]
fn status_says_a_target_runs_once_its_deployment_has_put_it_in_place() {
    use crate::deploy::{Deployment, RunOptions, run, want};
    use crate::status::{BEHIND_SECONDS, Level, status_with};
    let all = tempfile::tempdir().unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let git = |args: &[&str]| git_in(&repository, args);
    git(&["init", "-q", "-b", "main"]);
    let (earlier, newer) = ("1".repeat(40), "2".repeat(40));
    let now = std::time::SystemTime::now();

    let millis = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let minute = std::time::Duration::from_secs(60);
    for (commit, at) in [(&earlier, now - 60 * minute), (&newer, now - minute)] {
        let when = provable_steps::timestamp(at);
        let run = when.replace([':', '.'], "");
        let folder = admitted(&repository.join(".provable"), commit, (&run, &when), vec![]);
        fs::File::open(&folder).unwrap().set_modified(at).unwrap();
    }
    // The deployments, each with its own install command.
    let root = all.path().join("provable-deploy");
    let bin = all.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let deployment = |name: &str, commit: &str, script: &str| {
        let command = bin.join(name);
        fs::write(&command, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        want(
            &root,
            &Deployment {
                name: name.into(),
                repository: Some(repository.display().to_string()),
                target: "main".into(),
                commit: commit.into(),
                path: format!("/nix/store/{name}-{commit}"),
                command: command.display().to_string(),
                log: None,
                timeout: None,
                verify: None,
                retry_interval: None,
                verified_authority: None,
                routes: None,
                verified_remote: None,
                approved_by: vec![],
                approve_authority: None,
                service: None,
                from: None,
                from_authority: None,
                nar_hash: None,
                verify_detached: false,
                state: crate::deploy::STATE,
            },
        )
        .unwrap();
        run(
            &root,
            name,
            &RunOptions {
                agent: true,
                force: false,
                observer: None,
            },
        )
        .unwrap();
    };
    let look = |at: i64| {
        let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), at);
        let target = seen.repositories[0].targets[0].clone();
        (seen, target)
    };

    // The app's command says not now: wanted and waiting, which is as it should be.
    deployment("app", &newer, "echo installing\necho 'app is busy' >&2\nexit 75");
    let (seen, target) = look(millis(now));
    assert!(target.deployed_by.is_empty(), "{target:?}");
    let waiting: Vec<_> = target
        .waiting
        .iter()
        .map(|w| {
            (
                w.deployment.as_str(),
                w.outcome.as_deref(),
                w.attempts,
                w.why.as_deref(),
            )
        })
        .collect();
    assert_eq!(waiting, [("app", Some("not_yet"), 1, Some("app is busy"))]);
    assert_eq!((target.level, seen.level), (Level::Ok, Level::Ok));
    assert!(
        crate::status::said(&seen)
            .iter()
            .any(|line| line.contains("app waits (not_yet, 1 attempts") && line.ends_with(": app is busy")),
        "{:?}",
        crate::status::said(&seen)
    );
    // What a command prints is its own, and no reason; one it reports as its reason is, its
    // first line, from the latest attempt (`why` stays the first attempt's last line).
    assert_eq!(target.waiting[0].reason, None);
    deployment(
        "app",
        &newer,
        "echo 'checking 3 windows'\nprintf '{\"reason\": \"the app is keeping the machine awake\\\\nuntil 23:00\"}' > \"$PROVABLE_DEPLOY_REPORT\"\nexit 75",
    );
    let (_, target) = look(millis(now));
    assert_eq!(
        (target.waiting[0].why.as_deref(), target.waiting[0].reason.as_deref()),
        (Some("app is busy"), Some("the app is keeping the machine awake"))
    );
    assert_eq!(target.waiting[0].attempts, 2);
    // Its command succeeds: in place.
    deployment("app", &newer, "exit 0");
    let (_, target) = look(millis(now));
    assert_eq!(target.deployed_by, ["app"]);
    assert!(target.waiting.is_empty(), "{target:?}");

    // A phone's deployment still wants the earlier commit, a tablet's failed to put the newer
    // in place, and one the configuration no longer declares was last wanted days ago.
    deployment("app-phone", &earlier, "exit 0");
    deployment("app-tablet", &newer, "echo 'no space left' >&2\nexit 1");
    deployment("app-old", &earlier, "exit 0");
    fs::File::options()
        .write(true)
        .open(root.join("app-old/deployment.json"))
        .unwrap()
        .set_modified(now - 3 * 24 * 60 * minute)
        .unwrap();
    let (seen, target) = look(millis(now));
    assert_eq!(target.deployed_by, ["app"]);
    assert_eq!(target.behind, ["app-phone"]);
    // A failure wants a look at once.
    assert_eq!((target.level, seen.level), (Level::Attention, Level::Attention));
    let why = target.why.clone().unwrap();
    assert!(why.contains("app-tablet failed to put"), "{why}");
    assert!(why.ends_with(": no space left"), "{why}");
    assert!(!why.contains("app-phone"), "{why}");
    // Later than a deployment takes to be wanted, the one behind wants a look too.
    let (_, target) = look(millis(now) + BEHIND_SECONDS * 1000);
    assert!(
        target
            .why
            .as_deref()
            .unwrap()
            .contains("app-phone still runs an earlier commit"),
        "{target:?}"
    );
}

/// A commit that leaves a machine's configuration the same is not switched to, so what the
/// configuration declares is not wanted again by it. It wants the same all the same: the
/// deployments it declares stand at that commit, as the configuration's own does. A commit
/// that changes the configuration is theirs only once it is switched to.
#[test]
fn what_a_configuration_declares_stands_at_the_newest_commit_that_gives_the_same() {
    use crate::deploy::{read_wanted, want};
    let all = tempfile::tempdir().unwrap();
    let (root, configuration) = (all.path().join("provable-deploy"), all.path().join("configuration"));
    fs::create_dir(&configuration).unwrap();
    let (first, same, other) = ("1".repeat(40), "2".repeat(40), "3".repeat(40));
    // The first is switched to, which wants the stack. An application asks a channel of its own.
    deploys(&root, "home", None, "host", &first, "exit 0");
    deploys(&root, "stack", Some(&configuration), "main", &first, "exit 0");
    deploys(&root, "app", None, "main", &"a".repeat(40), "exit 0");
    let stand = || {
        let found = crate::status::deployments(&root, provable_observe::now_ms());
        let at = |name: &str| {
            let one = found.iter().find(|one| one.name == name).unwrap();
            (one.commit.clone(), one.in_place)
        };
        assert_eq!(at("app"), ("a".repeat(40), true));
        (at("home"), at("stack"))
    };
    assert_eq!(stand(), ((first.clone(), true), (first.clone(), true)));

    // The channel names one that gives the same path: nothing is run, and both stand at it.
    let mut wanted = read_wanted(&root.join("home")).unwrap().unwrap();
    wanted.commit = same.clone();
    assert!(!want(&root, &wanted).unwrap(), "the same path is in place already");
    assert_eq!(stand(), ((same.clone(), true), (same.clone(), true)));

    // One that gives another is not in place, and the stack stands where the machine is.
    wanted.commit = other.clone();
    wanted.path = format!("/nix/store/home-{other}");
    assert!(want(&root, &wanted).unwrap());
    assert_eq!(stand(), ((other, false), (first, true)));
}

/// A deployment's run that has not ended when its command's time is over wants a look,
/// whoever has the deployment's turn: nothing newer is put in place until it is settled, and
/// nothing else says so. One still within its time does not.
#[test]
fn a_deployments_run_that_never_ends_wants_a_look() {
    use crate::deploy::{RunOptions, run};
    use crate::status::{Kind, Level, status_with};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("provable-deploy");
    deploys(&root, "app", None, "main", "one", "exit 0");
    let by_hand = RunOptions {
        agent: false,
        force: false,
        observer: None,
    };
    run(&root, "app", &by_hand).unwrap();
    let seen = |after: i64| status_with(&[], None, Some(&root), provable_observe::now_ms() + after * 1000);
    // It ended, however long ago.
    assert_eq!(seen(100_000).level, Level::Ok);

    // Its provable was killed, and the command it left has the turn.
    let [only] = &fs::read_dir(root.join("app/runs"))
        .unwrap()
        .map(|run| run.unwrap().path())
        .collect::<Vec<_>>()[..]
    else {
        panic!("it ran once")
    };
    for end in ["steps/01_deploy.json", "ended.json"] {
        fs::remove_file(only.join(end)).unwrap();
    }
    let turn = fs::File::open(root.join("app/lock")).unwrap();
    turn.lock().unwrap();
    for held in [true, false] {
        if !held {
            turn.unlock().unwrap();
        }
        assert_eq!(seen(3000).level, Level::Ok, "an hour is what its command may take");
        let late = seen(4000);
        assert_eq!(late.level, Level::Attention);
        let [reason] = &late.reasons[..] else {
            panic!("one deployment: {:?}", late.reasons)
        };
        assert_eq!(reason.kind, Kind::Deployment);
        let id = only.file_name().unwrap().to_str().unwrap();
        assert!(
            reason.text.starts_with("machine: the deployment app: its run ") && reason.text.contains(id),
            "{}",
            reason.text
        );
    }
}

/// A deployment whose verify command failed for the path in place wants a look, until the
/// command passes for it or another path is wanted.
#[test]
fn a_deployment_in_place_whose_verify_failed_wants_a_look() {
    use crate::deploy::{Deployment, read_wanted, verify, want};
    use crate::status::{Kind, Level, status_with};
    let all = tempfile::tempdir().unwrap();
    let root = all.path().join("provable-deploy");
    let commit = "1".repeat(40);
    deploys(&root, "app", None, "main", &commit, "exit 0");
    let answer = all.path().join("answer");
    let proves = all.path().join("proves");
    fs::write(&proves, format!("#!/bin/sh\nexit $(cat {})\n", answer.display())).unwrap();
    fs::set_permissions(&proves, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let wanted = Deployment {
        verify: Some(proves.display().to_string()),
        ..read_wanted(&root.join("app")).unwrap().unwrap()
    };
    want(&root, &wanted).unwrap();
    let look = |exit: &str| {
        fs::write(&answer, exit).unwrap();
        verify(&root, "app", true, None).unwrap();
        status_with(&[], None, Some(&root), provable_observe::now_ms())
    };
    let seen = look("1");
    assert!(seen.machine.deploying[0].in_place);
    assert_eq!(seen.level, Level::Attention);
    let reasons: Vec<_> = seen.reasons.iter().map(|r| (r.kind, r.text.as_str())).collect();
    let [(Kind::Deployment, said)] = reasons[..] else {
        panic!("{reasons:?}")
    };
    let expected = "the deployment app is in place and not verified: its verify command failed (exit 1)";
    assert!(said.contains(expected), "{said}");
    // One that could not tell now says nothing against it, and one that passed settles it.
    for exit in ["75", "0"] {
        let seen = look(exit);
        assert_eq!((seen.level, &seen.machine.deploying[0].unverified), (Level::Ok, &None));
    }
}
