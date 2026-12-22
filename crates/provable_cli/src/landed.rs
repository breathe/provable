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
//!
//! A branch may move faster than another system's machine makes its part. So what was asked
//! for is not forgotten when the branch moves on: each look first judges the earlier commits
//! that still waited, on what is there by then, asking nobody. Only then does it ask at the
//! commit the branch names now. Without that no commit of such a branch would be admitted,
//! though each one was made.

use crate::admit::Ended;
use crate::nix::Nix;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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
        /// Before them: each commit the branch named earlier and a target that waited there,
        /// and how it ended now.
        earlier: Vec<(String, String, Result<Judged, String>)>,
    },
}

/// The commit last looked at, and the targets settled there.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    commit: String,
    settled: Vec<String>,
    /// Whether every target that says the branch is among them.
    all: bool,
    /// Each target asked there and not settled: how often, and when last.
    #[serde(default)]
    asked: BTreeMap<String, Tried>,
    /// The commits the branch named before that still have such targets, oldest first.
    #[serde(default)]
    before: Vec<Before>,
}

/// How often something was tried, and when last.
type Tried = (u32, i64);

/// A commit the branch named when targets were asked there, and names no more.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Before {
    commit: String,
    /// Each target that is not settled there, with the looks for its answer since.
    asked: BTreeMap<String, Tried>,
}

/// How often an earlier commit is looked at for an answer before it is let go: with
/// [`pause`] between, somewhat over an hour.
const LOOKS: u32 = 8;

impl Kept {
    /// What is kept once the branch names `commit`: a target that waits at the commit it
    /// named before still does.
    ///
    /// A machine makes one commit's part at a time and then the newest asked for. So of the
    /// earlier commits the oldest may be the one in its hands and the newest the one it takes
    /// next, and the ones between are never made: those two are kept.
    fn moved_to(mut self, commit: &str) -> Kept {
        if self.commit == commit {
            return self;
        }
        if !self.asked.is_empty() {
            self.before.push(Before {
                commit: self.commit,
                asked: self.asked.into_keys().map(|target| (target, (0, 0))).collect(),
            });
        }
        if self.before.len() > 2 {
            self.before.drain(1..self.before.len() - 1);
        }
        Kept {
            commit: commit.to_owned(),
            before: self.before,
            ..Default::default()
        }
    }

