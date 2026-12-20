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

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Which kind of thing a subject is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A commit of the repository's history: one a lock and an admission may be of.
    Commit,
    /// A snapshot of the tracked working tree, on its parent.
    WorkingTree,
    /// A snapshot of the index, on its parent.
    Staged,
}

/// What a run is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub kind: Kind,
    /// The commit Nix evaluates: the subject's own for a commit, the snapshot's otherwise.
    pub commit: String,
    /// The tree the commit holds.
    pub tree: String,
    /// The commit a snapshot was taken on (`HEAD`), when there is one.
    pub parent: Option<String>,
    /// The flake, pinned to the commit: `git+file:///repo?rev=…`, with `dir=` for a flake
    /// in a folder of the repository.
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
        match self.kind {
            Kind::Commit => format!("commit {}", short(&self.commit)),
            Kind::WorkingTree => format!("the working tree, as snapshot {}{on}", short(&self.commit)),
            Kind::Staged => format!("the index, as snapshot {}{on}", short(&self.commit)),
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
            std::fs::copy(index, &copy.0).map_err(|e| format!("{}: {e}", index.display()))?;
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
    let committed = |commit: String| -> Result<Subject, String> {
        let tree = git(&top, None, &["rev-parse", &format!("{commit}^{{tree}}")])?;
        Ok(Subject {
            kind: Kind::Commit,
            reference: reference(&commit),
            commit,
            tree,
            parent: None,
        })
    };
    let (kind, tree) = match of {
        Of::Taken(subject) => return Ok(Some((**subject).clone())),
        Of::Rev(rev) => {
            let commit = git(&top, None, &["rev-parse", "--verify", &format!("{rev}^{{commit}}")])
                .map_err(|_| format!("{rev} names no commit of {}", top.display()))?;
            return committed(commit).map(Some);
        }
        Of::Staged => (Kind::Staged, git(&top, None, &["write-tree"])?),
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
            (Kind::WorkingTree, tree)
        }
    };
    // What is `HEAD`'s tree is `HEAD`: a commit of the history, as a gate of it evaluates it.
    if let Some(head) = &head
        && git(&top, None, &["rev-parse", &format!("{head}^{{tree}}")])? == tree
    {
        return committed(head.clone()).map(Some);
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&top)
        // Never signed, whatever the user's Git signs: the same tree on the same parent is
        // the same commit, and nothing is asked of a key.
        .args([
            "-c",
            "commit.gpgsign=false",
            "commit-tree",
            &tree,
            "-m",
            "provable snapshot",
        ])
        .envs([
            ("GIT_AUTHOR_NAME", "provable"),
            ("GIT_AUTHOR_EMAIL", "provable@localhost"),
            ("GIT_AUTHOR_DATE", "@0 +0000"),
            ("GIT_COMMITTER_NAME", "provable"),
            ("GIT_COMMITTER_EMAIL", "provable@localhost"),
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
        kind,
        reference: reference(&commit),
        commit,
        tree,
        parent: head,
    }))
}
