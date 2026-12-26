//! Checks given a folder in place of what another check would have made (`crate::inputs`).

use super::*;
use crate::check::check_given;
use crate::inputs::Given;
use crate::report::Report;
use crate::status::status;
use std::collections::BTreeMap;

/// A checkout whose check `score` reads what `record` makes, `report` what `score` makes,
/// and whose family `each_score` has a member for each item of what `record` makes.
struct Checkout {
    all: tempfile::TempDir,
    nix: FakeNix,
}

impl Checkout {
    /// `record` runs `recording`.
    fn new(recording: &[&str]) -> Checkout {
        let all = tempfile::tempdir().unwrap();
        let store = all.path().join("store");
        fs::create_dir(&store).unwrap();
        let data = store.join("data");
        fs::create_dir(&data).unwrap();
        fs::write(data.join("a.txt"), "x\n").unwrap();
        let record = acts(&store, "record", recording);
        let score = acts(
            &store,
            "score",
            &[
                "take line $RECORDING/day.txt",
                "write $OUT/score.txt $line",
                "say scored $line",
            ],
        );
        let item = acts(&store, "item", &["say an item"]);
        let report = acts(&store, "report", &["take line $SCORES/score.txt", "say reported $line"]);
        let reads: BTreeMap<String, String> = [("RECORDING".to_owned(), "record".to_owned())].into();
        let specs = vec![
            Spec {
                outputs: Some("OUT".into()),
                ..spec("record", &record, &data)
            },
            Spec {
                outputs: Some("OUT".into()),
                consumes: reads.clone(),
                ..spec("score", &score, &data)
            },
            Spec {
                each: reads,
                ..spec("each_score", &item, &data)
            },
            Spec {
                consumes: [("SCORES".to_owned(), "score".to_owned())].into(),
                ..spec("report", &report, &data)
            },
        ];
        Checkout {
            nix: FakeNix::new(&store, specs),
            all,
        }
    }

    fn state(&self) -> PathBuf {
        self.all.path().join("project/.provable")
    }

    /// A folder that holds a recording of one day.
    fn recording(&self, name: &str, day: &str) -> PathBuf {
        let folder = self.all.path().join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("day.txt"), format!("{day}\n")).unwrap();
        folder
    }

    fn options(&self, only: &[&str]) -> Options {
        Options {
            flake: self.all.path().join("project"),
            state: self.state(),
            only: only.iter().map(|name| (*name).to_owned()).collect(),
            cache: CacheConfig {
                root: self.all.path().join("cache"),
                budget: Some(1 << 30),
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        }
    }

    fn given(&self, only: &[&str], variable: &str, folder: &Path) -> Result<Report, String> {
        let given: Given = [(variable.to_owned(), folder.to_path_buf())].into();
        check_given(&self.nix, &self.options(only), &given, None)
    }
}

fn outputs(report: &Report, at: usize) -> PathBuf {
    let path = &report.outcomes[at].record.output["outputs"]["path"];
    path.as_str().unwrap().into()
}

/// What is given has the key of the same bytes made by the check it stands in for, whichever
/// folder it is in: the pass the commit's own run made is reused. That check does not run.
#[test]
fn what_is_given_is_known_by_its_content() {
    let here = Checkout::new(&["write $OUT/day.txt monday"]);
    let own = check(&here.nix, &here.options(&["score"])).unwrap();
    let same = here.given(&["score"], "RECORDING", &here.recording("same", "monday"));
    let same = same.unwrap();
    assert_eq!(states(&same), [("score".into(), State::Reused)]);
    assert_eq!(same.outcomes[0].record.key, own.outcomes[1].record.key);

    // Another day's runs, on a machine that could not have recorded it too.
    let away = Checkout::new(&["exit 1"]);
    let tuesday = away.recording("tuesday", "tuesday");
    let first = away.given(&["score"], "RECORDING", &tuesday).unwrap();
    assert_eq!(states(&first), [("score".into(), State::Succeeded)]);
    let scored = fs::read_to_string(outputs(&first, 0).join("score.txt")).unwrap();
    assert_eq!(scored.trim(), "tuesday");
    // The record says which folder, and names no step that made it.
    let read = &first.outcomes[0].record.output["consumes"]["RECORDING"];
    assert_eq!(read["given"], tuesday.canonicalize().unwrap().to_str().unwrap());
    assert_eq!((&read["check"], read.get("step")), (&"record".into(), None));
    let again = away.given(&["score"], "RECORDING", &away.recording("copy", "tuesday"));
    assert_eq!(states(&again.unwrap()), [("score".into(), State::Reused)]);

    // What it made is made again when the store has lost it.
    fs::remove_dir_all(outputs(&first, 0)).unwrap();
    let remade = away.given(&["score"], "RECORDING", &tuesday).unwrap();
    assert_eq!(states(&remade), [("score".into(), State::Succeeded)]);
    assert!(outputs(&remade, 0).exists());
}

