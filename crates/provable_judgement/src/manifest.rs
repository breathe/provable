//! A tree's manifest: each path it holds, and for a file its SHA-256 and executable bit, for
//! a symbolic link its target. A pass records its inputs' manifest, so explain compares an
//! earlier tree with the current one from records alone, whether or not the earlier tree is
//! still in the Nix store. A manifest is stored once under the hash of its record, so passes
//! of the same tree share it.

use provable_records::{Created, Name, Schema, Store, hash};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

/// What a path in a tree is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Entry {
    File { sha256: String, executable: bool },
    Link { target: String },
    Directory,
}

/// Every path in a tree, relative to its root; the root itself is `.`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub entries: BTreeMap<String, Entry>,
}

impl Schema for Manifest {
    const SCHEMA: &'static str = "provable.manifest.v1";
}

impl Manifest {
    /// The manifest of the file, link or directory at `root`.
    pub fn of(root: &Path) -> io::Result<Manifest> {
        let mut entries = BTreeMap::new();
        walk(root, "", &mut entries)?;
        Ok(Manifest { entries })
    }

    /// The names of the entries at the top of the tree, in order: none for a tree that is a
    /// file or a link.
    pub fn top(&self) -> Vec<String> {
        self.children(None)
    }

    /// The names of the entries directly inside `dir`, or at the top of the tree when `dir`
    /// is `None`, in order.
    pub fn children(&self, dir: Option<&str>) -> Vec<String> {
        match dir {
            None => self
                .entries
                .keys()
                .filter(|path| path.as_str() != "." && !path.contains('/'))
                .cloned()
                .collect(),
            Some(dir) => {
                let prefix = format!("{dir}/");
                self.entries
                    .keys()
                    .filter_map(|path| path.strip_prefix(&prefix))
                    .filter(|rest| !rest.contains('/'))
                    .map(str::to_owned)
                    .collect()
            }
        }
    }

    /// Follow a relative symbolic link at `path` whose target stays within this manifest's
    /// tree, up to 8 hops. Non-links, absolute links, and links whose target escapes above
    /// the tree's root are returned unchanged. A link that stays inside the tree and names
    /// no entry, or a cycle, returns an error.
    pub fn resolve_internal(&self, path: &str) -> Result<String, String> {
        let mut current = path.to_owned();
        for _ in 0..8 {
            let Some(Entry::Link { target }) = self.entries.get(&current) else {
                return Ok(current);
            };
            if target.starts_with('/') {
                return Ok(current);
            }
            let mut parts: Vec<&str> = match current.rsplit_once('/') {
                Some((parent, _)) => parent.split('/').collect(),
                None => vec![],
            };
            let mut escaped = false;
            for segment in target.split('/') {
                match segment {
                    "" | "." => {}
                    ".." => {
                        if parts.pop().is_none() {
                            escaped = true;
                            break;
                        }
                    }
                    other => parts.push(other),
                }
            }
            if escaped || parts.is_empty() {
                return Ok(current);
            }
            let next = parts.join("/");
            if !self.entries.contains_key(&next) {
                return Err(format!(
                    "symbolic link {current:?} points to {next:?}, which is not in the outputs"
                ));
            }
            current = next;
        }
        Err(format!("symbolic link {path:?} loops within the outputs"))
    }

    /// The manifest of the entry `name` at the top of the tree, as [`Manifest::of`] gives it
    /// for that entry alone; `None` when the tree has no such entry.
    pub fn under(&self, name: &str) -> Option<Manifest> {
        let prefix = format!("{name}/");
        let entries: BTreeMap<String, Entry> = self
            .entries
            .iter()
            .filter_map(|(path, entry)| {
                let relative = if path == name { "." } else { path.strip_prefix(&prefix)? };
                Some((relative.to_owned(), entry.clone()))
            })
            .collect();
        (!entries.is_empty()).then_some(Manifest { entries })
    }

    /// The name this manifest is stored at: `manifests/<sha256 of its record>.json`.
    pub fn name(&self) -> Result<Name, provable_records::Error> {
        let bytes = provable_records::encode(self)?;
        Ok(Name::new(format!("{MANIFESTS}/{}.json", hash(bytes))).expect("lower-case hex"))
    }
}

const MANIFESTS: &str = "manifests";

fn walk(root: &Path, relative: &str, into: &mut BTreeMap<String, Entry>) -> io::Result<()> {
    let path = if relative.is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let meta = fs::symlink_metadata(&path)?;
    let kind = meta.file_type();
    let entry = if kind.is_symlink() {
        Entry::Link {
            target: fs::read_link(&path)?.to_string_lossy().into_owned(),
        }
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
        Entry::File {
            sha256: hash(fs::read(&path)?),
            executable: meta.permissions().mode() & 0o111 != 0,
        }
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

/// Store `manifest` under its name and return the name. A manifest already stored is
/// confirmed, not written again.
pub fn record_manifest(store: &dyn Store, manifest: &Manifest) -> Result<Name, provable_records::Error> {
    let name = manifest.name()?;
    let _: Created = provable_records::create(store, &name, manifest)?;
    Ok(name)
}

/// The manifest stored at `name`. A missing one is an error: a pass names only a manifest it
/// stored, and records are never removed.
pub fn read_manifest(store: &dyn Store, name: &str) -> Result<Manifest, provable_records::Error> {
    let name = Name::new(name)?;
    provable_records::read(store, &name)?.ok_or(provable_records::Error::Schema {
        expected: Manifest::SCHEMA,
        found: Some(format!("no record at {name}")),
    })
}
