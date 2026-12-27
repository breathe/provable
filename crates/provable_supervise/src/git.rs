//! Git, as provable runs it.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `git`, to be given a repository and what to do there. Every call of provable's starts
/// here. It runs no program the repository names for itself: not its hooks, one of which may
/// call provable and so start a landing inside a landing, and not a file system monitor.
/// How a remote is reached and who signs in there stay the user's own settings. Where those
/// do not say who, Git fails and says so. It does not ask on the terminal: provable may be
/// looking at many repositories with its output going elsewhere, and nobody would see the
/// question it waits on.
pub fn command() -> Command {
    let mut command = Command::new("git");
    command.args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"]);
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
}

/// What Git prints when it does `arguments` in `repository`, without the space around it; the
/// error is what it said.
pub fn git(repository: &Path, arguments: &[&str]) -> Result<String, String> {
    given(repository, &[], arguments).map(|said| said.trim().to_owned())
}

/// The same with `environment`, and every byte of what it prints.
pub fn given(repository: &Path, environment: &[(&str, &OsStr)], arguments: &[&str]) -> Result<String, String> {
    bytes(repository, environment, arguments).map(|said| String::from_utf8_lossy(&said).into_owned())
}

/// The same, where it need not be text.
pub fn bytes(repository: &Path, environment: &[(&str, &OsStr)], arguments: &[&str]) -> Result<Vec<u8>, String> {
    let mut command = command();
    command
        .arg("-C")
        .arg(repository)
        .args(arguments)
        .envs(environment.iter().copied())
        .stdin(Stdio::null());
    finish(&mut command, &arguments.join(" "), None)
}

/// The same, given `input`.
pub fn told(repository: &Path, arguments: &[&str], input: &[u8]) -> Result<String, String> {
    let mut command = command();
    command.arg("-C").arg(repository).args(arguments).stdin(Stdio::piped());
    let said = finish(&mut command, &arguments.join(" "), Some(input))?;
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

/// What `name` (a ref, or a commit as Git names one) is in `repository`; none when there is no
/// such thing.
pub fn tip(repository: &Path, name: &str) -> Option<String> {
    git(repository, &["rev-parse", "--verify", "--quiet", name]).ok()
}

/// What `reference` is at `remote` (a remote's name or a URL), asked of it; none when it has no
/// such ref.
pub fn tip_at(repository: &Path, remote: &str, reference: &str) -> Result<Option<String>, String> {
    let listed = git(repository, &["ls-remote", remote, reference])?;
    Ok(listed.split_whitespace().next().map(str::to_owned))
}

/// The commit `revision` names in `repository`.
pub fn commit_of(repository: &Path, revision: &str) -> Result<String, String> {
    git(
        repository,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
    )
}

/// The message of `commit`.
pub fn message(repository: &Path, commit: &str) -> Result<String, String> {
    git(repository, &["log", "-1", "--format=%B", commit])
}

/// The commits before `commit`, the nearest first, at most `count`.
pub fn before(repository: &Path, commit: &str, count: usize) -> Vec<String> {
    let count = format!("--max-count={count}");
    git(repository, &["rev-list", &count, "--skip=1", commit])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// What `command` prints, given `input` where its standard input is a pipe. `what` names it in
/// the error.
pub fn finish(command: &mut Command, what: &str, input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let failed = |error: std::io::Error| format!("git {what}: {error}");
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(failed)?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input).map_err(failed)?;
    }
    let output = child.wait_with_output().map_err(failed)?;
    match output.status.success() {
        true => Ok(output.stdout),
        false => Err(format!(
            "git {what} ended with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )),
    }
}

/// Whether `new` is `old` or comes after it; none when Git cannot say, as of a commit that is
/// not in `repository`.
pub fn comes_after(repository: &Path, old: &str, new: &str) -> Option<bool> {
    let mut command = command();
    command.arg("-C").arg(repository);
    command.args(["merge-base", "--is-ancestor", old, new]);
    match command.stdin(Stdio::null()).output().ok()?.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

/// Whether `new` is known to be `old` or to come after it.
pub fn is_after(repository: &Path, old: &str, new: &str) -> bool {
    comes_after(repository, old, new) == Some(true)
}

/// Whether `repository` has the commit.
pub fn has(repository: &Path, commit: &str) -> bool {
    git(repository, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

/// `found`, where a "no" is known to be one: a shallow clone lacks history it does not say it
/// lacks, so what was not found there may be there all the same.
pub fn in_whole_history(repository: &Path, found: bool) -> Result<bool, String> {
    if !found && git(repository, &["rev-parse", "--is-shallow-repository"])? == "true" {
        return Err(format!(
            "{} is a shallow clone, and what was looked for may be in the history it lacks (git fetch --unshallow)",
            repository.display()
        ));
    }
    Ok(found)
}

/// A commit of a repository checked out in a folder of provable's own, for as long as this
/// is held: the checkout a person works in may be anywhere, and is not written to. What an
/// earlier process left in the folder is removed first.
pub struct Checkout {
    repository: PathBuf,
    pub folder: PathBuf,
}

impl Checkout {
    pub fn new(repository: &Path, folder: PathBuf, commit: &str) -> Result<Checkout, String> {
        let repository = repository.to_path_buf();
        let checkout = Checkout { repository, folder };
        checkout.remove();
        let at = checkout.folder.display().to_string();
        let add = ["worktree", "add", "--quiet", "--detach", "--force", &at, commit];
        git(&checkout.repository, &add)?;
        Ok(checkout)
    }

    fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.folder);
        let _ = git(&self.repository, &["worktree", "prune"]);
    }
}

impl Drop for Checkout {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Whether `branch` of `remote` has `commit`, asked of the remote. One with no such branch has
/// not; an error when it cannot be told, as when the branch moved while it was being read or
/// this repository is shallow.
pub fn branch_has(repository: &Path, remote: &str, branch: &str, commit: &str) -> Result<bool, String> {
    let reference = format!("refs/heads/{branch}");
    let Some(tip) = tip_at(repository, remote, &reference)? else {
        return Ok(false);
    };
    if !has(repository, &tip) {
        git(repository, &["fetch", "--quiet", remote, &reference])?;
    }
    let unread = || format!("{reference} of {remote} was at {tip}, which could not be read here");
    if !has(repository, &tip) {
        return Err(unread());
    }
    // A commit the branch had would have come with its tip.
    let found = match has(repository, commit) {
        true => comes_after(repository, commit, &tip).ok_or_else(unread)?,
        false => false,
    };
    in_whole_history(repository, found)
}
