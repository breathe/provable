//! A run's subject (docs/design.md, A run's subject): what a run is of, taken once at its
//! start as a Git commit, and evaluated as that commit for everything the run does.
//!
//! The working tree, or the index, is made a commit the way `red.rs` makes one: its tree
//! written from a copy of the index (the checkout's own is not touched), given a commit on
//! `HEAD` with a fixed author, committer and date, so the same tree on the same parent is the
//! same commit. Such a commit is on no branch and is never pushed. A tree that is `HEAD`'s
//! is `HEAD` itself, a commit of the repository's history. Nix reads either as a locked
//! source (`git+file:…?rev=`), so nothing the checkout does once the commit is made reaches
//! the run.
//!
//! What was asked for ([`Asked`]) and what it came to ([`Kind`]) are kept apart: an index
//! that holds just what `HEAD` does was asked for as the index and is that commit, and a
//! snapshot named by its commit's id was asked for as a commit and is still a snapshot.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a snapshot's commit says, with [`EMAIL`] and a date of 0: how one is told from a
/// commit someone made, whoever names it.
const MESSAGE: &str = "provable snapshot";
const EMAIL: &str = "provable@localhost";

/// What a run is asked to be of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Of {
    /// The tracked files as they are in the working tree.
    #[default]
    WorkingTree,
    /// The index, exactly.
    Staged,
    /// A commit, by any name Git resolves (`HEAD`, a branch, a commit id).
    Rev(String),
    /// A subject already taken, by what began the run: it is the run's as it is.
    Taken(Box<Subject>),
}

/// What was asked for, as a run's record says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// The tracked files of the working tree.
    WorkingTree,
    /// The index.
    Index,
    /// A commit, by a name.
    Commit,
}

/// Which kind of thing a subject is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A commit of the repository's history: one a lock and an admission may be of.
    Commit,
    /// A snapshot provable made of the working tree or of the index, on its parent.
    Snapshot,
}

/// What a run is of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subject {
    pub asked: Asked,
    pub kind: Kind,
    /// The commit Nix evaluates: the subject's own for a commit, the snapshot's otherwise.
    pub commit: String,
    /// The tree the commit holds.
    pub tree: String,
    /// The commit a snapshot was taken on (`HEAD`), when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The flake, pinned to the commit: `git+file:///repo?rev=…`, with `dir=` for a flake
    /// in a folder of the repository. The run's own to use: its record says the rest.
    #[serde(skip)]
    pub reference: String,
}

impl Subject {
    /// Whether this is a commit of the repository's history, which a lock, an admission and
    /// a publication may be of. A snapshot never is.
    pub fn is_commit(&self) -> bool {
        self.kind == Kind::Commit
    }

    /// What the subject is, in a few words, for the first line of a run.
    pub fn said(&self) -> String {
        let short = |commit: &str| commit.chars().take(12).collect::<String>();
        let on = self
            .parent
            .as_deref()
            .map_or(String::new(), |parent| format!(" on {}", short(parent)));
        let commit = short(&self.commit);
        match (self.asked, self.kind) {
            (Asked::WorkingTree | Asked::Commit, Kind::Commit) => format!("commit {commit}"),
            (Asked::Index, Kind::Commit) => format!("the index, which is commit {commit}"),
            (Asked::WorkingTree, Kind::Snapshot) => format!("the working tree, as snapshot {commit}{on}"),
            (Asked::Index, Kind::Snapshot) => format!("the index, as snapshot {commit}{on}"),
            (Asked::Commit, Kind::Snapshot) => format!("snapshot {commit}{on}"),
        }
    }
}

/// A copy of an index, of this process's own, removed with the value (and the lock Git
/// may leave beside it).
struct Copy(PathBuf);

