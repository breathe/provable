//! `provable admit --due`: the targets admitted of themselves when a commit lands on the
//! branch they judge (`provable.targets.<name>.on.branch`).
//!
//! A target usually judges a commit because someone asks (`provable admit TARGET`). One
//! that says a branch is due whenever that branch names a commit it has not judged: a
//! configuration's target, which is to say whether each commit that lands builds, with
//! nobody asking. This looks at the branch as its remote has it and admits each such
//! target at that commit, as `provable admit` does, in a checkout of its own. No commit is
//! made and no lock file moves, so it is an admission and not a take.
//!
//! What it found is kept, replaced at each look, in `<state>/landed/<branch>.json`: the
//! commit looked at and the targets settled there. A look that finds the same commit with
//! every target settled does nothing, not even an evaluation. A target is settled when its
//! admission would come out the same if asked again: admitted, or refused for something
//! only another commit changes. It is not when what it lacked may still come with no new
//! commit: a machine of another system that had not built yet, a channel that could not
//! be pushed, an interrupt. Such a target is asked again, and not at every look: after a
//! minute, then after twice as long each time, to a quarter of an hour ([`pause`]).

use crate::admit::Ended;
use crate::nix::Nix;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Options {
    /// A checkout of the repository: asked for its remote and its objects, never written to.
    pub flake: PathBuf,
    pub state: PathBuf,
    /// The Git remote that has the branch, by name or URL.
    pub remote: String,
    pub branch: String,
    /// The time of the look, in seconds since 1970: the machine's clock, or what a test
    /// means to show.
    pub now: i64,
}

/// How long a target that was asked and is not settled is left before it is asked again,
/// after `tries` askings: a minute, then twice as long each time, to a quarter of an hour.
/// Each asking evaluates the flake, and what it waits for is another machine's build.
pub fn pause(tries: u32) -> i64 {
    (60i64 << tries.saturating_sub(1).min(4)).min(900)
}

/// Whom an admission asks for what another system's machine makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// The machines that make it, which are then waited for.
    Others,
    /// Nobody: what is there is judged, and nothing is waited for.
    Nobody,
}

/// How one target's admission ended, and whether asking again could end otherwise with no
/// new commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub ended: Ended,
    pub again: bool,
}

/// What a look came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Looked {
    /// The branch names the commit looked at before, and every target is settled there.
    Settled { commit: String },
    /// No target of the flake at that commit says this branch.
    NoTarget { commit: String },
    /// Every target not settled was asked too lately to be asked again: the seconds until
    /// the first is.
    Waiting { commit: String, seconds: i64 },
    /// Each target that was due, in the order of their names, and how it ended.
    Admitted {
        commit: String,
        targets: Vec<(String, Result<Judged, String>)>,
    },
}

/// The commit last looked at and the targets settled there.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    commit: String,
    settled: Vec<String>,
    /// Whether every target that says the branch is among them.
    all: bool,
    /// Each target asked there and not settled: how often, and when last.
    #[serde(default)]
    asked: std::collections::BTreeMap<String, (u32, i64)>,
}

fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = crate::git::command()
        .arg("-C")
        .arg(dir)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} in {} ended with {}: {}",
            arguments.join(" "),
            dir.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The file's name for a branch: a branch may have a slash.
fn kept_as(branch: &str) -> String {
    format!("{}.json", branch.replace('/', "%2F"))
}

/// Look at the branch, and admit each target that says it and is not settled at the commit
/// it names. `admit` admits one target in the checkout it is given, at that commit.
pub fn look(
    nix: &dyn Nix,
    options: &Options,
    admit: &mut dyn FnMut(&Path, &str, Asks) -> Result<Judged, String>,
) -> Result<Looked, String> {
    let folder = options.state.join("landed");
    fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    // One look at a time in a state folder.
    let held = fs::File::create(folder.join("lock")).map_err(|e| format!("landed lock: {e}"))?;
    held.lock().map_err(|e| format!("landed lock: {e}"))?;

    git(&options.flake, &["fetch", "--quiet", &options.remote, &options.branch])?;
    let commit = git(&options.flake, &["rev-parse", "FETCH_HEAD"])?;
    let file = folder.join(kept_as(&options.branch));
    let kept: Kept = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|kept: &Kept| kept.commit == commit)
        .unwrap_or_default();
    if kept.all {
        return Ok(Looked::Settled { commit });
    }
    // Every target here was settled or asked at the first look of the commit, so when each
    // one asked was asked too lately, there is nothing to do yet.
    let due_in = |(tries, at): &(u32, i64)| at + pause(*tries) - options.now;
    if let Some(seconds) = kept.asked.values().map(due_in).min()
        && seconds > 0
    {
        return Ok(Looked::Waiting { commit, seconds });
    }

    // A checkout of this command's at that commit: the one a person works in may be
    // anywhere, and is not written to.
    let checkout = folder.join("checkout");
    let remove = || {
        let _ = fs::remove_dir_all(&checkout);
        let _ = git(&options.flake, &["worktree", "prune"]);
    };
    remove();
    git(
        &options.flake,
        &[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            "--force",
            &checkout.display().to_string(),
            &commit,
        ],
    )?;
    let looked = (|| -> Result<Looked, String> {
        let says: Vec<String> = nix
            .targets(&nix.resolve(&checkout)?.reference)?
            .into_iter()
            .filter(|(_, target)| target.on.as_ref().is_some_and(|on| on.branch == options.branch))
            .map(|(name, _)| name)
            .collect();
        let mut settled: Vec<String> = kept.settled.into_iter().filter(|name| says.contains(name)).collect();
        let mut asked = kept.asked;
        asked.retain(|name, _| says.contains(name));
        let mut targets = vec![];
        for name in &says {
            if settled.contains(name) || asked.get(name).is_some_and(|before| due_in(before) > 0) {
                continue;
            }
            let judged = admit(&checkout, name, Asks::Others);
            match judged.as_ref().is_ok_and(|judged| !judged.again) {
                true => {
                    settled.push(name.clone());
                    asked.remove(name);
                }
                false => {
                    let tries = asked.get(name).map_or(0, |(tries, _)| *tries);
                    asked.insert(name.clone(), (tries + 1, options.now));
                }
            }
            targets.push((name.clone(), judged));
        }
        let now = Kept {
            all: says.iter().all(|name| settled.contains(name)),
            commit: commit.clone(),
            settled,
            asked,
        };
        let json = serde_json::to_vec_pretty(&now).map_err(|e| e.to_string())?;
        fs::write(&file, json).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(match says.is_empty() {
            true => Looked::NoTarget { commit },
            false => Looked::Admitted { commit, targets },
        })
    })();
    remove();
    looked
}
