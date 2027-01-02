//! What provable asks of Nix: the current system, a flake's declared checks, the realisation
//! of what a check needs, a development shell's variables, and garbage-collection roots.
//! [`NixCli`] runs the `nix` command; tests supply their own.

use provable_judgement::declared::{Builds, Differs, Sessions, ShellRef, Spec, TakesWith, Target};
use provable_observation::building::{BuildLog, Building};
use provable_observation::store::{Garbage, Registrations, garbage, registered_in};
use provable_trust::Acquired;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A flake directory as Nix resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The reference: `git+file:///repo?dir=sub` for a flake in a Git repository.
    pub reference: String,
    /// The commit its repository's HEAD is at, for a Git repository.
    pub head: Option<String>,
    /// Whether the working tree differs from that commit.
    pub dirty: bool,
}

/// What the flake at one commit gives: its source's hash, the names of its outputs, and the
/// derivation of each package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Outputs {
    /// The hash of the source's archive, as Nix writes it (`sha256-…`).
    pub nar_hash: String,
    /// Every output but `packages`, by name.
    pub names: Vec<String>,
    /// `packages.<system>.<name>`: each one's derivation.
    pub packages: BTreeMap<String, BTreeMap<String, String>>,
}

/// `reference` pinned to `commit`.
pub fn at_commit(reference: &str, commit: &str) -> String {
    let separator = if reference.contains('?') { '&' } else { '?' };
    format!("{reference}{separator}rev={commit}")
}

