//! What stands between here and converged, over repositories that take each other
//! (`crate::converge`).

use super::*;
use crate::change::State;
use crate::converge::{Around, Converged, Flakes, converge, said};
use provable_steps::admission::Came::{Error, Interrupted, NotPublished, OffLine, Refused};
use provable_steps::take::{Came, Found, Unmade};

/// Repositories that have all run on one machine. Their folders sort against the order they
/// take each other in: `tool` is taken by `middle`, and `middle` by `app`.
struct Machine {
    all: tempfile::TempDir,
    nix: FakeNix,
}

impl Machine {
    fn new(names: &[&str]) -> Machine {
        let machine = Machine {
            all: tempfile::tempdir().unwrap(),
            nix: FakeNix::new(Path::new("/"), vec![]),
        };
        for name in names {
            let folder = machine.at(name);
            fs::create_dir_all(folder.join(".provable")).unwrap();
            run_in(&folder, "git", &["init", "-q", "-b", "main"]);
            for (key, value) in [("user.name", "test"), ("user.email", "test@example.invalid")] {
                run_in(&folder, "git", &["config", key, value]);
            }
            crate::status::publish(&machine.cache(), &folder.join(".provable")).unwrap();
        }
        machine
    }

    fn at(&self, name: &str) -> PathBuf {
        self.all.path().join(name)
    }

    fn cache(&self) -> PathBuf {
        self.at("cache")
    }

    /// A new commit of `name`, which its gate admits: its channel's next move. It locks
    /// `input` at the commit given.
    fn admits(&self, name: &str, subject: &str, input: Option<&str>) -> String {
        let folder = self.at(name);
        if let Some(rev) = input {
            let lock = serde_json::json!({ "root": "root", "nodes": {
                "root": { "inputs": { "input": "input" } },
                "input": { "locked": { "type": "git", "rev": rev } },
            } });
            fs::write(folder.join("flake.lock"), lock.to_string()).unwrap();
            run_in(&folder, "git", &["add", "flake.lock"]);
        }
        let commit = commits_more(&folder, subject);
        self.moves(name, "main", &commit);
        commit
    }

    /// The next move of the channel of `target`, which names `commit`.
    fn moves(&self, name: &str, target: &str, commit: &str) {
        let folder = self.at(name);
        let reference = &format!("refs/provable/channel/{target}");
        let (tree, subject) = (format!("{commit}^{{tree}}"), format!("{target} at {commit}"));
        let before = run_in(&folder, "git", &["for-each-ref", "--format=%(objectname)", reference]);
        let mut make = vec!["commit-tree", &tree, "-m", &subject];
        if !before.is_empty() {
            make.extend(["-p", before.trim()]);
        }
        let moved = run_in(&folder, "git", &make);
        run_in(&folder, "git", &["update-ref", reference, moved.trim()]);
    }

    /// A take of `commit` of `input` that `name` began at `second`, and its record: how it
    /// ended when it has, and what was said of that.
    fn record(&self, name: &str, second: u64, input: &str, commit: &str, end: Option<(Came, &str)>) -> PathBuf {
        let end = end.map(|(came, said)| (Found::of(came), said));
        let state = self.at(name).join(".provable");
        take::on_record(&state, (input, second), take::taking(commit), end)
    }

    fn took(&self, name: &str, input: &str, commit: &str) {
        self.record(name, 1, input, commit, Some((Came::ADMITTED, "admitted")));
    }

    fn look(&self, machines: &[(String, Result<serde_json::Value, String>)]) -> Converged {
        converge(&Around {
            cache: &self.cache(),
            deploy: None,
            machines,
            machine: &Ok(Default::default()),
            flakes: &Flakes::of(&self.nix),
        })
    }
}

/// A machine whose one deployment is in place at `commit`, which is of target `main`.
fn deploys_at(commit: &str) -> [(String, Result<serde_json::Value, String>); 1] {
    let system = serde_json::json!({ "name": "system", "target": "main", "commit": commit, "in_place": true,
        "waiting": { "deployment": "system", "attempts": 1 } });
    [(
        "host".to_owned(),
        Ok(serde_json::json!({ "machine": { "deploying": [system] } })),
    )]
}

fn each(found: &Converged) -> Vec<(&str, &str, &str, State)> {
    let behind = found.between.iter();
    behind
        .map(|one| (one.newest.repository.as_str(), one.stage, one.who.as_str(), one.state))
        .collect()
}

