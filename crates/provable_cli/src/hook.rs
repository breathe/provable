//! A development shell that follows where a person is: loaded on entering a project, loaded
//! again when the project's shell changes, taken away on leaving.
//!
//! `provable shell-hook` prints a few lines for a person's shell to evaluate once. Before
//! each prompt they evaluate what `provable shell-env --within DIR` prints, which is
//! [`prompt`]: nothing while the session has the shell of the project it is in, else the
//! lines that make it so. What was there before a shell was loaded travels with the session
//! in `PROVABLE_SHELL_BEFORE`, so the shell can be taken away again, also by a shell started
//! from this one.
//!
//! [`deferred`] is the same idea for a harness that evaluates a file before each command: one
//! line that loads the shell each time, so no command runs in a shell loaded before the
//! project changed.

use crate::nix::Nix;
use crate::run::{SHELL_VARIABLE, Session};
use crate::shell::quote;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The variable holding what a session had before `provable shell-env --within` loaded a
/// shell into it: a JSON object of each variable the shell set and the value it had, `null`
/// for none. Only a shell loaded this way has it, and only such a shell is taken away or
/// replaced.
pub const BEFORE_VARIABLE: &str = "PROVABLE_SHELL_BEFORE";

/// The file, in a shell's root, naming the key of the files the shell last failed to load
/// from: a prompt says a failure once, not before every prompt.
pub const FAILED_FILE: &str = "failed";

/// The language of the lines printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `export` and `unset`, for sh, bash and zsh.
    Posix,
    /// `set -gx` and `set -e`, for fish.
    Fish,
}

impl Format {
    pub fn named(name: &str) -> Option<Format> {
        match name {
            "posix" => Some(Format::Posix),
            "fish" => Some(Format::Fish),
            _ => None,
        }
    }

    /// One line setting `name` to `value`, exported.
    fn set(self, name: &str, value: &str) -> String {
        match self {
            Format::Posix => format!("export {name}={}\n", quote(value)),
            // A variable named like a path list is one for fish too: split on colons, and
            // joined by them for a child, which is what the value means.
            Format::Fish if name.ends_with("PATH") => format!("set -gx --path {name} {}\n", quote_fish(value)),
            Format::Fish => format!("set -gx {name} {}\n", quote_fish(value)),
        }
    }

    /// One line taking `name` away.
    fn unset(self, name: &str) -> String {
        match self {
            Format::Posix => format!("unset {name}\n"),
            Format::Fish => format!("set -e {name}\n"),
        }
    }
}

/// `value` as one single-quoted fish word.
fn quote_fish(value: &str) -> String {
    format!("'{}'", value.replace('\\', r"\\").replace('\'', r"\'"))
}

/// The lines that set `session`'s variables over `caller`'s environment, each value written
/// out: what `provable shell-env --format` prints.
pub fn exports(session: &Session, format: Format, caller: impl Fn(&str) -> Option<String>) -> String {
    session
        .resolved(caller)
        .iter()
        .map(|(name, value)| format.set(name, value))
        .collect()
}

/// The project `directory` is in: the nearest folder at or above it holding a `flake.nix`,
/// when that folder is in one of `within`. Nothing is loaded from a project a person has not
/// named a folder for, since a shell's programs run in place of the person's own.
pub fn project(directory: &Path, within: &[PathBuf]) -> Option<PathBuf> {
    let directory = directory.canonicalize().ok()?;
    let flake = directory.ancestors().find(|dir| dir.join("flake.nix").is_file())?;
    within
        .iter()
        .filter_map(|allowed| allowed.canonicalize().ok())
        .any(|allowed| flake.starts_with(allowed))
        .then(|| flake.to_owned())
}

/// What a prompt evaluates, and what it is told.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Prompt {
    /// Lines for the session's shell to evaluate; empty when nothing changes.
    pub evaluate: String,
    /// What happened, for standard error; `None` when nothing did.
    pub said: Option<String>,
}

