//! What is kept of an attempt to admit a commit (`crate::attempt`).

use super::*;
use crate::admit::AdmitOptions;
use crate::attempt::{RunStands, Shown, Stands, StepShown, admit, show};
use crate::nix::{Land, Offered, Target};
use provable_steps::attempt::{Attempt, Began, Branch, Came, Channel, Ended, Has, all, lock, read, record};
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
        let tool = crate::nix::Entry {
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
        let began = Began {
            target: "main".into(),
            name: name.into(),
            commit: self.commits[at].clone(),
            pid: 1,
            began: "2026-01-01T00:00:00.000Z".into(),
            channel: Some(Channel {
                remote: Some(channels.into()),
                keys: vec![],
            }),
            branch: Some(Branch {
                remote: "code".into(),
                branch: "main".into(),
            }),
        };
        let recorded = record("main", name, "began.json").unwrap();
        provable_records::create(&DirectoryStore::new(&self.state), &recorded, &began).unwrap();
        File::create(lock(&self.state, "main", name)).unwrap();
    }

    fn show(&self, name: Option<&str>) -> Option<Shown> {
        show(&self.repo, &self.state, "main", name).unwrap()
    }

    fn read(&self, name: &str) -> Attempt {
        read(&self.state, "main", name).unwrap().unwrap()
    }
}

/// How an attempt ended is learnt from its records alone, by a name whoever started it gave,
/// and a name says one attempt for good.
#[test]
fn how_an_attempt_to_admit_ended_is_read_by_its_name() {
    let place = Place::new();
    assert_eq!(place.show(None), None);
    let ended = place.admit("first", 0).unwrap();
    assert_eq!(ended.came, Came::Admitted, "{ended:#?}");
    assert_eq!((ended.channel, ended.branch), (Some(Has::Yes), Some(Has::Yes)));
    assert!(place.state.join(ended.admission.as_ref().unwrap()).exists());
    assert!(!ended.runs.is_empty());
    let shown = place.show(Some("first")).unwrap();
    assert_eq!((shown.state, shown.end.as_ref()), (Stands::Ended, Some(&ended)));
    assert_eq!(shown.began.commit, place.commits[0]);

    // The name is had: the refusal says of which commit, and how that ended.
    let again = place.admit("first", 0).unwrap_err();
    assert!(again.contains("for this commit; it ended at"), "{again}");
    let other = place.admit("first", 1).unwrap_err();
    assert!(
        other.contains(&format!("for {}, and this is {}", place.commits[0], place.commits[1])),
        "{other}"
    );
    assert_eq!(all(&place.state, "main").unwrap().len(), 1);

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
    assert_eq!(ended.came, Came::NotPublished);
    assert_eq!((ended.channel, ended.branch), (Some(Has::Yes), Some(Has::No)));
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
        (ended.came, ended.channel, ended.branch),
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
        (ended.came, ended.branch),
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
    assert_eq!((ended.came, ended.channel), (Came::Interrupted, None), "{ended:#?}");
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
    provable_observation::sample::begin_as(&place.state, "check", None).unwrap();

    let mut seen = vec![];
    let ended = admit(&place.nix, &place.options, None, Some("live"), &mut |_| {
        let shown = place.show(Some("live")).unwrap();
        assert_eq!((shown.state, &shown.end), (Stands::Running, &None));
        seen.push(shown.runs);
    });
    let ended = ended.unwrap();
    assert_eq!(ended.came, Came::Admitted, "{ended:#?}");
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
    assert_eq!(ended.runs.iter().collect::<Vec<_>>(), runs);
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
    let (state, run) = provable_observation::sample::begin_as(&place.state, "admit", Some(&cut)).unwrap();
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
    assert_eq!(ended.came, Came::Error, "{ended:#?}");
    assert_eq!(place.read("cut").ended.unwrap().runs, [run]);
    let shown = place.show(Some("next")).unwrap();
    assert_eq!((shown.runs.len(), shown.runs[0].state), (1, RunStands::Stopped));
    assert!(shown.runs[0].why.is_some());
    assert_eq!(ended.runs, [shown.runs[0].run.clone()]);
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
    assert_eq!((shown.state, end.came), (Stands::CutShort, Came::CutShort));
    assert_eq!((end.channel, end.branch), (Some(Has::No), Some(Has::No)));
    // Looking recorded nothing.
    assert_eq!(place.read("early").ended, None);

    // Killed between its push to one remote and to the other.
    let main = format!("{}:refs/heads/main", place.commits[0]);
    run_in(&place.repo, "git", &["push", "-q", "code", &main]);
    place.killed("between", 0, "channels");
    let end = place.show(Some("between")).unwrap().end.unwrap();
    assert_eq!((end.channel, end.branch), (Some(Has::No), Some(Has::Yes)));

    // One whose channel's remote cannot be asked, and one that goes on.
    place.killed("unknown", 0, "/no/such/remote");
    place.killed("going", 0, "channels");
    let going = File::create(lock(&place.state, "main", "going")).unwrap();
    going.lock().unwrap();
    assert_eq!(place.show(Some("going")).unwrap().state, Stands::Running);

    // The next attempt settles what can be, before it moves anything itself.
    assert_eq!(place.admit("next", 0).unwrap().came, Came::Admitted);
    let settled = place.read("between").ended.unwrap();
    assert_eq!((settled.channel, settled.branch), (Some(Has::No), Some(Has::Yes)));
    assert_eq!(settled.settled_by.as_deref(), Some("next"));
    assert_eq!(place.read("early").ended.unwrap().channel, Some(Has::No));
    assert_eq!(place.read("unknown").ended, None);
    assert_eq!(place.read("going").ended, None);
    let end = place.show(Some("unknown")).unwrap().end.unwrap();
    assert_eq!((end.channel, end.branch), (Some(Has::Unknown), Some(Has::Yes)));

    // Killed once both had moved, and a later commit has moved them on since: they have it.
    place.killed("late", 0, "channels");
    assert_eq!(place.admit("after", 2).unwrap().came, Came::Admitted);
    let settled = place.read("late").ended.unwrap();
    assert_eq!((settled.channel, settled.branch), (Some(Has::Yes), Some(Has::Yes)));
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
    assert_eq!((end.channel, end.branch), (Some(Has::No), Some(Has::Unknown)));
    let end = place.show(Some("raced")).unwrap().end.unwrap();
    assert_eq!(end.branch, Some(Has::Yes));

    // The same, seen by the next attempt: it leaves that one open.
    run_in(code, "git", &["update-ref", "refs/heads/main", &ahead]);
    place.admit("next", 2).unwrap();
    assert_eq!(place.read("raced").ended, None);
    place.admit("later", 2).unwrap();
    assert_eq!(place.read("raced").ended.unwrap().branch, Some(Has::Yes));
}

