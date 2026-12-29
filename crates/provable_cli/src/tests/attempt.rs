//! What is kept of an attempt to admit a commit (`crate::attempt`).

use super::*;
use crate::admit::AdmitOptions;
use crate::attempt::{RunStands, Shown, Stands, StepShown, admit, show};
use provable_judgement::declared::{Land, Offered, Target};
use provable_steps::admission::{Admission, Attempt, Branch, Came, Channel, Ended, Has, attempts};
use provable_steps::attempt::{Attempts, Effect};
use provable_steps::runs::OfAttempt;

/// A repository with commits `one`, `two` and `three`, whose channel is published to one
/// remote and whose commits land on another.
struct Place {
    _all: tempfile::TempDir,
    repo: PathBuf,
    state: PathBuf,
    remotes: [PathBuf; 2],
    commits: Vec<String>,
    nix: FakeNix,
    options: AdmitOptions,
}

impl Place {
    fn new() -> Place {
        let all = tempfile::tempdir().unwrap();
        let made = |name: &str| {
            let folder = all.path().join(name);
            fs::create_dir(&folder).unwrap();
            folder
        };
        let (repo, state, store, cache) = (made("repo"), made("state"), made("store"), made("cache"));
        let commits = commits(&repo, &["one", "two", "three"]);
        let remotes = ["channels", "code"].map(|name| {
            let remote = made(name);
            run_in(&remote, "git", &["init", "-q", "--bare", "-b", "main"]);
            run_in(&repo, "git", &["remote", "add", name, remote.to_str().unwrap()]);
            remote
        });
        let nix = FakeNix::new(&store, vec![]);
        let out = store.join("tool-out").display().to_string();
        fs::create_dir(&out).unwrap();
        nix.cached.borrow_mut().insert(out.clone());
        let tool = provable_judgement::declared::Entry {
            outputs: [("out".to_owned(), out)].into(),
            ..entry("tool", false)
        };
        *nix.builds.borrow_mut() = Some(builds(None, vec![tool]));
        let offered = [("tool".to_owned(), Offered::Build { build: "tool".into() })];
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [("test-system".to_owned(), offered.into())].into(),
            channel_remote: Some("channels".into()),
            land: Some(Land {
                remote: "code".into(),
                branch: "main".into(),
            }),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        let key = all.path().join("signing.key");
        fs::write(&key, "test-1:secret").unwrap();
        let options = AdmitOptions {
            flake: repo.clone(),
            state: state.clone(),
            target: "main".into(),
            cache: CacheConfig {
                root: cache,
                ..no_cache()
            },
            binary_cache: signing(&key),
            wait: Default::default(),
            hints: vec![],
            interrupted: Default::default(),
            jobs: 1,
            observer: None,
            of: Default::default(),
        };
        Place {
            _all: all,
            repo,
            state,
            remotes,
            commits,
            nix,
            options,
        }
    }

    /// `provable admit --attempt name`, of the commit numbered `at`.
    fn admit(&self, name: &str, at: usize) -> Result<Ended, String> {
        *self.nix.head.borrow_mut() = Some(self.commits[at].clone());
        if let Some(builds) = self.nix.builds.borrow_mut().as_mut() {
            builds.revision = Some(self.commits[at].clone());
        }
        admit(&self.nix, &self.options, None, Some(name), &mut |_| {})
    }

    /// An attempt whose process was killed: it began, and nobody holds its lock.
    fn killed(&self, name: &str, at: usize, channels: &str) {
        let work = Admission {
            commit: self.commits[at].clone(),
            channel: Some(Channel {
                remote: Some(channels.into()),
                keys: vec![],
            }),
            branch: Some(Branch {
                remote: "code".into(),
                branch: "main".into(),
            }),
        };
        let early = std::time::UNIX_EPOCH;
        drop(self.attempts().begin_locked(name, early, work).unwrap());
    }

    fn attempts(&self) -> Attempts<Admission> {
        attempts(&self.state, "main").unwrap()
    }

