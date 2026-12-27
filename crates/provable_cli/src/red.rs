//! Red: a fix's test, as the fix has it, run against the parent's code (docs/design.md, A
//! change says what it is).
//!
//! A `fix` claims that a rule was broken and now holds, and names the test that states it.
//! Green is the test passing at the commit, which the gate reads from the passes. Red is the
//! same test failing before the fix, and the parent's passes rarely show it: the test is
//! usually new with the fix, or changed by it. So red is observed by running it: the
//! parent's tree with the commit's versions of the files the check declares as its tests
//! (`testFiles`), checked out apart, and of the check only the named tests where it says how
//! to be told which (`selectTests`).
//!
//! The run is a check like any other, kept in a state folder of its own
//! (`red/<commit>/state`), so it is never read as how the branch's checks ended and none of
//! its passes stands for a check of the branch. What it found is recorded beside it
//! (`red/<commit>/<run>.json`), and the gate's judgement of the claim reads that. Where red
//! cannot be observed, the record says what about the repository's shape keeps it from
//! being observed, so that a change to that shape is the way to an answer.

use crate::cache::CacheConfig;
use crate::check::{Options, check};
use crate::nix::Nix;
use crate::report::Report;
use provable_observation::observer::Asked;
use provable_records::{DirectoryStore, Name, Schema, files};
use provable_supervise::git::{Checkout, given};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// What a red run found: written once, never changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedRecord {
    pub commit: String,
    pub parent: String,
    /// The commit made of the parent's tree and the commit's test files, which was run:
    /// held by no ref, so Git collects it once the record is all that names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    /// The test files taken from the commit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken: Vec<String>,
    /// The Rust files whose test modules were taken from the commit into the parent's
    /// version of them (`crate::inline_tests`): tests written beside their code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spliced: Vec<String>,
    /// The run, in `red/<commit>/state`, when one was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// Each named test and how it ended against the parent's code: none when it did not run.
    pub tests: Vec<RedTest>,
    /// Why, in a line: what was found, or what keeps red from being observed and what change
    /// to the repository would let it be.
    pub said: String,
}

impl Schema for RedRecord {
    const SCHEMA: &'static str = "provable.red.v2";
    /// `v1` took whole test files only, and had no `spliced`.
    const BEFORE: &'static [&'static str] = &["provable.red.v1"];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedTest {
    /// As the claim names it.
    pub test: String,
    /// The check that ran it at the commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub outcome: Option<String>,
}

pub struct RedOptions {
    pub flake: PathBuf,
    pub state: PathBuf,
    pub target: String,
    pub cache: CacheConfig,
    pub interrupted: Arc<AtomicBool>,
    pub jobs: usize,
    /// Who watches its run (see `check::Options::observer`).
    pub observer: Option<Asked>,
}

/// The newest red record of `commit` in `state`.
pub fn newest(state: &Path, commit: &str) -> Option<RedRecord> {
    files::newest(&state.join("red").join(commit))
}

/// Run red for `commit`, an admitted commit that claims a fix whose named tests the
/// parent's passes did not see fail. Returns what was recorded, or none when there is
/// nothing to observe (no fix, no test named, no parent).
pub fn red(nix: &dyn Nix, options: &RedOptions, commit: &str) -> Result<Option<RedRecord>, String> {
    let repository = &options.flake;
    let message = provable_supervise::git::message(repository, commit)?;
    let claims = provable_steps::claims::claims(&message);
    if !claims.changes.iter().any(|kind| kind == "fix") || claims.tests.is_empty() {
        return Ok(None);
    }
    let Some(parent) = provable_supervise::git::tip(repository, &format!("{commit}^")) else {
        return Ok(None);
    };
    let run = provable_steps::runs::run_id(std::time::SystemTime::now());
    let red = Red {
        nix,
        options,
        commit,
        parent: parent.trim(),
        run: &run,
        tests: &claims.tests,
    };
    // Which check ran each named test at the commit.
    let held = crate::claims::holders(&options.state, &options.target, commit, &claims.tests);
    let mut checks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, check) in &held {
        checks.entry(check.clone()).or_default().push(name.clone());
    }
    let written = match checks.iter().collect::<Vec<_>>()[..] {
        [] => red.not_run(
            None,
            format!(
                "{} did not run at the commit in a check whose tests say how each ended, so there is nothing to run against the parent's code",
                claims.tests.join(", ")
            ),
        ),
        [(check_name, names)] => red.observe(check_name, names)?,
        _ => red.not_run(
            None,
            format!(
                "the named tests ran in {} checks ({}); red runs one: name tests of one check, or make one claim per check",
                checks.len(),
                checks.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        ),
    };
    let store = DirectoryStore::new(&options.state);
    let name = Name::new(format!("red/{commit}/{run}.json")).map_err(|e| e.to_string())?;
    provable_records::create(&store, &name, &written).map_err(|e| format!("{name}: {e}"))?;
    Ok(Some(written))
}

