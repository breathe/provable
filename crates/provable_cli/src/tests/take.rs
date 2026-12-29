//! How a take ends, by how the attempt that admits its commit did (`crate::take`).

use super::*;
use crate::take::{TakeOptions, Took};
use provable_observation::channel::{self, Channel};
use provable_steps::admission::{self, Admission, Branch, Came, Ended, Has, attempts};
use provable_steps::take::{Found, Made, TakeRecord, Taking, takes};

/// An attempt that ended so, of a target with no channel: its branch has the commit when it
/// was admitted, and not otherwise.
pub(super) fn attempt_that(came: Came, said: &str) -> Ended {
    let found = admission::Found {
        came,
        channel: None,
        branch: Some(if came == Came::Admitted { Has::Yes } else { Has::No }),
        admission: None,
        runs: vec![],
    };
    Ended {
        effect: found.effect(),
        said: said.into(),
        ended: "2026-01-01T00:00:01.000Z".into(),
        settled_by: None,
        found,
    }
}

/// The run `name` of the repository's checks, in which `failed` did not pass.
pub(super) fn ran(state: &Path, name: &str, failed: &[String]) {
    let run = state.join("runs").join(name);
    fs::create_dir_all(run.join("steps")).unwrap();
    let record = r#"{"schema":"provable.run.v2","run":"r","pid":1,"started":"t","command":"check","checks":[]}"#;
    fs::write(run.join("run.json"), record).unwrap();
    for (at, check) in failed.iter().enumerate() {
        let step = step_record(serde_json::json!({ "step": check, "state": "Failed" }));
        fs::write(run.join(format!("steps/{at:02}_{check}.json")), step).unwrap();
    }
}

/// The attempt `name` to admit `commit`, begun, whose process nobody holds the lock of.
pub(super) fn began(state: &Path, name: &str, commit: &str) {
    let work = Admission {
        commit: commit.into(),
        channel: None,
        branch: Some(Branch {
            remote: "origin".into(),
            branch: "main".into(),
        }),
    };
    let begun = attempts(state, "main").unwrap();
    drop(begun.begin_locked(name, std::time::UNIX_EPOCH, work).unwrap());
}

/// A repository whose lock is behind the commit its input's channel names.
struct Place {
    _all: tempfile::TempDir,
    origin: PathBuf,
    nix: FakeNix,
    options: TakeOptions,
}

impl Place {
    fn new() -> Place {
        let all = tempfile::tempdir().unwrap();
        let root = all.path().canonicalize().unwrap();
        let publisher = root.join("publisher");
        fs::create_dir(&publisher).unwrap();
        let two = commits(&publisher, &["one", "two"]);
        let record = format!(r#"{{"project":"dep","commit":"{}"}}"#, two[1]);
        fs::write(publisher.join("channel.json"), record).unwrap();
        run_in(&publisher, "git", &["add", "channel.json"]);
        let channel = commits_more(&publisher, "channel");
        let reference = "refs/provable/channel/main";
        run_in(&publisher, "git", &["update-ref", reference, &channel]);

        let (origin, work) = (root.join("origin.git"), root.join("work"));
        run_in(
            &root,
            "git",
            &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()],
        );
        fs::create_dir(&work).unwrap();
        commits(&work, &["begun"]);
        for (key, value) in [("user.name", "test"), ("user.email", "test@example.invalid")] {
            run_in(&work, "git", &["config", key, value]);
        }
        let lock = serde_json::json!({
            "nodes": {
                "root": { "inputs": { "dep": "dep" } },
                "dep": { "locked": { "type": "git", "url": format!("file://{}", publisher.display()), "rev": two[0] } }
            },
            "root": "root", "version": 7
        });
        fs::write(work.join("flake.lock"), lock.to_string()).unwrap();
        run_in(&work, "git", &["add", "flake.lock"]);
        commits_more(&work, "lock");
        run_in(&work, "git", &["remote", "add", "origin", origin.to_str().unwrap()]);
        run_in(&work, "git", &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        let nix = FakeNix::new(&root.join("store"), vec![]);
        *nix.updates_to.borrow_mut() = Some(two[1].clone());
        Place {
            origin,
            nix,
            options: TakeOptions {
                flake: work,
                state: root.join("state"),
                input: "dep".into(),
                target: "main".into(),
                branch: "main".into(),
                remote: "origin".into(),
                channel: "main".into(),
                project: "dep".into(),
                signed_by: vec![],
            },
            _all: all,
        }
    }

    fn publisher(&self) -> PathBuf {
        self.options.flake.with_file_name("publisher")
    }

    /// The input's channel moves to the commit `record` names; the commit that says so.
    fn moves(&self, record: &Channel) -> String {
        let publisher = self.publisher();
        fs::write(publisher.join("channel.json"), record.encode().unwrap()).unwrap();
        run_in(&publisher, "git", &["add", "channel.json"]);
        let at = commits_more(&publisher, &format!("main at {}", record.commit));
        run_in(&publisher, "git", &["update-ref", "refs/provable/channel/main", &at]);
        at
    }

    /// The branch's lock has `commit` of the input.
    fn locks(&self, commit: &str) {
        let work = &self.options.flake;
        let mut lock: serde_json::Value = serde_json::from_slice(&fs::read(work.join("flake.lock")).unwrap()).unwrap();
        lock["nodes"]["dep"]["locked"]["rev"] = commit.into();
        fs::write(work.join("flake.lock"), lock.to_string()).unwrap();
        run_in(work, "git", &["add", "flake.lock"]);
        commits_more(work, "lock");
        run_in(work, "git", &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    }

    fn take(&self, admit: &mut dyn FnMut(&Path, &str) -> Result<Ended, String>) -> Result<Took, String> {
        crate::take::take(&self.nix, &self.options, admit, &mut |_, _, _| Ok(()))
    }

    /// A take killed (a panic: nothing after it is run) once `admit` did what it does.
    fn killed(&self, admit: &dyn Fn(&Path, &str)) {
        let mut dies = |checkout: &Path, attempt: &str| -> Result<Ended, String> {
            admit(checkout, attempt);
            panic!("killed")
        };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.take(&mut dies))).unwrap_err();
    }

    /// What the next take records of the one that was killed. Its own admission is refused.
    fn settled(&self) -> TakeRecord {
        self.take(&mut |_, _| Ok(attempt_that(Came::Refused, "no"))).unwrap();
        takes(&self.options.state, "dep")[0].clone()
    }

    fn end(&self, attempt: &str, ended: &Ended) {
        let begun = attempts(&self.options.state, "main").unwrap();
        let began = begun.read(attempt).unwrap().unwrap().began;
        begun.at(attempt).opened(began).end(ended).unwrap();
    }
}

fn head(checkout: &Path) -> String {
    run_in(checkout, "git", &["rev-parse", "HEAD"]).trim().to_owned()
}

/// A take killed after its attempt ended and before its own end was written ends as the
/// attempt did, with the checks that did not pass. Nothing is asked of a remote, which may
/// have moved on since.
#[test]
fn a_take_killed_after_its_attempt_ended_ends_as_that_did() {
    let place = Place::new();
    place.killed(&|checkout, attempt| {
        began(&place.options.state, attempt, &head(checkout));
        ran(&place.options.state, "run-1", &["unit".into()]);
        let mut ended = attempt_that(Came::ChecksFailed, "a check did not pass");
        ended.found.runs = vec!["run-0".into(), "run-1".into()];
        place.end(attempt, &ended);
        // The lock of an attempt that ended is asked nothing.
        fs::remove_file(attempts(&place.options.state, "main").unwrap().at(attempt).lock()).unwrap();
    });
    let mut again = |_: &Path, _: &str| -> Result<Ended, String> { panic!("it is held, and admits nothing") };
    // The first take after it says so, as it would have itself: whoever is told how a take
    // ended was not told of this one. After that it is held.
    let Took::Tried(settled) = place.take(&mut again).unwrap() else {
        panic!("not told of")
    };
    let Took::Held(held) = place.take(&mut again).unwrap() else {
        panic!("not held")
    };
    assert_eq!(settled, held);
    assert!(
        held.ended.found.failed == ["unit"] && held.ended.found.run.as_deref() == Some("run-1"),
        "{held:?}"
    );
}

