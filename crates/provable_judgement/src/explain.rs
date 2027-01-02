use crate::manifest::{Entry, Manifest, read_manifest};
use crate::{KeyInputs, Pass, Source, newest_pass};
use provable_records::Store;
use provable_steps::StepRecord;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Whether a check's pass was reused, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Reuse {
    /// A stored pass under the same key stood in for the check.
    Hit { pass: String, run: String },
    /// A pass is stored under the key and the run was asked to run the check again
    /// (`--recheck`), to see whether it ends as the pass says.
    Recheck { pass: String, run: String },
    /// A pass is stored under the key, and a later run, `by`, failed under the same key:
    /// the pass says what happened once, so the check runs.
    Contradicted { pass: String, run: String, by: String },
    /// A pass is stored under the key, and the check has not passed on the version of the
    /// system this machine has `now`: it runs once more there. `was` is the version the pass
    /// was made on, when it says.
    SystemUpdated {
        pass: String,
        run: String,
        was: Option<String>,
        now: String,
    },
    /// The check has no stored pass at all.
    FirstRun,
    /// The check declares `reuse = false`: it reads what its key does not hold, so it runs every
    /// time, whether or not a pass is stored under its key.
    Always,
    /// A pass under this key is stored, but the store no longer has the outputs it made,
    /// and they are needed: a check that consumes them may run, or the check was asked for.
    OutputsGone {
        pass: String,
        /// The store path the pass names.
        outputs: String,
    },
    /// No pass under this key; the newest pass of the same check had another.
    Miss {
        /// The stored pass compared with.
        compared_with: String,
        /// The key fields that differ: `system`, `command`, `inputs`, `shell`, `env`,
        /// `outputs`, `consumes`, `item`, `copies`, `generates`, `host`, `network`, `gpu`,
        /// `borrows`, `selected`, `runner`.
        changed: Vec<String>,
        /// For `inputs`, the files that differ, from the two passes' manifests.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<FileChanges>,
        /// For `env`, each variable that differs, and its two values.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        env: Vec<EnvChange>,
        /// For `consumes`, each consumed outputs that differ, and their files.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        consumed: Vec<ConsumedChange>,
        /// For `item`, a family member's item as it is now, and its files that differ.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<Box<ItemChange>>,
        /// The commit the earlier pass was run from, when its flake is a Git repository: with
        /// the step record's own `source`, `git diff <earlier> -- <files>` shows the change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earlier_source: Option<Source>,
    },
}

/// The files that differ between two input trees, by path relative to each tree.
/// Directories are not listed; their files are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    /// How many paths were left out of the lists above, past the limit.
    pub omitted: usize,
}

/// A declared variable that differs between the earlier pass and now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvChange {
    pub variable: String,
    /// Its value in the earlier pass; `None` when it was not declared.
    pub earlier: Option<String>,
    /// Its value now; `None` when it no longer is declared.
    pub now: Option<String>,
}

/// Consumed outputs that differ between the earlier pass and now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumedChange {
    /// The variable the check reads them by.
    pub variable: String,
    /// The check that made them: now, or in the earlier pass when the check no longer
    /// consumes them.
    pub check: String,
    /// Their store path in the earlier pass; `None` when it did not consume them.
    pub earlier: Option<String>,
    /// Their store path now; `None` when the check no longer consumes them.
    pub now: Option<String>,
    /// The files that differ, from the two manifests, when both are consumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FileChanges>,
}

/// A family member's item that differs between the earlier pass and now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemChange {
    /// The variable the member reads its item by.
    pub variable: String,
    /// The check whose outputs hold the item.
    pub check: String,
    pub name: String,
    /// The files of the item that differ, from the two manifests, when its content does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FileChanges>,
}

impl FileChanges {
    /// For a person: how many files differ and the first five, `(2 files: +a ~b)`.
    fn listed(&self) -> String {
        let paths: Vec<String> = self
            .added
            .iter()
            .map(|p| format!("+{p}"))
            .chain(self.removed.iter().map(|p| format!("-{p}")))
            .chain(self.changed.iter().map(|p| format!("~{p}")))
            .take(5)
            .collect();
        let total = self.added.len() + self.removed.len() + self.changed.len() + self.omitted;
        let files = if total == 1 { "file" } else { "files" };
        let more = if total > paths.len() { " ..." } else { "" };
        format!("({total} {files}: {}{more})", paths.join(" "))
    }
}