/// What provable asks of Nix. Shared by the steps of a run, which may run at once.
pub trait Nix: Sync {
    /// The store directory, for example `/nix/store`.
    fn store(&self) -> &str;
    fn system(&self) -> Result<String, String>;
    /// The version of the system this machine runs, when it says: not of Nix, and asked here
    /// because a test gives a machine by giving this.
    fn system_version(&self) -> Option<String> {
        provable_supervise::system_version()
    }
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
    /// Copy the folder `folder` into the store under `name`, addressed by its content: the
    /// same name and bytes give the same store path, which is returned. Nothing holds it.
    fn add_to_store(&self, name: &str, folder: &Path) -> Result<String, String>;
    /// Delete the store path `path` now. `true` when the store no longer has it, `false`
    /// when Nix kept it because a root or another path still needs it.
    fn delete(&self, path: &str) -> Result<bool, String>;
    /// The hash of the store path `path`'s archive, as Nix writes it (`sha256-…`).
    fn nar_hash(&self, path: &str) -> Result<String, String>;
    /// The hash of each of `paths`' archives as a store records it (`sha256-…`): this
    /// machine's (`url` none), which checked it when the path came in, or the binary cache
    /// at `url`, read as `with`. A path the store lacks is not in the answer.
    fn nar_hashes(
        &self,
        url: Option<&str>,
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<BTreeMap<String, String>, String>;
    /// What the flake at `reference` declares for a session: `provable.homes` and
    /// `provable.underHome`.
    fn homes(&self, reference: &str) -> Result<Sessions, String>;
    /// The flake directory as Nix resolves it, and its repository's HEAD.
    fn resolve(&self, flake: &Path) -> Result<Resolved, String>;
    /// The checks the flake at `reference` declares for `system`, sorted by name.
    fn checks_at(&self, reference: &str, system: &str) -> Result<Vec<Spec>, String>;
    /// The subject `of` names for the flake in `flake`, taken now (docs/design.md, A run's
    /// subject): a commit Git makes or names. None for a folder in no Git repository.
    fn subject(&self, flake: &Path, of: &crate::subject::Of) -> Result<Option<provable_steps::runs::Subject>, String> {
        crate::subject::take(flake, of)
    }
    /// The checks a run's subject declares for `system`: its pinned reference, evaluated
    /// (docs/design.md, A run's subject).
    fn checks_of(&self, subject: &provable_steps::runs::Subject, system: &str) -> Result<Vec<Spec>, String> {
        self.checks_at(&subject.reference, system)
    }
    /// The targets the flake at `reference` declares.
    fn targets(&self, reference: &str) -> Result<BTreeMap<String, Target>, String>;
    /// What the flake at `reference` gives: see [`Outputs`]. Nothing is built.
    fn outputs_at(&self, reference: &str) -> Result<Outputs, String>;
    /// The build entries the flake at `reference` declares for `system`, evaluated twice
    /// from one snapshot of its source: with its own revision and time, and with another.
    fn builds(&self, reference: &str, system: &str) -> Result<Builds, String>;
    /// Build `installables`, held by links starting at `link` while they are used. What
    /// Nix says while it builds is given to `said` as it says it.
    fn build(&self, installables: &[String], link: &Path, said: &mut dyn FnMut(Building)) -> Result<BuildLog, String>;
    /// Fetch what building `installables` would fetch from a source: each derivation Nix
    /// would build for them whose output is named by its content (a download), realised
    /// now. Their derivations. A build is then left with what computes; none when this Nix
    /// does not say.
    fn fetch_first(&self, _installables: &[String]) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
    /// Which of `paths` the binary cache at `url` does not hold.
    fn cache_missing(&self, url: &str, paths: &[String], with: Option<&Acquired>) -> Result<Vec<String>, String>;
    /// Copy `paths` and their closures to the binary cache at `url`, signing what it writes
    /// with the secret key in `key`.
    fn push(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String>;
    /// Read `paths` back from the binary cache at `url`: every path of their closures is
    /// there, signed by one of `public_keys`.
    fn read_back(
        &self,
        url: &str,
        public_keys: &[String],
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<(), String>;
    /// Add the signature of the secret key in `key` to `paths` and their closures as the
    /// binary cache at `url` holds them: a path that was there before a push, from another
    /// writer, is not written again by it and so has not that signature.
    fn sign(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String>;
    /// The public key of the secret key in `secret`, as `name:base64`.
    fn public_key(&self, secret: &Path) -> Result<String, String>;
    /// Move `input` in the lock file of the flake in the folder `flake` to what its source
    /// names now, fetched now and not from what Nix remembers of it. The one place provable
    /// writes a lock file: for `provable take`, in a checkout of its own.
    fn update_input(&self, flake: &Path, input: &str) -> Result<(), String>;
    /// What the flake in the folder `flake` says moves with `input` when the input is taken
    /// (`provable.takes.<input>`).
    fn takes_with(&self, flake: &Path, input: &str) -> Result<TakesWith, String>;
    /// What the flake at `reference` has at another version than provable gives, by what it
    /// is (`provable.differs`).
    fn differs(&self, reference: &str) -> Result<BTreeMap<String, Differs>, String>;
    /// The newest registration in the store, and every path registered after `after`
    /// (none when `after` is none), as the store itself numbers them.
    fn registered(&self, _after: Option<u64>) -> Result<Registrations, String> {
        Err("this Nix does not say what its store registered".into())
    }
    /// Delete every path of the store that no root holds (`nix store gc`).
    fn collect_garbage(&self) -> Result<Garbage, String> {
        Err("this Nix does not collect garbage".into())
    }
    /// The authorities the flake at `reference` declares (`provable.authorities`).
    fn authorities(&self, _reference: &str) -> Result<BTreeMap<String, crate::authorities::Declared>, String> {
        Err("this Nix does not read declared authorities".into())
    }
}

/// Applied to a flake: what [`Outputs`] holds. A package is named with its derivation, which
/// is evaluated and not built; one that does not evaluate for a system (a package that
/// system does not have) is left out, so the channel does not give it.
const OUTPUTS: &str = r#"
flake:
let
  derived = package:
    let tried = builtins.tryEval (
      if (package.type or null) == "derivation"
      then builtins.unsafeDiscardStringContext package.drvPath
      else null);
    in if tried.success then tried.value else null;
  kept = builtins.mapAttrs (system: of:
    let all = builtins.mapAttrs (name: derived) of; in
    builtins.removeAttrs all (builtins.filter (name: all.${name} == null) (builtins.attrNames all)));
in {
  nar_hash = flake.sourceInfo.narHash;
  names = builtins.filter (name: name != "packages") (builtins.attrNames flake.outputs);
  packages = kept (flake.outputs.packages or { });
}
"#;

/// The `nix` command on the PATH.
pub struct NixCli;

/// Turns `provable.checks.<system>` into specs, each check first held to what a check may
/// declare (`nix/check.nix`). Each command word and the inputs are interpolated, so a path is
/// copied to the store and a derivation becomes its output path; their string context names
/// what must be realised; the context is then dropped so the result is plain JSON. A shell is
/// taken by its paths alone, so nothing builds it.
const APPLY: &str = concat!(
    "let held = ",
    include_str!("../../../nix/check.nix"),
    r#"; in
checks:
let
  wanted = words:
    let context = builtins.getContext (builtins.concatStringsSep " " words); in
    builtins.concatMap (path:
      let c = context.${path}; in
      if c ? allOutputs then [ "${path}^*" ]
      else if c ? outputs then [ "${path}^${builtins.concatStringsSep "," c.outputs}" ]
      else [ ]) (builtins.attrNames context);
  variables = declared: builtins.mapAttrs (_: value: "${value}") declared;
  plain = builtins.mapAttrs (_: builtins.unsafeDiscardStringContext);
in builtins.attrValues (builtins.mapAttrs (name: declared:
  let
    check = held "the check ${name}" declared;
    command = map (word: "${word}") check.command;
    inputs = "${check.inputs}";
    env = variables (check.env or { });
  in {
    inherit name;
    realise = wanted (command ++ [ inputs ] ++ builtins.attrValues env);
    command = map builtins.unsafeDiscardStringContext command;
    inputs = builtins.unsafeDiscardStringContext inputs;
    env = plain env;
    members = builtins.mapAttrs (_: member:
      let own = variables (member.env or { }); in
      { env = plain own; realise = wanted (builtins.attrValues own); }) (check.members or { });
    shell = if check ? shell && check.shell != null then {
      path = builtins.unsafeDiscardStringContext check.shell.outPath;
      drv = builtins.unsafeDiscardStringContext check.shell.drvPath;
    } else null;
    cache = check.cache or [ ];
    timeout = check.timeout or null;
    cache_slot = check.cacheSlot or null;
    outputs = check.outputs or null;
    consumes = check.consumes or { };
    each = check.each or { };
    copies = check.copies or [ ];
    needs = check.needs or [ ];
    reuse = check.reuse or true;
    generates = check.generates or null;
    host = check.host or false;
    network = check.network or false;
    gpu = check.gpu or false;
    exclusive = if (check.exclusive or [ ]) == true then [ ] else check.exclusive or [ ];
    borrows = check.borrows or { };
    on = check.on or { };
    alone = (check.exclusive or [ ]) == true;
    not_now = check.notNow or null;
    summary = check.summary or null;
    test_files = check.testFiles or [ ];
    select_tests = check.selectTests or null;
  }) checks)
"#
);

/// Applied to a flake: what it declares to provable, or an error when it declares something
/// provable does not know.
const DECLARED: &str = r#"
flake:
let
  declared = flake.provable or { };
  known = [
    "authorities" "binaryCache" "builds" "checkedBy" "checks" "differs" "homes" "project"
    "requireConfined" "takes" "targets" "thenRecheck" "underHome"
  ];
  stray = builtins.filter (name: !builtins.elem name known) (builtins.attrNames declared);
  list = builtins.concatStringsSep ", ";
in
if stray == [ ] then declared
else throw "the flake declares provable.${builtins.head stray}, which provable does not know; it knows ${list known}"
"#;

/// Applied to what a flake declares: its targets, each with the project's name, which the
/// flake says once, and with the checks its `systems` and `except` come to.
const TARGETS: &str = r#"
provable:
let
  apart = check: ((check.on or { }).every or null) != null || (check.on or { }).named or false;
  required = said: systems: except: system:
    let
      there = (provable.checks or { }).${system}
        or (throw "${said}.systems names ${system}, which the flake declares no checks for");
      ordinary = builtins.filter (check: !apart there.${check}) (builtins.attrNames there);
      left = except.${system} or { };
      stray = builtins.filter (check: !builtins.elem check ordinary) (builtins.attrNames left);
      bare = builtins.filter (check: !builtins.isString left.${check} || left.${check} == "") (builtins.attrNames left);
    in
    if stray != [ ] then throw "${said}.except.${system} names ${toString stray}: it would not be required anyway"
    else if bare != [ ] then throw "${said}.except.${system} gives no reason for ${toString bare}"
    else builtins.filter (check: !left ? ${check}) ordinary;
  checks = said: target:
    let
      systems = target.systems or [ ];
      except = target.except or { };
      elsewhere = builtins.filter (system: !builtins.elem system systems) (builtins.attrNames except);
    in
    if target ? checks then throw "${said} lists checks: a target names its systems, every check of them is required, and except leaves one out"
    else if elsewhere != [ ] then throw "${said}.except names ${toString elsewhere}, which its systems do not"
    else builtins.listToAttrs (map (system: { name = system; value = required said systems except system; }) systems);
  shaped = said: target:
    let
      channel = target.channel or { source = { }; };
      stray = builtins.filter (name: !builtins.elem name [ "offers" "keys" "source" ]) (builtins.attrNames channel);
      offered = builtins.concatMap builtins.attrNames (builtins.attrValues (channel.offers or { }));
    in
    if stray != [ ] then throw "${said}.channel declares ${builtins.head stray}, which provable does not know: a channel is { offers.<system>.<name> = …; keys = [ … ]; source = { … }; }, and the target's remote is where it is pushed"
    else if offered == [ ] && !channel ? source && channel.keys or [ ] == [ ] then throw "${said}.channel offers nothing, does not give the commit's source, and names no keys"
    else if target ? land && !(builtins.isString target.land && target ? remote) then throw "${said}.land is the branch an admitted commit is pushed to, by its name, and the target's remote says of which repository"
    else target;
in builtins.mapAttrs (name: target:
  let said = "provable.targets.${name}"; in
  shaped said target // { project = provable.project or null; checks = checks said target; }) (provable.targets or { })
"#;

/// Applied to a flake reference and a system: the binary cache and each build entry's
/// derivation and outputs. Run on the snapshot twice: given its own revision and time, and
/// given another.
const BUILDS: &str = r#"
ref: system:
let
  f = builtins.getFlake ref;
  plain = builtins.unsafeDiscardStringContext;
  entry = name: drv: {
    inherit name;
    drv = plain drv.drvPath;
    outputs = builtins.listToAttrs (map (o: { name = o; value = plain drv.${o}.outPath; })
      (drv.outputs or [ "out" ]));
  };
in {
  source = plain f.sourceInfo.outPath;
  revision = f.rev or null;
  dirty_revision = f.dirtyRev or null;
  binary_cache = f.provable.binaryCache or null;
  entries = builtins.attrValues (builtins.mapAttrs entry ((f.provable or { }).builds.${system} or { }));
}
"#;

/// The revision, count and time given to the second evaluation: no real commit has them.
const OTHER_REVISION: &str = "lastModified=1&rev=0000000000000000000000000000000000000001&revCount=1";

const SHELL_PATHS: &str = r#"
shell: {
  path = builtins.unsafeDiscardStringContext shell.outPath;
  drv = builtins.unsafeDiscardStringContext shell.drvPath;
}
"#;

/// The derivations `nix build --dry-run` says will be built: the lines under its "will be
/// built" heading, each a derivation's path, up to the next heading.
pub fn planned_builds(said: &str) -> Vec<String> {
    let mut listing = false;
    let mut planned = vec![];
    for line in said.lines() {
        let path = line.trim();
        if line.starts_with(char::is_whitespace) && path.starts_with('/') {
            if listing && path.ends_with(".drv") {
                planned.push(path.to_owned());
            }
            continue;
        }
        listing = path.contains("will be built");
    }
    planned
}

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

/// `text` as a Nix string literal. A JSON string is one, once `${` is escaped; control
/// characters, which JSON writes as `\u` escapes Nix does not read, are refused.
fn nix_string(text: &str) -> String {
    assert!(!text.chars().any(char::is_control), "{text:?} has a control character");
    serde_json::to_string(text).expect("a string").replace("${", "\\${")
}

/// `nix`, with no credentials but its own: what the caller's environment holds for an object
/// store does not reach it.
fn nix() -> Command {
    nix_with(None)
}

/// What `nix` prints for `arguments`, without the line's end.
pub(crate) fn asked(arguments: &[&str]) -> Result<String, String> {
    Ok(run(nix().args(arguments))?.trim().to_owned())
}

/// `nix`, with one authority's credentials and no others.
fn nix_with(acquired: Option<&Acquired>) -> Command {
    let mut command = Command::new("nix");
    command.args(["--extra-experimental-features", "nix-command flakes"]);
    provable_trust::deliver(&mut command, acquired);
    command
}

/// Whether what `nix path-info` said on failing means the store lacks a path it was asked
/// for. A folder answers `null` for such a path and succeeds; an object store fails with
/// this, which is also all it says when it refuses the key.
pub(crate) fn says_absent(error: &str) -> bool {
    error
        .lines()
        .any(|line| line.starts_with("error: path '") && line.trim_end().ends_with("' is not valid"))
}

/// `nix` for a call that asks a binary cache or pushes to it. The cache answers, each time:
/// Nix otherwise remembers on this machine which paths a remote cache holds or lacks, by the
/// cache's name, and would say a path is held that the cache has lost (or skip a push to a
/// cache that was emptied) without asking it. A folder's cache is never remembered.
fn nix_to_cache(acquired: Option<&Acquired>) -> Command {
    let mut command = nix_with(acquired);
    command.args(["--option", "narinfo-cache-positive-ttl", "0"]);
    command.args(["--option", "narinfo-cache-negative-ttl", "0"]);
    command
}

/// The flag that keeps Nix from writing or changing a flake's lock: provable never writes a
/// project's `flake.lock`, and a missing or incomplete one is an error, not locked by
/// whoever happened to run provable. Only this flag: with `--no-write-lock-file` as well,
/// Nix (2.35) locks the missing inputs in memory, fetching a branch's newest revision, and
/// only warns.
const LOCKED: [&str; 1] = ["--no-update-lock-file"];

/// What Nix says when a flake's lock is missing inputs or out of date.
const NEEDS_LOCK: &str = "requires lock file changes";

/// [`run`] on a command that evaluates `flake`, naming what to do when its lock is not
/// complete.
fn run_locked(command: &mut Command, flake: &str) -> Result<String, String> {
    run(command.args(LOCKED)).map_err(|error| {
        if error.contains(NEEDS_LOCK) {
            format!(
                "{flake}: its flake.lock is missing or does not lock every input, and provable does not \
                 write it; run `nix flake lock` and commit flake.lock ({error})"
            )
        } else {
            error
        }
    })
}

impl Nix for NixCli {
    fn registered(&self, after: Option<u64>) -> Result<Registrations, String> {
        // Where Nix keeps its state, as Nix itself is told it.
        let state = std::env::var_os("NIX_STATE_DIR").map_or_else(|| PathBuf::from("/nix/var/nix"), PathBuf::from);
        registered_in(&state, after)
    }

    fn takes_with(&self, flake: &Path, input: &str) -> Result<TakesWith, String> {
        let reference = self.resolve(flake)?.reference;
        let expression = format!(
            "(((builtins.getFlake {}).provable or {{ }}).takes or {{ }}).{} or {{ }}",
            nix_string(&reference),
            nix_string(input)
        );
        let json = run_locked(
            nix().args([
                "eval",
                "--json",
                "--impure",
                "--option",
                "flake-registry",
                "",
                "--expr",
                &expression,
            ]),
            &flake.display().to_string(),
        )?;
        serde_json::from_str(&json).map_err(|e| {
            format!(
                "provable.takes.{input} of {} is not `also`, a list of words, and `crates`, true or false: {e}",
                flake.display()
            )
        })
    }

    fn update_input(&self, flake: &Path, input: &str) -> Result<(), String> {
        run(nix()
            .args(["flake", "update", "--refresh", input, "--flake"])
            .arg(flake))
        .map(drop)
    }

    fn store(&self) -> &str {
        "/nix/store"
    }

    fn system(&self) -> Result<String, String> {
        // A process runs on one system: asked of Nix once.
        static SYSTEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if let Some(system) = SYSTEM.get() {
            return Ok(system.clone());
        }
        let system = run(nix().args(["eval", "--raw", "--impure", "--expr", "builtins.currentSystem"]))?
            .trim()
            .to_owned();
        Ok(SYSTEM.get_or_init(|| system).clone())
    }

    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        // A tree with nothing changed is its commit: evaluated as that, which is the
        // evaluation a gate of the commit makes, so one process makes it once
        // ([`Nix::checks_at`]).
        if let Ok(Resolved {
            reference,
            head: Some(head),
            dirty: false,
        }) = self.resolve(&flake)
        {
            return self.checks_at(&at_commit(&reference, &head), system);
        }
        let attribute = format!("{}#provable.checks.{system}", flake.display());
        let json = run_locked(
            nix().args(["eval", "--json", &attribute, "--apply", APPLY]),
            &flake.display().to_string(),
        )?;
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
        let json = run_locked(
            nix().args(["eval", "--json", &installable, "--apply", SHELL_PATHS]),
            &flake.display().to_string(),
        )?;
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

    fn add_to_store(&self, name: &str, folder: &Path) -> Result<String, String> {
        let path = run(nix().args(["store", "add", "--name", name]).arg(folder))?;
        Ok(path.trim().to_owned())
    }

    fn delete(&self, path: &str) -> Result<bool, String> {
        match run(nix().args(["store", "delete", path])) {
            Ok(_) => Ok(true),
            Err(error) if error.contains("Cannot delete path") => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn nar_hash(&self, path: &str) -> Result<String, String> {
        Ok(run(nix().args(["hash", "path", "--sri", path]))?.trim().to_owned())
    }

    fn nar_hashes(
        &self,
        url: Option<&str>,
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<BTreeMap<String, String>, String> {
        if paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut command = match url {
            Some(_) => nix_to_cache(with),
            None => nix(),
        };
        command.args([
            "path-info",
            "--json",
            "--json-format",
            "1",
            "--option",
            "substitute",
            "false",
        ]);
        if let Some(url) = url {
            command.args(["--store", url]);
        }
        let json = run(command.args(paths))?;
        let found: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(&json).map_err(|e| format!("path-info: {e}"))?;
        Ok(found
            .into_iter()
            .filter_map(|(path, info)| Some((path, info.get("narHash")?.as_str()?.to_owned())))
            .collect())
    }

    fn collect_garbage(&self) -> Result<Garbage, String> {
        let mut command = nix();
        command.args(["store", "gc"]).stdin(std::process::Stdio::null());
        let shown = format!("{command:?}");
        let output = command.output().map_err(|e| format!("{shown}: {e}"))?;
        // What it deleted is said on standard error, line by line, and the total last.
        let said = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        match output.status.success() {
            true => Ok(garbage(self.store(), &said)),
            false => Err(format!("{shown} exited with {}: {}", output.status, said.trim())),
        }
    }

    fn homes(&self, reference: &str) -> Result<Sessions, String> {
        // By getFlake, as for targets: `<flake>#provable` would find a package named provable.
        let expression = format!(
            "let declared = ({DECLARED}) (builtins.getFlake {}); in {{ homes = declared.homes or [ ]; underHome = declared.underHome or {{ }}; requireConfined = declared.requireConfined or false; thenRecheck = declared.thenRecheck or false; }}",
            nix_string(reference)
        );
        let json = run_locked(
            nix().args([
                "eval",
                "--json",
                "--impure",
                "--option",
                "flake-registry",
                "",
                "--expr",
                &expression,
            ]),
            reference,
        )?;
        serde_json::from_str(&json).map_err(|e| format!("the homes of {reference} evaluated to: {e}"))
    }

    fn resolve(&self, flake: &Path) -> Result<Resolved, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        // The reference Nix resolves the directory to: git+file, with `dir` for a flake in a
        // subfolder, so only tracked files are read and the revision is known.
        let metadata = run_locked(
            nix().args(["flake", "metadata", "--json"]).arg(&flake),
            &flake.display().to_string(),
        )?;
        let metadata: serde_json::Value =
            serde_json::from_str(&metadata).map_err(|e| format!("the metadata of {}: {e}", flake.display()))?;
        let reference = metadata["resolvedUrl"]
            .as_str()
            .ok_or(format!("the metadata of {} has no resolvedUrl", flake.display()))?
            .to_owned();
        // Nix gives `revision` for a clean tree and `dirtyRevision` (`<commit>-dirty`) otherwise.
        let clean = metadata["revision"].as_str().map(str::to_owned);
        let dirty = clean.is_none() && metadata["dirtyRevision"].is_string();
        let head = clean.or_else(|| {
            metadata["dirtyRevision"]
                .as_str()
                .map(|r| r.trim_end_matches("-dirty").to_owned())
        });
        Ok(Resolved { reference, head, dirty })
    }

    fn checks_at(&self, reference: &str, system: &str) -> Result<Vec<Spec>, String> {
        // A reference pinned to a commit names one tree, and its checks are a function of
        // that tree and the system: within one process they are evaluated once. An `admit`
        // asks for them for its checks, for each gate and for red, and each evaluation of a
        // flake costs seconds. Not kept beyond the process: an evaluation also copies the
        // flake's sources into the store and writes its derivations, which a later process
        // cannot assume are still there. An error is not kept.
        static EVALUATED: std::sync::Mutex<BTreeMap<(String, String), Vec<Spec>>> =
            std::sync::Mutex::new(BTreeMap::new());
        let pinned = reference.contains("?rev=") || reference.contains("&rev=");
        let key = (reference.to_owned(), system.to_owned());
        if pinned
            && let Some(specs) = EVALUATED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&key)
        {
            return Ok(specs.clone());
        }
        let attribute = format!("{reference}#provable.checks.{system}");
        let json = run_locked(
            nix()
                .args(["eval", "--json", "--option", "flake-registry", ""])
                .args([&attribute, "--apply", APPLY]),
            reference,
        )?;
        let mut specs: Vec<Spec> =
            serde_json::from_str(&json).map_err(|e| format!("the checks {attribute} evaluated to: {e}"))?;
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        if pinned {
            EVALUATED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, specs.clone());
        }
        Ok(specs)
    }

    fn authorities(&self, reference: &str) -> Result<BTreeMap<String, crate::authorities::Declared>, String> {
        let expression = format!(
            "((builtins.getFlake {}).provable or {{ }}).authorities or {{ }}",
            nix_string(reference)
        );
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        serde_json::from_str(&json).map_err(|e| format!("the authorities of {reference} evaluated to: {e}"))
    }

    fn differs(&self, reference: &str) -> Result<BTreeMap<String, Differs>, String> {
        let expression = format!(
            "((builtins.getFlake {}).provable or {{ }}).differs or {{ }}",
            nix_string(reference)
        );
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        serde_json::from_str(&json)
            .map_err(|e| format!("provable.differs of {reference} is not a `version` and a `why` for each: {e}"))
    }

    fn targets(&self, reference: &str) -> Result<BTreeMap<String, Target>, String> {
        // The attribute itself, by getFlake: `<flake>#provable` would find a package named
        // provable first.
        let expression = format!(
            "({TARGETS}) (({DECLARED}) (builtins.getFlake {}))",
            nix_string(reference)
        );
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        let targets: BTreeMap<String, Target> =
            serde_json::from_str(&json).map_err(|e| format!("the targets of {reference} evaluated to: {e}"))?;
        match targets
            .values()
            .find_map(|target| provable_records::project::misnamed(target.project.as_deref()?))
        {
            Some(why) => Err(format!("{reference}: {why}")),
            None => Ok(targets),
        }
    }

    fn outputs_at(&self, reference: &str) -> Result<Outputs, String> {
        let expression = format!("({OUTPUTS}) (builtins.getFlake {})", nix_string(reference));
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        serde_json::from_str(&json).map_err(|e| format!("the outputs of {reference} evaluated to: {e}"))
    }

    fn builds(&self, reference: &str, system: &str) -> Result<Builds, String> {
        // The snapshot: the source copied to the store once, with its revision. Nix may read
        // a Git source in place without copying it, and both evaluations read this copy.
        let prefetched = run(nix()
            .args(["flake", "prefetch", "--json", "--option", "flake-registry", ""])
            .arg(reference))?;
        let prefetched: serde_json::Value =
            serde_json::from_str(&prefetched).map_err(|e| format!("prefetching {reference}: {e}"))?;
        let source = prefetched["storePath"]
            .as_str()
            .ok_or(format!("prefetching {reference} gave no storePath"))?
            .to_owned();
        let locked = &prefetched["locked"];
        let text = |field: &str| locked[field].as_str().map(str::to_owned);
        let dir = reference
            .split_once('?')
            .and_then(|(_, query)| query.split('&').find_map(|p| p.strip_prefix("dir=")))
            .map(|dir| format!("dir={dir}"));
        // The snapshot as the source's own revision and time describe it.
        let own: Vec<String> = dir
            .iter()
            .cloned()
            .chain(locked["lastModified"].as_u64().map(|t| format!("lastModified={t}")))
            .chain(text("rev").map(|r| format!("rev={r}")))
            .chain(locked["revCount"].as_u64().map(|n| format!("revCount={n}")))
            .collect();
        let other: Vec<String> = dir.into_iter().chain([OTHER_REVISION.to_owned()]).collect();
        let evaluate = |query: &[String]| -> Result<Builds, String> {
            let reference = format!("path:{source}?{}", query.join("&"));
            let expression = format!("({BUILDS}) {} {}", nix_string(&reference), nix_string(system));
            let json = run(nix().args(["eval", "--json", "--impure", "--expr", &expression]))?;
            serde_json::from_str(&json).map_err(|e| format!("the builds of {reference} evaluated to: {e}"))
        };
        let mut builds = evaluate(&own)?;
        builds.source = source.clone();
        builds.revision = text("rev");
        builds.dirty_revision = text("dirtyRev");
        // A separate process: within one, Nix gives the second flake the first one's
        // revision information.
        let other = evaluate(&other)?;
        for entry in &mut builds.entries {
            entry.drv_without_revision = other
                .entries
                .iter()
                .find(|e| e.name == entry.name)
                .map(|e| e.drv.clone())
                .unwrap_or_default();
        }
        Ok(builds)
    }

    fn fetch_first(&self, installables: &[String]) -> Result<Vec<String>, String> {
        // What Nix would build, as it says before it builds anything.
        let mut planned = nix();
        planned.args(["build", "--dry-run"]).args(installables);
        let shown = format!("{planned:?}");
        let output = planned
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{shown}: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{shown} exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let to_build = planned_builds(&String::from_utf8_lossy(&output.stderr));
        if to_build.is_empty() {
            return Ok(vec![]);
        }
        // Of those, the ones whose output is named by its content: Nix says an output's
        // `hash` for exactly those.
        let shown = run(nix().args(["derivation", "show"]).args(&to_build))?;
        let shown: serde_json::Value = serde_json::from_str(&shown).map_err(|e| format!("nix derivation show: {e}"))?;
        let derivations = shown.get("derivations").unwrap_or(&shown);
        let fetches: Vec<String> = to_build
            .into_iter()
            .filter(|drv| {
                let name = drv.rsplit('/').next().unwrap_or(drv);
                derivations
                    .as_object()
                    .into_iter()
                    .flatten()
                    .find(|(key, _)| key.as_str() == drv || key.as_str() == name)
                    .and_then(|(_, derivation)| derivation["outputs"].as_object())
                    .is_some_and(|outputs| outputs.values().any(|output| output.get("hash").is_some()))
            })
            .collect();
        if fetches.is_empty() {
            return Ok(vec![]);
        }
        let outputs: Vec<String> = fetches.iter().map(|drv| format!("{drv}^*")).collect();
        run(nix().args(["build", "--no-link"]).args(&outputs))?;
        Ok(fetches)
    }

    fn build(&self, installables: &[String], link: &Path, said: &mut dyn FnMut(Building)) -> Result<BuildLog, String> {
        use std::io::BufRead as _;
        let mut command = nix();
        command
            .args(["build", "--log-format", "internal-json", "--out-link"])
            .arg(link)
            .args(installables)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let shown = format!("{command:?}");
        let mut child = command.spawn().map_err(|e| format!("{shown}: {e}"))?;
        // Read as it is said, so that what is built and what a builder prints are known
        // while the build runs, not when it ends.
        let (mut log, mut messages) = (BuildLog::default(), vec![]);
        let mut lines = std::io::BufReader::new(child.stderr.take().expect("standard error is piped"));
        let mut line = vec![];
        while lines.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
            let line_said = String::from_utf8_lossy(&line);
            if let Some(told) = log.take_in(line_said.trim_end_matches(['\n', '\r']), &mut messages) {
                said(told);
            }
            line.clear();
        }
        let status = child.wait().map_err(|e| format!("{shown}: {e}"))?;
        if status.success() {
            Ok(log)
        } else {
            Err(format!("{shown} exited with {status}: {}", messages.join("\n")))
        }
    }

    fn cache_missing(&self, url: &str, paths: &[String], with: Option<&Acquired>) -> Result<Vec<String>, String> {
        if paths.is_empty() {
            return Ok(vec![]);
        }
        // Substitution off: asking the cache must never fetch from another.
        let ask = |paths: &[String]| {
            run(nix_to_cache(with)
                .args([
                    "path-info",
                    "--json",
                    "--json-format",
                    "1",
                    "--option",
                    "substitute",
                    "false",
                ])
                .args(["--store", url])
                .args(paths))
        };
        let lacking = |json: &str| -> Result<Vec<String>, String> {
            let found: BTreeMap<String, serde_json::Value> =
                serde_json::from_str(json).map_err(|e| format!("{url}: path-info: {e}"))?;
            Ok(paths
                .iter()
                .filter(|p| found.get(*p).is_none_or(|v| v.is_null()))
                .cloned()
                .collect())
        };
        match ask(paths) {
            Ok(json) => lacking(&json),
            // Some stores answer for a path they lack by failing the whole question: each
            // path is then asked alone, and one that fails that way is lacking.
            Err(error) if says_absent(&error) => {
                let mut missing = vec![];
                for path in paths {
                    match ask(std::slice::from_ref(path)) {
                        Ok(json) => {
                            let found: BTreeMap<String, serde_json::Value> =
                                serde_json::from_str(&json).map_err(|e| format!("{url}: path-info: {e}"))?;
                            if found.get(path).is_none_or(|v| v.is_null()) {
                                missing.push(path.clone());
                            }
                        }
                        Err(error) if says_absent(&error) => missing.push(path.clone()),
                        Err(error) => return Err(error),
                    }
                }
                Ok(missing)
            }
            Err(error) => Err(error),
        }
    }

    fn push(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String> {
        let key = key.canonicalize().map_err(|e| format!("{}: {e}", key.display()))?;
        let separator = if url.contains('?') { '&' } else { '?' };
        let to = format!("{url}{separator}secret-key={}", key.display());
        run(nix_to_cache(with).args(["copy", "--to", &to]).args(paths)).map(|_| ())
    }

    fn sign(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String> {
        run(nix_to_cache(with)
            .args(["store", "sign", "--recursive", "--store", url, "--key-file"])
            .arg(key)
            .args(paths))
        .map(|_| ())
    }

    fn public_key(&self, secret: &Path) -> Result<String, String> {
        let file = std::fs::File::open(secret).map_err(|e| format!("{}: {e}", secret.display()))?;
        let public = run(nix().args(["key", "convert-secret-to-public"]).stdin(file))?;
        Ok(public.trim().to_owned())
    }

    fn read_back(
        &self,
        url: &str,
        public_keys: &[String],
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<(), String> {
        run(nix_to_cache(with)
            .args(["store", "verify", "--recursive", "--no-contents", "--sigs-needed", "1"])
            .args(["--option", "substitute", "false", "--store", url])
            .args(["--trusted-public-keys", &public_keys.join(" ")])
            .args(paths))
        .map(|_| ())
    }
}