/// A run given something is no run of what the commit names: how the commit's checks last
/// ended is as it was, and what they made is still held.
#[test]
fn a_run_given_something_says_nothing_of_the_commits_checks() {
    let here = Checkout::new(&["write $OUT/day.txt monday"]);
    let own = check(&here.nix, &here.options(&["score"])).unwrap();
    let stands = || {
        let folder = here.all.path().join("project");
        let mut status = serde_json::to_value(status(&[folder], None, 0)).unwrap();
        status["repositories"][0]["checks"].take()
    };
    let before = stands();
    assert!(before.as_array().is_some_and(|checks| !checks.is_empty()), "{before}");

    let empty = here.all.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let failed = here.given(&["score"], "RECORDING", &empty).unwrap();
    assert_eq!(states(&failed), [("score".into(), State::Failed)]);
    let other = here.given(&["score"], "RECORDING", &here.recording("other", "friday"));
    assert_eq!(states(&other.unwrap()), [("score".into(), State::Succeeded)]);
    assert_eq!(stands(), before);
    assert_eq!(provable_steps::runs::newest(&here.state()).unwrap().len(), 1);
    assert!(
        failed
            .run_dir
            .starts_with(here.state().join("given").canonicalize().unwrap())
    );

    collect(&here.all.path().join("store"), &here.all.path().join("cache"));
    assert!(outputs(&own, 0).exists() && outputs(&own, 1).exists());
}

/// A family has a member for each item of what is given.
#[test]
fn a_family_is_made_of_what_is_given() {
    let here = Checkout::new(&["write $OUT/day.txt monday"]);
    let week = here.recording("week", "monday");
    fs::write(week.join("next.txt"), "tuesday\n").unwrap();
    let ran = here.given(&["each_score"], "RECORDING", &week).unwrap();
    assert_eq!(
        states(&ran),
        [
            ("each_score.day.txt".into(), State::Succeeded),
            ("each_score.next.txt".into(), State::Succeeded)
        ]
    );
    let item = &ran.outcomes[0].record.output["item"];
    assert_eq!(item["given"], week.canonicalize().unwrap().to_str().unwrap());
}

/// What could not be read by any check named, or would be read in place of one that is named
/// too, is refused before anything runs.
#[test]
fn what_no_check_named_would_read_is_refused() {
    let here = Checkout::new(&["write $OUT/day.txt monday"]);
    let day = here.recording("day", "monday");
    let file = day.join("day.txt");
    let nowhere = here.all.path().join("nowhere");
    for (only, variable, folder, why) in [
        (
            &["score"][..],
            "OTHER",
            &day,
            "no check of the run reads another's outputs by OTHER",
        ),
        (
            &["record"],
            "RECORDING",
            &day,
            "no check of the run reads another's outputs by RECORDING",
        ),
        (&[], "RECORDING", &day, "name the checks that read it"),
        (&["score", "record"], "RECORDING", &day, "record, which is named too"),
        (&["scores"], "RECORDING", &day, "no check named [\"scores\"]"),
        (&["score"], "RECORDING", &file, "is not a folder"),
        (&["score"], "RECORDING", &nowhere, "nowhere"),
    ] {
        let refused = here.given(only, variable, folder).unwrap_err();
        assert!(refused.contains(why), "{only:?} {variable}: {refused}");
    }
    for typed in ["RECORDING", "=day", "RECORDING="] {
        assert!(crate::inputs::read(&[typed.to_owned()]).is_err(), "{typed}");
    }
    let twice = ["RECORDING=a".to_owned(), "RECORDING=b".to_owned()];
    assert!(crate::inputs::read(&twice).unwrap_err().contains("given twice"));
}

/// What a line of checks begins with is given to its last: those between run on it, each
/// reading what the one before it made of it.
#[test]
fn what_a_pipeline_begins_with_is_given_to_its_last_check() {
    let here = Checkout::new(&["exit 1"]);
    let day = here.recording("day", "tuesday");
    let ran = here.given(&["report"], "RECORDING", &day).unwrap();
    assert_eq!(
        states(&ran),
        [("score".into(), State::Succeeded), ("report".into(), State::Succeeded)]
    );
    let log = fs::read_to_string(ran.run_dir.join("logs/report.log")).unwrap();
    assert!(log.contains("reported tuesday"), "{log}");
    let again = here.given(&["report"], "RECORDING", &day).unwrap();
    assert!(states(&again).iter().all(|(_, state)| *state == State::Reused));

    // Scores that are given are read, and the check that would have made them does not run:
    // then nothing reads a recording.
    let scores = here.all.path().join("scores");
    fs::create_dir(&scores).unwrap();
    fs::write(scores.join("score.txt"), "wednesday\n").unwrap();
    let ran = here.given(&["report"], "SCORES", &scores).unwrap();
    assert_eq!(states(&ran), [("report".into(), State::Succeeded)]);
    let both: Given = [("SCORES".to_owned(), scores), ("RECORDING".to_owned(), day)].into();
    let refused = check_given(&here.nix, &here.options(&["report"]), &both, None).unwrap_err();
    assert!(
        refused.contains("the outputs of record would be read by no check"),
        "{refused}"
    );
}
