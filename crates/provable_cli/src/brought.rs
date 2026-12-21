//! Which commit of this repository another repository's commit brings with it
//! (docs/design.md, Where one change stands): a machine's configuration takes this
//! repository as a flake input, and what the machine then wants is a commit of the
//! configuration. The lock file at that commit says which commit of ours it brings, by
//! naming it or by naming the move of our channel that names it.
//!
//! The commit is looked for in the checkouts that have run on this machine. A checkout may
//! not have fetched it yet, just after it landed, and then those that take this repository
//! are asked to fetch, objects only: none of their refs, and nothing else of theirs, is
//! written. That a commit is nowhere, and that a checkout could not be asked, are two
//! answers.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a commit of another repository brings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Brought {
    /// This commit of ours, by the repository of this name.
    Ours { commit: String, by: String },
    /// A repository here has it, and takes nothing of ours at it.
    Nothing,
    /// No repository here has it, and every one that takes ours was asked.
    Nowhere,
    /// It could not be looked for, and why.
    Unread(String),
}

/// The checkouts asked to fetch in one look, and what came of it, so a look at many
/// changes asks each once.
#[derive(Debug, Default)]
pub struct Fetched(RefCell<BTreeMap<PathBuf, Result<(), String>>>);

fn git(folder: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(arguments)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("git: {error}"))?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    }
}

fn has(folder: &Path, commit: &str) -> bool {
    git(folder, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

/// The commits a lock file names for the flake's own inputs. What an input of an input is
/// locked to is that input's, and is not said to be brought by the flake.
fn own_inputs(lock: &str) -> Vec<String> {
    let Ok(lock) = serde_json::from_str::<serde_json::Value>(lock) else {
        return vec![];
    };
    lock["nodes"]["root"]["inputs"]
        .as_object()
        .into_iter()
        .flat_map(|inputs| inputs.values())
        .filter_map(|node| lock["nodes"][node.as_str()?]["locked"]["rev"].as_str())
        .map(str::to_owned)
        .collect()
}

/// The commit of ours the lock at `at` in `folder` names. `ours` says which commit of ours
/// a locked one is.
fn locks(folder: &Path, at: &str, ours: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let lock = git(folder, &["show", &format!("{at}:flake.lock")]).ok()?;
    own_inputs(&lock).iter().find_map(|locked| ours(locked))
}

/// Bring what the checkout's remotes have on their branches and as their channels' sources
/// into its objects: by commit, so no ref is written.
fn fetch(folder: &Path) -> Result<(), String> {
    for remote in git(folder, &["remote"])?.lines() {
        let failed = |why: String| format!("{remote} could not be fetched in {}: {why}", folder.display());
        let listed = git(folder, &["ls-remote", remote, "refs/heads/*", "refs/provable/source/*"]).map_err(failed)?;
        let lacking: BTreeSet<&str> = listed
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|commit| !has(folder, commit))
            .collect();
        if lacking.is_empty() {
            continue;
        }
        let mut arguments = vec!["fetch", "--quiet", "--no-tags", "--no-write-fetch-head", remote];
        arguments.extend(lacking);
        git(folder, &arguments).map_err(failed)?;
    }
    Ok(())
}

/// What each commit in `wanted`, none of them ours, brings, as the checkouts in `folders`
/// say.
pub fn brought(
    folders: &[PathBuf],
    wanted: &BTreeSet<String>,
    ours: &dyn Fn(&str) -> Option<String>,
    fetched: &Fetched,
) -> BTreeMap<String, Brought> {
    let read = |commit: &String| -> Option<Brought> {
        let folder = folders.iter().find(|folder| has(folder, commit))?;
        Some(match locks(folder, commit, ours) {
            Some(ours) => Brought::Ours {
                commit: ours,
                by: folder.file_name().map_or_else(
                    || folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
            },
            None => Brought::Nothing,
        })
    };
    let mut found: BTreeMap<String, Brought> = wanted
        .iter()
        .filter_map(|commit| Some((commit.clone(), read(commit)?)))
        .collect();
    if found.len() == wanted.len() {
        return found;
    }
    let takers: Vec<&PathBuf> = folders
        .iter()
        .filter(|folder| locks(folder, "HEAD", ours).is_some())
        .collect();
    let mut asked = fetched.0.borrow_mut();
    let unasked: Vec<&PathBuf> = takers
        .iter()
        .copied()
        .filter(|folder| !asked.contains_key(*folder))
        .collect();
    let answers: Vec<Result<(), String>> = std::thread::scope(|scope| {
        let asking: Vec<_> = unasked.iter().map(|folder| scope.spawn(|| fetch(folder))).collect();
        asking
            .into_iter()
            .map(|one| one.join().unwrap_or_else(|_| Err("the fetch panicked".into())))
            .collect()
    });
    asked.extend(unasked.into_iter().cloned().zip(answers));
    let failed: Vec<&str> = takers
        .iter()
        .filter_map(|folder| asked[*folder].as_ref().err().map(String::as_str))
        .collect();
    for commit in wanted {
        if !found.contains_key(commit) {
            let now = read(commit).unwrap_or_else(|| match failed.is_empty() {
                true => Brought::Nowhere,
                false => Brought::Unread(failed.join("; ")),
            });
            found.insert(commit.clone(), now);
        }
    }
    found
}
