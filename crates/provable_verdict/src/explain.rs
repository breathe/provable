use crate::{KeyInputs, Pass, newest_pass};
use provable_records::Store;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

/// Whether a check's pass was reused, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Reuse {
    /// A stored pass under the same key stood in for the check.
    Hit { pass: String, run: String },
    /// The check has no stored pass at all.
    FirstRun,
    /// No pass under this key; the newest pass of the same check had another.
    Miss {
        /// The stored pass compared with.
        compared_with: String,
        /// The key fields that differ: `system`, `command`, `inputs`, `shell`.
        changed: Vec<&'static str>,
        /// For `inputs`, the files that differ, when both trees can be read.
        #[serde(skip_serializing_if = "Option::is_none")]
        files: Option<FileChanges>,
    },
}

/// The files that differ between two input trees, by path relative to each tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChanges {
    Compared {
        added: Vec<String>,
        removed: Vec<String>,
        changed: Vec<String>,
        /// How many paths were left out of the lists above, past the limit.
        omitted: usize,
    },
    /// The earlier inputs are gone from the store (collected), so no file comparison.
    EarlierCollected { earlier: String },
    /// A tree could not be read; the error as it was given.
    Unreadable { path: String, error: String },
}

/// The most paths [`FileChanges::Compared`] lists in all.
pub const FILE_LIMIT: usize = 50;

impl Reuse {
    /// One line for a person: what was reused, or what made the check run.
    pub fn summary(&self) -> String {
        match self {
            Reuse::Hit { run, .. } => format!("reused the pass from run {run}"),
            Reuse::FirstRun => "ran: no earlier pass".into(),
            Reuse::Miss { changed, files, .. } => {
                let mut line = format!("ran: {} changed", changed.join(", "));
                match files {
                    Some(FileChanges::Compared {
                        added,
                        removed,
                        changed,
                        omitted,
                    }) => {
                        let paths: Vec<String> = added
                            .iter()
                            .map(|p| format!("+{p}"))
                            .chain(removed.iter().map(|p| format!("-{p}")))
                            .chain(changed.iter().map(|p| format!("~{p}")))
                            .take(5)
                            .collect();
                        let total = added.len() + removed.len() + changed.len() + omitted;
                        let files = if total == 1 { "file" } else { "files" };
                        line.push_str(&format!(" ({total} {files}: {}", paths.join(" ")));
                        line.push_str(if total > paths.len() { " ...)" } else { ")" });
                    }
                    Some(FileChanges::EarlierCollected { .. }) => line.push_str(" (earlier inputs collected)"),
                    Some(FileChanges::Unreadable { path, .. }) => line.push_str(&format!(" ({path} unreadable)")),
                    None => {}
                }
                line
            }
        }
    }
}

/// Why `inputs` misses, against the newest stored pass of the same check. The caller has
/// already found no pass under `inputs`' own key.
pub fn explain(store: &dyn Store, inputs: &KeyInputs) -> Result<Reuse, provable_records::Error> {
    let Some(earlier) = newest_pass(store, &inputs.check)? else {
        return Ok(Reuse::FirstRun);
    };
    let Pass { key_inputs: old, .. } = &earlier;
    let mut changed = Vec::new();
    if old.system != inputs.system {
        changed.push("system");
    }
    if old.command != inputs.command {
        changed.push("command");
    }
    let files = if old.inputs != inputs.inputs {
        changed.push("inputs");
        Some(compare_trees(&old.inputs, &inputs.inputs))
    } else {
        None
    };
    if old.shell != inputs.shell {
        changed.push("shell");
    }
    Ok(Reuse::Miss {
        compared_with: crate::pass_name(&earlier.key).to_string(),
        changed,
        files,
    })
}

#[derive(PartialEq)]
enum Entry {
    File([u8; 32], bool),
    Link(String),
    Directory,
}

fn walk(root: &Path, relative: &str, into: &mut BTreeMap<String, Entry>) -> io::Result<()> {
    let path = if relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let meta = fs::symlink_metadata(&path)?;
    let kind = meta.file_type();
    let entry = if kind.is_symlink() {
        Entry::Link(fs::read_link(&path)?.to_string_lossy().into_owned())
    } else if kind.is_dir() {
        let mut children: Vec<_> = fs::read_dir(&path)?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()?;
        children.sort();
        for child in children {
            let child = if relative.is_empty() {
                child
            } else {
                format!("{relative}/{child}")
            };
            walk(root, &child, into)?;
        }
        Entry::Directory
    } else {
        use std::os::unix::fs::PermissionsExt;
        let executable = meta.permissions().mode() & 0o111 != 0;
        Entry::File(Sha256::digest(fs::read(&path)?).into(), executable)
    };
    into.insert(
        if relative.is_empty() {
            ".".into()
        } else {
            relative.into()
        },
        entry,
    );
    Ok(())
}

fn compare_trees(earlier: &str, now: &str) -> FileChanges {
    if !Path::new(earlier).exists() {
        return FileChanges::EarlierCollected {
            earlier: earlier.into(),
        };
    }
    let mut trees = [BTreeMap::new(), BTreeMap::new()];
    for (path, tree) in [earlier, now].into_iter().zip(trees.iter_mut()) {
        if let Err(error) = walk(Path::new(path), "", tree) {
            return FileChanges::Unreadable {
                path: path.into(),
                error: error.to_string(),
            };
        }
    }
    let [old, new] = trees;
    let (mut added, mut removed, mut changed, mut omitted) = (vec![], vec![], vec![], 0);
    // One limit shared by the three lists; directories are not listed, their files are.
    let mut listed = 0;
    let mut push = |list: &mut Vec<String>, path: &String| {
        if listed < FILE_LIMIT {
            list.push(path.clone());
            listed += 1;
        } else {
            omitted += 1;
        }
    };
    for (path, entry) in new.iter().filter(|(_, e)| **e != Entry::Directory) {
        match old.get(path) {
            None => push(&mut added, path),
            Some(before) if before != entry => push(&mut changed, path),
            Some(_) => {}
        }
    }
    for (path, _) in old.iter().filter(|(_, e)| **e != Entry::Directory) {
        if !new.contains_key(path) {
            push(&mut removed, path);
        }
    }
    FileChanges::Compared {
        added,
        removed,
        changed,
        omitted,
    }
}
