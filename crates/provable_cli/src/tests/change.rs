//! Where a change stands, read from the records behind it (`crate::change`).

use super::*;

/// `provable show change` says where one commit stands, stage by stage, from the records:
/// admitted and published for a commit a gate admitted and the channel names, waiting for
/// one no gate has judged, with the commit the channel names instead. A deployment here, and
/// one another machine says it has, each stand with the commit they want: running it, or
/// still wanting an earlier one. A machine that gave no status is said, with why, and judged
/// nothing.
#[test]
fn a_change_says_where_it_stands_stage_by_stage() {
    use crate::change::{Asked, State, change, said};
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let deploy = deploy.path().join("provable-deploy");
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    nix.targets.borrow_mut().insert(
        "main".into(),
        Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: offers_tool(&[]),
            ..Default::default()
        },
    );
    let report = gate(
        &nix,
        &GateOptions {
            commit: Some(ids[0].clone()),
            cache_root: cache.path().into(),
            ..plain_gate_options(repo.path(), state.path())
        },
    )
    .unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let channel = run_in(repo.path(), "git", &["rev-parse", "refs/provable/channel/main"])
        .trim()
        .to_owned();
    // A deployment here asked the channel, and runs what it named.
    deploys(&deploy, "tool", None, "main", &ids[0], "exit 0");
    let asked = |commit: &str, machines: &[(String, Result<serde_json::Value, String>)]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit,
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines,
            takers: &[],
            signed_by: &[],
            declared: &[],
            channels: &[],
            fetched: &Default::default(),
        })
    };
    let stage = |found: &crate::change::Change, name: &str| {
        found.stages.iter().find(|stage| stage.stage == name).unwrap().clone()
    };

    let first = asked(&ids[0], &[]);
    assert_eq!(first.subject.as_deref(), Some("one"));
    assert_eq!(stage(&first, "admitted").state, State::Done);
    let published = stage(&first, "published");
    assert!(
        published.state == State::Done && published.said.contains(&channel[..12]),
        "{published:?}"
    );
    let deployed = stage(&first, "deployed");
    assert_eq!(
        (
            deployed.state,
            deployed.parts[0].who.as_str(),
            deployed.parts[0].said.as_str()
        ),
        (State::Done, "this machine: tool", "runs it")
    );
    assert_eq!(first.stands, State::Done);

    // The next commit: no gate has judged it, the channel names the one before, and the
    // deployment still wants that.
    let second = asked(&ids[1], &[]);
    assert_eq!(stage(&second, "proved").state, State::NotSeen);
    assert_eq!(stage(&second, "admitted").state, State::Waiting);
    let published = stage(&second, "published");
    assert!(
        published.state == State::Waiting && published.said.contains(&ids[0][..12]),
        "{published:?}"
    );
    let deployed = stage(&second, "deployed");
    assert!(
        deployed.state == State::Waiting && deployed.parts[0].said == format!("still wants {}", &ids[0][..12]),
        "{deployed:?}"
    );
    assert_eq!(second.stands, State::Waiting);
    assert!(
        said(&second).last().unwrap().starts_with("stands: waiting at admitted"),
        "{:#?}",
        said(&second)
    );

    // Another machine's word, as its status says it: a deployment there runs the same
    // commit, one of another target of this repository failed to put it in place, and one
    // wants a commit of some other repository. A machine that gave no status is said with
    // why, and counts for nothing either way.
    let machines = [
        (
            "other".to_owned(),
            Ok(serde_json::json!({ "machine": { "deploying": [
                { "name": "tool", "target": "main", "commit": ids[0], "in_place": true,
                  "wanted": "2026-01-01T00:00:00.000Z", "waiting": { "deployment": "tool", "attempts": 1 } },
                { "name": "watch", "target": "main", "commit": ids[0], "in_place": true,
                  "unverified": "its verify command failed (exit 1)",
                  "waiting": { "deployment": "watch", "attempts": 1 } },
                { "name": "phone", "target": "phones", "commit": ids[0], "in_place": false,
                  "waiting": { "deployment": "phone", "outcome": "failed", "attempts": 2, "why": "no space left" } },
                { "name": "another", "target": "main", "commit": "0000000000000000000000000000000000000000",
                  "in_place": true, "waiting": { "deployment": "another", "attempts": 1 } },
            ] } })),
        ),
        ("gone".to_owned(), Err("no route to it".to_owned())),
    ];
    let seen = asked(&ids[0], &machines);
    let parts = stage(&seen, "deployed").parts;
    let part = |who: &str| parts.iter().find(|part| part.who == who).unwrap().clone();
    assert_eq!(part("other: tool").state, State::Done);
    let watch = part("other: watch");
    assert_eq!(
        (watch.state, watch.said.as_str()),
        (State::Held, "runs it, not verified: its verify command failed (exit 1)")
    );
    let phone = part("other: phone (target phones)");
    assert_eq!(
        (phone.state, phone.said.as_str()),
        (State::Held, "failed to put in place: no space left")
    );
    assert!(parts.iter().all(|part| part.who != "other: another"), "{parts:?}");
    let gone = part("gone");
    assert!(
        gone.state == State::Unread && gone.said.contains("no route to it"),
        "{gone:?}"
    );
    assert_eq!(seen.stands, State::Held);
    let document = serde_json::to_value(asked(&ids[0], &[])).unwrap();
    assert_eq!(document["schema"], "provable.change.v2");
    assert_eq!(document["stands"], "done");

    // The board shows the newest changes, one to a row and newest first, as one page that
    // needs nothing else: each change's standing, each stage's, and what was said, with
    // whatever a commit's subject holds written as text.
    assert_eq!(crate::change::recent(repo.path(), 5), [ids[1].clone(), ids[0].clone()]);
    let page = crate::change::board(
        &[asked(&ids[1], &[]), asked(&ids[0], &[])],
        "a repository <of ours>",
        "a time",
    );
    assert!(
        page.starts_with("<!doctype html>") && !page.contains("<script"),
        "{page}"
    );
    assert!(page.contains("a repository &lt;of ours&gt;, as its records"), "{page}");
    let (two, one) = (page.find(">two</p>").unwrap(), page.find(">one</p>").unwrap());
    assert!(two < one, "newest first");
    assert!(
        page.contains("<span class=\"chip waiting\">waiting</span><p class=\"subject\">two</p>")
            && page.contains("<span class=\"chip done\">done</span><p class=\"subject\">one</p>"),
        "{page}"
    );
    assert!(page.contains("<b>this machine: tool</b> runs it"), "{page}");

    // A repository that takes this one's commits says how each take ended where its own
    // channel is published: on its taken ref, one commit a take, in commits and the names
    // of its checks. Whoever can read that repository reads it from there, wherever the
    // take ran.
    use provable_observation::taken::{self, Took};
    let elsewhere = tempfile::tempdir().unwrap();
    let taker = elsewhere.path().join("consumer");
    fs::create_dir(&taker).unwrap();
    commits(&taker, &["its own"]);
    let took = |ended: &str, failed: &[&str], at: &str| Took {
        project: None,
        input: "tool".into(),
        commit: ids[0].clone(),
        channel_commit: channel.clone(),
        from: "0".repeat(40),
        branch: "main".into(),
        branch_at: "1".repeat(40),
        made: None,
        at: at.into(),
        ended: ended.into(),
        failed: failed.iter().map(|name| (*name).to_owned()).collect(),
        differed: vec![],
    };
    let held = took("checks_failed", &["unit", "lint"], "2026-01-01T00:00:00.000Z");
    let said_once = provable_effect::taken::publish(&taker, &held, &Default::default()).unwrap();
    assert_eq!(said_once.reference, "refs/provable/taken/tool");
    assert!(!said_once.signed && said_once.pushed.is_none());
    // The same take said again is said once.
    assert_eq!(
        provable_effect::taken::publish(&taker, &held, &Default::default())
            .unwrap()
            .at,
        said_once.at
    );
    assert_eq!(
        taken::commits(&taker, &taken::reference("tool")),
        [(said_once.at.clone(), held.clone())]
    );
    // What is published is the record and nothing else of the repository's.
    assert_eq!(
        run_in(&taker, "git", &["ls-tree", "--name-only", "refs/provable/taken/tool"]).trim(),
        "took.json"
    );
    let with_takers = |takers: &[String]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit: &ids[0],
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines: &[],
            takers,
            signed_by: &[],
            declared: &[],
            channels: &[],
            fetched: &Default::default(),
        })
    };
    let asked_of = [taker.display().to_string(), "/nonexistent/repository".to_owned()];
    let found = with_takers(&asked_of);
    let taken = stage(&found, "taken");
    assert_eq!(taken.state, State::Held, "{taken:?}");
    assert_eq!(
        (taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        ("consumer, as it says, unchecked", "checks failed: unit, lint")
    );
    assert!(
        taken.parts[1].state == State::Unread && taken.parts[1].said.contains("could not be fetched"),
        "{taken:?}"
    );
    assert_eq!(found.stands, State::Held);
    // It takes the commit again and admits it: its newest word for that commit is read.
    provable_effect::taken::publish(
        &taker,
        &took("admitted", &[], "2026-01-02T00:00:00.000Z"),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        run_in(&taker, "git", &["rev-list", "--count", "refs/provable/taken/tool"]).trim(),
        "2"
    );
    let found = with_takers(&asked_of[..1]);
    let taken = stage(&found, "taken");
    assert_eq!(
        (taken.state, taken.parts[0].said.as_str()),
        (State::Done, "admitted"),
        "{taken:?}"
    );

    // With a key given, only what that key signed is read. Whoever can push to the
    // repository can write its taken ref; only who holds the key can sign what is on it.
    // Both of its words so far are unsigned: neither is read, and that is said.
    let (key, public) = ssh_key(elsewhere.path(), "taker-key");
    let with_keys = |keys: &[String]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit: &ids[0],
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines: &[],
            takers: &asked_of[..1],
            signed_by: keys,
            declared: &[],
            channels: &[],
            fetched: &Default::default(),
        })
    };
    let taken = stage(&with_keys(std::slice::from_ref(&public)), "taken");
    assert_eq!(taken.state, State::NotSeen, "{taken:?}");
    assert!(
        taken.parts[0]
            .said
            .contains("2 unsigned or signed by another were not read"),
        "{taken:?}"
    );
    // It says a take signed with that key: that word is read, and the unsigned
    // "admitted" before it, which anyone could have written, is not.
    let signing = provable_effect::refs::Publication {
        key: Some(&key),
        ..Default::default()
    };
    let said = provable_effect::taken::publish(
        &taker,
        &took("checks_failed", &["unit"], "2026-01-03T00:00:00.000Z"),
        &signing,
    )
    .unwrap();
    assert!(said.signed);
    let taken = stage(&with_keys(std::slice::from_ref(&public)), "taken");
    assert_eq!(
        (taken.state, taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        (State::Held, "consumer, as it says, signed", "checks failed: unit"),
        "{taken:?}"
    );
    // Signed by a key that was not given, it is not read either.
    let (another_key, another) = ssh_key(elsewhere.path(), "another-key");
    let taken = stage(&with_keys(std::slice::from_ref(&another)), "taken");
    assert!(
        taken.state == State::NotSeen && taken.parts[0].said.contains("3 unsigned or signed by another"),
        "{taken:?}"
    );

    // With no key given, the key that signed the repository's newest signed word is
    // remembered, the first time it is read, and said to be new; from then on only that
    // key's word is read, with nobody having to give it.
    let first = stage(&with_takers(&asked_of[..1]), "taken");
    assert_eq!(
        (first.state, first.parts[0].who.as_str(), first.parts[0].said.as_str()),
        (
            State::Held,
            "consumer, as it says, signed by a key first seen now",
            "checks failed: unit"
        ),
        "{first:?}"
    );
    let remembered: Vec<_> = fs::read_dir(state.path().join("takers")).unwrap().collect();
    assert_eq!(remembered.len(), 1);
    // Someone who can push to the repository, and has not its key, says the commit was
    // admitted, signed with a key of their own. It is not read: the word that stands is
    // still the one the remembered key signed.
    let forging = provable_effect::refs::Publication {
        key: Some(&another_key),
        ..Default::default()
    };
    provable_effect::taken::publish(&taker, &took("admitted", &[], "2026-01-04T00:00:00.000Z"), &forging).unwrap();
    let again = stage(&with_takers(&asked_of[..1]), "taken");
    assert_eq!(
        (again.state, again.parts[0].who.as_str(), again.parts[0].said.as_str()),
        (
            State::Held,
            "consumer, as it says, signed by the key first seen",
            "checks failed: unit"
        ),
        "{again:?}"
    );

    // The machine's file says who follows this repository and by which key: the
    // repository is then asked with nobody naming it, and only that key's word is read,
    // over the key first seen. Here the file names the other key, whose word is "admitted".
    let machine: crate::machine::Machine = serde_json::from_value(serde_json::json!({
        "schema": "provable.machine.v1",
        "takers": [
            { "of": repo.path(), "repository": taker, "signed_by": [another] },
            { "of": "https://example.invalid/other.git", "repository": "/nonexistent/other" },
        ],
    }))
    .unwrap();
    // A repository is the one followed by a checkout of it, or by an address a remote has.
    let declared = machine.takers_of(repo.path(), &[]);
    assert_eq!(declared.len(), 1, "{declared:?}");
    assert_eq!(
        machine
            .takers_of(Path::new("/elsewhere"), &["https://example.invalid/other/".to_owned()])
            .len(),
        1
    );
    // However either reaches it: the file says it as the machine fetches it, and a checkout
    // may have cloned it another way.
    for remote in [
        "git@example.invalid:other.git",
        "ssh://git@example.invalid/other",
        "ssh://example.invalid/other.git/",
    ] {
        let found = machine.takers_of(Path::new("/elsewhere"), &[remote.to_owned()]);
        assert_eq!(found.len(), 1, "{remote}");
    }
    for remote in [
        "https://example.invalid/another",
        "https://elsewhere.invalid/other",
        "/other",
    ] {
        let found = machine.takers_of(Path::new("/elsewhere"), &[remote.to_owned()]);
        assert!(found.is_empty(), "{remote}");
    }
    let by_the_file = change(&Asked {
        repository: repo.path(),
        state: state.path(),
        target: "main",
        commit: &ids[0],
        cache: Some(cache.path()),
        deploy: Some(&deploy),
        machines: &[],
        takers: &[],
        signed_by: &[],
        declared: &declared,
        channels: &[],
        fetched: &Default::default(),
    });
    let taken = stage(&by_the_file, "taken");
    assert_eq!(
        (taken.state, taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        (
            State::Done,
            "consumer, as it says, signed by a key this machine names for it",
            "admitted"
        ),
        "{taken:?}"
    );
    // A repository heard more than once is counted once.
    let names: std::collections::BTreeSet<&str> = taken
        .parts
        .iter()
        .map(|part| part.who.split(", as it says").next().unwrap())
        .collect();
    assert_eq!(taken.said, format!("repositories: {} done", names.len()), "{taken:?}");
}

/// A change that a gate elsewhere admitted is read where that gate published it: a checkout
/// that has not heard of it since says so of it all the same, and one whose remote does not
/// answer says that, and never that the change waits or is held.
#[test]
fn a_change_admitted_elsewhere_is_read_where_its_channel_is_published() {
    use crate::change::{Asked, Change, Published, State, change, published};
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two", "three", "four"]);
    let origin = tempfile::tempdir().unwrap();
    let origin = origin.path().join("origin.git");
    let address = origin.display().to_string();
    run_in(repo.path(), "git", &["clone", "--quiet", "--bare", ".", &address]);
    run_in(repo.path(), "git", &["remote", "add", "origin", &address]);
    // A move of the channel in the repository at `at`, as a gate there makes one.
    let moves = |at: &Path, commit: &str| {
        let tip = std::process::Command::new("git")
            .arg("-C")
            .arg(at)
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/channel/main"])
            .output()
            .unwrap();
        let tip = String::from_utf8(tip.stdout).unwrap().trim().to_owned();
        let (tree, said) = (format!("{commit}^{{tree}}"), format!("main at {commit}"));
        let mut make = vec!["commit-tree", &tree, "-m", &said];
        if !tip.is_empty() {
            make.extend(["-p", &tip]);
        }
        let made = git_in(at, &make);
        run_in(at, "git", &["update-ref", "refs/provable/channel/main", &made]);
        made
    };
    // The checkout has the channel's first move; the gate elsewhere then admitted the third
    // commit, passing over the second.
    let own = moves(&origin, &ids[0]);
    run_in(
        repo.path(),
        "git",
        &[
            "fetch",
            "--quiet",
            "origin",
            "refs/provable/channel/main:refs/provable/channel/main",
        ],
    );
    moves(&origin, &ids[2]);
    let asked = |commit: &str, channels: &[Published]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit,
            cache: None,
            deploy: None,
            machines: &[],
            takers: &[],
            signed_by: &[],
            declared: &[],
            channels,
            fetched: &Default::default(),
        })
    };
    let stages = |found: &Change| -> (State, State, State) {
        let state = |name: &str| found.stages.iter().find(|stage| stage.stage == name).unwrap().state;
        (state("admitted"), state("published"), found.stands)
    };
    // From its own refs alone the checkout does not know.
    assert_eq!(
        stages(&asked(&ids[2], &[])),
        (State::Waiting, State::Waiting, State::Waiting)
    );
    let channels = published(repo.path());
    assert_eq!(channels.len(), 1);
    assert_eq!(
        stages(&asked(&ids[2], &channels)),
        (State::Done, State::Done, State::Done)
    );
    // The one passed over will not be admitted, and nothing waits for it: what runs a later
    // commit has what it brings, and what runs an earlier one does not.
    assert_eq!(
        stages(&asked(&ids[1], &channels)),
        (State::NotSeen, State::Done, State::Done)
    );
    let deploy = tempfile::tempdir().unwrap();
    let deploy = deploy.path().join("provable-deploy");
    deploys(&deploy, "tool", None, "main", &ids[2], "exit 0");
    let runs = |commit: &str| {
        let found = change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit,
            cache: None,
            deploy: Some(&deploy),
            machines: &[],
            takers: &[],
            signed_by: &[],
            declared: &[],
            channels: &channels,
            fetched: &Default::default(),
        });
        found.stages.last().unwrap().parts[0].said.clone()
    };
    assert_eq!(runs(&ids[1]), format!("runs a later commit, {}", &ids[2][..12]));
    assert_eq!(runs(&ids[3]), format!("still wants {}", &ids[2][..12]));
    assert_eq!(
        stages(&asked(&ids[3], &channels)),
        (State::Waiting, State::Waiting, State::Waiting)
    );
    // Reading a remote's channel moved nothing of the checkout's own.
    let still = run_in(repo.path(), "git", &["rev-parse", "refs/provable/channel/main"]);
    assert_eq!(still.trim(), own);
    // A channel published from here and not there yet is ahead of the remote's.
    run_in(
        repo.path(),
        "git",
        &[
            "fetch",
            "--quiet",
            "origin",
            "refs/provable/channel/main:refs/provable/channel/main",
        ],
    );
    let published_said = |found: &Change| {
        let stage = found.stages.iter().find(|stage| stage.stage == "published").unwrap();
        stage.said.clone()
    };
    let alone = "that is this checkout's own channel, and origin has not its last move";
    assert!(!published_said(&asked(&ids[2], &published(repo.path()))).contains(alone));
    moves(repo.path(), &ids[3]);
    let ahead = asked(&ids[3], &published(repo.path()));
    assert_eq!(stages(&ahead), (State::Done, State::Done, State::Done));
    // And it says that nobody else has it.
    assert!(published_said(&ahead).ends_with(alone), "{}", published_said(&ahead));
    run_in(repo.path(), "git", &["update-ref", "refs/provable/channel/main", &own]);

    // The remote does not answer: what the checkout has says of the first, and of another
    // it is not known. That is no word that it waits, nor that the channel will not come.
    fs::rename(&origin, origin.with_extension("away")).unwrap();
    let away = published(repo.path());
    assert!(away[0].channels.is_err());
    assert_eq!(stages(&asked(&ids[0], &away)), (State::Done, State::Done, State::Done));
    let unknown = asked(&ids[2], &away);
    let stage = unknown.stages.iter().find(|stage| stage.stage == "published").unwrap();
    assert_eq!(stage.state, State::Unread, "{stage:?}");
    assert!(stage.said.contains("origin may name it, but"), "{stage:?}");
}