/// The most paths [`FileChanges`] lists in all.
pub const FILE_LIMIT: usize = 50;

/// A commit as a person reads it: its first 12 digits, and whether the tree had changes no
/// commit holds.
fn short(source: &Source) -> String {
    let revision = provable_steps::short(&source.revision);
    if source.dirty {
        format!("{revision} with uncommitted changes")
    } else {
        revision.to_owned()
    }
}

impl Reuse {
    /// What `record` says of its step's reuse; none when it says nothing, as of a step that
    /// ended before its key was looked up.
    pub fn of(record: &StepRecord) -> Option<Reuse> {
        Reuse::deserialize(record.observed("reuse")).ok()
    }

    /// Why the step ran, each part by itself: a file that changed, wherever its key holds
    /// it, and otherwise the part of the key.
    pub fn reasons(&self) -> BTreeSet<String> {
        let (changed, files, consumed, item) = match self {
            Reuse::Miss {
                changed,
                files,
                consumed,
                item,
                ..
            } => (changed, files, consumed, item),
            Reuse::Hit { .. } => return BTreeSet::from(["hit".to_owned()]),
            Reuse::Recheck { .. } => return BTreeSet::from(["recheck".to_owned()]),
            Reuse::Contradicted { .. } => return BTreeSet::from(["contradicted".to_owned()]),
            Reuse::SystemUpdated { .. } => return BTreeSet::from(["system updated".to_owned()]),
            Reuse::FirstRun => return BTreeSet::from(["no earlier pass".to_owned()]),
            Reuse::Always => return BTreeSet::from(["not reused".to_owned()]),
            Reuse::OutputsGone { .. } => return BTreeSet::from(["outputs gone".to_owned()]),
        };
        let mut found = BTreeSet::new();
        for part in changed {
            // The parts of a key that hold files, each with those that changed.
            let held: Vec<&FileChanges> = match part.as_str() {
                "inputs" => files.iter().collect(),
                "item" => item.iter().filter_map(|item| item.files.as_ref()).collect(),
                "consumes" => consumed.iter().filter_map(|one| one.files.as_ref()).collect(),
                _ => vec![],
            };
            let files: Vec<&String> = held
                .into_iter()
                .flat_map(|files| files.added.iter().chain(&files.removed).chain(&files.changed))
                // An input that is one file has no name of its own.
                .filter(|file| *file != ".")
                .collect();
            let moved = if files.is_empty() { vec![part] } else { files };
            found.extend(moved.into_iter().map(|what| format!("{what} changed")));
        }
        found
    }