    fn show(&self, name: Option<&str>) -> Option<Shown> {
        show(&self.repo, &self.state, "main", name).unwrap()
    }

    fn read(&self, name: &str) -> Attempt {
        self.attempts().read(name).unwrap().unwrap()
    }
}

/// How an attempt ended is learnt from its records alone, by a name whoever started it gave,
/// and a name says one attempt for good.
#[test]
fn how_an_attempt_to_admit_ended_is_read_by_its_name() {
    let place = Place::new();
    assert_eq!(place.show(None), None);
    let ended = place.admit("first", 0).unwrap();
    assert_eq!(ended.found.came, Came::Admitted, "{ended:#?}");
    assert_eq!(
        (ended.found.channel, ended.found.branch),
        (Some(Has::Yes), Some(Has::Yes))
    );
    assert_eq!(ended.effect, Some(Effect::Kept));
    assert!(place.state.join(ended.found.admission.as_ref().unwrap()).exists());
    assert!(!ended.found.runs.is_empty());
    let shown = place.show(Some("first")).unwrap();
    assert_eq!((shown.state, shown.end.as_ref()), (Stands::Ended, Some(&ended)));
    assert_eq!(shown.began.work.commit, place.commits[0]);

    // The name is had: the refusal says of which commit, and how that ended.
    let again = place.admit("first", 0).unwrap_err();
    assert!(again.contains("for this commit; it ended at"), "{again}");
    let other = place.admit("first", 1).unwrap_err();
    assert!(
        other.contains(&format!("for {}, and this is {}", place.commits[0], place.commits[1])),
        "{other}"
    );
    assert_eq!(place.attempts().all().unwrap().len(), 1);

    // A target that is not there is no attempt.
    let mut unknown = Place::new();
    unknown.options.target = "nope".into();
    assert!(unknown.admit("first", 0).unwrap_err().contains("no target named"));
    assert!(!unknown.state.join("attempts").exists());

    // Refused by its branch's remote after the channel moved: each is said for itself.
    let hook = place.remotes[1].join("hooks/update");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let ended = place.admit("half", 1).unwrap();
    assert_eq!(ended.found.came, Came::NotPublished);
    assert_eq!(
        (ended.found.channel, ended.found.branch),
        (Some(Has::Yes), Some(Has::No))
    );
    assert_eq!(ended.effect, Some(Effect::Uncertain));
    assert!(ended.said.contains("could not be pushed"), "{}", ended.said);
}

/// A commit lands on the branch whoever asked named, where the target names none and has no
/// channel that would move with it: a repository may take what it only judges.
#[test]
fn an_admitted_commit_lands_on_the_branch_it_was_asked_to() {
    let place = Place::new();
    let mut targets = place.nix.targets.borrow_mut();
    let target = targets.get_mut("main").unwrap();
    (target.land, target.channel, target.channel_remote) = (None, Default::default(), None);
    drop(targets);
    *place.nix.head.borrow_mut() = Some(place.commits[0].clone());
    place.nix.builds.borrow_mut().as_mut().unwrap().revision = Some(place.commits[0].clone());
    let onto = Land {
        remote: "code".into(),
        branch: "main".into(),
    };
    let ended = admit(&place.nix, &place.options, Some(&onto), Some("asked"), &mut |_| {}).unwrap();
    assert_eq!(
        (ended.found.came, ended.found.channel, ended.found.branch),
        (Came::Admitted, None, Some(Has::Yes))
    );
    let at = run_in(&place.remotes[1], "git", &["rev-parse", "main"]);
    assert_eq!(at.trim(), place.commits[0]);
}