impl Copy {
    fn of(index: &Path) -> Result<Copy, String> {
        static COPIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COPIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let copy = Copy(std::env::temp_dir().join(format!("provable-index-{}-{n}", std::process::id())));
        // A repository with nothing staged yet has no index: the copy starts empty too.
        if index.exists() {
            // With the index's own time, read before its content. Git takes a file whose size
            // and times are as the index has them for unchanged, and reads it only when it is
            // no older than the index: a copy that looked newer would hide an edit of the
            // same size made in the second the index was written.
            let copied = std::fs::metadata(index)
                .and_then(|of| of.modified())
                .and_then(|written| {
                    std::fs::copy(index, &copy.0)?;
                    std::fs::File::options()
                        .write(true)
                        .open(&copy.0)?
                        .set_modified(written)
                });
            copied.map_err(|e| format!("{}: {e}", index.display()))?;
        }
        Ok(copy)
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

/// `git` in `dir`, with `index` as its index when given: what it printed, trimmed.
fn git(dir: &Path, index: Option<&Path>, arguments: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(arguments);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} ended with {}: {}",
            arguments.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The files of the working tree that `subject` leaves out, since Git neither tracks nor
/// ignores them: a new file not yet added is the usual one, and a run without it is not of
/// what its author sees. None for a run that was not asked of the working tree, and none
/// when Git cannot say.
pub fn left_out(flake: &Path, subject: &Subject) -> Vec<String> {
    if subject.asked != Asked::WorkingTree {
        return vec![];
    }
    let listed = git(flake, None, &["rev-parse", "--show-toplevel"]).and_then(|top| {
        let others = ["ls-files", "--others", "--exclude-standard", "-z"];
        git(Path::new(&top), None, &others)
    });
    listed
        .unwrap_or_default()
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The subject `of` names for the flake in the folder `flake`, taken now; none when the
/// folder is in no Git repository, which is then evaluated as a path.
pub fn take(flake: &Path, of: &Of) -> Result<Option<Subject>, String> {
    let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
    let Ok(top) = git(&flake, None, &["rev-parse", "--show-toplevel"]) else {
        return Ok(None);
    };
    let top = PathBuf::from(top);
    let folder = flake
        .strip_prefix(top.canonicalize().unwrap_or_else(|_| top.clone()))
        .unwrap_or(Path::new(""))
        .to_path_buf();
    let reference = |commit: &str| {
        let mut url = format!("git+file://{}", top.display());
        if !folder.as_os_str().is_empty() {
            url.push_str(&format!("?dir={}", folder.display()));
        }
        crate::nix::at_commit(&url, commit)
    };
    let head = git(&top, None, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).ok();
    // A commit named: its tree, and whether it is a snapshot's own, which is no commit of
    // the history however it was named (a recheck names its run's by its id).
    let committed = |commit: String, asked: Asked| -> Result<Subject, String> {
        let told = git(&top, None, &["log", "-1", "--format=%T%n%P%n%ce %ct%n%B", &commit])?;
        let mut lines = told.splitn(4, '\n');
        let mut line = || lines.next().unwrap_or_default().to_owned();
        let (tree, parents, by, message) = (line(), line(), line(), line());
        let snapshot = by == format!("{EMAIL} 0") && message.trim() == MESSAGE;
        Ok(Subject {
            asked,
            kind: if snapshot { Kind::Snapshot } else { Kind::Commit },
            reference: reference(&commit),
            commit,
            tree,
            parent: (snapshot && !parents.is_empty()).then_some(parents),
        })
    };
    let (asked, tree) = match of {
        Of::Taken(subject) => return Ok(Some((**subject).clone())),
        Of::Rev(rev) => {
            let commit = git(&top, None, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
                .map_err(|_| format!("{rev} names no commit of {}", top.display()))?;
            return committed(commit, Asked::Commit).map(Some);
        }
        Of::Staged => (Asked::Index, git(&top, None, &["write-tree"])?),
        Of::WorkingTree => {
            // A copy of the index brought up to the tracked files as they are, as
            // `git add -u` would: what Nix reads of a working tree, and the checkout's own
            // index is left as it was.
            let index = git(&top, None, &["rev-parse", "--git-path", "index"])?;
            let index = top.join(index);
            // Git reads the files one after another, so a file written while they are read
            // could leave a tree of two moments. So the tree is one only when, once written,
            // no tracked file differs from it: taken again when one does, a few times, and
            // otherwise said rather than evaluated.
            let mut taken = None;
            for _ in 0..3 {
                let copy = Copy::of(&index)?;
                git(&top, Some(&copy.0), &["add", "--update", "--", "."])?;
                let tree = git(&top, Some(&copy.0), &["write-tree"])?;
                if git(&top, Some(&copy.0), &["diff", "--quiet", "--", "."]).is_ok() {
                    taken = Some(tree);
                    break;
                }
            }
            let tree = taken.ok_or_else(|| {
                format!(
                    "the tracked files of {} changed while they were being read, three times over; nothing was evaluated",
                    top.display()
                )
            })?;
            (Asked::WorkingTree, tree)
        }
    };
    // What is `HEAD`'s tree is `HEAD`: a commit of the history, as a gate of it evaluates it.
    if let Some(head) = &head
        && git(&top, None, &["rev-parse", &format!("{head}^{{tree}}")])? == tree
    {
        return committed(head.clone(), asked).map(Some);
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&top)
        // Never signed, whatever the user's Git signs: the same tree on the same parent is
        // the same commit, and nothing is asked of a key.
        .args(["-c", "commit.gpgsign=false", "commit-tree", &tree, "-m", MESSAGE])
        .envs([
            ("GIT_AUTHOR_NAME", "provable"),
            ("GIT_AUTHOR_EMAIL", EMAIL),
            ("GIT_AUTHOR_DATE", "@0 +0000"),
            ("GIT_COMMITTER_NAME", "provable"),
            ("GIT_COMMITTER_EMAIL", EMAIL),
            ("GIT_COMMITTER_DATE", "@0 +0000"),
        ]);
    if let Some(head) = &head {
        command.args(["-p", head]);
    }
    let output = command.output().map_err(|e| format!("git commit-tree: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git commit-tree ended with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok(Some(Subject {
        asked,
        kind: Kind::Snapshot,
        reference: reference(&commit),
        commit,
        tree,
        parent: head,
    }))
}
