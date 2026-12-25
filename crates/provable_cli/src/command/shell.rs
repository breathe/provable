//! `run`, `update` and `shell`: working in a check's folder and in the development shell.

use crate::{Done, ended, status_of, this_program, warn_if_stale};
use provable_cli::asked::ShellAsked;
use provable_cli::hook::{self, Format};
use provable_cli::nix::{Nix, NixCli};
use provable_cli::run::{Session, last_session, prepare_run, session, start, start_session, update};
use provable_cli::{eprintln, print, println};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn command(asked: ShellAsked) -> ExitCode {
    match asked {
        ShellAsked::Env {
            attribute,
            cache,
            format,
            within,
            ..
        } if !within.is_empty() => ended("shell-env", prompt(&within, attribute.as_deref(), &cache, format)),
        ShellAsked::Env {
            flake,
            attribute,
            cache,
            format,
            deferred,
            last,
            ..
        } => ended(
            "shell-env",
            lines(&flake, attribute.as_deref(), &cache, format, deferred, last),
        ),
        ShellAsked::Hook { shell, within, cache } => ended("shell-hook", hook_lines(shell, &within, &cache)),
        ShellAsked::Start {
            flake,
            attribute,
            cache,
            last,
            command,
        } => ended("shell", shell(&flake, attribute.as_deref(), &cache, last, command)),
    }
}

pub fn run_check(options: &provable_cli::run::RunOptions) -> Done {
    warn_if_stale(&NixCli);
    let prepared = prepare_run(&NixCli, options)?;
    eprintln!(
        "provable run: {} in {} (scratch {}, kept until its next run)",
        options.check,
        prepared.directory.display(),
        prepared.scratch.display()
    );
    let status = start(&prepared).map_err(|error| format!("{} could not be started: {error}", prepared.program))?;
    eprintln!(
        "provable run: {status}; scratch kept until its next run at {}",
        prepared.scratch.display()
    );
    Ok(status_of(status))
}

pub fn update_files(options: &provable_cli::run::RunOptions, only: &[String]) -> Done {
    warn_if_stale(&NixCli);
    for check in &update(&NixCli, options, only)? {
        for (path, written) in &check.files {
            let what = if *written { "written" } else { "already up to date" };
            println!("provable update: {}: {path} {what}", check.check);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A prompt: where the session is decides the project, and a shell that cannot be loaded is
/// said, never a reason for the prompt to fail.
fn prompt(within: &[PathBuf], attribute: Option<&str>, cache: &Path, format: Option<Format>) -> Done {
    say_command_used(cache);
    let here = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
    let format = format.unwrap_or(Format::Posix);
    let prompt = hook::prompt(&NixCli, &here, within, attribute, cache, format, &|name| {
        std::env::var(name).ok()
    });
    if let Some(said) = prompt.said {
        eprintln!("{said}");
    }
    print!("{}", prompt.evaluate);
    Ok(ExitCode::SUCCESS)
}

fn lines(
    flake: &Path,
    attribute: Option<&str>,
    cache: &Path,
    format: Option<Format>,
    deferred: bool,
    last: bool,
) -> Done {
    let lines = if deferred {
        hook::deferred(&NixCli, &this_program()?, flake, attribute, cache)?
    } else {
        say_command_used(cache);
        let session = asked_session(flake, attribute, cache, last)?;
        match format {
            None => session.exports(),
            Some(format) => hook::exports(&session, format, |name| std::env::var(name).ok()),
        }
    };
    print!("{lines}");
    Ok(ExitCode::SUCCESS)
}

/// The shell the flake has now or, when `last` asks for it, the one that last loaded, which
/// is said each time: nobody works in it without being told.
fn asked_session(flake: &Path, attribute: Option<&str>, cache: &Path, last: bool) -> Result<Session, String> {
    if !last {
        return session(&NixCli, flake, attribute, cache);
    }
    let session = last_session(&NixCli, flake, attribute, cache)?;
    eprintln!(
        "provable: this is the shell that last loaded, which may not be the one the files declare now: {}",
        session.loaded()
    );
    Ok(session)
}

fn hook_lines(shell: hook::Shell, within: &[PathBuf], cache: &Path) -> Done {
    let provable = this_program()?;
    let mut folders = vec![];
    for dir in within {
        folders.push(dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?);
    }
    let attribute = provable_cli::run::default_shell(&NixCli.system()?);
    hook::hold_command(&NixCli, &provable, cache)?;
    print!("{}", hook::script(shell, &provable, &folders, &attribute, cache));
    Ok(ExitCode::SUCCESS)
}

fn shell(flake: &Path, attribute: Option<&str>, cache: &Path, last: bool, mut command: Vec<String>) -> Done {
    let session = asked_session(flake, attribute, cache, last)?;
    if command.is_empty() {
        // The caller's own interactive shell, as the system names it.
        let own = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty());
        command.push(own.unwrap_or("/bin/sh".into()));
    }
    start_session(&session, &command)
        .map(status_of)
        .map_err(|error| format!("{} could not be started: {error}", command[0]))
}

/// Mark this `provable` used by the session that called it. A mark that cannot be made is
/// said and stops nothing: the command still gets its shell.
fn say_command_used(cache: &std::path::Path) {
    let marked = this_program().and_then(|provable| hook::command_used(&NixCli, &provable, cache));
    if let Err(error) = marked {
        eprintln!("provable shell-env: this provable could not be marked used: {error}");
    }
}