    /// One line for a person: what was reused, or what made the check run.
    pub fn summary(&self) -> String {
        match self {
            Reuse::Hit { run, .. } => format!("reused the pass from run {run}"),
            Reuse::Recheck { run, .. } => format!("ran: asked to run again, to recheck its pass from run {run}"),
            Reuse::Contradicted { run, by, .. } => {
                format!("ran: its pass from run {run} was contradicted by run {by}, which failed under the same key")
            }
            Reuse::SystemUpdated { run, was, now, .. } => {
                let was = match was {
                    Some(was) => format!("was made on {was}"),
                    None => "does not say what system it was made on".to_owned(),
                };
                format!("ran: it has not passed on {now}, which this machine has now; its pass from run {run} {was}")
            }
            Reuse::FirstRun => "ran: no earlier pass".into(),
            Reuse::Always => "ran: it runs every time (`reuse = false`)".into(),
            Reuse::OutputsGone { outputs, .. } => {
                format!("ran: the outputs of its pass are needed and are no longer in the store ({outputs})")
            }
            Reuse::Miss {
                changed,
                files,
                env,
                consumed,
                item,
                earlier_source,
                ..
            } => {
                let mut line = format!("ran: {} changed", changed.join(", "));
                if let Some(earlier) = earlier_source {
                    line.push_str(&format!(" since {}", short(earlier)));
                }
                if let Some(files) = files {
                    line.push_str(&format!(" {}", files.listed()));
                }
                for change in env {
                    line.push_str(&format!("; {}", change.variable));
                    match (&change.earlier, &change.now) {
                        (Some(earlier), Some(now)) => line.push_str(&format!(" was {earlier}, now {now}")),
                        (None, Some(now)) => line.push_str(&format!(" is newly set, to {now}")),
                        (_, None) => line.push_str(" is no longer set"),
                    }
                }
                for change in consumed {
                    line.push_str(&format!("; {}, the outputs of {}", change.variable, change.check));
                    match (&change.earlier, &change.now, &change.files) {
                        (None, _, _) => line.push_str(", is newly consumed"),
                        (_, None, _) => line.push_str(", is no longer consumed"),
                        (_, _, Some(files)) => line.push_str(&format!(" {}", files.listed())),
                        _ => {}
                    }
                }
                if let Some(item) = item {
                    line.push_str(&format!("; {}, item {} of {}", item.variable, item.name, item.check));
                    if let Some(files) = &item.files {
                        line.push_str(&format!(" {}", files.listed()));
                    }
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
    let mut env = vec![];
    if old.env != inputs.env {
        changed.push("env");
        let variables: std::collections::BTreeSet<&String> = old.env.keys().chain(inputs.env.keys()).collect();
        for variable in variables {
            let (earlier, now) = (old.env.get(variable), inputs.env.get(variable));
            if earlier != now {
                env.push(EnvChange {
                    variable: variable.clone(),
                    earlier: earlier.cloned(),
                    now: now.cloned(),
                });
            }
        }
    }
    if old.outputs != inputs.outputs {
        changed.push("outputs");
    }
    let mut consumed = vec![];
    if old.consumes != inputs.consumes {
        changed.push("consumes");
        let variables: std::collections::BTreeSet<&String> =
            old.consumes.keys().chain(inputs.consumes.keys()).collect();
        for variable in variables {
            let (earlier, now) = (old.consumes.get(variable), inputs.consumes.get(variable));
            if earlier == now {
                continue;
            }
            let files = match (earlier, now) {
                (Some(earlier), Some(now)) if earlier.path != now.path => Some(compare(
                    &read_manifest(store, &earlier.manifest)?,
                    &read_manifest(store, &now.manifest)?,
                )),
                _ => None,
            };
            consumed.push(ConsumedChange {
                variable: variable.clone(),
                check: now.or(earlier).map(|c| c.check.clone()).unwrap_or_default(),
                earlier: earlier.map(|c| c.path.clone()),
                now: now.map(|c| c.path.clone()),
                files,
            });
        }
    }
    let item = match &inputs.item {
        now if *now == old.item => None,
        now => {
            changed.push("item");
            let files = match (&old.item, now) {
                (Some(earlier), Some(now)) if earlier.manifest != now.manifest => Some(compare(
                    &read_manifest(store, &earlier.manifest)?,
                    &read_manifest(store, &now.manifest)?,
                )),
                _ => None,
            };
            now.as_ref().map(|now| {
                Box::new(ItemChange {
                    variable: now.variable.clone(),
                    check: now.check.clone(),
                    name: now.name.clone(),
                    files,
                })
            })
        }
    };
    if old.copies != inputs.copies {
        changed.push("copies");
    }
    if old.generates != inputs.generates {
        changed.push("generates");
    }
    if old.host != inputs.host {
        changed.push("host");
    }
    if old.network != inputs.network {
        changed.push("network");
    }
    if old.gpu != inputs.gpu {
        changed.push("gpu");
    }
    if old.borrows != inputs.borrows {
        changed.push("borrows");
    }
    if old.selected != inputs.selected {
        changed.push("selected");
    }
    if old.runner != inputs.runner {
        changed.push("runner");
    }
    Ok(Reuse::Miss {
        compared_with: crate::pass_name(&earlier.key).to_string(),
        changed: changed.into_iter().map(str::to_owned).collect(),
        files,
        env,
        consumed,
        item,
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