/// Converging, turn by turn: each thing that is behind is named once, under the channel it is
/// behind, those that others wait on first, until every take and deployment is there.
#[test]
fn what_is_behind_is_named_once_until_all_have_come() {
    let machine = Machine::new(&["tool", "middle", "app"]);
    let tool = machine.admits("tool", "one", None);
    let middle = machine.admits("middle", "takes one", Some(&tool));
    let app = machine.admits("app", "takes that", Some(&middle));
    machine.took("middle", "tool", &tool);
    machine.took("app", "middle", &middle);
    let found = machine.look(&deploys_at(&app));
    assert_eq!((found.stands, each(&found)), (State::Done, vec![]), "{found:#?}");
    let order: Vec<&str> = found.channels.iter().map(|one| one.repository.as_str()).collect();
    assert_eq!(order, ["tool", "middle", "app"]);
    assert!(said(&found).last().unwrap().starts_with("converged: 3 channels"));

    // The first moves, and nobody has taken it yet. The one that takes it has begun to.
    let next = machine.admits("tool", "two", None);
    machine.record("middle", 2, "tool", &next, None);
    let found = machine.look(&deploys_at(&app));
    assert_eq!(each(&found), [("tool", "taken", "middle", State::Waiting)]);
    assert_eq!(found.stands, State::Waiting);
    let waits = &found.between[0];
    assert!(
        waits.said.contains(&tool[..12]) && waits.said.contains(&format!("trying {}", &next[..12])),
        "{waits:?}"
    );
    assert_eq!(waits.act, "middle takes it by itself at its next look");

    // Its take fails, which wants a commit: that is said with what the take said.
    fs::remove_dir_all(machine.at("middle").join(".provable/attempts/take")).unwrap();
    let failed = "checks failed: unit";
    machine.record(
        "middle",
        3,
        "tool",
        &next,
        Some((Came::Unmade(Unmade::LockNotMoved), failed)),
    );
    // And what `app` takes has moved too, which it comes to by itself: it waits on nothing
    // held, and is said after.
    machine.admits("middle", "of its own", Some(&tool));
    let found = machine.look(&deploys_at(&app));
    assert_eq!(
        each(&found),
        [
            ("tool", "taken", "middle", State::Held),
            ("middle", "taken", "app", State::Waiting)
        ]
    );
    assert_eq!(found.stands, State::Held);
    assert_eq!(found.between[0].said, failed);
    assert_eq!(
        found.between[0].act,
        "a commit in middle, or in tool where the change there is at fault"
    );
    let last = said(&found).pop().unwrap();
    assert!(
        last.starts_with("held: 1 ") && last.ends_with("1 on their way"),
        "{last}"
    );
}

/// A repository may come to an input's newest commit by a commit of its own, which leaves no
/// take's record: what its branch has at its remote says so, and it is not said to be behind,
/// nor held by a take that failed before. One whose branch has an older commit still is.
#[test]
fn a_repository_that_took_it_by_its_own_commit_is_there() {
    let machine = Machine::new(&["tool", "app"]);
    let first = machine.admits("tool", "one", None);
    machine.admits("app", "takes one", Some(&first));
    machine.took("app", "tool", &first);
    let lands = |commit: &str| {
        run_in(
            &machine.at("app"),
            "git",
            &["update-ref", "refs/remotes/origin/main", commit],
        )
    };
    lands("main");
    let next = machine.admits("tool", "two", None);
    let behind = |state| vec![("tool", "taken", "app", state)];
    assert_eq!(each(&machine.look(&[])), behind(State::Waiting));
    let failed = Some((Came::Attempt(Refused), "checks failed: unit"));
    machine.record("app", 2, "tool", &next, failed);
    assert_eq!(each(&machine.look(&[])), behind(State::Held));
    // Brought by hand, with what the failure asked for.
    machine.admits("app", "takes two and mends it", Some(&next));
    assert_eq!(each(&machine.look(&[])), behind(State::Held), "it has not landed");
    lands("main");
    let found = machine.look(&[]);
    assert_eq!((found.stands, each(&found)), (State::Done, vec![]), "{found:#?}");
}