/// A branch that has the commit and has gone on has what was asked: a second push of it would be
/// refused, as going back, and the commit is where it was to be.
#[test]
fn a_commit_its_branch_has_gone_past_has_landed() {
    let place = Place::new();
    let mut targets = place.nix.targets.borrow_mut();
    let target = targets.get_mut("main").unwrap();
    (target.channel, target.channel_remote) = (Default::default(), None);
    drop(targets);
    let work = place.options.flake.to_str().unwrap();
    let later = format!("{}:refs/heads/main", place.commits[1]);
    run_in(&place.remotes[1], "git", &["fetch", "-q", work, &later]);
    *place.nix.head.borrow_mut() = Some(place.commits[0].clone());
    place.nix.builds.borrow_mut().as_mut().unwrap().revision = Some(place.commits[0].clone());
    let onto = Land {
        remote: "code".into(),
        branch: "main".into(),
    };
    let ended = admit(&place.nix, &place.options, Some(&onto), Some("late"), &mut |_| {}).unwrap();
    assert_eq!(
        (ended.found.came, ended.found.branch),
        (Came::Admitted, Some(Has::Yes)),
        "{}",
        ended.said
    );
    let at = run_in(&place.remotes[1], "git", &["rev-parse", "main"]);
    assert_eq!(at.trim(), place.commits[1]);
}

/// An attempt told to stop says so itself.
#[test]
fn an_attempt_told_to_stop_ends_as_interrupted() {
    let place = Place::new();
    let source = place.state.join("source");
    fs::create_dir(&source).unwrap();
    let unit = spec("unit", &acts(&place.state, "pass", &[]), &source);
    *place.nix.specs.borrow_mut() = vec![unit];
    place.nix.targets.borrow_mut().get_mut("main").unwrap().checks =
        [("test-system".to_owned(), vec!["unit".to_owned()])].into();
    place
        .options
        .interrupted
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let ended = place.admit("told", 0).unwrap();
    assert_eq!(
        (ended.found.came, ended.found.channel),
        (Came::Interrupted, None),
        "{ended:#?}"
    );
    assert_eq!(ended.effect, None);
}

/// The runs of an attempt are known by its name while it goes on, each from its beginning,
/// and a run made for something else is none of them.
#[test]
fn the_runs_of_an_attempt_are_known_while_it_goes_on() {
    let place = Place::new();
    let store = PathBuf::from(place.nix.store());
    let source = store.join("source");
    fs::create_dir(&source).unwrap();
    let unit = spec("unit", &acts(&store, "pass", &[]), &source);
    *place.nix.specs.borrow_mut() = vec![unit];
    place.nix.targets.borrow_mut().get_mut("main").unwrap().checks =
        [("test-system".to_owned(), vec!["unit".to_owned()])].into();
    *place.nix.head.borrow_mut() = Some(place.commits[0].clone());
    place.nix.builds.borrow_mut().as_mut().unwrap().revision = Some(place.commits[0].clone());
    // One beside it, by hand.
    let _beside = provable_observation::sample::begin_as(&place.state, "check", None).unwrap();

    let mut seen = vec![];
    let ended = admit(&place.nix, &place.options, None, Some("live"), &mut |_| {
        let shown = place.show(Some("live")).unwrap();
        assert_eq!((shown.state, &shown.end), (Stands::Running, &None));
        seen.push(shown.runs);
    });
    let ended = ended.unwrap();
    assert_eq!(ended.found.came, Came::Admitted, "{ended:#?}");
    // The checks had ended, though the process went on; then the builds had too.
    let step = |step: &str, state| StepShown {
        step: step.into(),
        state: Some(state),
    };
    let checks = &seen[0][0];
    assert_eq!((seen[0].len(), checks.state), (1, RunStands::Ended));
    assert_eq!(checks.checks, ["unit"]);
    assert_eq!(checks.steps, [step("unit", State::Succeeded)]);
    let builds = &seen[1][1];
    assert_eq!((seen[1].len(), builds.state), (2, RunStands::Ended));
    assert_eq!(builds.command.as_deref(), Some("build"));
    assert_eq!(builds.steps[0].step, "tool");
    // Its end names the same.
    let shown = place.show(Some("live")).unwrap();
    assert_eq!(&shown.runs, seen.last().unwrap());
    let runs: Vec<&String> = shown.runs.iter().map(|part| &part.run).collect();
    assert_eq!(ended.found.runs.iter().collect::<Vec<_>>(), runs);
}

