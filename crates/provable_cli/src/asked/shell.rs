//! `provable shell`, `shell-env` and `shell-hook`, read.

use super::{cache_root, flake};
use crate::given::Given;
use crate::hook::Format;
use std::path::PathBuf;

/// `provable shell`, `shell-env` and `shell-hook`.
pub enum ShellAsked {
    Env {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// The language of the lines; POSIX `export` lines when `None`.
        format: Option<Format>,
        /// The folders whose projects a prompt loads the shell of; not a prompt when empty.
        within: Vec<PathBuf>,
        /// Print one line that loads the shell each time it is evaluated.
        deferred: bool,
        /// The shell that last loaded, not the one the flake has now.
        last: bool,
    },
    Hook {
        shell: crate::hook::Shell,
        within: Vec<PathBuf>,
        cache: PathBuf,
    },
    Start {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// As for `Env`.
        last: bool,
        /// The command to start; the caller's own shell when empty.
        command: Vec<String>,
    },
}

pub(super) fn shell_env(mut given: Given) -> Result<ShellAsked, String> {
    let format = match given.text("--format")? {
        None => None,
        Some(name) => {
            let format = Format::named(&name);
            Some(format.ok_or_else(|| given.wrong(format!("--format {name:?} is not posix or fish")))?)
        }
    };
    let within: Vec<PathBuf> = given.all("--within")?.into_iter().map(PathBuf::from).collect();
    let deferred = given.flag("--deferred");
    if deferred && (format.is_some() || !within.is_empty()) {
        return Err(given.wrong("--deferred prints one line for a POSIX shell; it takes neither --format nor --within"));
    }
    let last = given.flag("--last");
    if last && (deferred || !within.is_empty()) {
        return Err(given.wrong(
            "--last is asked for each time it is wanted; it takes neither --deferred nor --within, which load a shell by themselves",
        ));
    }
    Ok(ShellAsked::Env {
        flake: flake(&mut given)?,
        cache: cache_root(given.path("--cache")?)?,
        format,
        within,
        deferred,
        last,
        attribute: given.at_most_one("shell")?,
    })
}

pub(super) fn shell_hook(mut given: Given) -> Result<ShellAsked, String> {
    let cache = cache_root(given.path("--cache")?)?;
    let takes = given.wrong("it takes bash, fish or zsh, and the folders whose projects it loads");
    let mut words = given.words()?.into_iter();
    let shell = words.next().and_then(|name| crate::hook::Shell::named(&name));
    let within: Vec<PathBuf> = words.map(PathBuf::from).collect();
    match shell {
        Some(shell) if !within.is_empty() => Ok(ShellAsked::Hook { shell, within, cache }),
        _ => Err(takes),
    }
}