    /// `target` was admitted at a commit after the first `earlier` of those kept: what they
    /// waited for is of no use to it now.
    fn overtaken(&mut self, target: &str, earlier: usize) {
        for before in &mut self.before[..earlier] {
            before.asked.remove(target);
        }
    }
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

/// Do `what` in a checkout of this command's at `commit`: the one a person works in may be
/// anywhere, and is not written to.
fn checked_out<T>(
    options: &Options,
    checkout: &Path,
    commit: &str,
    what: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let remove = || {
        let _ = fs::remove_dir_all(checkout);
        let _ = git(&options.flake, &["worktree", "prune"]);
    };
    remove();
    let at = checkout.display().to_string();
    let add = ["worktree", "add", "--quiet", "--detach", "--force", &at, commit];
    let done = git(&options.flake, &add).and_then(|_| what());
    remove();
    done
}

/// Look at the branch, and admit each target that says it and is not settled at the commit
/// it names. What was asked for at an earlier commit is looked for first. `admit` admits one
/// target in the checkout it is given, at that commit.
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
    let mut kept = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Kept>(&bytes).ok())
        .unwrap_or_default();
    kept = kept.moved_to(&commit);
    // Every target is settled or asked at the first look of the commit that ends.
    let looked_at = kept.all || !kept.asked.is_empty();
    // The branch may have been moved to another line, where an earlier commit is not.
    kept.before.retain(|before| {
        !before.asked.is_empty()
            && git(
                &options.flake,
                &["merge-base", "--is-ancestor", &before.commit, &commit],
            )
            .is_ok()
    });
    if kept.all && kept.before.is_empty() {
        return Ok(Looked::Settled { commit });
    }
    // When each one asked was asked too lately, there is nothing to do yet. One not tried
    // since the branch moved on is due at once.
    let due_in = |(tries, at): &Tried| match tries {
        0 => 0,
        tries => at + pause(*tries) - options.now,
    };
    let waits = kept
        .asked
        .values()
        .chain(kept.before.iter().flat_map(|before| before.asked.values()));
    if let Some(seconds) = waits.map(due_in).min()
        && looked_at
        && seconds > 0
    {
        return Ok(Looked::Waiting { commit, seconds });
    }

    let checkout = folder.join("checkout");
    let keep = |kept: &Kept| -> Result<(), String> {
        let json = serde_json::to_vec_pretty(kept).map_err(|e| e.to_string())?;
        fs::write(&file, json).map_err(|e| format!("{}: {e}", file.display()))
    };

    // First what was asked for before the branch moved on, the newest first: one admitted
    // there leaves nothing to look for at those before it.
    let mut earlier = vec![];
    for at in (0..kept.before.len()).rev() {
        let before = kept.before[at].clone();
        let due: Vec<&String> = before
            .asked
            .iter()
            .filter(|(_, tried)| due_in(tried) <= 0)
            .map(|(target, _)| target)
            .collect();
        if due.is_empty() {
            continue;
        }
        let judged = checked_out(options, &checkout, &before.commit, || {
            Ok(due
                .iter()
                .map(|target| admit(&checkout, target, Asks::Nobody))
                .collect::<Vec<_>>())
        })?;
        for (target, judged) in due.into_iter().zip(judged) {
            let tries = before.asked[target].0 + 1;
            match judged.as_ref().is_ok_and(|judged| !judged.again) || tries >= LOOKS {
                true => drop(kept.before[at].asked.remove(target)),
                false => drop(kept.before[at].asked.insert(target.clone(), (tries, options.now))),
            }
            if judged.as_ref().is_ok_and(|judged| judged.ended == Ended::Admitted) {
                kept.overtaken(target, at);
            }
            earlier.push((before.commit.clone(), target.clone(), judged));
        }
    }
    if !earlier.is_empty() {
        keep(&kept)?;
    }

    let mut says = vec![];
    let mut targets = vec![];
    if !looked_at || kept.asked.values().any(|tried| due_in(tried) <= 0) {
        checked_out(options, &checkout, &commit, || {
            says = nix
                .targets(&nix.resolve(&checkout)?.reference)?
                .into_iter()
                .filter(|(_, target)| target.on.as_ref().is_some_and(|on| on.branch == options.branch))
                .map(|(name, _)| name)
                .collect();
            kept.settled.retain(|name| says.contains(name));
            kept.asked.retain(|name, _| says.contains(name));
            for name in &says {
                if kept.settled.contains(name) || kept.asked.get(name).is_some_and(|tried| due_in(tried) > 0) {
                    continue;
                }
                let judged = admit(&checkout, name, Asks::Others);
                match judged.as_ref().is_ok_and(|judged| !judged.again) {
                    true => {
                        kept.settled.push(name.clone());
                        kept.asked.remove(name);
                    }
                    false => {
                        let tries = kept.asked.get(name).map_or(0, |(tries, _)| *tries);
                        kept.asked.insert(name.clone(), (tries + 1, options.now));
                    }
                }
                if judged.as_ref().is_ok_and(|judged| judged.ended == Ended::Admitted) {
                    kept.overtaken(name, kept.before.len());
                }
                targets.push((name.clone(), judged));
            }
            kept.all = says.iter().all(|name| kept.settled.contains(name));
            Ok(())
        })?;
        kept.before.retain(|before| !before.asked.is_empty());
        keep(&kept)?;
        if says.is_empty() && earlier.is_empty() {
            return Ok(Looked::NoTarget { commit });
        }
    }
    Ok(Looked::Admitted {
        commit,
        targets,
        earlier,
    })
}