/// An attempt that was killed, or whose run stopped with no report, has the runs it began:
/// none of a killed one goes on, whichever process has its id now.
#[test]
fn an_attempt_that_was_cut_short_keeps_its_runs() {
    let place = Place::new();
    place.killed("cut", 0, "channels");
    let cut = OfAttempt {
        target: "main".into(),
        name: "cut".into(),
    };
    // This test's process is there, as another's would be that was given the id since.
    let (state, going) = provable_observation::sample::begin_as(&place.state, "admit", Some(&cut)).unwrap();
    let run = going.run.id.clone();
    let events = provable_steps::runs::Run::of(&state, &run).events("unit");
    fs::create_dir_all(events.parent().unwrap()).unwrap();
    fs::write(&events, "").unwrap();
    let shown = place.show(Some("cut")).unwrap();
    let part = &shown.runs[0];
    assert_eq!((shown.state, part.state), (Stands::CutShort, RunStands::CutShort));
    let begun = StepShown {
        step: "unit".into(),
        state: None,
    };
    assert_eq!((&part.run, &part.steps), (&run, &vec![begun]));

    // Whoever settles it says so. That attempt's own run stops: its builds cannot be had.
    *place.nix.builds.borrow_mut() = None;
    let ended = place.admit("next", 0).unwrap();
    assert_eq!(ended.found.came, Came::Error, "{ended:#?}");
    assert_eq!(place.read("cut").ended.unwrap().found.runs, [run]);
    let shown = place.show(Some("next")).unwrap();
    assert_eq!((shown.runs.len(), shown.runs[0].state), (1, RunStands::Stopped));
    assert!(shown.runs[0].why.is_some());
    assert_eq!(ended.found.runs, [shown.runs[0].run.clone()]);
}

/// A killed attempt says nothing of its end, so its remotes are asked. Whether it had moved
/// them is what they say, wherever it was killed; and what cannot be asked is not guessed.
#[test]
fn an_attempt_that_was_cut_short_is_settled_by_what_its_remotes_say() {
    let place = Place::new();
    // Killed before it pushed anything.
    place.killed("early", 1, "channels");
    let shown = place.show(Some("early")).unwrap();
    let end = shown.end.unwrap();
    assert_eq!((shown.state, end.found.came), (Stands::CutShort, Came::CutShort));
    assert_eq!((end.found.channel, end.found.branch), (Some(Has::No), Some(Has::No)));
    assert_eq!(end.effect, Some(Effect::Undone));
    // Looking recorded nothing.
    assert_eq!(place.read("early").ended, None);

    // Killed between its push to one remote and to the other.
    let main = format!("{}:refs/heads/main", place.commits[0]);
    run_in(&place.repo, "git", &["push", "-q", "code", &main]);
    place.killed("between", 0, "channels");
    let end = place.show(Some("between")).unwrap().end.unwrap();
    assert_eq!((end.found.channel, end.found.branch), (Some(Has::No), Some(Has::Yes)));

    // One whose channel's remote cannot be asked, and one that goes on.
    place.killed("unknown", 0, "/no/such/remote");
    place.killed("going", 0, "channels");
    let going = File::create(place.attempts().at("going").lock()).unwrap();
    going.lock().unwrap();
    assert_eq!(place.show(Some("going")).unwrap().state, Stands::Running);

    // The next attempt settles what can be, before it moves anything itself.
    assert_eq!(place.admit("next", 0).unwrap().found.came, Came::Admitted);
    let settled = place.read("between").ended.unwrap();
    assert_eq!(
        (settled.found.channel, settled.found.branch),
        (Some(Has::No), Some(Has::Yes))
    );
    assert_eq!(settled.settled_by.as_deref(), Some("next"));
    assert_eq!(place.read("early").ended.unwrap().found.channel, Some(Has::No));
    assert_eq!(place.read("unknown").ended, None);
    assert_eq!(place.read("going").ended, None);
    let end = place.show(Some("unknown")).unwrap().end.unwrap();
    assert_eq!(
        (end.found.channel, end.found.branch),
        (Some(Has::Unknown), Some(Has::Yes))
    );

    // Killed once both had moved, and a later commit has moved them on since: they have it.
    place.killed("late", 0, "channels");
    assert_eq!(place.admit("after", 2).unwrap().found.came, Came::Admitted);
    let settled = place.read("late").ended.unwrap();
    assert_eq!(
        (settled.found.channel, settled.found.branch),
        (Some(Has::Yes), Some(Has::Yes))
    );
    assert_eq!(place.show(None).unwrap().began.name, "after");
}

