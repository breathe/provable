//! What a passing check's command made: what it generated held to what is committed, and
//! its outputs, stored, held, and compared with an earlier pass's.

use crate::nix::Nix;
use crate::passes::Records;
use crate::roots::{OutputsError, Released, hold_outputs};
use provable_judgement::keying::Refused;
use provable_judgement::{Manifest, NotCommitted, Outputs, compare, judge_generated, read_manifest, record_manifest};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// The most a generated or committed file may hold for its differing lines to be shown.
const DIFF_BYTES: u64 = 64 << 10;
/// The most differing lines shown for one file.
const DIFF_LINES: usize = 20;

/// The lines `committed` has and `made` has not, each after `-`, then the lines `made` has
/// and `committed` has not, each after `+`: enough to see what a small text file's change
/// is. Nothing for a file that is large or not text.
fn differing_lines(committed: &Path, made: &Path) -> Option<Vec<String>> {
    let text = |path: &Path| {
        let small = fs::metadata(path).is_ok_and(|meta| meta.len() <= DIFF_BYTES);
        match fs::read(path) {
            Ok(bytes) if small => String::from_utf8(bytes).ok(),
            // A file that is not committed has no lines.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
            _ => None,
        }
    };
    let (old, new) = (text(committed)?, text(made)?);
    let only = |sign: char, from: &str, other: &str| -> Vec<String> {
        let other: BTreeSet<&str> = other.lines().collect();
        from.lines()
            .filter(|line| !other.contains(line))
            .map(|line| format!("{sign}{line}"))
            .collect()
    };
    let mut lines = only('-', &old, &new);
    lines.extend(only('+', &new, &old));
    lines.truncate(DIFF_LINES);
    Some(lines)
}

/// A generated file that is not what is committed.
#[derive(Serialize)]
struct Differing {
    path: String,
    committed: bool,
    /// The lines that differ, of a small text file (see [`differing_lines`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    lines: Option<Vec<String>>,
}

impl Differing {
    /// For a person: the file, and the first lines that differ.
    fn shown(&self) -> String {
        let Differing { path, committed, lines } = self;
        match lines.as_deref() {
            _ if !committed => format!("{path} is not in its inputs"),
            None | Some([]) => path.clone(),
            Some(lines) => format!("{path}: {}", lines[..lines.len().min(4)].join(" ")),
        }
    }
}

/// The files the command of `name` left in `folder`, its generated files, by path relative
/// to it, when each equals the committed file at the same path in `inputs` (whose manifest
/// is `committed`). Otherwise why not, with the lines that differ.
pub(crate) fn generated(
    name: &str,
    folder: &Path,
    inputs: &Path,
    committed: &Manifest,
) -> Result<Vec<String>, Refused> {
    let shown_at = || json!({ "generated": folder.display().to_string() });
    let made = Manifest::of(folder).map_err(|error| Refused {
        code: "generated_unreadable",
        summary: format!("{name} passed but what it generated could not be read: {error}"),
        details: shown_at(),
    })?;
    let paths = match judge_generated(&made, committed) {
        Ok(files) => return Ok(files),
        Err(NotCommitted::Link(path)) => {
            return Err(Refused {
                code: "generated_refused",
                summary: format!("{name} generated {path}, a symbolic link; it generates files"),
                details: json!({ "path": path }),
            });
        }
        Err(NotCommitted::Nothing) => {
            return Err(Refused {
                code: "generated_nothing",
                summary: format!("{name} passed but generated no file, so it showed nothing to be up to date"),
                details: shown_at(),
            });
        }
        Err(NotCommitted::Differs(paths)) => paths,
    };
    let differs: Vec<Differing> = paths
        .into_iter()
        .map(|path| Differing {
            committed: committed.entries.contains_key(&path),
            lines: differing_lines(&inputs.join(&path), &folder.join(&path)),
            path,
        })
        .collect();
    let shown: Vec<String> = differs.iter().take(3).map(Differing::shown).collect();
    let more = if differs.len() > shown.len() { "; ..." } else { "" };
    Err(Refused {
        code: "generated_differs",
        summary: format!(
            "{name}: what is committed is not what it generates ({}{more}); run `provable update {name}`",
            shown.join("; ")
        ),
        details: json!({ "files": differs }),
    })
}