/// A deployment that is behind by another repository's commit is left to that repository's
/// take only where the take was heard of. Else nothing would say that it is behind.
#[test]
fn a_deployment_behind_by_a_take_nobody_heard_of_is_said() {
    let machine = Machine::new(&["tool", "app"]);
    let tool = machine.admits("tool", "one", None);
    let app = machine.admits("app", "takes one", Some(&tool));
    machine.admits("tool", "two", None);
    let found = machine.look(&deploys_at(&app));
    assert_eq!(each(&found), [("tool", "deployed", "host: system", State::Waiting)]);
    assert!(
        found.between[0].act.starts_with("app takes it"),
        "{:?}",
        found.between[0]
    );
    // By what it deploys, `app` is known to stand behind `tool`, though it sorts before.
    assert_eq!(found.channels[0].repository, "tool");
    // Once the take is heard of, it says so and the deployment is not said again.
    machine.took("app", "tool", &tool);
    let found = machine.look(&deploys_at(&app));
    assert_eq!(each(&found), [("tool", "taken", "app", State::Waiting)]);
}

/// A deployment follows its own target's channel, and is not behind another target's of the
/// same repository.
#[test]
fn a_deployment_is_behind_its_own_targets_channel_only() {
    let machine = Machine::new(&["tool"]);
    let first = machine.admits("tool", "one", None);
    let second = machine.admits("tool", "two", None);
    machine.moves("tool", "other", &first);
    machine.moves("tool", "other", &second);
    let found = machine.look(&deploys_at(&first));
    assert_eq!(found.channels.len(), 2);
    assert_eq!(each(&found), [("tool", "deployed", "host: system", State::Waiting)]);
    assert_eq!(found.between[0].newest.target, "main");
    // With no channel of its own to be said under, it is said under the one there is.
    let channel = "refs/provable/channel/main";
    run_in(&machine.at("tool"), "git", &["update-ref", "-d", channel]);
    let found = machine.look(&deploys_at(&first));
    assert_eq!(found.between.len(), 1);
    assert_eq!(found.between[0].newest.target, "other");
}

/// What gives no answer leaves it not known whether all have come: a machine, the remote a
/// channel is published to, this machine's own file, or a place where no repository has run.
/// Each is said once, however many channels there are.
#[test]
fn what_does_not_answer_is_not_converged() {
    let machine = Machine::new(&["tool", "app"]);
    assert_eq!(machine.look(&[]).stands, State::NotSeen);
    let one = machine.admits("tool", "one", None);
    machine.moves("tool", "other", &one);
    assert_eq!(machine.look(&[]).stands, State::Done);
    let unread = |found: Converged| -> Vec<String> {
        assert_eq!((found.stands, each(&found)), (State::Unread, vec![]), "{found:#?}");
        assert!(said(&found).pop().unwrap().starts_with("not known: "));
        found.unread.into_iter().map(|one| one.who).collect()
    };
    let gone = [("host".to_owned(), Err("no route to it".to_owned()))];
    assert_eq!(unread(machine.look(&gone)), ["host"]);
    let file = Err("it is not JSON".to_owned());
    let found = converge(&Around {
        cache: &machine.cache(),
        deploy: None,
        machines: &[],
        machine: &file,
        flakes: &Flakes::of(&machine.nix),
    });
    assert_eq!(unread(found), ["this machine's file"]);
    // `app` has no channel here, and may have one there.
    let nowhere = ["remote", "add", "origin", "/nonexistent/repository"];
    run_in(&machine.at("app"), "git", &nowhere);
    let found = unread(machine.look(&[]));
    assert!(found.len() == 1 && found[0].starts_with("origin of "), "{found:?}");
}

/// A repository may have taken a commit on its branch before the channel its machine follows
/// names that: the machine is behind, and no other line says so.
#[test]
fn a_deployment_waits_for_its_channel_to_name_what_was_taken() {
    let machine = Machine::new(&["tool", "app"]);
    let first = machine.admits("tool", "one", None);
    let app = machine.admits("app", "takes one", Some(&first));
    let second = machine.admits("tool", "two", None);
    machine.took("app", "tool", &second);
    let found = machine.look(&deploys_at(&app));
    assert_eq!(each(&found), [("tool", "deployed", "host: system", State::Waiting)]);
    // Its channel names it, and the machine is behind that: the one line says why.
    machine.admits("app", "takes two", Some(&second));
    let found = machine.look(&deploys_at(&app));
    assert_eq!(each(&found), [("app", "deployed", "host: system", State::Waiting)]);
}