/// A branch that is replaced between the look at where it is and the reading of it: what it
/// was at cannot be read, so whether it had the commit is not known, and the attempt stays
/// open. Said to be a "no", it would be settled for good by a look that saw nothing.
#[test]
fn an_attempt_whose_branch_moved_as_it_was_read_is_settled_by_a_later_look() {
    let place = Place::new();
    let code = &place.remotes[1];
    // The branch is after the attempt's commit, by a commit this repository does not have.
    let elsewhere = tempfile::tempdir().unwrap();
    let from = place.repo.to_str().unwrap();
    run_in(elsewhere.path(), "git", &["clone", "-q", from, "."]);
    let ahead = commits_more(elsewhere.path(), "ahead");
    let push = [
        "push",
        "-q",
        code.to_str().unwrap(),
        &format!("{ahead}:refs/heads/main"),
        &format!("{}:refs/heads/other", place.commits[2]),
    ];
    run_in(elsewhere.path(), "git", &push);
    // Whoever reads the remote finds it so once, and then moved to another commit.
    let reads = elsewhere.path().join("reads");
    let moved = format!(
        "#!/bin/sh\ngit-upload-pack \"$@\"\ngit -C '{}' update-ref refs/heads/main {}\n",
        code.display(),
        place.commits[2]
    );
    fs::write(&reads, moved).unwrap();
    fs::set_permissions(&reads, fs::Permissions::from_mode(0o755)).unwrap();
    let reads = ["config", "remote.code.uploadpack", reads.to_str().unwrap()];
    run_in(&place.repo, "git", &reads);

    place.killed("raced", 0, "channels");
    let end = place.show(Some("raced")).unwrap().end.unwrap();
    assert_eq!(
        (end.found.channel, end.found.branch),
        (Some(Has::No), Some(Has::Unknown))
    );
    let end = place.show(Some("raced")).unwrap().end.unwrap();
    assert_eq!(end.found.branch, Some(Has::Yes));

    // The same, seen by the next attempt: it leaves that one open.
    run_in(code, "git", &["update-ref", "refs/heads/main", &ahead]);
    place.admit("next", 2).unwrap();
    assert_eq!(place.read("raced").ended, None);
    place.admit("later", 2).unwrap();
    assert_eq!(place.read("raced").ended.unwrap().found.branch, Some(Has::Yes));
}

/// Only a lock that was had says that nobody holds it. An attempt whose lock is gone or cannot
/// be opened may have a push that goes on, so it is given no end; the others are, all the same.
#[test]
fn an_attempt_whose_lock_cannot_be_asked_is_given_no_end() {
    let place = Place::new();
    for name in ["shut", "gone", "free"] {
        place.killed(name, 0, "channels");
    }
    let shut = place.attempts().at("shut").lock();
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    fs::remove_file(place.attempts().at("gone").lock()).unwrap();
    for name in ["shut", "gone"] {
        let why = show(&place.repo, &place.state, "main", Some(name)).unwrap_err();
        assert!(why.contains("ask who holds"), "{why}");
        // Nor is its name free.
        assert!(place.admit(name, 0).unwrap_err().contains("has no end on record"));
    }
    assert_eq!(place.admit("next", 0).unwrap().found.came, Came::Admitted);
    assert_eq!(place.read("shut").ended, None);
    assert_eq!(place.read("gone").ended, None);
    assert_eq!(place.read("free").ended.unwrap().found.came, Came::CutShort);
    // Once it can be asked, it is settled.
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o600)).unwrap();
    place.admit("later", 0).unwrap();
    assert_eq!(place.read("shut").ended.unwrap().found.came, Came::CutShort);
}