/// An attempt that was cut short is settled by what its branch has, and one whose branch
/// cannot be asked is not guessed at: the take stays open, and nothing else is taken first.
#[test]
fn a_take_whose_attempt_was_cut_short_is_settled_with_it() {
    let place = Place::new();
    let state = &place.options.state;
    place.killed(&|checkout, attempt| began(state, attempt, &head(checkout)));
    let away = place.origin.with_extension("away");
    fs::rename(&place.origin, &away).unwrap();
    let mut nothing = |_: &Path, _: &str| -> Result<Ended, String> { panic!("it admits nothing") };
    let why = place.take(&mut nothing).unwrap_err();
    assert!(why.contains("ended cannot be told"), "{why}");
    assert!(takes(state, "dep").is_empty() && provable_steps::take::open(state, "dep").is_some());

    fs::rename(&away, &place.origin).unwrap();
    let settled = place.settled();
    assert!(
        settled.ended.found.came.name() == "cut_short"
            && settled.ended.said.contains("the branch does not have the commit"),
        "{settled:?}"
    );
    assert_eq!(provable_steps::take::open(state, "dep"), None);
    let of = attempts(state, "main").unwrap().all().unwrap();
    assert_eq!(
        of[0].ended.as_ref().unwrap().settled_by.as_deref(),
        Some("a later take of dep")
    );
}

/// A push that a killed take began may go on, and moves the branch when it ends. The next take
/// waits for that before it looks, and so finds the commit there.
#[test]
fn a_take_waits_for_the_push_of_the_one_that_was_killed() {
    let place = Place::new();
    let state = &place.options.state;
    let pushing = RefCell::new(None);
    place.killed(&|checkout, attempt| {
        let commit = head(checkout);
        began(state, attempt, &commit);
        let lock = File::open(attempts(state, "main").unwrap().at(attempt).lock()).unwrap();
        lock.lock().unwrap();
        *pushing.borrow_mut() = Some((lock, commit));
    });
    let (lock, commit) = pushing.take().unwrap();
    let work = &place.options.flake;
    let took = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let to = format!("{commit}:refs/heads/main");
            run_in(work, "git", &["push", "-q", "origin", &to]);
            drop(lock);
        });
        let mut nothing = |_: &Path, _: &str| -> Result<Ended, String> { panic!("it admits nothing") };
        place.take(&mut nothing).unwrap()
    });
    let Took::Tried(record) = took else { panic!("{took:?}") };
    assert!(
        record.ended.found.came.name() == "admitted" && record.began.work.made.as_ref().unwrap().commit == commit,
        "{record:?}"
    );
}

/// What each end of an attempt says of the take, and whether that take is held.
#[test]
fn a_take_ends_as_its_attempt_did() {
    let (yes, no) = (Some(Has::Yes), Some(Has::No));
    let cases = [
        (Came::Admitted, None, yes, "admitted", false),
        // Its channel moved and its branch did not, and the other way.
        (Came::NotPublished, yes, no, "not_published", false),
        (Came::NotPublished, None, no, "not_published", false),
        (Came::NotPublished, no, no, "not_published", false),
        (Came::NotPublished, no, yes, "not_published", false),
        (Came::NotPublished, yes, yes, "admitted", false),
        (Came::OffLine, None, None, "off_line", false),
        (Came::Refused, None, None, "refused", true),
        (Came::BuildsFailed, None, None, "builds_failed", true),
        (Came::ChecksFailed, None, None, "checks_failed", true),
        (Came::Interrupted, None, None, "interrupted", false),
        // The branch moved and the channel did not, whatever ended it.
        (Came::Error, no, yes, "not_published", false),
        (Came::CutShort, no, yes, "not_published", false),
        // It failed, and before that the branch had moved.
        (Came::Error, None, yes, "admitted", false),
        (Came::Error, None, no, "error", false),
        (Came::Error, None, Some(Has::Unknown), "error", false),
    ];
    let place = Place::new();
    for (came, channel, branch, ended, holds) in cases {
        let options = TakeOptions {
            state: tempfile::tempdir().unwrap().keep(),
            ..place.options.clone()
        };
        let mut admit = |_: &Path, _: &str| {
            let mut ended = attempt_that(came, "what it said");
            (ended.found.channel, ended.found.branch) = (channel, branch);
            Ok(ended)
        };
        let took = crate::take::take(&place.nix, &options, &mut admit, &mut |_, _, _| Ok(())).unwrap();
        fs::remove_dir_all(&options.state).unwrap();
        let Took::Tried(record) = took else { panic!("{took:?}") };
        assert_eq!(
            (record.ended.found.came.name().as_str(), record.ended.found.came.holds()),
            (ended, holds),
            "{came:?} {channel:?} {branch:?}"
        );
    }
}

/// What a take of `commit` begins with.
pub(super) fn taking(commit: &str) -> Taking {
    Taking {
        commit: commit.into(),
        channel_commit: "d".repeat(40),
        from: "a".repeat(40),
        branch: "main".into(),
        branch_at: "b".repeat(40),
        made: Some(Made {
            commit: "e".repeat(40),
            moved: vec!["flake.lock".into()],
        }),
        span: None,
        span_unread: None,
    }
}

/// A take of `input` that began at `second`, on record in `state`, and the record of its end
/// when it has one: what it `found`, and what was said of that.
pub(super) fn on_record(
    state: &Path,
    (input, second): (&str, u64),
    work: Taking,
    end: Option<(Found, &str)>,
) -> PathBuf {
    let began = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_767_225_600 + second);
    let name = provable_steps::stamp(began);
    let takes = provable_steps::take::attempts(state, input).unwrap();
    let (open, _) = takes.begin_locked(&name, began, work).unwrap();
    if let Some((found, said)) = end {
        let ended = provable_steps::attempt::Ended {
            effect: None,
            said: said.into(),
            ended: provable_steps::timestamp(began),
            settled_by: None,
            found,
        };
        open.end(&ended).unwrap();
    }
    provable_steps::take::recorded_as(state, input, &name)
}

/// How a take ended is said as the branch it was made on declares it, where the checkout the
/// machine keeps is behind that branch: a take never moves the checkout, so what it is at
/// may be of long ago, with another remote or another key, or none that can be read.
#[test]
fn a_take_is_said_as_the_branch_declares_and_not_as_an_old_checkout_does() {
    let repo = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(repo.path(), vec![]);
    *nix.head.borrow_mut() = Some("0ld".into());
    nix.targets.borrow_mut().insert("main".into(), Default::default());
    let taken = taking(&"c".repeat(40));
    let branch_at = taken.branch_at.clone();
    let state = repo.path().join(".provable");
    on_record(
        &state,
        ("tool", 1),
        taken,
        Some((Found::of(provable_steps::take::Came::ADMITTED), "admitted")),
    );
    let record = takes(&state, "tool").pop().unwrap();
    let said = crate::gate::say_taken(&nix, (repo.path(), "main"), &Default::default(), &(&record).into());
    // The target names no remote to say it on.
    assert_eq!(said, Ok(None));
    assert_eq!(
        *nix.evaluated_at.borrow(),
        [format!("git+file:///flake?rev={branch_at}")]
    );
}