/// What a step record says of outputs it holds: their store path, their manifest, the root
/// folder that keeps them from collection, and the outputs that root let go for them.
pub(crate) fn held(outputs: &Outputs, root: &Path, released: Option<Released>) -> serde_json::Value {
    let mut held = json!({
        "path": outputs.path,
        "manifest": outputs.manifest,
        "root": root.display().to_string(),
    });
    if let Some(released) = released {
        held["released"] = serde_json::to_value(released).expect("plain data");
    }
    held
}

pub(crate) fn unrooted(name: &str, path: &str, root: &Path, error: String) -> Refused {
    Refused {
        code: "outputs_unrooted",
        summary: format!(
            "the outputs of {name} could not be held from garbage collection under {}",
            root.display()
        ),
        details: json!({ "error": error, "outputs": path, "root": root.display().to_string() }),
    }
}

/// Add `folder`, which a passing check's command filled, to the Nix store, hold it by
/// `root`, and store its manifest. Nothing here is skipped when it fails: outputs that are
/// not in the store, held and described make no pass.
pub(crate) fn store(
    nix: &dyn Nix,
    store: &Records,
    name: &str,
    folder: &Path,
    root: &Path,
    keep: Option<&Outputs>,
) -> Result<(Outputs, Option<Released>, Option<Outputs>), Refused> {
    let shown = folder.display().to_string();
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Err(Refused {
            code: "outputs_missing",
            summary: format!("{name} passed but left no folder at {shown}, where its outputs go"),
            details: json!({ "outputs": shown }),
        });
    }
    let path = nix
        .add_to_store(&crate::inputs::outputs_name(name), folder)
        .map_err(|error| Refused {
            code: "outputs_not_stored",
            summary: format!("{name} passed but its outputs could not be added to the Nix store"),
            details: json!({ "error": error, "outputs": shown }),
        })?;
    let described = |path: String| -> Result<Outputs, Refused> {
        let manifest = Manifest::of(Path::new(&path))
            .map_err(|error| error.to_string())
            .and_then(|manifest| record_manifest(store, &manifest).map_err(|error| error.to_string()))
            .map_err(|error| Refused {
                code: "outputs_unreadable",
                summary: format!("{name} passed but the manifest of its outputs could not be stored: {error}"),
                details: json!({ "outputs": path }),
            })?;
        Ok(Outputs {
            manifest: manifest.to_string(),
            path,
        })
    };
    // Outputs to keep that the store still has, and that these are not: they stay held, and
    // what was made now is named and left for the store to collect.
    if let Some(kept) = keep.filter(|kept| kept.path != path && Path::new(&kept.path).exists()) {
        return Ok((kept.clone(), None, Some(described(path)?)));
    }
    let released = hold_outputs(nix, root, &path).map_err(|error| {
        let error = match error {
            OutputsError::Gone => "the store no longer has them".into(),
            OutputsError::Unrooted(error) => error,
        };
        unrooted(name, &path, root, error)
    })?;
    Ok((described(path)?, released, None))
}

/// How outputs made now differ from the ones `pass` names: the earlier store path, and the
/// files that differ, from the two manifests.
pub(crate) fn differs(store: &Records, pass: &str, earlier: &Outputs, now: &Outputs) -> serde_json::Value {
    let mut differs = json!({ "pass": pass, "path": earlier.path });
    let files = read_manifest(store, &earlier.manifest)
        .and_then(|old| read_manifest(store, &now.manifest).map(|new| compare(&old, &new)));
    match files {
        Ok(files) => differs["files"] = serde_json::to_value(files).expect("plain data"),
        Err(error) => differs["files_error"] = error.to_string().into(),
    }
    differs
}
