//! The crates a repository takes from the repository of one of its flake inputs: the input
//! gives its Nix parts, and Cargo has its crates from the same source, at a commit that
//! `Cargo.lock` names beside the one `flake.lock` does.
//!
//! A take moves these with the input (`provable.takes.<input>.crates`), but only when what
//! they are built from is different at the new commit. Cargo names a crate by its commit, so
//! moving one that is the same builds it, and everything that uses it, again for nothing.
//!
//! What a crate is built from is its own folder, and the `[workspace]` sections of each
//! manifest in a folder above it, which it may inherit from. The crates of the repository
//! that it uses are in `Cargo.lock` too, and are held to the same. `provable.lib.cargoPin`
//! (nix/lib.nix) holds a repository's two locks to this rule.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use provable_supervise::git::git;

/// The crates of one repository that a `Cargo.lock` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crates {
    /// The commit they are at.
    pub at: String,
    pub names: Vec<String>,
}

/// What `key = "value"` says in `text`, the first time it does.
fn said<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        line.strip_prefix(key)?
            .trim_start()
            .strip_prefix('=')?
            .trim_start()
            .strip_prefix('"')?
            .split('"')
            .next()
    })
}

impl Crates {
    /// Those from the repository at `url` in the text of a `Cargo.lock`.
    pub fn of(lock: &str, url: &str) -> Result<Crates, String> {
        let mut at = BTreeSet::new();
        let mut names = vec![];
        for package in lock.split("[[package]]").skip(1) {
            let Some(rest) = said(package, "source").and_then(|source| source.strip_prefix(&format!("git+{url}")))
            else {
                continue;
            };
            // The rest of a longer address is another repository's.
            if let (Some(name), true, Some((_, commit))) = (
                said(package, "name"),
                rest.starts_with(['?', '#']),
                rest.split_once('#'),
            ) {
                at.insert(commit.to_owned());
                names.push(name.to_owned());
            }
        }
        let mut at = at.into_iter();
        match (at.next(), at.next()) {
            (Some(at), None) => Ok(Crates { at, names }),
            (None, _) => Err(format!("Cargo.lock names no crate of {url}")),
            (Some(one), Some(other)) => Err(format!("Cargo.lock names crates of {url} at {one} and at {other}")),
        }
    }

    /// What they are built from that is different at the commit `to`, in words: none when
    /// each would be built the same. `repository` has both commits.
    pub fn changed(&self, repository: &Path, to: &str) -> Result<Vec<String>, String> {
        let before = At::read(repository, &self.at)?;
        let after = At::read(repository, to)?;
        let mut changed = BTreeSet::new();
        for name in &self.names {
            match (before.folder(name), after.folder(name)) {
                (Some(was), Some(is)) if was == is => {
                    if before.tree(was)? != after.tree(is)? {
                        changed.insert(name.clone());
                    }
                    for above in Path::new(was).ancestors().skip(1) {
                        let above = above.to_string_lossy();
                        if before.workspace(&above) != after.workspace(&above) {
                            changed.insert(format!("the workspace {name} is in"));
                        }
                    }
                }
                _ => {
                    changed.insert(format!("where {name} is"));
                }
            }
        }
        Ok(changed.into_iter().collect())
    }

    /// Name the commit `to` in place of the one they are at, in `Cargo.lock` and in every
    /// manifest of `checkout` that names it.
    pub fn moved(&self, checkout: &Path, url: &str, to: &str) -> Result<(), String> {
        let mut manifests = 0;
        for file in git(checkout, &["ls-files", "--", "*Cargo.toml", "Cargo.lock"])?.lines() {
            let path = checkout.join(file);
            let text = fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
            let moved: String = text
                .split_inclusive('\n')
                .map(|line| match line.contains(url) {
                    true => line.replace(&self.at, to),
                    false => line.to_owned(),
                })
                .collect();
            if moved != text {
                fs::write(&path, moved).map_err(|e| format!("{file}: {e}"))?;
                manifests += usize::from(file != "Cargo.lock");
            }
        }
        match manifests {
            0 => Err(format!(
                "no Cargo.toml names a crate of {url} with rev = \"{}\", the commit Cargo.lock has",
                self.at
            )),
            _ => Ok(()),
        }
    }
}

/// A repository's manifests at one commit.
struct At<'a> {
    repository: &'a Path,
    commit: &'a str,
    /// The folder of each, from the root (empty for the root's own), with its text.
    manifests: Vec<(String, String)>,
}

impl<'a> At<'a> {
    fn read(repository: &'a Path, commit: &'a str) -> Result<At<'a>, String> {
        let files = git(repository, &["ls-tree", "-r", "--name-only", "-z", commit])?;
        let manifests = files
            .split('\0')
            .filter_map(|file| match file.strip_suffix("Cargo.toml")? {
                "" => Some(""),
                folder => folder.strip_suffix('/'),
            })
            .map(|folder| {
                let file = match folder {
                    "" => "Cargo.toml".to_owned(),
                    folder => format!("{folder}/Cargo.toml"),
                };
                Ok((
                    folder.to_owned(),
                    git(repository, &["show", &format!("{commit}:{file}")])?,
                ))
            })
            .collect::<Result<_, String>>()?;
        Ok(At {
            repository,
            commit,
            manifests,
        })
    }

    /// The folder of the crate `name`.
    fn folder(&self, name: &str) -> Option<&str> {
        self.manifests
            .iter()
            .find(|(_, text)| {
                text.split_once("[package]")
                    .is_some_and(|(_, package)| said(package, "name") == Some(name))
            })
            .map(|(folder, _)| folder.as_str())
    }

    /// What Git names the whole of a folder's content by.
    fn tree(&self, folder: &str) -> Result<String, String> {
        git(self.repository, &["rev-parse", &format!("{}:{folder}", self.commit)])
    }

    /// The `[workspace]` sections of the manifest in `folder`, without its empty lines.
    fn workspace(&self, folder: &str) -> Option<String> {
        let (_, text) = self.manifests.iter().find(|(at, _)| at == folder)?;
        let mut within = false;
        Some(
            text.lines()
                .filter(|line| {
                    if line.starts_with('[') {
                        within = line.starts_with("[workspace");
                    }
                    within && !line.trim().is_empty()
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
}