/// A shallow clone lacks history without a sign of it in what is asked of a commit, so there a
/// commit that is not found is not said to be missing from its branch.
#[test]
fn a_shallow_clone_does_not_say_that_a_branch_lacks_a_commit() {
    let place = Place::new();
    let last = format!("{}:refs/heads/main", place.commits[2]);
    run_in(&place.repo, "git", &["push", "-q", "code", &last]);
    let shallow = tempfile::tempdir().unwrap();
    let from = format!("file://{}", place.remotes[1].display());
    run_in(shallow.path(), "git", &["clone", "-q", "--depth", "1", &from, "."]);
    let has = |commit: &str| provable_supervise::git::branch_has(shallow.path(), "origin", "main", commit);
    assert_eq!(has(&place.commits[2]), Ok(true));
    assert!(has(&place.commits[0]).unwrap_err().contains("shallow clone"));
    run_in(shallow.path(), "git", &["fetch", "-q", "--unshallow"]);
    assert_eq!(has(&place.commits[0]), Ok(true));
}

/// A refusal says of each thing that is not met why, in one word a program can go by
/// (docs/design.md, The gate), and `show attempt` says the same of the attempt it ended: one
/// that failed, one that nobody has run, and one that waits for a check that has no pass are
/// not one kind of absence.
#[test]
fn an_attempt_says_in_a_word_why_each_requirement_was_not_met() {
    use provable_judgement::Reason;
    let place = Place::new();
    let store = PathBuf::from(place.nix.store());
    let source = store.join("source");
    fs::create_dir(&source).unwrap();
    let passes = acts(&store, "pass", &[]);
    let makes = Spec {
        outputs: Some("OUT".into()),
        ..spec("makes", &passes, &source)
    };
    let uses = Spec {
        consumes: [("MADE".to_owned(), "makes".to_owned())].into(),
        ..spec("uses", &passes, &source)
    };
    let fails = spec("fails", &acts(&store, "fail", &["exit 3"]), &source);
    *place.nix.specs.borrow_mut() = vec![fails, makes, uses];
    *place.nix.head.borrow_mut() = Some(place.commits[0].clone());
    place.nix.builds.borrow_mut().as_mut().unwrap().revision = Some(place.commits[0].clone());
    // Of another system, so that the attempt has nothing to run here and is judged.
    let named = ["fails", "makes", "uses", "undeclared"].map(str::to_owned).to_vec();
    place.nix.targets.borrow_mut().get_mut("main").unwrap().checks = [("other-system".to_owned(), named)].into();
    // What a machine of that system would have in the folder it judges from.
    let ran = |only: &str| {
        *place.nix.system.borrow_mut() = "other-system".into();
        let options = Options {
            only: vec![only.to_owned()],
            ..plain_options(&place.state)
        };
        let report = check(&place.nix, &options).unwrap();
        *place.nix.system.borrow_mut() = "test-system".into();
        report.all_passed()
    };
    assert!(!ran("fails"));

    let ended = place.admit("refused", 0).unwrap();
    assert_eq!(ended.found.came, Came::Refused, "{ended:#?}");
    let shown = place.show(Some("refused")).unwrap();
    let unmet: Vec<_> = shown.unmet.iter().map(|r| (r.name.as_str(), r.reason)).collect();
    let expected = [
        ("fails", Some(Reason::Failed)),
        ("makes", Some(Reason::NotRun)),
        ("uses", Some(Reason::Blocked)),
        ("undeclared", None),
    ];
    assert_eq!(unmet, expected, "{:#?}", shown.unmet);
    assert!(shown.unmet.iter().all(|r| r.why.is_some()));
    assert_eq!(shown.unread, None);
    let printed = serde_json::to_value(&shown).unwrap();
    assert_eq!(printed["unmet"][1]["reason"], "not_run");

    // An admission that is gone is said to be, and is not a refusal with nothing unmet.
    fs::remove_file(place.state.join(ended.found.admission.unwrap())).unwrap();
    let gone = place.show(Some("refused")).unwrap();
    assert!(gone.unmet.is_empty() && gone.unread.unwrap().contains("is not there"));
}