/// What a session in `directory` evaluates before its prompt to have the shell of the
/// project it is in (`attribute` of it, the default shell when `None`), and no shell outside
/// one. `caller` looks up the session's variables.
///
/// - In a project, with no shell: the shell is loaded.
/// - With the project's shell as it is now: nothing.
/// - With the project's shell as it was, or another project's: what was there before is
///   restored and the shell that belongs is loaded.
/// - Outside a project: what was there before is restored.
///
/// A shell this did not load (one from `provable shell`, with no `PROVABLE_SHELL_BEFORE`) is
/// left as it is. A shell that cannot be loaded leaves the session as it is too, and is said
/// once for each state of the project's files.
pub fn prompt(
    nix: &dyn Nix,
    directory: &Path,
    within: &[PathBuf],
    attribute: Option<&str>,
    cache: &Path,
    format: Format,
    caller: &dyn Fn(&str) -> Option<String>,
) -> Prompt {
    let loaded = caller(SHELL_VARIABLE).filter(|loaded| !loaded.is_empty());
    let before: Option<BTreeMap<String, Option<String>>> =
        caller(BEFORE_VARIABLE).and_then(|json| serde_json::from_str(&json).ok());
    if loaded.is_some() && before.is_none() {
        return Prompt::default();
    }
    let before = before.unwrap_or_default();
    let target = project(directory, within);
    let from = loaded
        .as_deref()
        .and_then(|loaded| loaded.split_once(' '))
        .and_then(|(_, from)| from.rsplit_once('#'))
        .map(|(flake, _)| PathBuf::from(flake));
    let Some(flake) = &target else {
        // Outside a project: nothing to do, or the loaded shell goes.
        let Some(from) = from else {
            return Prompt::default();
        };
        return Prompt {
            evaluate: restore(&before, format),
            said: Some(format!("provable: left {}, its shell is unloaded", from.display())),
        };
    };
    let new = match hook_session(nix, flake, attribute, cache) {
        Ok(new) => new,
        Err(said) => {
            return Prompt {
                evaluate: String::new(),
                said,
            };
        }
    };
    if loaded.as_deref() == Some(new.loaded()) {
        return Prompt::default();
    }
    // The session as it was before any shell: what the new one is loaded over.
    let base = |name: &str| match before.get(name) {
        Some(value) => value.clone(),
        None => caller(name),
    };
    let set = new.resolved(base);
    let mut kept: BTreeMap<String, Option<String>> = set.iter().map(|(name, _)| (name.clone(), base(name))).collect();
    kept.insert(BEFORE_VARIABLE.into(), None);
    let mut evaluate = restore(&before, format);
    for (name, value) in &set {
        evaluate.push_str(&format.set(name, value));
    }
    let kept = serde_json::to_string(&kept).expect("variables are JSON");
    evaluate.push_str(&format.set(BEFORE_VARIABLE, &kept));
    let said = match &from {
        Some(from) if from == flake => format!("provable: the shell of {} changed, loaded again", flake.display()),
        _ => format!("provable: loaded the shell of {}", flake.display()),
    };
    Prompt {
        evaluate,
        said: Some(said),
    }
}

/// The lines that put back each variable of `before`.
fn restore(before: &BTreeMap<String, Option<String>>, format: Format) -> String {
    before
        .iter()
        .map(|(name, value)| match value {
            Some(value) => format.set(name, value),
            None => format.unset(name),
        })
        .collect()
}

/// The session of `flake` for a prompt. An error is said (`Err(Some)`) the first time for a
/// state of the project's files, and after that is silent (`Err(None)`) without evaluating
/// again until a file changes.
fn hook_session(nix: &dyn Nix, flake: &Path, attribute: Option<&str>, cache: &Path) -> Result<Session, Option<String>> {
    let failed = || {
        let attribute = match attribute {
            Some(attribute) => attribute.to_owned(),
            None => crate::run::default_shell(&nix.system().ok()?),
        };
        Some(crate::roots::shell_root(cache, flake, &attribute).join(FAILED_FILE))
    };
    let key = crate::tree::key(flake);
    let failed = key.as_ref().and_then(|_| failed());
    if let (Some(key), Some(failed)) = (&key, &failed)
        && fs::read_to_string(failed).is_ok_and(|was| &was == key)
    {
        return Err(None);
    }
    match crate::run::session_keyed(nix, flake, attribute, cache, key.clone()) {
        Ok(session) => {
            if let Some(failed) = &failed {
                let _ = fs::remove_file(failed);
            }
            Ok(session)
        }
        Err(error) => {
            // Kept in the shell's root, which the next check removes once it is unused.
            if let (Some(key), Some(failed)) = (&key, &failed)
                && let Some(root) = failed.parent()
                && crate::roots::mark_used(root).is_ok()
            {
                let _ = fs::write(failed, key);
            }
            Err(Some(format!(
                "provable: the shell of {} could not be loaded: {error}",
                flake.display()
            )))
        }
    }
}

/// The shells `provable shell-hook` knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Fish,
    Zsh,
}

impl Shell {
    pub fn named(name: &str) -> Option<Shell> {
        match name {
            "bash" => Some(Shell::Bash),
            "fish" => Some(Shell::Fish),
            "zsh" => Some(Shell::Zsh),
            _ => None,
        }
    }
}