/// A take that learnt nothing is tried again, and wants a person once that happens twice
/// running (docs/design.md, A repository takes what an input's gate admitted). The sequence
/// is the race it came from: a person's commit lands while the take waits for another
/// machine, and the next take, on that commit, is admitted.
#[test]
fn a_take_that_is_tried_again_wants_a_person_only_the_second_time() {
    use crate::status::{Level, status};
    use provable_steps::admission::Came::{Admitted, Error, Interrupted, NotPublished, OffLine, Refused};
    use provable_steps::take::{Came, Found, Unmade};
    let folder = tempfile::tempdir().unwrap();
    let repository = folder.path().to_path_buf();
    let mut times = 0;
    let mut ends = |came: Came| {
        times += 1;
        let end = Some((Found::of(came), "how it ended"));
        let work = take::taking(&"c".repeat(40));
        take::on_record(&repository.join(".provable"), ("dep", times), work, end);
        let seen = status(std::slice::from_ref(&repository), None, 1_797_000_000);
        (seen.repositories[0].takes[0].level, seen.level)
    };
    let ok = (Level::Ok, Level::Ok);
    let attention = (Level::Attention, Level::Attention);
    assert_eq!(ends(Came::Attempt(OffLine)), ok);
    assert_eq!(ends(Came::Attempt(Admitted)), ok);
    // Another kind of the same: it is the second running that counts, not its name.
    assert_eq!(ends(Came::Attempt(Interrupted)), ok);
    assert_eq!(ends(Came::Attempt(NotPublished)), attention);
    assert_eq!(ends(Came::Attempt(Error)), attention);
    // A finding wants a person at once, and what comes after one is a first again.
    assert_eq!(ends(Came::Attempt(Refused)), attention);
    assert_eq!(ends(Came::Attempt(Error)), ok);
    assert_eq!(ends(Came::Unmade(Unmade::LockNotMoved)), attention);
}

/// After a take, the repository's checks that ended otherwise than at the commit the branch
/// was at are named beside the claims of what it brings that might explain them: a
/// `refactor` claims that nothing ends otherwise, so it is contradicted; the other kinds
/// might explain it. A check with no run at that commit, or one that ended the same, is not
/// named. The step records are scripted, as a check writes them.
#[test]
fn a_take_names_the_checks_that_ended_otherwise_beside_the_claims() {
    use provable_judgement::differed_said;
    use provable_observation::differed::differed;
    let state = tempfile::tempdir().unwrap();
    let (before, after) = ("b".repeat(40), "t".repeat(40));
    let step = |run: &str, n: usize, check: &str, at: &str, dirty: bool, ended: &str| {
        let steps = state.path().join("runs").join(run).join("steps");
        fs::create_dir_all(&steps).unwrap();
        fs::write(
            steps.join(format!("{n:02}_{check}.json")),
            step_record(serde_json::json!({
                "step": check, "state": ended,
                "output": { "source": { "revision": at, "dirty": dirty } },
            })),
        )
        .unwrap();
    };
    // At the branch's commit: an older run, and a newer one that counts.
    step("20261201T000000000Z-1", 1, "unit", &before, false, "Failed");
    step("20261202T000000000Z-1", 1, "unit", &before, false, "Succeeded");
    step("20261202T000000000Z-1", 2, "lint", &before, false, "Reused");
    step("20261202T000000000Z-1", 3, "e2e", &before, false, "Failed");
    // With changes in the tree: not the branch's commit.
    step("20261203T000000000Z-1", 1, "docs", &before, true, "Succeeded");
    // The take's run.
    let take = "20261204T000000000Z-1";
    step(take, 1, "unit", &after, false, "Failed");
    step(take, 2, "lint", &after, false, "Succeeded");
    step(take, 3, "e2e", &after, false, "Succeeded");
    step(take, 4, "docs", &after, false, "Failed");
    step(take, 5, "new", &after, false, "Failed");
    let found = differed(state.path(), take, &before);
    let named: Vec<(&str, &str, &str)> = found
        .iter()
        .map(|d| (d.check.as_str(), d.before.as_str(), d.after.as_str()))
        .collect();
    assert_eq!(named, [("e2e", "Failed", "Succeeded"), ("unit", "Succeeded", "Failed")]);
    assert_eq!(found[1].run_before, "20261202T000000000Z-1");

    let change = |commit: char, subject: &str, kind: &str| provable_steps::claims::Change {
        commit: commit.to_string().repeat(40),
        subject: subject.into(),
        claims: provable_steps::claims::claims(&format!("S\n\nChange: {kind}")),
    };
    let span = provable_steps::claims::Span {
        from: "a".repeat(40),
        to: "c".repeat(40),
        commits: vec![
            change('1', "Hold the lock once", "fix"),
            change('2', "Tidy the reader", "refactor"),
            provable_steps::claims::Change {
                commit: "3".repeat(40),
                subject: "Wording".into(),
                claims: Default::default(),
            },
        ],
        more: 0,
    };
    assert_eq!(
        differed_said(&found, Some(&span)).unwrap(),
        "ended otherwise than before the take: e2e (Failed then, Succeeded now), unit (Succeeded then, Failed now); \
         what might explain it: 111111111111 fix (Hold the lock once); \
         it contradicts what these claim, that nothing ends otherwise: 222222222222 refactor (Tidy the reader)"
    );
    assert_eq!(differed_said(&[], Some(&span)), None);
    assert_eq!(
        differed_said(&found[..1], None).unwrap(),
        "ended otherwise than before the take: e2e (Failed then, Succeeded now); \
         no commit it brings claims a change that might explain that"
    );
}

/// A state folder named from where the command was started, as `--flake .` names it, is the
/// one a take works in, though it runs Git in others: it gets as far as the gate, which is
/// given a checkout that is there.
#[test]
fn a_take_works_in_a_state_folder_named_from_where_it_was_started() {
    let all = tempfile::tempdir().unwrap();
    let all = all.path().canonicalize().unwrap();
    let git = git_in;
    // The publisher: two commits, and a channel that names the second.
    let publisher = all.join("publisher");
    fs::create_dir(&publisher).unwrap();
    git(&publisher, &["init", "-q", "-b", "main"]);
    let commit = |text: &str| {
        git(&publisher, &["commit", "-q", "--allow-empty", "-m", text]);
        git(&publisher, &["rev-parse", "HEAD"])
    };
    let (first, second) = (commit("one"), commit("two"));
    let record = format!(r#"{{"project":"dep","commit":"{second}"}}"#);
    fs::write(publisher.join("channel.json"), record).unwrap();
    git(&publisher, &["add", "channel.json"]);
    commit("channel");
    git(&publisher, &["update-ref", "refs/provable/channel/main", "HEAD"]);
    // The repository that takes, locked to the first, with itself as its remote.
    let work = all.join("work");
    fs::create_dir(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "test"), ("user.email", "test@example.invalid")] {
        git(&work, &["config", key, value]);
    }
    git(&work, &["remote", "add", "origin", work.to_str().unwrap()]);
    let lock = serde_json::json!({
        "nodes": {
            "root": { "inputs": { "dep": "dep" } },
            "dep": { "locked": { "type": "git", "url": format!("file://{}", publisher.display()), "rev": first } }
        },
        "root": "root", "version": 7
    });
    fs::write(work.join("flake.lock"), serde_json::to_string_pretty(&lock).unwrap()).unwrap();
    git(&work, &["add", "flake.lock"]);
    git(&work, &["commit", "-q", "-m", "lock"]);

    // The state folder by a path from here: up to the root, and down.
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    let up: PathBuf = here.ancestors().skip(1).map(|_| "..").collect();
    let state = up.join(work.join(".provable").strip_prefix("/").unwrap());
    assert!(state.is_relative());
    let nix = FakeNix::new(&all.join("store"), vec![]);
    *nix.updates_to.borrow_mut() = Some(second);
    let options = crate::take::TakeOptions {
        flake: work.clone(),
        state,
        input: "dep".into(),
        target: "main".into(),
        branch: "main".into(),
        remote: "origin".into(),
        channel: "main".into(),
        project: "dep".into(),
        signed_by: vec![],
    };
    let mut given = None;
    let mut gate = |checkout: &Path, _: &str| {
        given = Some(checkout.join("flake.lock").is_file());
        Err("the gate, as far as this goes".to_owned())
    };
    let ended = crate::take::take(&nix, &options, &mut gate, &mut |_, _, _| Ok(()));
    assert_eq!(given, Some(true), "{:?}", ended.err());
    assert!(!work.join(".provable/take/.provable").exists());
}