/// A machine's deployment that wants another repository's commit stands by the commit of
/// ours that commit's lock brings, found in a checkout here, fetched first when the
/// checkout does not have it yet. What could not be looked for is not said to be done.
#[test]
fn a_deployment_stands_by_the_commit_another_repository_brings_it() {
    use crate::change::{Asked, State, change, moved, said};
    let folder = tempfile::tempdir().unwrap();
    let made = |name: &str| {
        let made = folder.path().join(name);
        fs::create_dir(&made).unwrap();
        made
    };
    let (ours, state, cache) = (made("ours"), made("state"), made("cache"));
    let all = commits(&ours, &["one", "passed over", "two"]);
    let ids = [all[0].clone(), all[2].clone()];
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    // The channel of ours: a move for each commit, whose subject names it.
    let mut channel: Vec<String> = vec![];
    for id in &ids {
        let subject = format!("main at {id}");
        let tree = format!("{id}^{{tree}}");
        let mut arguments = identity.to_vec();
        arguments.extend(["commit-tree", &tree, "-m", &subject]);
        if let Some(parent) = channel.last() {
            arguments.extend(["-p", parent]);
        }
        let at = run_in(&ours, "git", &arguments).trim().to_owned();
        run_in(&ours, "git", &["update-ref", "refs/provable/channel/main", &at]);
        channel.push(at);
    }
    // A configuration that takes ours, by our channel's moves, and has something else that
    // locks another of our commits for itself, which is not what the configuration brings.
    let upstream = made("upstream");
    commits(&upstream, &["its own"]);
    let locked = |rev: &str| {
        let lock = serde_json::json!({ "nodes": {
            "root": { "inputs": { "tool": "tool_2", "other": "other", "follows": ["other", "tool"] } },
            "tool_2": { "locked": { "type": "git", "rev": rev } },
            "tool": { "locked": { "type": "git", "rev": ids[1] } },
            "other": { "inputs": { "tool": "tool" }, "locked": { "type": "git", "rev": "0".repeat(40) } },
        } });
        fs::write(upstream.join("flake.lock"), lock.to_string()).unwrap();
        run_in(&upstream, "git", &["add", "flake.lock"]);
        let mut arguments = identity.to_vec();
        arguments.extend(["commit", "-q", "-m", "take"]);
        run_in(&upstream, "git", &arguments);
        run_in(&upstream, "git", &["rev-parse", "HEAD"]).trim().to_owned()
    };
    let earlier = locked(&channel[0]);
    let checkout = folder.path().join("configuration");
    run_in(
        folder.path(),
        "git",
        &["clone", "-q", upstream.to_str().unwrap(), checkout.to_str().unwrap()],
    );
    fs::create_dir(checkout.join(".provable")).unwrap();
    crate::status::publish(&cache, &checkout.join(".provable")).unwrap();
    // It lands after the checkout last fetched.
    let later = locked(&channel[1]);

    let wants = |commit: &str| {
        let system = |name: &str| {
            serde_json::json!({ "name": name, "target": "host", "commit": commit, "in_place": true,
                "waiting": { "deployment": name, "attempts": 1 } })
        };
        [(
            "host".to_owned(),
            Ok(serde_json::json!({ "machine": { "deploying": [system("system"), system("home")] } })),
        )]
    };
    let asked = |commit: &str, machines: &[(String, Result<serde_json::Value, String>)]| {
        change(&Asked {
            repository: &ours,
            state: &state,
            target: "main",
            commit,
            cache: Some(&cache),
            deploy: None,
            machines,
            takers: &[],
            signed_by: &[],
            declared: &[],
            channels: &[],
            fetched: &Default::default(),
        })
    };
    let deployed = |found: &crate::change::Change| {
        let stage = found.stages.iter().find(|stage| stage.stage == "deployed").unwrap();
        assert_eq!(stage.parts.len(), 1, "{stage:?}");
        (
            stage.parts[0].who.clone(),
            stage.parts[0].state,
            stage.parts[0].said.clone(),
        )
    };
    let who = "host: system (target host), home (target host)".to_owned();
    let before = asked(&ids[1], &wants(&earlier));
    assert_eq!(
        deployed(&before),
        (
            who.clone(),
            State::Waiting,
            format!("still wants {}, by configuration at {}", &ids[0][..12], &earlier[..12])
        )
    );
    let refs = || run_in(&checkout, "git", &["for-each-ref"]);
    let had = refs();
    let after = asked(&ids[1], &wants(&later));
    let runs = format!("runs it, by configuration at {}", &later[..12]);
    assert_eq!(deployed(&after), (who.clone(), State::Done, runs.clone()));
    assert_eq!(refs(), had, "only objects were fetched");
    // The earlier commit stands done by the later one.
    assert_eq!(deployed(&asked(&ids[0], &wants(&later))).1, State::Done);
    // What a wait says between the two looks is what changed.
    let news = moved(&before, &after);
    assert!(
        news.iter().any(|line| line.contains(&runs)) && !news.contains(&said(&after)[0]),
        "{news:?}"
    );

    // A commit the channel passed over for a later one is published by it. One the channel's
    // is not before will never be named, which is held and not a wait: here the branch was
    // rewritten after the channel moved.
    let published = |commit: &str| {
        let found = asked(commit, &[]);
        let stage = found.stages.iter().find(|stage| stage.stage == "published").unwrap();
        (stage.state, stage.said.clone())
    };
    let passed = published(&all[1]);
    assert!(
        passed.0 == State::Done && passed.1.contains(&format!("a later commit, {}", &ids[1][..12])),
        "{passed:?}"
    );
    let mut rewriting = identity.to_vec();
    let tree = format!("{}^{{tree}}", ids[1]);
    rewriting.extend(["commit-tree", &tree, "-m", "two again", "-p", &all[0]]);
    let rewritten = run_in(&ours, "git", &rewriting).trim().to_owned();
    let refused = published(&rewritten);
    assert!(
        refused.0 == State::Held && refused.1.contains("only moves forward"),
        "{refused:?}"
    );

    // A commit no repository here has, all of them asked: seen, and nothing known of it.
    let nowhere = "1".repeat(40);
    let unknown = deployed_parts(&asked(&ids[1], &wants(&nowhere)));
    assert!(
        unknown.iter().all(|part| part.state == State::NotSeen)
            && unknown.iter().any(|part| part
                .said
                .contains("no repository here has the commit wanted by system, home")),
        "{unknown:?}"
    );
    // The same when the repository cannot be asked: that is no answer about the change,
    // which is not said to be done, and a wait looks again.
    run_in(
        &checkout,
        "git",
        &["remote", "set-url", "origin", "/nonexistent/upstream"],
    );
    let unread = asked(&ids[1], &wants(&nowhere));
    assert!(
        deployed_parts(&unread)
            .iter()
            .any(|part| part.state == State::Unread && part.said.contains("could not be fetched")),
        "{unread:?}"
    );
    let lost = asked(&ids[1], &[("host".to_owned(), Err("no route to it".to_owned()))]);
    assert_eq!(deployed(&lost).1, State::Unread);
    for found in [&unread, &lost] {
        // The gate's part has no record here, so the change waits there first; alone, the
        // stage says it could not look.
        let stage = found.stages.iter().find(|stage| stage.stage == "deployed").unwrap();
        assert!(stage.state == State::Unread && stage.state.unsettled(), "{stage:?}");
    }
}

