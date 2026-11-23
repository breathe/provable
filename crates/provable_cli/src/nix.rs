//! What provable asks of Nix: the current system, a flake's declared checks, the realisation
//! of what a check needs, a development shell's variables, and garbage-collection roots.
//! [`NixCli`] runs the `nix` command; tests supply their own.

use serde::Deserialize;
use std::path::Path;
use std::process::Command;

/// One declared check, evaluated: its command and inputs as store-path strings, and the
/// derivation outputs to realise before it runs (`<drv>^<outputs>`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Spec {
    pub name: String,
    pub command: Vec<String>,
    pub inputs: String,
    #[serde(default)]
    pub realise: Vec<String>,
    /// The development shell the check runs in, if it declares one.
    #[serde(default)]
    pub shell: Option<ShellRef>,
    /// Environment variables provable sets to kept folders; with any, the working directory
    /// is the check's kept source tree.
    #[serde(default)]
    pub cache: Vec<String>,
    /// Seconds the command may run before its process group is stopped.
    #[serde(default)]
    pub timeout: Option<u64>,
}

/// A development shell: its output path, which keys it, and its derivation, which
/// `nix print-dev-env` reads. The output is never built.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShellRef {
    pub path: String,
    pub drv: String,
}

pub trait Nix {
    /// The store directory, for example `/nix/store`.
    fn store(&self) -> &str;
    fn system(&self) -> Result<String, String>;
    /// The checks `flake` declares for `system`, sorted by name.
    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String>;
    /// Build or substitute `installables`.
    fn realise(&self, installables: &[String]) -> Result<(), String>;
    /// The shell at `attribute` of `flake`.
    fn shell(&self, flake: &Path, attribute: &str) -> Result<ShellRef, String>;
    /// What `nix print-dev-env --json` prints for `shell`, building what it needs. With
    /// `profile`, that environment is also made the profile's newest generation, which holds
    /// it from garbage collection.
    fn dev_env(&self, shell: &ShellRef, profile: Option<&Path>) -> Result<String, String>;
    /// Make `link` a garbage-collection root for `paths` (store paths, or `<drv>^<outputs>`,
    /// built if missing). With several, the links are `link`, `link-1`, `link-2`, ….
    fn add_root(&self, link: &Path, paths: &[String]) -> Result<(), String>;
}

/// The `nix` command on the PATH.
pub struct NixCli;

/// Turns `provable.checks.<system>` into specs. Each command word and the inputs are
/// interpolated, so a path is copied to the store and a derivation becomes its output path;
/// their string context names what must be realised; the context is then dropped so the
/// result is plain JSON. A shell is taken by its paths alone, so nothing builds it.
const APPLY: &str = r#"
checks: builtins.attrValues (builtins.mapAttrs (name: check:
  let
    command = map (word: "${word}") check.command;
    inputs = "${check.inputs}";
    context = builtins.getContext (builtins.concatStringsSep " " (command ++ [ inputs ]));
    realise = builtins.concatMap (path:
      let c = context.${path}; in
      if c ? allOutputs then [ "${path}^*" ]
      else if c ? outputs then [ "${path}^${builtins.concatStringsSep "," c.outputs}" ]
      else [ ]) (builtins.attrNames context);
  in {
    inherit name realise;
    command = map builtins.unsafeDiscardStringContext command;
    inputs = builtins.unsafeDiscardStringContext inputs;
    shell = if check ? shell && check.shell != null then {
      path = builtins.unsafeDiscardStringContext check.shell.outPath;
      drv = builtins.unsafeDiscardStringContext check.shell.drvPath;
    } else null;
    cache = check.cache or [ ];
    timeout = check.timeout or null;
  }) checks)
"#;

const SHELL_PATHS: &str = r#"
shell: {
  path = builtins.unsafeDiscardStringContext shell.outPath;
  drv = builtins.unsafeDiscardStringContext shell.drvPath;
}
"#;

fn run(command: &mut Command) -> Result<String, String> {
    let shown = format!("{command:?}");
    let output = command.output().map_err(|e| format!("{shown}: {e}"))?;
    if output.status.success() {
        String::from_utf8(output.stdout).map_err(|e| format!("{shown}: {e}"))
    } else {
        Err(format!(
            "{shown} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn nix() -> Command {
    let mut command = Command::new("nix");
    command.args(["--extra-experimental-features", "nix-command flakes"]);
    command
}

impl Nix for NixCli {
    fn store(&self) -> &str {
        "/nix/store"
    }

    fn system(&self) -> Result<String, String> {
        Ok(
            run(nix().args(["eval", "--raw", "--impure", "--expr", "builtins.currentSystem"]))?
                .trim()
                .to_owned(),
        )
    }

    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        let attribute = format!("{}#provable.checks.{system}", flake.display());
        let json = run(nix().args(["eval", "--json", &attribute, "--apply", APPLY]))?;
        let mut specs: Vec<Spec> =
            serde_json::from_str(&json).map_err(|e| format!("the checks {attribute} evaluated to: {e}"))?;
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(specs)
    }

    fn realise(&self, installables: &[String]) -> Result<(), String> {
        if installables.is_empty() {
            return Ok(());
        }
        run(nix().args(["build", "--no-link"]).args(installables)).map(|_| ())
    }

    fn shell(&self, flake: &Path, attribute: &str) -> Result<ShellRef, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        let installable = format!("{}#{attribute}", flake.display());
        let json = run(nix().args(["eval", "--json", &installable, "--apply", SHELL_PATHS]))?;
        serde_json::from_str(&json).map_err(|e| format!("the shell {installable} evaluated to: {e}"))
    }

    fn dev_env(&self, shell: &ShellRef, profile: Option<&Path>) -> Result<String, String> {
        let mut command = nix();
        command.args(["print-dev-env", "--json"]);
        if let Some(profile) = profile {
            command.arg("--profile").arg(profile);
        }
        run(command.arg(format!("{}^*", shell.drv)))
    }

    fn add_root(&self, link: &Path, paths: &[String]) -> Result<(), String> {
        run(nix().args(["build", "--out-link"]).arg(link).args(paths)).map(|_| ())
    }
}