/// A repository of crates that others take from: `used`, which uses `base`, and `other`,
/// which neither does. What it is after each change, with whether `used` is then built from
/// something different.
fn a_repository_of_crates(folder: &Path) -> (String, Vec<(&'static str, String, bool)>) {
    let git = |args: &[&str]| git_in(folder, args);
    let write = |file: &str, text: &str| {
        fs::create_dir_all(folder.join(file).parent().unwrap()).unwrap();
        fs::write(folder.join(file), text).unwrap();
    };
    let workspace = "[workspace]\nmembers = [\"crates/*\"]\n\n[workspace.dependencies]\nserde = \"1\"\n";
    fs::create_dir_all(folder).unwrap();
    git(&["init", "-q", "-b", "main"]);
    write("Cargo.toml", workspace);
    for name in ["used", "base", "other"] {
        write(
            &format!("crates/{name}/Cargo.toml"),
            // A program of one crate may have the name of another.
            &format!("[package]\nname = \"{name}\"\nserde.workspace = true\n\n[[bin]]\nname = \"base\"\n"),
        );
        write(&format!("crates/{name}/src/lib.rs"), "");
    }
    let commit = |what: &str| {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", what]);
        git(&["rev-parse", "HEAD"])
    };
    let first = commit("first");
    let edits: [(&'static str, &dyn Fn(), bool); 7] = [
        ("a document", &|| write("docs/design.md", "a"), false),
        ("another crate", &|| write("crates/other/src/lib.rs", "// a"), false),
        (
            "how the repository builds its own",
            &|| write("Cargo.toml", &format!("{workspace}\n[profile.release]\nlto = true\n")),
            false,
        ),
        ("its code", &|| write("crates/used/src/lib.rs", "// a"), true),
        ("a crate it uses", &|| write("crates/base/src/lib.rs", "// a"), true),
        (
            "what it inherits",
            &|| write("Cargo.toml", &workspace.replace("\"1\"", "\"2\"")),
            true,
        ),
        (
            "where it is",
            &|| fs::rename(folder.join("crates/used"), folder.join("crates/moved")).unwrap(),
            true,
        ),
    ];
    let after = edits
        .into_iter()
        .map(|(what, edit, changes)| {
            // Each from the first, so that what it changes is all there is.
            git(&["checkout", "-q", "-B", "main", &first]);
            edit();
            (what, commit(what), changes)
        })
        .collect();
    (first, after)
}

/// The `Cargo.lock` and `flake.lock` of a project that has `used` at one commit and the
/// input `dep` at another.
fn locks_of_crates(url: &str, crates_at: &str, input_at: &str) -> (String, String) {
    let package = |name: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"0.0.0\"\nsource = \"git+{url}?rev={crates_at}#{crates_at}\"\n\n"
        )
    };
    let lock = format!(
        "version = 4\n\n{}[[package]]\nname = \"mine\"\nversion = \"0.0.0\"\ndependencies = [\n \"used\",\n]\n\n{}",
        package("base"),
        package("used")
    );
    let flake_lock = serde_json::json!({
        "nodes": {
            "root": { "inputs": { "dep": "dep" } },
            "dep": { "locked": { "type": "git", "url": url, "rev": input_at } }
        },
        "root": "root", "version": 7
    });
    (lock, serde_json::to_string_pretty(&flake_lock).unwrap())
}