/// The records behind an admitted commit are read together afterwards: the admission names
/// the pass each check rests on, the pass is read under that key with what was seen of it
/// since, and the channel's move that named the commit is found, wherever the channel is
/// now, with whether a pinned key signed it. A pass that last failed, or is gone, or a
/// commit no move names, breaks the chain and is said. And Lean judges each chain as this
/// does: the model the theorems are about is the one the command reads by.
#[test]
fn the_records_behind_an_admitted_commit_are_read_as_one_chain() {
    use crate::evidence::{Chain, Options as Asked, complete, gaps, gather, lean_term};
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let ids = commits(repo.path(), &["one", "two"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = provable_judgement::declared::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    nix.targets.borrow_mut().insert(
        "main".into(),
        Target {
            checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: offers_tool(&[&public]),
            ..Default::default()
        },
    );
    let gated = |commit: &str| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        gate(
            &nix,
            &GateOptions {
                commit: Some(commit.to_owned()),
                cache: crate::binary_cache::CacheOverride {
                    routes: provable_trust::Routes::parse(&format!("this-machine={}", key.display())).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                ..plain_gate_options(repo.path(), state.path())
            },
        )
        .unwrap()
    };
    let chain = |commit: &str| {
        gather(&Asked {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            commit: Some(commit.to_owned()),
            shared: false,
        })
    };
    // Each chain judged here, for Lean to judge too.
    let mut judged: Vec<Chain> = vec![];
    let mut keep = |chain: &Chain| judged.push(chain.clone());

    // Nothing judged the commit yet: there is no chain to read, and the way to one is said.
    let none = chain(&ids[0]).unwrap_err();
    assert!(
        none.contains("no admission") && none.contains("provable admit --only-judge main --rev"),
        "{none}"
    );

    // Refused, for want of a pass: the chain is of that refusal, and not complete.
    assert!(!gated(&ids[0]).admission.admitted);
    let refused = chain(&ids[0]).unwrap();
    assert!(!complete(&refused) && !refused.admitted, "{refused:#?}");
    assert!(
        gaps(&refused)
            .iter()
            .any(|gap| gap.contains("check test-system/unit is not met"))
    );
    keep(&refused);

    // The check passes and the gate admits: every link is there.
    let checked = check(&nix, &plain_options(state.path())).unwrap();
    assert!(checked.all_passed());
    let report = gated(&ids[0]);
    assert!(
        report.admission.admitted && matches!(report.channel, Some(Ok(_))),
        "{report:#?}"
    );
    let whole = chain(&ids[0]).unwrap();
    assert!(complete(&whole) && gaps(&whole).is_empty(), "{whole:#?}");
    // For a program the same chain is one document, judged the same way.
    let said = crate::evidence::json(&whole);
    assert_eq!(
        (&said["schema"], &said["complete"], &said["gaps"]),
        (&"provable.evidence.v1".into(), &true.into(), &serde_json::json!([]))
    );
    assert_eq!(said["chain"]["commit"], ids[0].as_str());
    assert_eq!(said["chain"]["channel"]["signed_by"], serde_json::json!([public]));
    let requirement = &said["chain"]["requirements"][0];
    assert_eq!(
        (&requirement["met"], &requirement["pass"]["named"].is_string()),
        (&true.into(), &true)
    );
    let refused_said = crate::evidence::json(&refused);
    assert_eq!(refused_said["complete"], false);
    assert!(
        refused_said["gaps"].as_array().is_some_and(|gaps| !gaps.is_empty()),
        "{refused_said}"
    );
    assert_eq!(
        whole.admission,
        report.record.to_string(),
        "the newest that admitted it"
    );
    // An admission of every version since v4, the first to name its passes, is read as this
    // one is: they differ by what they may lack.
    let written = state.path().join(&whole.admission);
    let now = fs::read_to_string(&written).unwrap();
    let schema = |version: u32| format!("provable.admission.v{version}");
    let newest: u32 = <provable_judgement::Admission as provable_records::Schema>::SCHEMA
        .trim_start_matches("provable.admission.v")
        .parse()
        .unwrap();
    for version in 4..newest {
        let earlier = now.replace(&schema(newest), &schema(version));
        assert_ne!(earlier, now);
        fs::remove_file(&written).unwrap();
        fs::write(&written, earlier).unwrap();
        let read = chain(&ids[0]).unwrap();
        assert!(
            complete(&read) && read.admission == whole.admission,
            "v{version}: {read:#?}"
        );
    }
    fs::write(&written, &now).unwrap();
    assert_eq!(
        (&whole.admission_target, &whole.admission_commit),
        (&"main".to_owned(), &ids[0])
    );
    let unit = whole
        .requirements
        .iter()
        .find(|r| r.name == "check test-system/unit")
        .unwrap();
    let link = unit.pass.clone().unwrap();
    assert_eq!(
        link.held.as_ref(),
        Some(&link.named),
        "the record is under the key the admission names"
    );
    assert!(
        link.confined.is_some() && link.signed_by.is_none() && link.runs == 0,
        "{link:?}"
    );
    assert!(
        whole
            .requirements
            .iter()
            .any(|r| r.name == "build test-system/tool" && r.pass.is_none())
    );
    let named = whole.channel.clone().unwrap();
    assert!(named.names == ids[0] && named.signed, "{named:?}");
    keep(&whole);

    // The pass runs again and fails: the newest observation decides, and the chain breaks
    // though no record of it changed. It passes again: whole, with the failure counted.
    let again = |run: &str, agreed: bool| {
        let name = provable_records::Name::new(format!("rechecks/{}/{run}.json", link.named)).unwrap();
        let observed = provable_judgement::Recheck {
            key: link.named.clone(),
            check: "unit".into(),
            pass_run: link.run.clone().unwrap(),
            run: run.into(),
            state: if agreed { "Succeeded" } else { "Failed" }.into(),
            agreed,
            outputs_agreed: None,
            observed: None,
            system_version: None,
        };
        provable_records::create(&DirectoryStore::new(state.path()), &name, &observed).unwrap();
    };
    again("20300101T000000000Z-1", false);
    let failed = chain(&ids[0]).unwrap();
    assert!(!complete(&failed), "{failed:#?}");
    assert!(
        gaps(&failed)
            .iter()
            .any(|gap| gap.contains("failed the last time it ran again")),
        "{:?}",
        gaps(&failed)
    );
    keep(&failed);
    again("20300101T000000000Z-2", true);
    let passed = chain(&ids[0]).unwrap();
    let seen = passed.requirements.iter().find_map(|r| r.pass.clone()).unwrap();
    assert!(
        complete(&passed) && (seen.runs, seen.failed, seen.newest_failed) == (2, 1, false),
        "{seen:?}"
    );
    keep(&passed);

    // The channel moves on to the next commit: the first commit's chain is still whole, by
    // the move that named it, and the second has its own.
    assert!(gated(&ids[1]).admission.admitted);
    let earlier = chain(&ids[0]).unwrap();
    let later = chain(&ids[1]).unwrap();
    assert!(complete(&earlier) && complete(&later), "{earlier:#?} {later:#?}");
    assert_ne!(earlier.channel.as_ref().unwrap().at, later.channel.as_ref().unwrap().at);
    keep(&later);

    // A key the target does not pin signed nothing: the same move, judged by another key.
    let (_, other_public) = ssh_key(keys.path(), "other");
    let by_other = provable_observation::channel::named(repo.path(), "main", &ids[0], &[other_public])
        .unwrap()
        .unwrap();
    assert!(by_other.names == ids[0] && !by_other.signed, "{by_other:?}");
    // And a commit no move named is said to be so, with what the channel names now.
    let unnamed = provable_observation::channel::named(
        repo.path(),
        "main",
        "0000000000000000000000000000000000000000",
        &[public],
    )
    .unwrap()
    .unwrap();
    assert!(unnamed.names == ids[1] && !unnamed.signed, "{unnamed:?}");

    // The pass record goes: the admission still names it, and nothing stands behind that.
    fs::remove_file(state.path().join(format!("passes/{}.json", link.named))).unwrap();
    let gone = chain(&ids[0]).unwrap();
    assert!(!complete(&gone), "{gone:#?}");
    assert!(
        gaps(&gone)
            .iter()
            .any(|gap| gap.contains("is not among this machine's records")),
        "{:?}",
        gaps(&gone)
    );
    keep(&gone);

    // What records here did not show, made by hand from the whole chain: each way a link
    // can fail to hold, and each way it holds.
    let with = |change: &dyn Fn(&mut Chain)| {
        let mut changed = whole.clone();
        change(&mut changed);
        changed
    };
    let pass_of = |chain: &mut Chain, change: &dyn Fn(&mut crate::evidence::PassLink)| {
        change(chain.requirements.iter_mut().find_map(|r| r.pass.as_mut()).unwrap())
    };
    let made: Vec<(Chain, bool)> = vec![
        (with(&|c| c.admission_commit = ids[1].clone()), false),
        (with(&|c| c.admission_target = "other".into()), false),
        (with(&|c| c.channel.as_mut().unwrap().signed = false), false),
        (with(&|c| c.channel.as_mut().unwrap().names = ids[1].clone()), false),
        (with(&|c| c.channel = None), true),
        (with(&|c| pass_of(c, &|p| p.held = Some("another".into()))), false),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("inherited".into()))
            }),
            false,
        ),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("none".into()))
            }),
            false,
        ),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("provable".into()))
            }),
            true,
        ),
        // A host check's pass says nothing of confinement.
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = None)
            }),
            true,
        ),
        // Unconfined, where the target does not ask.
        (with(&|c| pass_of(c, &|p| p.confined = Some("none".into()))), true),
        // Another machine's, taken signed; and one nothing vouches for.
        (
            with(&|c| {
                pass_of(c, &|p| {
                    p.held = None;
                    p.confined = None;
                    p.signed_by = Some("mldsa65 \"quoted\\key".into())
                })
            }),
            true,
        ),
        (with(&|c| pass_of(c, &|p| p.held = None)), false),
    ];
    for (chain, expected) in &made {
        assert_eq!(complete(chain), *expected, "{chain:#?}");
        assert_eq!(gaps(chain).is_empty(), *expected, "{:?} {chain:#?}", gaps(chain));
        judged.push(chain.clone());
    }
    for chain in &judged {
        assert_eq!(complete(chain), gaps(chain).is_empty(), "{chain:#?}");
    }

    // Lean judges every one of them by `Chain.complete`, and each file's statement is what
    // this judged: the file checks only where the two agree.
    let proofs = tempfile::tempdir().unwrap();
    let model = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../proofs/evidence.lean");
    fs::copy(&model, proofs.path().join("evidence.lean")).unwrap_or_else(|e| panic!("{}: {e}", model.display()));
    let mut chains = String::from("import evidence\nopen Provable\n\n");
    for (index, chain) in judged.iter().enumerate() {
        chains.push_str(&lean_term(chain, &format!("chain_{index}")));
        chains.push('\n');
    }
    fs::write(proofs.path().join("chains.lean"), &chains).unwrap();
    let lean = |args: &[&str]| {
        let output = std::process::Command::new("lean")
            .args(args)
            .current_dir(proofs.path())
            .env("LEAN_PATH", proofs.path())
            .output()
            .expect("lean, which the flake's shell has");
        assert!(
            output.status.success(),
            "lean {args:?}: {}{}\n{chains}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    lean(&["-o", "evidence.olean", "evidence.lean"]);
    lean(&["chains.lean"]);
    // And a statement that is not so does not check: the file is no formality.
    let wrong = chains.replacen("chain_0.complete = false", "chain_0.complete = true", 1);
    assert_ne!(wrong, chains);
    fs::write(proofs.path().join("wrong.lean"), wrong).unwrap();
    let refused = std::process::Command::new("lean")
        .arg("wrong.lean")
        .current_dir(proofs.path())
        .env("LEAN_PATH", proofs.path())
        .output()
        .unwrap();
    assert!(!refused.status.success());
}
