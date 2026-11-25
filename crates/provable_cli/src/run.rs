//! `provable run` and `provable shell-env`: a check's environment and a development shell's
//! variables, for a person or an agent working by hand. Neither records anything; a pass
//! counts only from `provable check`.

use crate::check::{Prepared, prepare};
use crate::nix::{Nix, ShellRef};
use crate::shell::{ShellEnv, quote};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

/// The variable naming the shell a session loaded: its store path, a space, and where it
/// came from as `<flake directory>#<attribute>`. Store paths hold no spaces, so the first
/// space divides the two.
pub const SHELL_VARIABLE: &str = "PROVABLE_SHELL";

pub struct RunOptions {
    pub flake: PathBuf,
    pub check: String,
    /// The command to run instead of the check's own; the check's when empty.
    pub command: Vec<String>,
    pub cache: crate::cache::CacheConfig,
}

/// The check `options.check` prepared in a fresh scratch folder, which is kept: its program,
/// environment and copied inputs, ready to start.
pub fn prepare_run(nix: &dyn Nix, options: &RunOptions) -> Result<Prepared, String> {
    let system = nix.system()?;
    let specs = nix.checks(&options.flake, &system)?;
    let Some(spec) = specs.iter().find(|s| s.name == options.check) else {
        let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
        return Err(format!(
            "no check named {:?}; the flake declares {known:?}",
            options.check
        ));
    };
    let command = if options.command.is_empty() {
        &spec.command
    } else {
        &options.command
    };
    if command.is_empty() {
        return Err(format!("check {:?} has no command", spec.name));
    }
    let stamp: String = provable_steps::timestamp(SystemTime::now())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let scratch = std::env::temp_dir()
        .join(format!("provable-run-{stamp}-{}", std::process::id()))
        .join(&spec.name);
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    let root = crate::roots::check_root(&options.cache.root, &flake, &spec.name);
    let mut phases = crate::check::Phases::default();
    crate::check::realise(nix, spec, &mut phases)
        .and_then(|()| prepare(nix, spec, command, &scratch, &options.cache, &root, &mut phases))
        .map_err(|refused| {
            let details = match refused.details {
                serde_json::Value::Object(map) if !map.is_empty() => format!(" {}", serde_json::Value::Object(map)),
                _ => String::new(),
            };
            format!("{} ({}){details}", refused.summary, refused.code)
        })
}

/// Start `prepared` with the terminal attached and wait for it.
pub fn start(prepared: &Prepared) -> std::io::Result<std::process::ExitStatus> {
    Command::new(&prepared.program)
        .args(&prepared.arguments)
        .current_dir(&prepared.directory)
        .env_clear()
        .envs(&prepared.environment)
        .status()
}

/// The folder, in a shell's root, that holds its tool homes.
pub const HOMES: &str = "homes";

/// The default shell attribute on `system`.
pub fn default_shell(system: &str) -> String {
    format!("devShells.{system}.default")
}

/// `export` lines for the shell at `attribute` of `flake` (the default shell when `None`),
/// then each tool home the flake declares (`provable.homes`) set to a folder of the session's
/// own, ending with `PROVABLE_SHELL`, which lets a later command see the session's shell is
/// stale.
/// The shell's whole environment is first held by a root under `cache`, so a garbage
/// collection cannot take the tools from a session using it. A shell that cannot be held is
/// an error.
pub fn shell_env(nix: &dyn Nix, flake: &Path, attribute: Option<&str>, cache: &Path) -> Result<String, String> {
    let attribute = match attribute {
        Some(attribute) => attribute.to_owned(),
        None => default_shell(&nix.system()?),
    };
    let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
    let shell = nix.shell(&flake, &attribute)?;
    let root = crate::roots::shell_root(cache, &flake, &attribute);
    let json = crate::roots::rooted_dev_env(nix, &shell, &root).map_err(|error| match error {
        crate::roots::DevEnvError::Unrooted(error) => format!(
            "the shell could not be held from garbage collection under {}: {error}",
            root.display()
        ),
        crate::roots::DevEnvError::Unreadable(error) => error,
    })?;
    let env = ShellEnv::from_dev_env(&json).map_err(|e| e.to_string())?;
    let mut lines = env.exports();
    // Tool homes: each declared variable names a folder of the session's own, beside the
    // shell's root, so a tool reads nothing from the caller's home through it.
    for variable in nix.homes(&flake)? {
        if !crate::check::settable(&variable) || env.variables.contains_key(&variable) {
            return Err(format!(
                "provable.homes: {variable:?} cannot be a tool home; a home is an upper-case variable that \
                 neither provable nor the shell sets"
            ));
        }
        let home = root.join(HOMES).join(&variable);
        fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        lines.push_str(&format!("export {variable}={}\n", quote(&home.display().to_string())));
    }
    let loaded = format!("{} {}#{attribute}", shell.path, flake.display());
    lines.push_str(&format!("export {SHELL_VARIABLE}={}\n", quote(&loaded)));
    Ok(lines)
}

/// A warning when the shell `loaded` names (the value of `PROVABLE_SHELL`) is not what its
/// flake attribute evaluates to now. Nothing when it is unset or malformed or the shell cannot
/// be evaluated: the warning is a convenience, never a reason to fail.
pub fn stale_shell(nix: &dyn Nix, loaded: Option<&str>) -> Option<String> {
    let (loaded, from) = loaded?.split_once(' ')?;
    let (flake, attribute) = from.rsplit_once('#')?;
    let ShellRef { path: now, .. } = nix.shell(Path::new(flake), attribute).ok()?;
    (now != loaded).then(|| {
        format!(
            "this session's shell is out of date: it loaded {loaded}, and {flake}#{attribute} is now \
             {now}; start a new session or reload the shell"
        )
    })
}