/// Only a lock that was had says that nobody holds it. An attempt whose lock is gone or cannot
/// be opened may have a push that goes on, so it is given no end; the others are, all the same.
#[test]
fn an_attempt_whose_lock_cannot_be_asked_is_given_no_end() {
    let place = Place::new();
    for name in ["shut", "gone", "free"] {
        place.killed(name, 0, "channels");
    }
    let shut = lock(&place.state, "main", "shut");
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
    fs::remove_file(lock(&place.state, "main", "gone")).unwrap();
    for name in ["shut", "gone"] {
        let why = show(&place.repo, &place.state, "main", Some(name)).unwrap_err();
        assert!(why.contains("is held cannot be told"), "{why}");
        // Nor is its name free.
        assert!(place.admit(name, 0).unwrap_err().contains("has no end on record"));
    }
    assert_eq!(place.admit("next", 0).unwrap().came, Came::Admitted);
    assert_eq!(place.read("shut").ended, None);
    assert_eq!(place.read("gone").ended, None);
    assert_eq!(place.read("free").ended.unwrap().came, Came::CutShort);
    // Once it can be asked, it is settled.
    fs::set_permissions(&shut, fs::Permissions::from_mode(0o600)).unwrap();
    place.admit("later", 0).unwrap();
    assert_eq!(place.read("shut").ended.unwrap().came, Came::CutShort);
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
    let has = |commit: &str| crate::git::branch_has(shallow.path(), "origin", "main", commit);
    assert_eq!(has(&place.commits[2]), Ok(true));
    assert!(has(&place.commits[0]).unwrap_err().contains("shallow clone"));
    run_in(shallow.path(), "git", &["fetch", "-q", "--unshallow"]);
    assert_eq!(has(&place.commits[0]), Ok(true));
}