/// What `provable shell-hook` prints: lines that, evaluated once by a person's `shell`, make
/// it evaluate `provable shell-env --within` before each prompt, for projects in `within`.
/// `provable` is the command to call and `attribute` the shell asked for, both written out,
/// so a prompt starts one program and asks Nix nothing while the shell is current.
pub fn script(shell: Shell, provable: &Path, within: &[PathBuf], attribute: &str, cache: &Path) -> String {
    let word = |text: &str| match shell {
        Shell::Fish => quote_fish(text),
        Shell::Bash | Shell::Zsh => quote(text),
    };
    let mut call = format!(
        "{} shell-env --format {} --cache {}",
        word(&provable.display().to_string()),
        if shell == Shell::Fish { "fish" } else { "posix" },
        word(&cache.display().to_string()),
    );
    for dir in within {
        call.push_str(&format!(" --within {}", word(&dir.display().to_string())));
    }
    call.push_str(&format!(" {}", word(attribute)));
    match shell {
        Shell::Fish => format!("function __provable_shell --on-event fish_prompt\n    {call} | source\nend\n"),
        // The last command's status is the prompt's to show: the hook gives it back.
        Shell::Zsh => format!(
            "__provable_shell() {{\n    local last=$?\n    eval \"$({call})\"\n    return $last\n}}\n\
             autoload -Uz add-zsh-hook\nadd-zsh-hook precmd __provable_shell\n"
        ),
        Shell::Bash => format!(
            "__provable_shell() {{\n    local last=$?\n    eval \"$({call})\"\n    return $last\n}}\n\
             PROMPT_COMMAND=\"__provable_shell${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}\"\n"
        ),
    }
}

/// What `provable shell-env --deferred` prints: one line for a POSIX shell that loads the
/// shell at `attribute` of `flake` each time it is evaluated, by calling `provable` then. A
/// harness that evaluates a file before each command keeps this line there in place of the
/// variables, and every command gets the shell the project has at that moment.
///
/// `provable` is held from garbage collection ([`hold_command`]).
pub fn deferred(
    nix: &dyn Nix,
    provable: &Path,
    flake: &Path,
    attribute: Option<&str>,
    cache: &Path,
) -> Result<String, String> {
    let attribute = match attribute {
        Some(attribute) => attribute.to_owned(),
        None => crate::run::default_shell(&nix.system()?),
    };
    let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
    hold_command(nix, provable, cache)?;
    Ok(format!(
        "eval \"$({} shell-env --flake {} --cache {} {})\"\n",
        quote(&provable.display().to_string()),
        quote(&flake.display().to_string()),
        quote(&cache.display().to_string()),
        quote(&attribute),
    ))
}

/// The link, in its root, holding a `provable` that a session's lines name.
pub const COMMAND_LINK: &str = "provable";

/// Hold `provable`, which lines a session keeps are about to name, from garbage collection,
/// when it is in the store. Each `provable` has a root of its own, so a session that names a
/// newer one takes nothing from the sessions that name this one.
pub fn hold_command(nix: &dyn Nix, provable: &Path, cache: &Path) -> Result<(), String> {
    let Some(held) = store_path(nix.store(), provable) else {
        return Ok(());
    };
    let root = crate::roots::command_root(cache, &held);
    let kept = if fs::read_link(root.join(COMMAND_LINK)).is_ok_and(|to| to == Path::new(&held)) {
        // Held already: a shell that starts asks Nix nothing for it.
        crate::roots::mark_used(&root).map_err(|error| format!("{}: {error}", root.display()))
    } else {
        crate::roots::hold(nix, &root, COMMAND_LINK, COMMAND_LINK, &[held])
    };
    kept.map_err(|error| format!("provable itself could not be held from garbage collection: {error}"))
}

/// Say that a session's lines called `provable` now, if one ever named it: its root is kept
/// for its time to live from here.
pub fn command_used(nix: &dyn Nix, provable: &Path, cache: &Path) -> Result<(), String> {
    let Some(held) = store_path(nix.store(), provable) else {
        return Ok(());
    };
    let root = crate::roots::command_root(cache, &held);
    if !root.exists() {
        return Ok(());
    }
    crate::roots::mark_used(&root).map_err(|error| format!("{}: {error}", root.display()))
}

/// The store path `file` is in, if it is in `store`.
fn store_path(store: &str, file: &Path) -> Option<String> {
    let inside = file.strip_prefix(store).ok()?;
    let name = inside.components().next()?;
    Some(Path::new(store).join(name).display().to_string())
}
