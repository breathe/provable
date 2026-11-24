//! A development shell's variables, as a check and an agent's session both take them.
//!
//! `nix print-dev-env --json` reports every variable the shell's setup leaves. One rule,
//! [`ShellEnv::from_dev_env`], keeps the ones the shell means to export and drops what belongs
//! to whoever runs the command: a check supplies its own `HOME` and `TMPDIR`, a session keeps
//! the caller's. A shell with a `shellHook` is refused, since `nix develop` would run the hook
//! and neither a check nor `provable shell-env` does.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Variables that belong to the caller or to the build that captured the shell, never to the
/// shell itself: those `nix develop` ignores too, and the caller's own. Among them
/// `NIX_ENFORCE_PURITY`, which makes Linux's compiler wrappers refuse any path outside the
/// store and the build folder, so a build in a kept target folder could not link.
const CALLERS: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "TZ",
    "TMPDIR",
    "TMP",
    "TEMP",
    "TEMPDIR",
    "NIX_BUILD_TOP",
    "NIX_ENFORCE_PURITY",
    "NIX_REMOTE",
    "NIX_LOG_FD",
    "BASHOPTS",
    "SHELLOPTS",
    "PPID",
    "UID",
    "SOURCE_DATE_EPOCH",
    "CONFIG_SHELL",
];

/// The variables a shell exports, filtered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellEnv {
    pub variables: BTreeMap<String, String>,
}

/// Why a shell's variables cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    /// The shell has a non-empty `shellHook`; its text, as declared.
    Hook(String),
    /// What `nix print-dev-env --json` printed is not what it documents.
    Malformed(String),
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellError::Hook(_) => f.write_str(
                "the shell has a shellHook, which nix develop runs and provable does not; \
                 declare what the command needs as the shell's variables and packages instead",
            ),
            ShellError::Malformed(error) => write!(f, "the shell's variables could not be read: {error}"),
        }
    }
}

#[derive(Deserialize)]
struct DevEnv {
    variables: BTreeMap<String, Variable>,
}

#[derive(Deserialize)]
struct Variable {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    value: serde_json::Value,
}

impl ShellEnv {
    /// The shell's variables from `nix print-dev-env --json`: exported, upper case (lower-case
    /// and `__` names are the derivation's attributes), and not the caller's.
    pub fn from_dev_env(json: &str) -> Result<ShellEnv, ShellError> {
        let env: DevEnv = serde_json::from_str(json).map_err(|e| ShellError::Malformed(e.to_string()))?;
        if let Some(hook) = env.variables.get("shellHook")
            && let serde_json::Value::String(text) = &hook.value
            && !text.trim().is_empty()
        {
            return Err(ShellError::Hook(text.clone()));
        }
        let variables = env
            .variables
            .into_iter()
            .filter(|(name, variable)| {
                variable.kind == "exported"
                    && name.starts_with(|c: char| c.is_ascii_uppercase())
                    && !CALLERS.contains(&name.as_str())
            })
            .filter_map(|(name, variable)| match variable.value {
                serde_json::Value::String(value) => Some((name, value)),
                _ => None,
            })
            .collect();
        Ok(ShellEnv { variables })
    }

    /// Where `program` is on the shell's `PATH`: the first directory holding an executable
    /// file of that name.
    pub fn find(&self, program: &str) -> Option<PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.variables.get("PATH")?;
        path.split(':')
            .filter(|dir| !dir.is_empty())
            .map(|dir| Path::new(dir).join(program))
            .find(|candidate| {
                candidate
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })
    }

    /// `export` lines for a POSIX shell, with `PATH` put before the caller's, and the build
    /// folder the shell's compiler wrappers expect, as `nix develop` gives it: the session's
    /// own if it has one, else its temporary folder.
    pub fn exports(&self) -> String {
        let mut lines: String = self
            .variables
            .iter()
            .map(|(name, value)| {
                if name == "PATH" {
                    format!("export PATH={}:\"$PATH\"\n", quote(value))
                } else {
                    format!("export {name}={}\n", quote(value))
                }
            })
            .collect();
        lines.push_str("export NIX_BUILD_TOP=\"${NIX_BUILD_TOP:-${TMPDIR:-/tmp}}\"\n");
        lines
    }
}

/// `value` as one single-quoted POSIX shell word.
pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}
