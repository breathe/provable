//! A key for what a flake in a Git repository evaluates from, made without evaluating it.
//!
//! Nix evaluates such a flake from the repository's tracked files as they are in the working
//! tree. [`key`] digests what Git says of them: the commit, and each tracked file that
//! differs from it, with the file's size and time of change. Two equal keys mean the same
//! files, so what was evaluated under one stands under the other; `provable shell-env`
//! remembers a loaded shell by it. A different key means only "evaluate again".

use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

/// The key of the repository holding `flake`, or `None` when `flake` is in no Git
/// repository or Git cannot say: then nothing is remembered and every use evaluates.
pub fn key(flake: &Path) -> Option<String> {
    let top = flake.ancestors().find(|dir| dir.join(".git").exists())?;
    let output = Command::new("git")
        .arg("-C")
        .arg(top)
        // A status that only reads: it must work where the repository cannot be written.
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=no",
            "-z",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut digest = Sha256::new();
    let mut feed = |bytes: &[u8]| {
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    };
    // The command itself: another provable may keep the shell's variables by another rule.
    let exe = std::env::current_exe().ok()?;
    feed(exe.as_os_str().as_encoded_bytes());
    feed(stat(&exe).as_bytes());
    let mut records = output.stdout.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        // Of the headers only the commit: the branch's name and its upstream change nothing
        // Nix reads.
        if record.starts_with(b"# ") {
            if record.starts_with(b"# branch.oid ") {
                feed(record);
            }
            continue;
        }
        // An entry is its fields, then its path, which may hold spaces: `1` has 8 fields, `2`
        // (a rename) 9 and the path it had as the next record, `u` (unmerged) 10.
        let fields = match record.first() {
            Some(b'1') => 8,
            Some(b'2') => 9,
            Some(b'u') => 10,
            _ => continue,
        };
        feed(record);
        if fields == 9 {
            feed(records.next().unwrap_or_default());
        }
        let path = record.splitn(fields + 1, |byte| *byte == b' ').nth(fields)?;
        let path = top.join(std::str::from_utf8(path).ok()?);
        feed(stat(&path).as_bytes());
    }
    Some(digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A file's size and time of change, as Git itself tells a changed file from an unchanged
/// one; `absent` when it cannot be read.
fn stat(path: &Path) -> String {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return "absent".into();
    };
    let changed = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    format!("{} {changed}", meta.len())
}