/// A take is held when it found something out. One that came to nothing is tried again by
/// itself, and so is one being tried now, whatever the one before it found.
#[test]
fn a_take_that_is_tried_again_waits_and_is_not_held() {
    let ends = [
        (Came::Attempt(Error), State::Waiting),
        (Came::Attempt(Interrupted), State::Waiting),
        (Came::Attempt(NotPublished), State::Waiting),
        (Came::Attempt(OffLine), State::Waiting),
        (Came::Attempt(Refused), State::Held),
    ];
    for (came, stands) in ends {
        let machine = Machine::new(&["tool", "app"]);
        let tool = machine.admits("tool", "one", None);
        let named = came.name();
        let record = machine.record("app", 1, "tool", &tool, Some((came, "as it was")));
        let found = machine.look(&[]);
        assert_eq!(each(&found), [("tool", "taken", "app", stands)], "{named}");
        // Where the whole of it is, for whoever is to act.
        let whole = found.between[0].record.clone().unwrap();
        assert_eq!(fs::read(&whole).unwrap(), fs::read(&record).unwrap(), "{whole}");
        assert_eq!(
            said(&found).iter().any(|line| line.contains(&whole)),
            stands == State::Held
        );
        machine.record("app", 2, "tool", &tool, None);
        assert_eq!(machine.look(&[]).stands, State::Waiting, "{named}");
    }
}

/// A repository is one, whatever its checkout is called and however it is heard of; and it
/// has taken a commit when anyone saw that it did.
#[test]
fn a_repository_heard_of_under_two_names_is_one() {
    let machine = Machine::new(&["tool", "checkout"]);
    let first = machine.admits("tool", "one", None);
    machine.took("checkout", "tool", &first);
    let second = machine.admits("tool", "two", None);
    let published = machine.at("app.git");
    run_in(
        &machine.at("checkout"),
        "git",
        &["init", "-q", "--bare", published.to_str().unwrap()],
    );
    let origin = ["remote", "add", "origin", published.to_str().unwrap()];
    run_in(&machine.at("checkout"), "git", &origin);
    let there = |commit: &str, ended: &str| {
        let take = serde_json::json!({ "input": "tool", "commit": commit, "ended": ended,
            "at": "2026-01-02T00:00:00.000Z", "said": "as it says" });
        let status = serde_json::json!({ "repositories": [{ "folder": "/srv/app", "takes": [take] }] });
        [("host".to_owned(), Ok(status))]
    };
    // A worktree of it that sorts first is not what it is called by.
    let worktree = machine.at("a-worktree");
    let add = ["worktree", "add", "-q", "--detach", worktree.to_str().unwrap()];
    commits_more(&machine.at("checkout"), "its own");
    run_in(&machine.at("checkout"), "git", &add);
    fs::create_dir(worktree.join(".provable")).unwrap();
    crate::status::publish(&machine.cache(), &worktree.join(".provable")).unwrap();
    // Held there, by a newer word than the record here, which is of the commit before.
    let found = machine.look(&there(&second, "checks_failed"));
    assert_eq!(each(&found), [("tool", "taken", "checkout", State::Held)]);
    assert_eq!(
        found.between[0].record.as_deref(),
        Some("the takes of /srv/app, on host")
    );
    // Taken there: the older record here says nothing against it.
    let found = machine.look(&there(&second, "admitted"));
    assert_eq!((found.stands, each(&found)), (State::Done, vec![]), "{found:#?}");
}

/// Two repositories that take each other are both said, and the look ends.
#[test]
fn repositories_that_take_each_other_are_both_said() {
    let machine = Machine::new(&["one", "other"]);
    let one = machine.admits("one", "first", None);
    let other = machine.admits("other", "first", Some(&one));
    machine.took("other", "one", &one);
    machine.took("one", "other", &other);
    machine.admits("one", "second", Some(&other));
    machine.admits("other", "second", Some(&one));
    let mut behind: Vec<String> = machine.look(&[]).between.into_iter().map(|one| one.who).collect();
    behind.sort();
    assert_eq!(behind, ["one", "other"]);
}