/// One run of red: the commit's named `tests` against the code of its `parent`.
struct Red<'a> {
    nix: &'a dyn Nix,
    options: &'a RedOptions,
    commit: &'a str,
    parent: &'a str,
    run: &'a str,
    tests: &'a [String],
}

impl Red<'_> {
    /// The record when none of the named tests ran, in `check` when one is known, and why.
    fn not_run(&self, check: Option<&str>, said: String) -> RedRecord {
        let not_run = |test: &String| RedTest {
            test: test.clone(),
            check: check.map(str::to_owned),
            outcome: None,
        };
        RedRecord {
            commit: self.commit.to_owned(),
            parent: self.parent.to_owned(),
            tree: None,
            taken: vec![],
            spliced: vec![],
            run: None,
            tests: self.tests.iter().map(not_run).collect(),
            said,
        }
    }

    fn observe(&self, check_name: &str, names: &[String]) -> Result<RedRecord, String> {
        let options = self.options;
        // The check as the commit declares it: its test files and how it is told which to run.
        let resolved = self.nix.resolve(&options.flake)?;
        let at_commit = crate::nix::at_commit(&resolved.reference, self.commit);
        let specs = self.nix.checks_at(&at_commit, &self.nix.system()?)?;
        let family = check_name.split('.').next().unwrap_or(check_name);
        let named = |name: &str| specs.iter().find(|spec| spec.name == name);
        let Some(spec) = named(check_name).or_else(|| named(family)) else {
            let said = format!("the commit declares no check {check_name}");
            return Ok(self.not_run(Some(check_name), said));
        };
        // The commit's changes to its test files, onto the parent's tree.
        let taken = match spec.test_files.is_empty() {
            true => vec![],
            false => self.changed(&spec.test_files)?,
        };
        let folder = options.state.join("red").join(self.commit);
        fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let spliced = self.spliced(&folder, &taken)?;
        if taken.is_empty() && spliced.is_empty() {
            let said = match spec.test_files.is_empty() {
                true => format!(
                    "check {} declares no testFiles, and the fix changed no test module of a Rust file, so its tests cannot be told from its code: declare them to have red observed",
                    spec.name
                ),
                false => format!(
                    "the fix changed none of {}'s test files ({}) and no test module of a Rust file: its test is the parent's own, as the parent's passes ran it, or lives in a file declared as code",
                    spec.name,
                    spec.test_files.join(", ")
                ),
            };
            return Ok(self.not_run(Some(check_name), said));
        }
        let tree = self.tree(&folder, &taken, &spliced)?;
        // Checked out apart, and removed whatever happens. One place for every red run of the
        // repository: a check's kept cache slot is named by the checkout it runs from, so each
        // red run warms the next and they hold one slot between them.
        let checkout = Checkout::new(&options.flake, options.state.join("red").join("checkout"), &tree)?;
        let ran = check(
            self.nix,
            &Options {
                flake: checkout.folder.clone(),
                state: folder.join("state"),
                only: vec![check_name.to_owned()],
                cache: options.cache.clone(),
                interrupted: options.interrupted.clone(),
                recheck: false,
                jobs: options.jobs,
                observer: options.observer.clone(),
                select: BTreeMap::from([(check_name.to_owned(), names.to_vec())]),
                // The checkout is of the parent's code, so its working tree is that commit.
                of: Default::default(),
            },
        );
        drop(checkout);
        let report = ran?;
        let tests = self.ended(&report, check_name, names);
        let mut said = said(&tests, &report, check_name);
        if spec.select_tests.is_none() && tests.iter().any(|test| test.outcome.is_some()) {
            said.push_str(&format!(
                "; {} declares no selectTests, so all its tests ran: declare it to run only the named ones",
                spec.name
            ));
        }
        Ok(RedRecord {
            tree: Some(tree),
            taken,
            spliced: spliced.into_iter().map(|(file, _)| file).collect(),
            run: Some(report.run),
            tests,
            ..self.not_run(None, said)
        })
    }

    /// The files that match `patterns` and that the commit changed.
    fn changed(&self, patterns: &[String]) -> Result<Vec<String>, String> {
        let globbed: Vec<String> = patterns.iter().map(|p| format!(":(glob){p}")).collect();
        let mut words = vec!["diff", "--name-only", self.parent, self.commit, "--"];
        words.extend(globbed.iter().map(String::as_str));
        let listed = given(&self.options.flake, &[], &words)?;
        Ok(listed.lines().filter(|f| !f.is_empty()).map(str::to_owned).collect())
    }

    /// The commit's test modules of each Rust file it changed that is not among `taken`, put
    /// into the parent's version of the file: tests written beside their code. Each file, and
    /// the Git blob of what was made of it. A file the parent did not have is all new code,
    /// and is not taken.
    fn spliced(&self, folder: &Path, taken: &[String]) -> Result<Vec<(String, String)>, String> {
        let repository = &self.options.flake;
        let at = |commit: &str, file: &str| given(repository, &[], &["show", &format!("{commit}:{file}")]);
        let mut spliced = vec![];
        for file in self.changed(&["**/*.rs".to_owned()])? {
            if taken.contains(&file) {
                continue;
            }
            let (Ok(before), Ok(after)) = (at(self.parent, &file), at(self.commit, &file)) else {
                continue;
            };
            let Some(text) = crate::inline_tests::splice(&before, &after) else {
                continue;
            };
            let written = folder.join(format!("{}.spliced", self.run));
            fs::write(&written, text).map_err(|e| format!("{}: {e}", written.display()))?;
            let path = written.display().to_string();
            let blob = given(repository, &[], &["hash-object", "-w", "--", &path]);
            let _ = fs::remove_file(&written);
            spliced.push((file, blob?.trim().to_owned()));
        }
        Ok(spliced)
    }

    /// The commit red is run at: the parent's tree with the files `taken` from the commit and
    /// the `spliced` ones.
    fn tree(&self, folder: &Path, taken: &[String], spliced: &[(String, String)]) -> Result<String, String> {
        let repository = &self.options.flake;
        let index = folder.join(format!("{}.index", self.run));
        let with_index = [("GIT_INDEX_FILE", index.as_os_str())];
        let in_index = |words: &[&str]| given(repository, &with_index, words);
        let put = |mode: &str, blob: &str, file: &str| {
            in_index(&["update-index", "--add", "--cacheinfo", &format!("{mode},{blob},{file}")])
        };
        let made = (|| -> Result<String, String> {
            in_index(&["read-tree", self.parent])?;
            for (file, blob) in spliced {
                let listed = given(repository, &[], &["ls-tree", self.parent, "--", file])?;
                put(listed.split_whitespace().next().unwrap_or("100644"), blob, file)?;
            }
            for file in taken {
                let listed = given(repository, &[], &["ls-tree", self.commit, "--", file])?;
                match listed.split_whitespace().collect::<Vec<_>>()[..] {
                    [mode, _, blob, ..] => put(mode, blob, file)?,
                    _ => in_index(&["update-index", "--force-remove", "--", file])?,
                };
            }
            in_index(&["write-tree"])
        })();
        let _ = fs::remove_file(&index);
        let message = format!("provable red of {}: the parent's code with its tests", self.commit);
        // provable's, whoever runs it (who may have no Git identity, as under a check's
        // confinement), at a fixed time: the same tree and parent make the same commit.
        let made_by: [(&str, &std::ffi::OsStr); 6] = [
            ("GIT_AUTHOR_NAME", "provable".as_ref()),
            ("GIT_AUTHOR_EMAIL", "red@provable.invalid".as_ref()),
            ("GIT_AUTHOR_DATE", "@0 +0000".as_ref()),
            ("GIT_COMMITTER_NAME", "provable".as_ref()),
            ("GIT_COMMITTER_EMAIL", "red@provable.invalid".as_ref()),
            ("GIT_COMMITTER_DATE", "@0 +0000".as_ref()),
        ];
        let tree = made?;
        let words = ["commit-tree", tree.trim(), "-p", self.parent, "-m", &message];
        Ok(given(repository, &made_by, &words)?.trim().to_owned())
    }

    /// How each named test ended, from the step's events.
    fn ended(&self, report: &Report, check_name: &str, names: &[String]) -> Vec<RedTest> {
        let events = report.run_dir.join("events").join(format!("{check_name}.jsonl"));
        let ended = crate::events::outcomes(&fs::read_to_string(events).unwrap_or_default());
        let is = |name: &String, test: &String| {
            names.contains(name)
                && (name == test || name.ends_with(&format!("::{test}")) || name.ends_with(&format!("${test}")))
        };
        let of = |test: &String| RedTest {
            test: test.clone(),
            check: Some(check_name.to_owned()),
            outcome: ended
                .iter()
                .find(|(name, _)| is(name, test))
                .map(|(_, outcome)| outcome.clone()),
        };
        self.tests.iter().map(of).collect()
    }
}

/// What the run against the parent's code showed.
fn said(tests: &[RedTest], report: &Report, check_name: &str) -> String {
    let ended = |test: &RedTest, passed: bool| test.outcome.as_deref().is_some_and(|o| (o == "passed") == passed);
    let failed: Vec<&str> = tests
        .iter()
        .filter(|test| ended(test, false))
        .map(|test| test.test.as_str())
        .collect();
    match () {
        () if !failed.is_empty() => format!("against the parent's code {} did not pass", failed.join(", ")),
        () if tests.iter().any(|test| ended(test, true)) => "against the parent's code the named tests passed".into(),
        () if report.outcomes.iter().any(|o| !o.record.state.is_success()) => format!(
            "{check_name} failed against the parent's code before its tests ran: the test needs what the fix added; a test that states the rule through what the parent already had shows red"
        ),
        () => format!("{check_name} ran against the parent's code and its events named none of the tests"),
    }
}