/// The checks an admission runs are watched when it is asked, as those of `provable prove`
/// are. There is no such observer here, so the step says why nothing was observed.
#[test]
fn an_admissions_checks_are_watched_when_asked() {
    let mut place = Place::new();
    let store = place._all.path().join("store");
    let src = store.join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let unit = acts(&store, "unit", &["say ran"]);
    *place.nix.specs.borrow_mut() = vec![spec("unit", &unit, &src)];
    let required = [("test-system".to_owned(), vec!["unit".to_owned()])];
    place.nix.targets.borrow_mut().get_mut("main").unwrap().checks = required.into();
    let program = provable_observation::observer::Asked::Program("/nowhere/watch".into());
    place.options.observer = Some(program);
    let ended = place.admit("watched", 0).unwrap();
    assert_eq!(ended.found.came, Came::Admitted, "{ended:#?}");
    let runs = provable_steps::runs::newest(&place.state).unwrap();
    let watched = runs.iter().find_map(|run| run.step("unit").unwrap()).unwrap();
    let why = watched.read().unwrap().output["observed"]["not_observed"].clone();
    let why = why.as_str().unwrap();
    assert!(why.starts_with("/nowhere/watch: it could not be started"), "{why}");
}

/// Every step of an admission is on record once it ended, however it ended: what it did and
/// how long that took, or which step before it did not succeed.
#[test]
fn each_step_of_an_admission_is_on_record() {
    let place = Place::new();
    let steps = |name: &str| {
        let steps = place.show(Some(name)).unwrap().steps;
        assert!(
            steps
                .iter()
                .all(|step| step.run == name && step.ended.is_some() == step.started.is_some())
        );
        steps
    };
    let states = |steps: &[provable_steps::StepRecord]| -> Vec<(String, State)> {
        steps.iter().map(|step| (step.step.clone(), step.state)).collect()
    };
    let expected = |all: &[(&str, State)]| -> Vec<(String, State)> {
        all.iter().map(|(step, state)| (step.to_string(), *state)).collect()
    };
    let blocked_by = |step: &provable_steps::StepRecord| step.cause.as_ref().unwrap().details["blocked_by"].clone();
    use State::{Blocked, Failed, Succeeded};

    let ended = place.admit("lands", 0).unwrap();
    assert_eq!(ended.found.came, Came::Admitted, "{ended:#?}");
    let done = steps("lands");
    let all = [("builds", Succeeded), ("gate", Succeeded), ("publish", Succeeded)];
    assert_eq!(states(&done), expected(&all), "{done:#?}");
    assert!(done.iter().all(|step| step.seconds().is_some()));
    assert_eq!(done[0].observed("run"), &ended.found.runs[0]);
    assert_eq!(done[1].observed("admission"), &ended.found.admission.clone().unwrap());
    let published = &done[2];
    let named = published.observed("channel");
    let now = git_in(&place.repo, &["rev-parse", named["reference"].as_str().unwrap()]);
    assert_eq!(
        (named["at"].as_str(), &named["before"]),
        (Some(now.as_str()), &serde_json::Value::Null)
    );
    let parts = published.observed("phases").as_array().unwrap();
    let parts: Vec<_> = parts.iter().map(|part| part["phase"].as_str().unwrap()).collect();
    assert!(parts.contains(&"channel") && parts.contains(&"branch"), "{parts:?}");
    let said = place.show(Some("lands")).unwrap().said();
    assert!(said.contains("\n  publish: Succeeded, "), "{said}");

    // The remote of its branch takes no push: what did move is said beside why it fell short.
    let hook = place.remotes[1].join("hooks/update");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    place.admit("half", 1).unwrap();
    let done = steps("half");
    assert_eq!(done[2].state, Failed);
    assert_eq!(done[2].cause.as_ref().unwrap().code, "not_published");
    assert_eq!(done[2].observed("channel")["before"], now.as_str());

    // A check of another system has no pass: the gate refuses, and nothing is published.
    let checks = |system: &str| [(system.to_owned(), vec!["unit".to_owned()])].into();
    let requires = |system: &str| place.nix.targets.borrow_mut().get_mut("main").unwrap().checks = checks(system);
    let store = PathBuf::from(place.nix.store());
    let source = store.join("source");
    fs::create_dir(&source).unwrap();
    *place.nix.specs.borrow_mut() = vec![spec("unit", &acts(&store, "fail", &["exit 3"]), &source)];
    requires("other-system");
    assert_eq!(place.admit("refused", 2).unwrap().found.came, Came::Refused);
    let done = steps("refused");
    let at = done.iter().position(|step| step.step == "gate").unwrap();
    assert_eq!((done[at].state, done[at + 1].state), (Failed, Blocked), "{done:#?}");
    assert_eq!(blocked_by(&done[at + 1]), "gate");

    // A check that fails here ends it: what follows never started, and says so.
    requires("test-system");
    assert_eq!(place.admit("fails", 2).unwrap().found.came, Came::ChecksFailed);
    let done = steps("fails");
    let all = [
        ("checks", Failed),
        ("builds", Blocked),
        ("gate", Blocked),
        ("publish", Blocked),
    ];
    assert_eq!(states(&done), expected(&all), "{done:#?}");
    assert!(
        done[1..]
            .iter()
            .all(|step| step.started.is_none() && blocked_by(step) == "checks")
    );
}