/// Cargo names a crate by its commit, so one that is moved is built again, with all that
/// uses it. A take moves it when something it is built from changed, and only then.
#[test]
fn a_take_moves_the_crates_of_an_input_only_when_what_they_are_built_from_changed() {
    use crate::take::{TakeOptions, Took, take};
    use provable_steps::admission::Came;
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let publisher = all_path.join("publisher");
    let (first, after) = a_repository_of_crates(&publisher);
    let url = format!("file://{}", publisher.display());
    let git = git_in;
    for (number, (what, commit, changes)) in after.iter().enumerate() {
        // The publisher's gate admitted that commit.
        git(&publisher, &["checkout", "-q", "-B", "channel", commit]);
        fs::write(
            publisher.join("channel.json"),
            format!(r#"{{"project":"dep","commit":"{commit}"}}"#),
        )
        .unwrap();
        git(&publisher, &["add", "channel.json"]);
        git(&publisher, &["commit", "-q", "-m", "channel"]);
        git(&publisher, &["update-ref", "refs/provable/channel/main", "HEAD"]);

        let folder = all_path.join(number.to_string());
        let (origin, work) = (folder.join("origin.git"), folder.join("work"));
        fs::create_dir(&folder).unwrap();
        git(&folder, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(&folder, &["clone", "-q", "origin.git", "work"]);
        git(&work, &["config", "user.name", "test"]);
        git(&work, &["config", "user.email", "test@example.invalid"]);
        git(&work, &["checkout", "-q", "-b", "main"]);
        let (lock, flake_lock) = locks_of_crates(&url, &first, &first);
        fs::write(work.join("Cargo.lock"), &lock).unwrap();
        fs::write(work.join("flake.lock"), flake_lock).unwrap();
        fs::create_dir_all(work.join("crates/mine")).unwrap();
        let manifest = format!("[dependencies]\nused = {{ git = \"{url}\", rev = \"{first}\" }}\n");
        fs::write(work.join("crates/mine/Cargo.toml"), &manifest).unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "first"]);
        git(&work, &["push", "-q", "origin", "main"]);

        let nix = FakeNix::new(&folder, vec![]);
        nix.crates.set(true);
        *nix.updates_to.borrow_mut() = Some(commit.clone());
        let options = TakeOptions {
            flake: work.clone(),
            state: folder.join("state"),
            input: "dep".into(),
            target: "main".into(),
            branch: "main".into(),
            remote: "origin".into(),
            channel: "main".into(),
            project: "dep".into(),
            signed_by: vec![],
        };
        // The gate does not admit it: what the take committed is what is looked at.
        let mut seen = None;
        let mut added = 0;
        let took = take(
            &nix,
            &options,
            &mut |checkout, _| {
                let read = |file: &str| fs::read_to_string(checkout.join(file)).unwrap();
                seen = Some((
                    read("Cargo.lock"),
                    read("crates/mine/Cargo.toml"),
                    git(checkout, &["log", "-1", "--format=%B"]),
                ));
                Ok(take::attempt_that(Came::Refused, ""))
            },
            // The project declares no command: this is Cargo's, for crates that moved.
            &mut |_, words, _| {
                assert_eq!(words, ["cargo", "update", "--workspace"], "{what}");
                added += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(added, i32::from(*changes), "{what}");
        let Took::Tried(record) = took else {
            panic!("{what}: {took:?}")
        };
        assert_eq!(record.ended.found.came.name(), "refused", "{what}: {record:?}");
        let made = record.began.work.made.as_ref().unwrap();
        let (lock_after, manifest_after, message) = seen.unwrap();
        match changes {
            true => {
                assert_eq!(
                    made.moved,
                    ["Cargo.lock", "crates/mine/Cargo.toml", "flake.lock"],
                    "{what}"
                );
                assert_eq!(lock_after, lock.replace(&first, commit), "{what}");
                assert_eq!(manifest_after, manifest.replace(&first, commit), "{what}");
                assert!(!message.contains("stay at"), "{what}: {message}");
            }
            false => {
                assert_eq!(made.moved, ["flake.lock"], "{what}");
                assert_eq!((&lock_after, &manifest_after), (&lock, &manifest), "{what}");
                assert!(
                    message.contains(&format!("Its crates stay at {}", &first[..12]))
                        && message.contains("(base, used)"),
                    "{what}: {message}"
                );
            }
        }
        assert!(origin.is_dir());
    }
}

/// A crate that moves may use one that the lock does not name, and nothing builds until it
/// does. What the take commits is a lock that Cargo has nothing to add to.
#[test]
fn a_take_that_moves_crates_adds_what_they_newly_use_to_the_lock() {
    use crate::take::{TakeOptions, take};
    use provable_steps::admission::Came;
    let all = tempfile::tempdir().unwrap();
    let folder = all.path().canonicalize().unwrap();
    let (publisher, work) = (folder.join("publisher"), folder.join("work"));
    let git = git_in;
    let write = |file: PathBuf, text: &str| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let cargo = |checkout: &Path, words: &[&str]| {
        let output = std::process::Command::new("cargo")
            .args(words)
            .current_dir(checkout)
            .env("CARGO_HOME", folder.join("cargo_home"))
            .output()
            .unwrap();
        match output.status.success() {
            true => Ok(()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let package = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n");
    let commit = |repository: &Path, what: &str| {
        git(repository, &["add", "-A"]);
        git(repository, &["commit", "-q", "-m", what]);
        git(repository, &["rev-parse", "HEAD"])
    };

    // The publisher's `used` comes to use `extra`, which was there and which nothing used.
    fs::create_dir(&publisher).unwrap();
    git(&publisher, &["init", "-q", "-b", "main"]);
    write(
        publisher.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n",
    );
    for name in ["used", "extra"] {
        write(publisher.join(format!("crates/{name}/Cargo.toml")), &package(name));
        write(publisher.join(format!("crates/{name}/src/lib.rs")), "");
    }
    let first = commit(&publisher, "first");
    let uses = format!(
        "{}\n[dependencies]\nextra = {{ path = \"../extra\" }}\n",
        package("used")
    );
    write(publisher.join("crates/used/Cargo.toml"), &uses);
    let admitted = commit(&publisher, "used uses extra");
    write(
        publisher.join("channel.json"),
        &format!(r#"{{"project":"dep","commit":"{admitted}"}}"#),
    );
    commit(&publisher, "channel");
    git(&publisher, &["update-ref", "refs/provable/channel/main", "HEAD"]);
    let url = format!("file://{}", publisher.display());

    git(&folder, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&folder, &["clone", "-q", "origin.git", "work"]);
    git(&work, &["config", "user.name", "test"]);
    git(&work, &["config", "user.email", "test@example.invalid"]);
    git(&work, &["checkout", "-q", "-b", "main"]);
    let manifest = format!(
        "{}\n[dependencies]\nused = {{ git = \"{url}\", rev = \"{first}\" }}\n",
        package("mine")
    );
    write(work.join("Cargo.toml"), &manifest);
    write(work.join("src/lib.rs"), "");
    cargo(&work, &["generate-lockfile"]).unwrap();
    write(work.join("flake.lock"), &locks_of_crates(&url, &first, &first).1);
    commit(&work, "first");
    git(&work, &["push", "-q", "origin", "main"]);

    let nix = FakeNix::new(&folder, vec![]);
    nix.crates.set(true);
    *nix.updates_to.borrow_mut() = Some(admitted.clone());
    let options = TakeOptions {
        flake: work.clone(),
        state: folder.join("state"),
        input: "dep".into(),
        target: "main".into(),
        branch: "main".into(),
        remote: "origin".into(),
        channel: "main".into(),
        project: "dep".into(),
        signed_by: vec![],
    };
    let mut whole = None;
    take(
        &nix,
        &options,
        &mut |checkout, _| {
            // Refuses a lock that it would have to change.
            whole = Some(cargo(checkout, &["metadata", "--format-version", "1", "--locked"]));
            Ok(take::attempt_that(Came::Refused, ""))
        },
        &mut |checkout, words, _| {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            assert_eq!(words[0], "cargo");
            cargo(checkout, &words[1..])
        },
    )
    .unwrap();
    assert_eq!(whole, Some(Ok(())));
}
/// The check that holds a project's two locks to one source says the same of a crate that
/// was left where it is as the take that left it: they are one rule, written twice.
#[test]
fn real_nix_the_pin_check_takes_a_crate_at_another_commit_only_when_it_is_the_same_there() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let publisher = all_path.join("publisher");
    let (first, after) = a_repository_of_crates(&publisher);
    let url = format!("file://{}", publisher.display());
    // Every commit is reached from a name, as a repository's are.
    for (_, commit, _) in &after {
        run_in(&publisher, "git", &["branch", &format!("at-{commit}"), commit]);
    }
    // The commands are built together: one evaluation, and one program for each case.
    let mut cases = vec![("the same commit", first.clone(), false)];
    cases.extend(after);
    let mut commands = String::new();
    for (number, (_, input_at, _)) in cases.iter().enumerate() {
        let project = all_path.join(format!("project-{number}"));
        fs::create_dir(&project).unwrap();
        let (lock, flake_lock) = locks_of_crates(&url, &first, input_at);
        fs::write(project.join("Cargo.lock"), lock).unwrap();
        fs::write(project.join("flake.lock"), flake_lock).unwrap();
        commands.push_str(&format!(
            "\"{number}\" = builtins.head (plib.cargoPin {{ inherit pkgs; src = {}; input = \"dep\"; }}).command;\n",
            project.display()
        ));
    }
    let expression = format!(
        "let pkgs = import {nixpkgs} {{ }}; plib = import {}/lib.nix {{ inherit (pkgs) lib; }}; \
         in pkgs.linkFarm \"pins\" {{ {commands} }}",
        helpers.display()
    );
    let built = nix_in(
        &helpers,
        &[
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let programs = PathBuf::from(String::from_utf8(built.stdout).unwrap().trim());
    for (number, (what, input_at, changes)) in cases.iter().enumerate() {
        let output = std::process::Command::new(programs.join(number.to_string()))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), !changes, "{what}: {said}");
        if *changes {
            assert!(
                said.contains(input_at.as_str()) && said.contains(&first),
                "{what}: {said}"
            );
        }
    }
}

/// `provable take`: a repository takes the commit of an input that the input's gate
/// admitted, on a commit of its own that goes through its own gate. Refused, nothing is
/// pushed, the record says which commit of the input it does not pass with and at what, and
/// it is not tried again until the channel or the branch moves. Admitted, the commit that
/// moves the lock is pushed to the branch. The checkout a person works in is never written
/// to. Git is real here; moving a lock is Nix's part and admitting is `admit`'s, and both
/// are scripted.
#[test]
fn a_repository_takes_what_an_inputs_gate_admitted_through_its_own_gate() {
    use crate::take::{TakeOptions, Took};
    use provable_steps::admission::{self, Came};
    use provable_steps::take::{Found, takes};
    type Admits<'a> = &'a mut dyn FnMut(&Path, &str) -> Result<admission::Ended, String>;
    // What the repository says moves with the input is run in the take's checkout: here it
    // writes another lock that names the input's commit.
    let also_ran = RefCell::new(vec![]);
    let take = |nix: &FakeNix, options: &TakeOptions, admit: Admits| {
        crate::take::take(nix, options, admit, &mut |checkout, words, commit| {
            also_ran.borrow_mut().push((words.to_vec(), commit.to_owned()));
            fs::write(checkout.join("other.lock"), commit).map_err(|e| e.to_string())
        })
    };
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let git = git_in;
    // The publisher: a commit, and a channel whose record says the gate admitted it.
    let publisher = all_path.join("publisher");
    fs::create_dir(&publisher).unwrap();
    git(&publisher, &["init", "-q", "-b", "main"]);
    let publish = |text: &str| {
        fs::write(publisher.join("a.txt"), text).unwrap();
        git(&publisher, &["add", "a.txt"]);
        git(&publisher, &["commit", "-q", "-m", text]);
        let admitted = git(&publisher, &["rev-parse", "HEAD"]);
        git(&publisher, &["checkout", "-q", "-B", "channel"]);
        let record = format!(r#"{{"project":"dep","commit":"{admitted}"}}"#);
        fs::write(publisher.join("channel.json"), record).unwrap();
        git(&publisher, &["add", "channel.json"]);
        git(&publisher, &["commit", "-q", "-m", "channel"]);
        git(&publisher, &["update-ref", "refs/provable/channel/main", "HEAD"]);
        git(&publisher, &["checkout", "-q", "main"]);
        admitted
    };
    let first = publish("one");
    // Between the two it admits, a commit that says what it is (`crate::claims`).
    git(
        &publisher,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Hold the lock once\n\nWhy, in prose.\n\nChange: fix\nRule: a lock is held once\nTest: a_lock_is_held_once",
        ],
    );
    let claimed = git(&publisher, &["rev-parse", "HEAD"]);
    let second = publish("two");

    // The repository that takes: its remote, and the checkout a person works in, whose
    // lock names the publisher's first commit.
    let origin = all_path.join("origin.git");
    git(
        &all_path,
        &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()],
    );
    let work = all_path.join("work");
    git(
        &all_path,
        &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()],
    );
    git(&work, &["config", "user.name", "test"]);
    git(&work, &["config", "user.email", "test@example.invalid"]);
    git(&work, &["checkout", "-q", "-b", "main"]);
    let lock = serde_json::json!({
        "nodes": {
            "root": { "inputs": { "dep": "dep" } },
            "dep": { "locked": { "type": "git", "url": format!("file://{}", publisher.display()), "rev": first } }
        },
        "root": "root", "version": 7
    });
    fs::write(work.join("flake.lock"), serde_json::to_string_pretty(&lock).unwrap()).unwrap();
    git(&work, &["add", "flake.lock"]);
    git(&work, &["commit", "-q", "-m", "lock"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let began = git(&work, &["rev-parse", "HEAD"]);
    // Work a person has not committed, which no take may touch.
    fs::write(work.join("notes.txt"), "mine").unwrap();

    let state = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let options = TakeOptions {
        flake: work.clone(),
        state: state.path().into(),
        input: "dep".into(),
        target: "main".into(),
        branch: "main".into(),
        remote: "origin".into(),
        channel: "main".into(),
        project: "dep".into(),
        signed_by: vec![],
    };
    let remote_main = || git(&origin, &["rev-parse", "refs/heads/main"]);
    let asked = std::cell::Cell::new(0);
    let ends = |came: Came, failed: &[&str]| {
        let failed: Vec<String> = failed.iter().map(|name| (*name).to_owned()).collect();
        let second = second.clone();
        let (asked, state) = (&asked, state.path());
        move |checkout: &Path, _: &str| -> Result<admission::Ended, String> {
            asked.set(asked.get() + 1);
            // What is admitted is a commit of the checkout made for it, whose lock names
            // the admitted commit.
            let lock = fs::read_to_string(checkout.join("flake.lock")).unwrap();
            assert!(lock.contains(&second), "{lock}");
            assert_eq!(run_in(checkout, "git", &["status", "--porcelain"]), "");
            if came == Came::Admitted {
                run_in(checkout, "git", &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            }
            take::ran(state, "run-1", &failed);
            let mut ended = take::attempt_that(came, "the gate did not admit the commit: check a/unit: its reason");
            ended.found.runs = vec!["run-1".into()];
            Ok(ended)
        }
    };

    // The channel named the commit, and what the input names still fetches the commit the
    // lock has: the publisher's branch lands after its channel moves, and this take looked
    // between the two. Nothing is learnt of the two commits, so nothing is recorded and
    // nothing is held: the same look again finds the same, and is not refused as held.
    *nix.updates_to.borrow_mut() = Some(first.clone());
    for _ in 0..2 {
        assert_eq!(
            take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap(),
            Took::NotYet {
                commit: second.clone(),
                fetches: first.clone()
            }
        );
    }
    assert!(takes(state.path(), "dep").is_empty() && asked.get() == 0);
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // And so it is when what the input fetches is another commit before the admitted one,
    // not the one the lock has: the input's source lags the channel. It is the same look
    // made too early, and holds nothing; held, the repository would stay where it is until
    // the publisher's channel next moved.
    *nix.updates_to.borrow_mut() = Some(claimed.clone());
    assert!(
        matches!(
            take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap(),
            Took::NotYet { .. }
        ),
        "a source that lags the channel is not yet, not a hold"
    );
    assert!(takes(state.path(), "dep").is_empty() && asked.get() == 0);

    // The input's source names something the channel did not admit: nothing is committed.
    *nix.updates_to.borrow_mut() = Some("f".repeat(40));
    let Took::Tried(record) = take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap() else {
        panic!("not tried");
    };
    assert_eq!(
        (record.ended.found.came.name(), asked.get()),
        ("lock_not_moved".into(), 0)
    );
    assert!(record.ended.found.came.holds() && record.began.work.made.is_none());
    assert!(
        record.ended.said.contains("is not what the channel admitted"),
        "{}",
        record.ended.said
    );

    // It fetches the admitted commit, and this repository's checks do not pass with it:
    // nothing is pushed, and the record says which commit and which checks.
    *nix.updates_to.borrow_mut() = Some(second.clone());
    // (The lock case above holds this commit until something moves; the branch does.)
    fs::write(work.join("b.txt"), "b").unwrap();
    git(&work, &["add", "b.txt"]);
    git(&work, &["commit", "-q", "-m", "work"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let pushed = git(&work, &["rev-parse", "HEAD"]);
    // A take killed before its commit was pushed (a panic here: nothing after it is run)
    // has begun and not ended.
    let killed = |nix: &FakeNix, options: &TakeOptions, admit: &mut dyn FnMut(&Path, &str)| {
        let mut dies = |checkout: &Path, attempt: &str| -> Result<admission::Ended, String> {
            admit(checkout, attempt);
            panic!("killed")
        };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| take(nix, options, &mut dies))).unwrap_err();
    };
    let open = || provable_steps::take::open(state.path(), "dep").is_some();
    killed(&nix, &options, &mut |_, _| ());
    assert_eq!((takes(state.path(), "dep").len(), open()), (1, true));
    // A take stopped from outside while its checks ran learnt nothing of the commit: it
    // is written down as that, holds nothing, and the next take tries the same commit.
    // Before it, this one settles the one that was killed: the branch has not its commit.
    let Took::Tried(record) = take(&nix, &options, &mut ends(Came::Interrupted, &[])).unwrap() else {
        panic!("not tried");
    };
    assert!(
        record.ended.found.came.name() == "interrupted" && !record.ended.found.came.holds(),
        "{record:?}"
    );
    let settled = takes(state.path(), "dep")[1].clone();
    assert!(
        settled.ended.found.came.name() == "cut_short"
            && settled.ended.found.run.is_none()
            && settled.ended.said.contains("main does not have its commit"),
        "{settled:?}"
    );
    assert!(!open());
    // One the gate refuses says what was not met, which is what a later look repeats while
    // the commit is held.
    let elsewhere = tempfile::tempdir().unwrap();
    let there = TakeOptions {
        state: elsewhere.path().into(),
        ..options.clone()
    };
    let Took::Tried(record) = take(&nix, &there, &mut ends(Came::Refused, &[])).unwrap() else {
        panic!("not tried");
    };
    assert_eq!(record.ended.found.came.name(), "refused", "{record:?}");
    assert!(
        record
            .ended
            .said
            .contains("the gate did not admit the commit: check a/unit: its reason;"),
        "{}",
        record.ended.said
    );
    let Took::Tried(record) = take(&nix, &options, &mut ends(Came::ChecksFailed, &["unit"])).unwrap() else {
        panic!("not tried");
    };
    assert_eq!(
        (record.began.work.commit.as_str(), record.began.work.from.as_str()),
        (second.as_str(), first.as_str())
    );
    let (found, commit) = (&record.ended.found, record.began.work.made.as_ref().unwrap());
    assert_eq!(found.came.name(), "checks_failed");
    assert_eq!(
        (found.failed.clone(), found.run.clone(), commit.moved.clone()),
        (
            vec!["unit".to_owned()],
            Some("run-1".to_owned()),
            vec!["flake.lock".to_owned()]
        )
    );
    assert_eq!(record.began.work.branch_at, pushed);
    assert!(
        record.ended.said.contains("these checks do not pass: unit"),
        "{}",
        record.ended.said
    );
    // What it brings is the publisher's commits after the one the lock named, oldest
    // first, each with what it claims; said beside the checks that do not pass.
    let span = record.began.work.span.as_ref().expect("the span was read");
    assert_eq!(record.began.work.span_unread, None);
    assert_eq!(
        (span.from.as_str(), span.to.as_str(), span.more),
        (first.as_str(), second.as_str(), 0)
    );
    let brought: Vec<(&str, &str)> = span
        .commits
        .iter()
        .map(|change| (change.commit.as_str(), change.subject.as_str()))
        .collect();
    assert_eq!(
        brought,
        [(claimed.as_str(), "Hold the lock once"), (second.as_str(), "two")]
    );
    assert_eq!(span.commits[0].claims.changes, ["fix"]);
    assert_eq!(span.commits[0].claims.tests, ["a_lock_is_held_once"]);
    assert!(span.commits[1].claims.is_empty());
    assert!(
        record.ended.said.ends_with("; it brings 2 commits, claiming fix"),
        "{}",
        record.ended.said
    );
    // The commit that moves the lock says it too, and claims what it is itself.
    let message = git(&work, &["log", "-1", "--format=%B", &commit.commit]);
    assert!(
        message.contains("It brings 2 commits, claiming fix:")
            && message.contains("fix (rule a lock is held once; test a_lock_is_held_once): Hold the lock once")
            && message.contains("- 1 more that claim nothing"),
        "{message}"
    );
    assert_eq!(provable_steps::claims::claims(&message).changes, ["dependency"]);
    assert_eq!(remote_main(), pushed);
    // The publisher's repository, here, whose gate admitted the commit, is told: a
    // contradiction of its admission, which its status says until it no longer holds.
    let cache = tempfile::tempdir().unwrap();
    let its_state = publisher.join(".provable");
    admitted(&its_state, &second, ("run1", "2026-12-10T00:00:00.000Z"), vec![]);
    crate::status::publish(cache.path(), &publisher.join(".provable")).unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let publisher_status = || {
        let status = crate::status::status_with(
            std::slice::from_ref(&publisher),
            Some(cache.path()),
            Some(deploy.path()),
            1_765_324_800_000,
        );
        status.repositories[0].targets[0].clone()
    };
    assert_eq!(publisher_status().level, crate::status::Level::Ok);
    let told = crate::told::tell_input(cache.path(), &work, "main", &record);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with(publisher.join(".provable/taken_by/main").join(&second)));
    let target = publisher_status();
    assert_eq!(target.level, crate::status::Level::Attention);
    assert_eq!(target.refused_by, [work.display().to_string()]);
    assert_eq!(
        target.why.as_deref(),
        Some(format!("work took {} and its checks unit did not pass", &second[..12]).as_str())
    );
    // Told nothing of an ending that says nothing of the commit.
    let mut stopped = record.clone();
    stopped.ended.found.came = provable_steps::take::Came::Attempt(Came::Error);
    assert!(crate::told::tell_input(cache.path(), &work, "main", &stopped).is_empty());
    // The person's checkout is as it was, and the take's own is gone.
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), pushed);
    assert_eq!(git(&work, &["status", "--porcelain"]), "?? notes.txt");
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // Nothing moved: it is held, and nothing runs.
    let before = asked.get();
    let Took::Held(held) = take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap() else {
        panic!("not held");
    };
    assert_eq!(
        (held.ended.found.came.name().as_str(), asked.get()),
        ("checks_failed", before)
    );

    // The branch moves (someone made it pass): tried again, admitted, and pushed on top.
    fs::write(work.join("b.txt"), "fixed").unwrap();
    git(&work, &["commit", "-q", "-am", "fix"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let fixed = git(&work, &["rev-parse", "HEAD"]);
    // The repository now says what else names the input's commit and how it is moved:
    // that runs in the same checkout, and what it changes is in the same commit.
    assert!(also_ran.borrow().is_empty());
    *nix.also.borrow_mut() = vec!["move-other-lock".into()];
    let Took::Tried(record) = take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap() else {
        panic!("not tried");
    };
    assert_eq!(record.ended.found.came.name(), "admitted", "{record:?}");
    let commit = record.began.work.made.as_ref().unwrap();
    assert_eq!(
        *also_ran.borrow(),
        [(vec!["move-other-lock".to_owned()], second.clone())]
    );
    assert_eq!(commit.moved, ["flake.lock", "other.lock"]);
    let made = commit.commit.clone();
    assert_eq!(remote_main(), made);
    assert_eq!(git(&origin, &["rev-parse", &format!("{made}^")]), fixed);
    assert!(git(&origin, &["show", &format!("{made}:flake.lock")]).contains(&second));
    assert_eq!(
        git(&origin, &["show", "--name-only", "--format=", &made]),
        "flake.lock\nother.lock"
    );
    assert_eq!(git(&origin, &["show", &format!("{made}:other.lock")]), second);
    assert_eq!(git(&work, &["status", "--porcelain"]), "?? notes.txt");
    // Told that the consumer's newer take of it was admitted, the publisher's target no
    // longer wants attention for it.
    assert_eq!(crate::told::tell_input(cache.path(), &work, "main", &record).len(), 1);
    let target = publisher_status();
    assert_eq!((target.level, target.refused_by.len()), (crate::status::Level::Ok, 0));

    // And then the lock names what the channel admitted.
    assert_eq!(
        take(&nix, &options, &mut ends(Came::Admitted, &[])).unwrap(),
        Took::Current { commit: second.clone() }
    );
    // Every take was written down, in the order they were made.
    let ended: Vec<String> = takes(state.path(), "dep")
        .iter()
        .map(|take| take.ended.found.came.name())
        .collect();
    assert_eq!(
        ended,
        [
            "lock_not_moved",
            "cut_short",
            "interrupted",
            "checks_failed",
            "admitted"
        ]
    );
    assert_ne!(began, made);
    // Its two records say what it began with, and what it came to by its name.
    let failed = &takes(state.path(), "dep")[3];
    let ended = provable_steps::take::recorded_as(state.path(), "dep", &failed.began.name);
    let read = |file: &Path| -> serde_json::Value { serde_json::from_slice(&fs::read(file).unwrap()).unwrap() };
    let written = read(&ended);
    assert_eq!(
        (
            &written["schema"],
            &written["came"],
            &written["failed"][0],
            &written["run"]
        ),
        (
            &"provable.attempt_end.v2".into(),
            &"checks_failed".into(),
            &"unit".into(),
            &"run-1".into()
        )
    );
    assert_eq!(written["admission"], format!("take-dep-{}", failed.began.name));
    let written = read(&ended.with_file_name(format!("{}.began.json", failed.began.name)));
    assert_eq!((&written["kind"], &written["of"]), (&"take".into(), &"dep".into()));
    assert_eq!(written["span"]["commits"][0]["claims"]["changes"][0], "fix");
    assert!(written["made"]["commit"].is_string(), "{written}");

    // Where several repositories are with the newest commit any of them has a take of is
    // read from their records alone. Four repositories: one took it, one is held by its
    // checks, one was interrupted after an earlier refusal of the same commit (the newest
    // record of the commit decides), and one only has a take of the commit before.
    let folders = tempfile::tempdir().unwrap();
    let wrote = |folder: &str, second: u64, commit: &str, came: Came, failed: &[&str]| {
        let mut found = Found::of(provable_steps::take::Came::Attempt(came));
        found.failed = failed.iter().map(|name| (*name).to_owned()).collect();
        let state = folders.path().join(folder).join(".provable");
        take::on_record(&state, ("dep", second), take::taking(commit), Some((found, "s")));
    };
    wrote("took", 1, "old", Came::Admitted, &[]);
    wrote("took", 3, "new", Came::Admitted, &[]);
    wrote("held", 2, "new", Came::ChecksFailed, &["unit"]);
    wrote("again", 2, "new", Came::Refused, &[]);
    wrote("again", 4, "new", Came::Interrupted, &[]);
    wrote("behind", 1, "old", Came::Admitted, &[]);
    fs::create_dir(folders.path().join("none")).unwrap();
    let asked: Vec<PathBuf> = ["took", "held", "again", "behind", "none"]
        .iter()
        .map(|folder| folders.path().join(folder))
        .collect();
    use crate::stands::Stands;
    let at = |second: u32| format!("2026-01-01T00:00:0{second}.000Z");
    let (newest, stands) = crate::stands::taken("dep", &asked);
    assert_eq!(newest.as_deref(), Some("new"));
    let stands: Vec<Stands> = stands.into_iter().map(|(_, stands)| stands).collect();
    assert!(
        matches!(&stands[..], [
            Stands::At(took),
            Stands::Held(held),
            Stands::Unsettled(again),
            Stands::Behind(Some(behind)),
            Stands::Behind(None),
        ] if took.began.began == at(3) && held.ended.found.came.name() == "checks_failed" && again.began.began == at(4) && behind.began.work.commit == "old"),
        "{stands:?}"
    );
    let said = crate::stands::stands_said(Path::new("held"), &stands[1]);
    let from = "a".repeat(12);
    assert_eq!(
        said,
        format!(
            "held: held at {from}: new was tried {} and ended checks_failed: s",
            at(2)
        )
    );
    // For a program the same is one document: each repository's folder, where it stands,
    // and the take that says so, as its record has it (or null).
    let named: Vec<(PathBuf, Stands)> = ["took", "held", "again", "behind", "none"]
        .iter()
        .map(PathBuf::from)
        .zip(stands.iter().cloned())
        .collect();
    let json = crate::stands::taken_json("dep", Some("new"), &named);
    assert_eq!(
        (&json["schema"], &json["newest"]),
        (&"provable.taken.v2".into(), &"new".into())
    );
    let repositories = json["repositories"].as_array().unwrap();
    let each: Vec<(&str, &str)> = repositories
        .iter()
        .map(|r| (r["folder"].as_str().unwrap(), r["stands"].as_str().unwrap()))
        .collect();
    assert_eq!(
        each,
        [
            ("took", "at"),
            ("held", "held"),
            ("again", "unsettled"),
            ("behind", "behind"),
            ("none", "behind")
        ]
    );
    assert_eq!(repositories[1]["take"]["ended"]["came"], "checks_failed");
    assert_eq!(repositories[1]["take"]["ended"]["failed"][0], "unit");
    assert!(repositories[4]["take"].is_null(), "{json}");
    // With no take anywhere there is no newest commit, and nobody is at it.
    let (newest, stands) = crate::stands::taken("other", &asked);
    assert!(newest.is_none() && stands.iter().all(|(_, stands)| stands == &Stands::Behind(None)));

    // A take killed after its commit was pushed, and before it said so: the lock names what
    // the channel admitted, so no later take would have anything to do, and the next one
    // says first how that one ended. It admits nothing.
    let third = publish("three");
    *nix.updates_to.borrow_mut() = Some(third.clone());
    killed(&nix, &options, &mut |checkout, attempt| {
        take::began(state.path(), attempt, &git(checkout, &["rev-parse", "HEAD"]));
        git(checkout, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    });
    let count = takes(state.path(), "dep").len();
    let mut nothing = |_: &Path, _: &str| -> Result<admission::Ended, String> { panic!("it admits nothing") };
    let Took::Tried(record) = take(&nix, &options, &mut nothing).unwrap() else {
        panic!("not settled");
    };
    assert!(
        record.ended.found.came.name() == "admitted"
            && record.began.work.made.as_ref().unwrap().commit == remote_main(),
        "{record:?}"
    );
    assert_eq!(record.began.work.commit, third);
    // It is settled once.
    assert_eq!(
        take(&nix, &options, &mut nothing).unwrap(),
        Took::Current { commit: third }
    );
    assert_eq!((takes(state.path(), "dep").len(), open()), (count + 1, false));

    // A channel of another project than the one followed is not taken.
    let another = TakeOptions {
        project: "app".into(),
        ..options
    };
    let refused = take(&nix, &another, &mut ends(Came::Admitted, &[])).unwrap_err();
    assert!(
        refused.contains("is of the project \"dep\" and not of \"app\""),
        "{refused}"
    );
    let options = TakeOptions {
        project: "dep".into(),
        ..another
    };

    // A channel commit no named key signed is not taken.
    let pinned = TakeOptions {
        signed_by: vec!["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ7d0u0xq0s9l9W1l3yqg1mJ8p0m0l3c9v6Yk5Xw2s4a".into()],
        ..options
    };
    let refused = take(&nix, &pinned, &mut ends(Came::Admitted, &[])).unwrap_err();
    assert!(refused.contains("not signed by a key named for it"), "{refused}");
    // Nor one whose keys name a post-quantum co-signer, when the channel is not co-signed:
    // a take requires what a deployment of the channel requires, both signatures.
    let cosigned = TakeOptions {
        signed_by: vec!["mldsa65 AAAA".into()],
        ..pinned
    };
    let refused = take(&nix, &cosigned, &mut ends(Came::Admitted, &[])).unwrap_err();
    assert!(
        refused.contains("not co-signed by a co-signing key named for it"),
        "{refused}"
    );
}

/// A channel's record of `commit`, whose outputs other than packages are made of `code`.
pub(super) fn gives(commit: &str, code: &str) -> Channel {
    let offer = channel::Offer::Build {
        build: "tool".into(),
        path: "/nix/store/tool".into(),
        drv: "/nix/store/tool.drv".into(),
        binary_cache: String::new(),
        nar_hash: "sha256-tool".into(),
    };
    let system = channel::System {
        offers: [("tool".to_owned(), offer)].into(),
    };
    Channel {
        project: Some("dep".into()),
        target: "main".into(),
        commit: commit.into(),
        systems: [("test-system".to_owned(), system)].into(),
        source: Some(channel::Source {
            url: "file:///dep".into(),
            reference: "refs/provable/source/main".into(),
            nar_hash: format!("sha256-{commit}"),
            code: code.into(),
            outputs: vec!["lib".into()],
            packages: [(
                "test-system".to_owned(),
                [("other".to_owned(), "/nix/store/other.drv".to_owned())].into(),
            )]
            .into(),
        }),
    }
}

/// A take is made for what it brings: where the channel's records say that the commit the
/// lock has and the one admitted now give the same, none is, whichever of the two commits of
/// a move the lock has. Where anything a repository could use differs, or either record does
/// not say what its commit gives, the take is made.
#[test]
fn a_take_that_would_bring_nothing_new_is_not_made() {
    type Changes = fn(&mut Channel);
    let cases: [(&str, bool, Changes); 7] = [
        ("nothing", true, |_| ()),
        ("where it is fetched from", true, |now| {
            now.source.as_mut().unwrap().url = "https://example.invalid/dep".into();
        }),
        ("its code", false, |now| {
            now.source.as_mut().unwrap().code = "/nix/store/b".into()
        }),
        ("an output", false, |now| {
            now.source.as_mut().unwrap().outputs.push("templates".into())
        }),
        ("a package", false, |now| now.source.as_mut().unwrap().packages.clear()),
        ("what it offers", false, |now| now.systems.clear()),
        ("that it says no more", false, |now| now.source = None),
    ];
    let had = gives("one", "/nix/store/a");
    for (what, same, change) in &cases {
        let mut now = gives("two", "/nix/store/a");
        change(&mut now);
        assert_eq!(now.gives_as(&had), *same, "{what} changed");
    }
    let mut silent = had.clone();
    silent.source = None;
    assert!(
        !silent.gives_as(&silent),
        "neither says what it gives, so not that it is the same"
    );
    for of_channel in [false, true] {
        let place = Place::new();
        let publisher = place.publisher();
        let first = run_in(&publisher, "git", &["rev-parse", "main~2"]).trim().to_owned();
        let at = place.moves(&gives(&first, "/nix/store/a"));
        if of_channel {
            place.locks(&at);
        }
        let locked = if of_channel { at } else { first };
        let mut admit = |_: &Path, _: &str| Ok(attempt_that(Came::Refused, "no"));
        let next = commits_more(&publisher, "its documents");
        place.moves(&gives(&next, "/nix/store/a"));
        assert_eq!(place.take(&mut admit).unwrap(), Took::Same { commit: next, locked });
        assert!(takes(&place.options.state, "dep").is_empty());
        let next = commits_more(&publisher, "its code");
        place.moves(&gives(&next, "/nix/store/b"));
        *place.nix.updates_to.borrow_mut() = Some(next);
        assert!(matches!(place.take(&mut admit).unwrap(), Took::Tried(_)));
    }
}
