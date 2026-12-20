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
use provable_records::{DirectoryStore, Name, Schema};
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
}

/// The newest red record of `commit` in `state`.
pub fn newest(state: &Path, commit: &str) -> Option<RedRecord> {
    let folder = state.join("red").join(commit);
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    let store = DirectoryStore::new(state);
    files.iter().rev().find_map(|file| {
        let name = Name::new(file.strip_prefix(state).ok()?.to_string_lossy().into_owned()).ok()?;
        provable_records::read::<RedRecord>(&store, &name).ok()?
    })
}

/// Run red for `commit`, an admitted commit that claims a fix whose named tests the
/// parent's passes did not see fail. Returns what was recorded, or none when there is
/// nothing to observe (no fix, no test named, no parent).
pub fn red(nix: &dyn Nix, options: &RedOptions, commit: &str) -> Result<Option<RedRecord>, String> {
    let repository = &options.flake;
    let message = git(repository, &[], &["log", "-1", "--format=%B", commit])?;
    let claims = crate::claims::claims(&message);
    if !claims.changes.iter().any(|kind| kind == "fix") || claims.tests.is_empty() {
        return Ok(None);
    }
    let Ok(parent) = git(
        repository,
        &[],
        &["rev-parse", "--verify", "--quiet", &format!("{commit}^")],
    ) else {
        return Ok(None);
    };
    let parent = parent.trim().to_owned();
    let run = crate::check::run_id(std::time::SystemTime::now());
    let record = |tree, taken, run: Option<String>, tests, said: String| RedRecord {
        commit: commit.to_owned(),
        parent: parent.clone(),
        tree,
        taken,
        spliced: vec![],
        run,
        tests,
        said,
    };
    let unrun = |tests: &[String], check: Option<&str>| -> Vec<RedTest> {
        tests
            .iter()
            .map(|test| RedTest {
                test: test.clone(),
                check: check.map(str::to_owned),
                outcome: None,
            })
            .collect()
    };
    // Which check ran each named test at the commit.
    let held = crate::claims::holders(&options.state, &options.target, commit, &claims.tests);
    let mut checks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, check) in &held {
        checks.entry(check.clone()).or_default().push(name.clone());
    }
    let written = match checks.len() {
        0 => record(
            None,
            vec![],
            None,
            unrun(&claims.tests, None),
            format!(
                "{} did not run at the commit in a check whose tests say how each ended, so there is nothing to run against the parent's code",
                claims.tests.join(", ")
            ),
        ),
        1 => {
            let (check_name, names) = checks.into_iter().next().expect("one");
            observe(
                nix,
                options,
                commit,
                &parent,
                &check_name,
                &names,
                &claims.tests,
                &run,
                &record,
                &unrun,
            )?
        }
        _ => record(
            None,
            vec![],
            None,
            unrun(&claims.tests, None),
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

/// Makes a record of `commit` from its tree, the files taken, the run, the tests and what
/// was said.
type Recorder<'a> = &'a dyn Fn(Option<String>, Vec<String>, Option<String>, Vec<RedTest>, String) -> RedRecord;
/// The named tests, none of them run, in a check when one is known.
type Unrun<'a> = &'a dyn Fn(&[String], Option<&str>) -> Vec<RedTest>;

#[allow(clippy::too_many_arguments)]
fn observe(
    nix: &dyn Nix,
    options: &RedOptions,
    commit: &str,
    parent: &str,
    check_name: &str,
    names: &[String],
    tests: &[String],
    run: &str,
    record: Recorder,
    unrun: Unrun,
) -> Result<RedRecord, String> {
    let repository = &options.flake;
    // The check as the commit declares it: its test files and how it is told which to run.
    let resolved = nix.resolve(repository)?;
    let specs = nix.checks_at(&crate::nix::at_commit(&resolved.reference, commit), &nix.system()?)?;
    let family = check_name.split('.').next().unwrap_or(check_name);
    let Some(spec) = specs
        .iter()
        .find(|s| s.name == check_name)
        .or_else(|| specs.iter().find(|s| s.name == family))
    else {
        return Ok(record(
            None,
            vec![],
            None,
            unrun(tests, Some(check_name)),
            format!("the commit declares no check {check_name}"),
        ));
    };
    let changed = |patterns: &[String]| -> Result<Vec<String>, String> {
        let mut pathspecs = vec!["diff", "--name-only", parent, commit, "--"];
        let globbed: Vec<String> = patterns.iter().map(|p| format!(":(glob){p}")).collect();
        pathspecs.extend(globbed.iter().map(String::as_str));
        Ok(git(repository, &[], &pathspecs)?
            .lines()
            .filter(|f| !f.is_empty())
            .map(str::to_owned)
            .collect())
    };
    // The commit's changes to its test files, onto the parent's tree.
    let taken: Vec<String> = match spec.test_files.is_empty() {
        true => vec![],
        false => changed(&spec.test_files)?,
    };
    // And the commit's test modules of each Rust file it changed that is not a test file,
    // into the parent's version of the file: tests written beside their code. A file the
    // parent did not have is all new code, and is not taken.
    let folder = options.state.join("red").join(commit);
    fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut spliced: Vec<(String, String)> = vec![];
    for file in changed(&["**/*.rs".to_owned()])?
        .into_iter()
        .filter(|file| !taken.contains(file))
    {
        let (Ok(before), Ok(after)) = (
            git(repository, &[], &["show", &format!("{parent}:{file}")]),
            git(repository, &[], &["show", &format!("{commit}:{file}")]),
        ) else {
            continue;
        };
        if let Some(text) = crate::inline_tests::splice(&before, &after) {
            let written = folder.join(format!("{run}.spliced"));
            fs::write(&written, text).map_err(|e| format!("{}: {e}", written.display()))?;
            let blob = git(
                repository,
                &[],
                &["hash-object", "-w", "--", &written.display().to_string()],
            );
            let _ = fs::remove_file(&written);
            spliced.push((file, blob?.trim().to_owned()));
        }
    }
    let spliced_files: Vec<String> = spliced.iter().map(|(file, _)| file.clone()).collect();
    let record = |tree, taken, run, tests, said| RedRecord {
        spliced: spliced_files.clone(),
        ..record(tree, taken, run, tests, said)
    };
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
        return Ok(record(None, vec![], None, unrun(tests, Some(check_name)), said));
    }
    let index = folder.join(format!("{run}.index"));
    let with_index = [("GIT_INDEX_FILE", index.as_os_str())];
    let made = (|| -> Result<String, String> {
        git(repository, &with_index, &["read-tree", parent])?;
        for (file, blob) in &spliced {
            let listed = git(repository, &[], &["ls-tree", parent, "--", file])?;
            let mode = listed.split_whitespace().next().unwrap_or("100644").to_owned();
            git(
                repository,
                &with_index,
                &["update-index", "--add", "--cacheinfo", &format!("{mode},{blob},{file}")],
            )?;
        }
        for file in &taken {
            let listed = git(repository, &[], &["ls-tree", commit, "--", file])?;
            match listed.split_whitespace().collect::<Vec<_>>()[..] {
                [mode, _, blob, ..] => {
                    git(
                        repository,
                        &with_index,
                        &["update-index", "--add", "--cacheinfo", &format!("{mode},{blob},{file}")],
                    )?;
                }
                _ => {
                    git(repository, &with_index, &["update-index", "--force-remove", "--", file])?;
                }
            }
        }
        let tree = git(repository, &with_index, &["write-tree"])?.trim().to_owned();
        let message = format!("provable red of {commit}: the parent's code with its tests");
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
        Ok(git(
            repository,
            &made_by,
            &["commit-tree", &tree, "-p", parent, "-m", &message],
        )?
        .trim()
        .to_owned())
    })();
    let _ = fs::remove_file(&index);
    let tree = made?;
    // Checked out apart, and removed whatever happens. One place for every red run of the
    // repository: a check's kept cache slot is named by the checkout it runs from, so each
    // red run warms the next and they hold one slot between them.
    let checkout = options.state.join("red").join("checkout");
    let _ = fs::remove_dir_all(&checkout);
    let _ = git(repository, &[], &["worktree", "prune"]);
    git(
        repository,
        &[],
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            "--force",
            &checkout.display().to_string(),
            &tree,
        ],
    )?;
    let selected = spec.select_tests.is_some();
    let ran = check(
        nix,
        &Options {
            flake: checkout.clone(),
            state: folder.join("state"),
            only: vec![check_name.to_owned()],
            cache: options.cache.clone(),
            interrupted: options.interrupted.clone(),
            recheck: false,
            jobs: options.jobs,
            select: BTreeMap::from([(check_name.to_owned(), names.to_vec())]),
            // The checkout is of the parent's code, so its working tree is that commit.
            of: Default::default(),
        },
    );
    let _ = fs::remove_dir_all(&checkout);
    let _ = git(repository, &[], &["worktree", "prune"]);
    let report = ran?;
    // How each named test ended, from the step's events.
    let events =
        fs::read_to_string(report.run_dir.join("events").join(format!("{check_name}.jsonl"))).unwrap_or_default();
    let mut ended: BTreeMap<String, String> = BTreeMap::new();
    for line in events.lines() {
        let Ok(sent) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let event = &sent["event"];
        if let (Some("test"), Some(name), Some(outcome)) = (
            event["kind"].as_str(),
            event["name"].as_str(),
            event["outcome"].as_str(),
        ) {
            ended.insert(name.to_owned(), outcome.to_owned());
        }
    }
    let results: Vec<RedTest> = tests
        .iter()
        .map(|test| RedTest {
            test: test.clone(),
            check: Some(check_name.to_owned()),
            outcome: ended
                .iter()
                .find(|(name, _)| {
                    names.contains(name)
                        && (*name == test
                            || name.ends_with(&format!("::{test}"))
                            || name.ends_with(&format!("${test}")))
                })
                .map(|(_, outcome)| outcome.clone()),
        })
        .collect();
    let step_failed = report.outcomes.iter().any(|o| !o.record.state.is_success());
    let said = if results.iter().all(|t| t.outcome.is_none()) {
        match step_failed {
            true => format!(
                "{check_name} failed against the parent's code before its tests ran: the test needs what the fix added; a test that states the rule through what the parent already had shows red"
            ),
            false => format!("{check_name} ran against the parent's code and its events named none of the tests"),
        }
    } else {
        let failed: Vec<&str> = results
            .iter()
            .filter(|t| t.outcome.as_deref().is_some_and(|o| o != "passed"))
            .map(|t| t.test.as_str())
            .collect();
        let mut said = match failed.is_empty() {
            true => "against the parent's code the named tests passed".to_owned(),
            false => format!("against the parent's code {} did not pass", failed.join(", ")),
        };
        if !selected {
            said.push_str(&format!(
                "; {} declares no selectTests, so all its tests ran: declare it to run only the named ones",
                spec.name
            ));
        }
        said
    };
    Ok(record(Some(tree), taken, Some(report.run.clone()), results, said))
}

pub(crate) fn git(dir: &Path, environment: &[(&str, &std::ffi::OsStr)], arguments: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(arguments)
        .envs(environment.iter().copied())
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(format!(
            "git {} ended with {}: {}",
            arguments.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}
