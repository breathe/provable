//! How a take ends, by how the attempt that admits its commit did (`crate::take`).

use super::*;
use crate::take::{Found, Made, TakeOptions, TakeRecord, Taking, Took, takes};
use provable_steps::admission::{self, Admission, Branch, Came, Ended, Has, attempts};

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
        let step = format!(r#"{{"step":"{check}","state":"Failed"}}"#);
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
    assert!(takes(state, "dep").is_empty() && crate::take::open(state, "dep").is_some());

    fs::rename(&away, &place.origin).unwrap();
    let settled = place.settled();
    assert!(
        settled.ended.found.came.name() == "cut_short"
            && settled.ended.said.contains("the branch does not have the commit"),
        "{settled:?}"
    );
    assert_eq!(crate::take::open(state, "dep"), None);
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
    let takes = crate::take::attempts(state, input).unwrap();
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
    crate::take::recorded_as(state, input, &name)
}