/// What a repository said of its takes is read whole, past a commit that holds no such word.
#[test]
fn a_taken_ref_is_read_past_a_commit_that_says_nothing() {
    use provable_observation::taken::{self, Took};
    let machine = Machine::new(&["app"]);
    let app = machine.at("app");
    let took = |commit: &str, failed: &str| Took {
        project: None,
        input: "tool".into(),
        commit: commit.repeat(40),
        channel_commit: "0".repeat(40),
        from: "0".repeat(40),
        branch: "main".into(),
        branch_at: "1".repeat(40),
        made: None,
        at: "2026-01-01T00:00:00.000Z".into(),
        ended: "checks_failed".into(),
        failed: vec![failed.into()],
        differed: vec![],
    };
    // A name of more bytes than letters, so that a length read as letters is seen.
    let (first, last) = (took("a", "é, ü and ñ"), took("b", "unit"));
    let reference = taken::reference("tool");
    provable_effect::taken::publish(&app, &first, &Default::default()).unwrap();
    let empty = run_in(&app, "git", &["hash-object", "-w", "-t", "tree", "/dev/null"]);
    let entry = format!("040000 tree {}\ttook.json\n", empty.trim());
    let folder = provable_supervise::git::finish(
        provable_supervise::git::command()
            .arg("-C")
            .arg(&app)
            .arg("mktree")
            .stdin(std::process::Stdio::piped()),
        "mktree",
        Some(entry.as_bytes()),
    );
    let folder = String::from_utf8(folder.unwrap()).unwrap();
    // A commit without the file, and one where that name is a folder.
    for tree in [empty.trim(), folder.trim()] {
        let made = ["commit-tree", tree, "-m", "nothing", "-p", &reference];
        let made = run_in(&app, "git", &made);
        run_in(&app, "git", &["update-ref", &reference, made.trim()]);
    }
    provable_effect::taken::publish(&app, &last, &Default::default()).unwrap();
    let read: Vec<Took> = taken::commits(&app, &reference)
        .into_iter()
        .map(|(_, took)| took)
        .collect();
    assert_eq!(read, [last, first]);
}

/// A project that says it differs from what provable gives every project is listed with its
/// version and its reason, and is converged all the same. Each commit is evaluated once,
/// however often it is looked at.
#[test]
fn a_project_that_differs_is_listed_and_is_converged() {
    let machine = Machine::new(&["tool", "app"]);
    let tool = machine.admits("tool", "one", None);
    let app = machine.admits("app", "takes one", Some(&tool));
    machine.took("app", "tool", &tool);
    // Two targets of one project are one line.
    machine.moves("app", "other", &app);
    let declared = provable_judgement::declared::Differs {
        version: "1.99.0".into(),
        why: "a later one miscompiles the parser".into(),
    };
    let declared = [("rust".to_owned(), declared)].into();
    machine.nix.differs.borrow_mut().insert(app.clone(), declared);
    let flakes = Flakes::of(&machine.nix);
    for _ in 0..2 {
        let found = converge(&Around {
            cache: &machine.cache(),
            deploy: None,
            machines: &[],
            machine: &Ok(Default::default()),
            flakes: &flakes,
        });
        assert_eq!(found.stands, State::Done, "{found:#?}");
        let lines = said(&found);
        let differs: Vec<&String> = lines.iter().filter(|line| line.starts_with("differs")).collect();
        assert_eq!(
            differs,
            ["differs  app has rust 1.99.0: a later one miscompiles the parser"]
        );
        let json = serde_json::to_value(&found).unwrap();
        assert_eq!(json["differing"][0]["version"], "1.99.0", "{json}");
    }
    let mut evaluated = machine.nix.evaluated_at.borrow().clone();
    evaluated.sort_unstable_by_key(|reference| !reference.ends_with(&tool));
    assert!(
        evaluated.len() == 2 && evaluated[0].ends_with(&tool) && evaluated[1].ends_with(&app),
        "{evaluated:?}"
    );
}

/// Whoever has an earlier commit that gives the same as the newest has all there is to take:
/// the take is not made, and neither the repository nor the machine that runs what it gives
/// is behind for that. Once a commit gives something else, both are.
#[test]
fn whoever_has_an_earlier_commit_that_gives_the_same_is_there() {
    let machine = Machine::new(&["tool", "app"]);
    // A channel's commit has its record; the commits here have it too.
    let admits = |subject: &str, code: &str| {
        let record = take::gives(subject, code).encode().unwrap();
        fs::write(machine.at("tool").join("channel.json"), record).unwrap();
        run_in(&machine.at("tool"), "git", &["add", "channel.json"]);
        machine.admits("tool", subject, None)
    };
    let first = admits("one", "/nix/store/a");
    machine.admits("app", "takes one", Some(&first));
    machine.took("app", "tool", &first);
    admits("only its documents", "/nix/store/a");
    let found = machine.look(&deploys_at(&first));
    assert_eq!((found.stands, each(&found)), (State::Done, vec![]), "{found:#?}");
    admits("its code", "/nix/store/b");
    let behind = [
        ("tool", "taken", "app", State::Waiting),
        ("tool", "deployed", "host: system", State::Waiting),
    ];
    assert_eq!(each(&machine.look(&deploys_at(&first))), behind);
}
