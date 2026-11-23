//! What `provable check` asks of Nix: the current system, a flake's declared checks, and the
//! realisation of what a check needs. [`NixCli`] runs the `nix` command; tests supply their own.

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
}

pub trait Nix {
    /// The store directory, for example `/nix/store`.
    fn store(&self) -> &str;
    fn system(&self) -> Result<String, String>;
    /// The checks `flake` declares for `system`, sorted by name.
    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String>;
    /// Build or substitute `installables`.
    fn realise(&self, installables: &[String]) -> Result<(), String>;
}

/// The `nix` command on the PATH.
pub struct NixCli;

/// Turns `provable.checks.<system>` into specs. Each command word and the inputs are
/// interpolated, so a path is copied to the store and a derivation becomes its output path;
/// their string context names what must be realised; the context is then dropped so the
/// result is plain JSON.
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
  }) checks)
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
}