/// A build a target requires is outstanding until the binary cache holds it, by what the gate
/// asks: one that was there at an earlier commit says so, and a cache that cannot be asked is
/// not one that lacks it.
#[test]
fn a_required_build_is_due_until_the_cache_holds_it() {
    use crate::outstanding::{passed, said};
    let place = Place::new();
    let gate = crate::gate::GateOptions {
        cache: place.options.binary_cache.clone(),
        cache_root: place.options.cache.root.clone(),
        ..plain_gate_options(&place.repo, &place.state)
    };
    let due = || {
        let due = crate::outstanding::outstanding(&place.nix, &gate).unwrap();
        (said("main", &due), passed(&due))
    };
    let first =
        |commit: &str, held| format!("main at {commit}: the binary cache holds {held} of the 1 builds it requires");
    let [one, two] = [&place.commits[0], &place.commits[1]];
    assert_eq!(place.admit("one", 0).unwrap().found.came, Came::Admitted);
    assert_eq!(due(), (vec![first(one, 1)], Some(true)));

    // The next commit makes another output, which the cache lacks.
    *place.nix.head.borrow_mut() = Some(two.clone());
    let out = Path::new(place.nix.store()).join("tool-two").display().to_string();
    let builds = |change: &dyn Fn(&mut provable_judgement::declared::Builds)| {
        change(place.nix.builds.borrow_mut().as_mut().unwrap());
    };
    builds(&|builds| builds.entries[0].outputs = [("out".to_owned(), out.clone())].into());
    let lacks = format!(
        "due here: build tool (test-system); was built one commit ago, at {}",
        &one[..12]
    );
    assert_eq!(due(), (vec![first(two, 0), lacks], Some(false)));
    place.nix.cached.borrow_mut().insert(out);
    assert_eq!(due(), (vec![first(two, 1)], Some(true)));

    // Nothing says what its builds are.
    *place.nix.builds.borrow_mut() = None;
    let (lines, all) = due();
    assert_eq!(all, None, "{lines:#?}");
    assert!(
        lines[1].starts_with("not known: build tool (test-system, which runs here too)"),
        "{lines:#?}"
    );
    assert!(
        lines[2].starts_with("could not look: the builds of test-system: "),
        "{lines:#?}"
    );
}
