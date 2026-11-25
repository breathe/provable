use crate::manifest::{Entry, Manifest, read_manifest};
use crate::{KeyInputs, Pass, Source, newest_pass};
use provable_records::Store;
use serde::Serialize;

/// Whether a check's pass was reused, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Reuse {
    /// A stored pass under the same key stood in for the check.
    Hit { pass: String, run: String },
    /// The check has no stored pass at all.
    FirstRun,
    /// A pass under this key is stored, but the store no longer has the outputs it made:
    /// they were released and collected, and only the check can make them again.
    OutputsGone {
        pass: String,
        /// The store path the pass names.
        outputs: String,
    },
    /// No pass under this key; the newest pass of the same check had another.
    Miss {
        /// The stored pass compared with.
        compared_with: String,
        /// The key fields that differ: `system`, `command`, `inputs`, `shell`, `outputs`,
        /// `runner`.
        changed: Vec<&'static str>,
        /// For `inputs`, the files that differ, from the two passes' manifests.
        #[serde(skip_serializing_if = "Option::is_none")]
        files: Option<FileChanges>,
        /// The commit the earlier pass was run from, when its flake is a Git repository: with
        /// the step record's own `source`, `git diff <earlier> -- <files>` shows the change.
        #[serde(skip_serializing_if = "Option::is_none")]
        earlier_source: Option<Source>,
    },
}

/// The files that differ between two input trees, by path relative to each tree.
/// Directories are not listed; their files are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    /// How many paths were left out of the lists above, past the limit.
    pub omitted: usize,
}

/// The most paths [`FileChanges`] lists in all.
pub const FILE_LIMIT: usize = 50;

/// A commit as a person reads it: its first 12 digits, and whether the tree had changes no
/// commit holds.
fn short(source: &Source) -> String {
    let revision: String = source.revision.chars().take(12).collect();
    if source.dirty {
        format!("{revision} with uncommitted changes")
    } else {
        revision
    }
}

impl Reuse {
    /// One line for a person: what was reused, or what made the check run.
    pub fn summary(&self) -> String {
        match self {
            Reuse::Hit { run, .. } => format!("reused the pass from run {run}"),
            Reuse::FirstRun => "ran: no earlier pass".into(),
            Reuse::OutputsGone { outputs, .. } => {
                format!("ran: the outputs of its pass are no longer in the store ({outputs})")
            }
            Reuse::Miss {
                changed,
                files,
                earlier_source,
                ..
            } => {
                let mut line = format!("ran: {} changed", changed.join(", "));
                if let Some(earlier) = earlier_source {
                    line.push_str(&format!(" since {}", short(earlier)));
                }
                if let Some(FileChanges {
                    added,
                    removed,
                    changed,
                    omitted,
                }) = files
                {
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
                line
            }
        }
    }
}

/// Why `inputs` misses, against the newest stored pass of the same check. The caller has
/// already found no pass under `inputs`' own key; `manifest` is the manifest of the inputs
/// now. Explain reads records only, never the
/// earlier tree, so it works after that tree is collected or on another machine.
pub fn explain(store: &dyn Store, inputs: &KeyInputs, manifest: &Manifest) -> Result<Reuse, provable_records::Error> {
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
        Some(compare(&read_manifest(store, &earlier.inputs_manifest)?, manifest))
    } else {
        None
    };
    if old.shell != inputs.shell {
        changed.push("shell");
    }
    if old.outputs != inputs.outputs {
        changed.push("outputs");
    }
    if old.runner != inputs.runner {
        changed.push("runner");
    }
    Ok(Reuse::Miss {
        compared_with: crate::pass_name(&earlier.key).to_string(),
        changed,
        files,
        earlier_source: earlier.source.clone(),
    })
}

/// The files that differ between two trees, from their manifests.
pub fn compare(old: &Manifest, new: &Manifest) -> FileChanges {
    let (old, new) = (&old.entries, &new.entries);
    let (mut added, mut removed, mut changed, mut omitted) = (vec![], vec![], vec![], 0);
    // One limit shared by the three lists.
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
    FileChanges {
        added,
        removed,
        changed,
        omitted,
    }
}
