//! What a check's command is given before it starts: its program found, its variables, its
//! scratch folder with a writable copy of its inputs (or the kept tree of its slot), the
//! outputs it consumes, and what confines it. `provable prove` and `provable run` prepare a
//! check alike, so what one shows of it is what the other does.

use crate::cache::{CacheConfig, Slot, sync_tree};
use crate::confine::Confinement;
use crate::keying::{Member, Refused};
use crate::nix::{Nix, Spec};
use crate::phases::Phases;
use crate::roots::{self, check_root};
use crate::shell::{ShellEnv, ShellError};
use crate::step::{SELECTED_FILE, SUMMARY_FILE};
use provable_judgement::Consumed;
use provable_records::Name;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

/// What a check runs: its program found, its environment, its scratch folder, and its
/// working directory: a writable copy of its inputs in the scratch folder, or the kept tree
/// of its slot when it declares caches.
#[derive(Debug)]
pub struct Prepared {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub scratch: PathBuf,
    pub directory: PathBuf,
    /// The slot, locked until this is dropped, and what syncing its tree did.
    pub kept: Option<Kept>,
    /// The empty folder the command fills, for a check that declares `outputs`.
    pub outputs: Option<PathBuf>,
    /// The empty folder the command fills with generated files, for a check that declares
    /// `generates`.
    pub generated: Option<PathBuf>,
    /// What confines the command: where it may write, and whom it may signal.
    pub confinement: Confinement,
    /// The home folder of whoever runs provable, by its resolved path.
    pub home: Option<PathBuf>,
    /// The check's own folders: all it may write, and what it is shown beside the store.
    pub own: Vec<PathBuf>,
    /// The machine-wide locks held until this is dropped, taken once it is prepared.
    pub exclusive: Vec<roots::Exclusive>,
    /// The machine, held shared, or alone for an exclusive check, until this is dropped.
    pub machine: Option<roots::Machine>,
}

#[derive(Debug)]
pub struct Kept {
    pub slot: Slot,
    pub synced: crate::cache::Synced,
}

impl Prepared {
    /// What the command must have to itself, to give to it: the machine, the locks it names
    /// and its slot. They are then held for as long as any of it runs, whatever becomes of
    /// this process.
    pub fn lent(&self) -> io::Result<Vec<OwnedFd>> {
        let mut lent = match &self.machine {
            Some(machine) => machine.lent()?,
            None => vec![],
        };
        let locks = self.exclusive.iter().map(|named| &named.lock);
        for lock in locks.chain(self.kept.as_ref().map(|kept| &kept.slot.lock)) {
            lent.push(lock.lent()?);
        }
        Ok(lent)
    }

    /// Leave all of that to the command, some of which could not be stopped.
    pub fn leave(&mut self) {
        if let Some(machine) = self.machine.take() {
            machine.leave();
        }
        self.exclusive.drain(..).for_each(|named| named.lock.leave());
        if let Some(kept) = self.kept.take() {
            kept.slot.lock.leave();
        }
    }
}

/// The `PATH` of a host check: where a system keeps its own tools. On Linux that includes
/// the folder a system that keeps nothing in `/usr/bin` links its tools into.
#[cfg(not(target_os = "linux"))]
pub const HOST_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[cfg(target_os = "linux")]
pub const HOST_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin:/run/current-system/sw/bin";

/// What a check's command is given when its shell does not say: the time zone, the locale
/// and where OpenSSL reads its settings. Unset, a program takes each from the machine (its
/// zone file, its locale files, `openssl.cnf` under a prefix of the machine's), which is an
/// answer no key holds: two machines with one key could end a check differently. An
/// observer saw checks read each of the three.
pub const PINNED: &[(&str, &str)] = &[("TZ", "UTC"), ("LC_ALL", "C.UTF-8"), ("OPENSSL_CONF", "/dev/null")];

/// What no variable a check names may be: what provable itself sets.
const RESERVED: &[&str] = &["HOME", "TMPDIR", "PATH", "NIX_BUILD_TOP", provable_events::VARIABLE];

/// Whether provable may set `variable` to a folder it keeps: an upper-case name that is not
/// one provable itself sets.
pub fn settable(variable: &str) -> bool {
    variable.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && variable
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&variable)
}

/// When `error`, reading `from` (in a store path), was that the store path is gone: what
/// let it go, as a clause for the step's summary and as `details.gone` (the `path`, and each
/// release of it the roots folder under `cache` recorded, `released`). A path gone that no
/// root of provable's on this machine released was deleted by something else.
fn vanished(store: &str, cache: &Path, from: &str, error: &std::io::Error) -> Option<(String, serde_json::Value)> {
    if error.kind() != std::io::ErrorKind::NotFound {
        return None;
    }
    let name = Path::new(from).strip_prefix(store).ok()?.components().next()?;
    gone(cache, &Path::new(store).join(name))
}

/// When the store no longer has `path`: what let it go, as [`vanished`] says it.
fn gone(cache: &Path, path: &Path) -> Option<(String, serde_json::Value)> {
    if path.exists() {
        return None;
    }
    let path = path.display().to_string();
    let releases = roots::releases_of(cache, &path);
    let collections = crate::collect::collections_of(cache, &path);
    let mut said = match releases.last() {
        Some(release) => format!(
            "; the store no longer has {path}, which process {} ({}) released at {} ({})",
            release["pid"],
            release["command"].as_str().unwrap_or("?"),
            release["at"].as_str().unwrap_or("?"),
            release["why"].as_str().unwrap_or("?"),
        ),
        None if collections.is_empty() => format!(
            "; the store no longer has {path}, and no root of provable's on this machine released it, so something else deleted it"
        ),
        None => format!("; the store no longer has {path}"),
    };
    // A collection deletes what nothing roots: what provable never rooted, or let go.
    if let Some(collected) = collections.last() {
        said.push_str(&format!(
            ", and provable's garbage collection at {} (process {}) deleted it",
            collected["at"].as_str().unwrap_or("?"),
            collected["pid"],
        ));
    }
    Some((
        said,
        json!({ "path": path, "released": releases, "collected": collections }),
    ))
}

/// What starts the name of the links, in a check's root folder, to what its `env` names.
const ENV_LINK: &str = "env-";

/// The paths of `store` that `values` name, each once and whole: `<store>/<name>` of
/// `<store>/<name>/bin/tool`.
fn store_paths<'a>(values: impl Iterator<Item = &'a String>, store: &str) -> Vec<String> {
    let folder = format!("{store}/");
    let mut found = BTreeSet::new();
    for value in values {
        for (at, _) in value.match_indices(&folder) {
            let name: String = value[at + folder.len()..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "+-._?=".contains(*c))
                .collect();
            if !name.is_empty() {
                found.insert(format!("{folder}{name}"));
            }
        }
    }
    found.into_iter().collect()
}

/// Build or substitute what `spec` names: its inputs, the programs of its command and what
/// its variables name.
pub fn realise(nix: &dyn Nix, spec: &Spec, phases: &mut Phases) -> Result<(), Refused> {
    phases
        .time("realise", || nix.realise(&spec.realise))
        .map_err(|error| Refused {
            code: "realise_failed",
            summary: format!("what {} runs could not be built", spec.name),
            details: json!({ "error": error, "realise": spec.realise }),
        })
}

/// A check about to be prepared. What it names is already built ([`realise`]).
pub struct Preparing<'a> {
    pub nix: &'a dyn Nix,
    pub spec: &'a Spec,
    /// The outputs it consumes, by the variable that is set to where they are.
    pub consumed: &'a BTreeMap<String, Consumed>,
    /// The item it is given, when it is a member of a family.
    pub member: Option<&'a Member>,
    /// Its scratch folder, which must not exist yet.
    pub scratch: &'a Path,
    pub cache: &'a CacheConfig,
    /// The checkout it runs from, which its kept slot belongs to.
    pub flake: &'a Path,
    /// The folder of roots that holds its shell.
    pub root: &'a Path,
}

impl Preparing<'_> {
    /// Prepare `command`, the check's own or another in its place.
    pub fn prepare(&self, command: &[String], phases: &mut Phases) -> Result<Prepared, Refused> {
        let spec = self.spec;
        self.variables()?;
        let host_home = self.host_home()?;
        let shell = self.shell(phases)?;
        self.hold_named(shell.as_ref(), phases)?;
        let (program, arguments) = command.split_first().expect("a command has a program");
        let program = self.program(shell.as_ref(), program)?;

        let tmp = self.scratch.join("tmp");
        self.make_scratch(&tmp).map_err(|error| {
            let scratch = self.scratch.display();
            self.unmade(format!("the scratch folder {scratch} could not be made: {error}"))
        })?;
        let mut environment = shell.map(|s| s.variables).unwrap_or_default();
        environment.extend(spec.env.clone());
        let (directory, kept) = self.inputs(&mut environment, phases)?;
        // Each always a new, empty folder, outside the working directory: nothing of an earlier
        // run or of the inputs is in it, so what the pass records is what this command made.
        // What it generates is at the places the committed files have in the inputs.
        let outputs = self.empty(spec.outputs.as_ref(), "outputs", &mut environment)?;
        let generated = self.empty(spec.generates.as_ref(), "generated", &mut environment)?;
        // Where it may say what it found in a line, read after its command whatever the outcome.
        if let Some(variable) = &spec.summary {
            let file = self.scratch.join(SUMMARY_FILE);
            environment.insert(variable.clone(), file.display().to_string());
        }
        self.select_tests(&mut environment)?;
        self.consumed(&mut environment, phases)?;
        self.item(&mut environment, phases)?;
        self.provables_own(&mut environment, &tmp, host_home)?;
        let (confinement, own) = self.confinement(&mut environment, kept.as_ref());
        // None where it is `/`, which every path is in.
        let home = std::env::var_os("HOME").and_then(|home| PathBuf::from(home).canonicalize().ok());
        Ok(Prepared {
            confinement,
            home: home.filter(|home| home.parent().is_some()),
            own,
            exclusive: vec![],
            machine: None,
            program,
            arguments: arguments.to_vec(),
            environment,
            scratch: self.scratch.to_path_buf(),
            directory,
            kept,
            outputs,
            generated,
        })
    }

    fn refused(&self, code: &'static str, why: String, details: Value) -> Refused {
        Refused {
            code,
            summary: format!("{}: {why}", self.spec.name),
            details,
        }
    }

    /// Why something in the scratch folder could not be made.
    fn unmade(&self, why: String) -> Refused {
        let details = json!({ "scratch": self.scratch.display().to_string() });
        self.refused("scratch_failed", why, details)
    }

    /// Each variable the check names is an upper-case one that provable does not set, and has
    /// one use: nothing the check declares takes another's place.
    fn variables(&self) -> Result<(), Refused> {
        let (spec, consumed) = (self.spec, self.consumed);
        if let Some(variable) = spec.cache.iter().find(|variable| !settable(variable)) {
            let why =
                format!("{variable:?} cannot be a cache; a cache is an upper-case variable provable does not set");
            return Err(self.refused("cache_refused", why, json!({ "cache": spec.cache })));
        }
        if let Some(slot) = &spec.cache_slot
            && (spec.cache.is_empty() || slot.contains('/') || Name::new(slot).is_err())
        {
            let why = format!(
                "the cache slot {slot:?} is not usable; it names a folder (ASCII letters, digits, '.', '_' and '-') \
                 and needs a cache"
            );
            let details = json!({ "cache_slot": slot, "cache": spec.cache });
            return Err(self.refused("cache_refused", why, details));
        }
        if let Some(variable) = spec.copies.iter().find(|variable| !consumed.contains_key(*variable)) {
            let why = format!("{variable:?} is in `copies` and is not a variable of its `consumes`");
            let details = json!({ "copies": spec.copies, "consumes": spec.consumes });
            return Err(self.refused("consumes_refused", why, details));
        }
        let mut used: BTreeSet<&str> = spec.cache.iter().map(String::as_str).collect();
        let mut one_use = |code, variable, cannot: &str, details: Value| match settable(variable)
            && used.insert(variable)
        {
            true => Ok(()),
            false => {
                let why = format!(
                    "{variable:?} cannot {cannot}; it is an upper-case variable that provable does not set and that \
                     the check uses for nothing else"
                );
                Err(self.refused(code, why, details))
            }
        };
        if let Some(variable) = &spec.outputs {
            let details = json!({ "outputs": variable, "cache": spec.cache });
            one_use("outputs_refused", variable, "name its outputs", details)?;
        }
        for variable in consumed.keys() {
            let details = json!({ "consumes": spec.consumes, "cache": spec.cache, "outputs": spec.outputs });
            one_use("consumes_refused", variable, "name outputs it consumes", details)?;
        }
        if let Some(member) = self.member {
            let details =
                json!({ "each": spec.each, "consumes": spec.consumes, "cache": spec.cache, "outputs": spec.outputs });
            one_use("each_refused", &member.item.variable, "name its item", details)?;
        }
        if let Some(variable) = &spec.generates {
            let details = json!({ "generates": variable });
            one_use("generates_refused", variable, "name what it generates", details)?;
        }
        if let Some(variable) = &spec.summary {
            let details = json!({ "summary": variable });
            one_use("summary_refused", variable, "name the file of its summary", details)?;
        }
        if let Some(variable) = &spec.select_tests {
            let details = json!({ "select_tests": variable });
            one_use(
                "select_tests_refused",
                variable,
                "name the file of the tests to run",
                details,
            )?;
        }
        for variable in spec.env.keys() {
            let details = json!({ "variable": variable });
            one_use("env_refused", variable, "be one of its variables (`env`)", details)?;
        }
        Ok(())
    }

    /// The caller's home folder, for a host check: it and a shell are two answers to where
    /// tools come from.
    fn host_home(&self) -> Result<Option<String>, Refused> {
        let why = match (self.spec.host, &self.spec.shell, std::env::var("HOME")) {
            (false, _, _) => return Ok(None),
            (true, None, Ok(home)) if !home.is_empty() => return Ok(Some(home)),
            (true, Some(_), _) => "a host check takes its tools from the machine and declares no shell",
            (true, None, _) => "a host check is given the caller's home folder, and HOME is not set",
        };
        Err(self.refused("host_refused", why.into(), json!({ "host": true })))
    }

    /// The check's shell's variables, held from garbage collection.
    fn shell(&self, phases: &mut Phases) -> Result<Option<ShellEnv>, Refused> {
        let Some(shell) = &self.spec.shell else {
            return Ok(None);
        };
        let (name, root) = (&self.spec.name, self.root.display());
        let read = phases.time("shell", || roots::rooted_dev_env(self.nix, shell, self.root, &[]));
        let json = read.map_err(|error| match error {
            roots::DevEnvError::Unrooted(error) => Refused {
                code: "shell_unrooted",
                summary: format!("the shell of {name} could not be held from garbage collection under {root}"),
                details: json!({ "error": error, "shell": shell.path, "root": root.to_string() }),
            },
            // A shell whose derivation the store no longer has says what let it go.
            roots::DevEnvError::Unreadable(error) => {
                let mut refused = Refused {
                    code: "shell_unreadable",
                    summary: format!("the shell of {name} could not be read"),
                    details: json!({ "error": error, "shell": shell.path }),
                };
                refused.explain(gone(&self.cache.root, Path::new(&shell.drv)));
                refused
            }
        })?;
        ShellEnv::from_dev_env(&json).map(Some).map_err(|error| {
            let (code, details) = match &error {
                ShellError::Hook(hook) => ("shell_hook_refused", json!({ "shell": shell.path, "shell_hook": hook })),
                _ => ("shell_unreadable", json!({ "shell": shell.path })),
            };
            self.refused(code, error.to_string(), details)
        })
    }

    /// Hold what the check's variables name in the store from collection, as its shell holds
    /// what it names, in a root folder of the member's own: it goes when the member is no
    /// longer proven. None of them is one its shell sets: a value declared in both would be
    /// one of them unsaid.
    fn hold_named(&self, shell: Option<&ShellEnv>, phases: &mut Phases) -> Result<(), Refused> {
        let (spec, name) = (self.spec, &self.spec.name);
        let twice = shell.and_then(|shell| spec.env.keys().find(|variable| shell.variables.contains_key(*variable)));
        if let Some(variable) = twice {
            let why =
                format!("{variable:?} is one of its variables (`env`) and its shell sets it too; declare it once");
            let details = json!({ "variable": variable, "shell": spec.shell.as_ref().map(|s| &s.path) });
            return Err(self.refused("env_refused", why, details));
        }
        let named = store_paths(spec.env.values(), self.nix.store());
        if named.is_empty() {
            return Ok(());
        }
        let folder = check_root(&self.cache.root, self.flake, name);
        let link = format!("{ENV_LINK}{}", provable_records::digest(&named.join("\n")));
        let held = phases.time("env", || roots::hold(self.nix, &folder, ENV_LINK, &link, &named));
        held.map(drop).map_err(|error| Refused {
            code: "env_unrooted",
            summary: format!(
                "what the variables of {name} name could not be held from garbage collection under {}",
                folder.display()
            ),
            details: json!({ "error": error, "paths": named, "root": folder.display().to_string() }),
        })
    }

    /// Where `program` is: in the store, when it is named alone and found by the shell's `PATH`.
    fn program(&self, shell: Option<&ShellEnv>, program: &str) -> Result<String, Refused> {
        let Some(shell) = shell.filter(|_| !program.contains('/')) else {
            return Ok(program.to_owned());
        };
        let why = match shell.find(program) {
            Some(found) if found.starts_with(self.nix.store()) => return Ok(found.display().to_string()),
            Some(found) => format!("{program} is {}, outside the store", found.display()),
            None => format!("{program} is not on the shell's PATH"),
        };
        Err(self.refused("program_not_found", why, json!({ "program": program })))
    }

    fn make_scratch(&self, tmp: &Path) -> io::Result<()> {
        fs::create_dir_all(self.scratch.parent().expect("a scratch folder has a parent"))?;
        fs::create_dir(self.scratch)?;
        fs::create_dir(tmp)?;
        match self.spec.host {
            true => Ok(()),
            false => crate::confine::give(&self.scratch.join("given")),
        }
    }

    /// The folder its command works in: a copy of its inputs in the scratch folder, or for a
    /// check that keeps caches its slot's tree, made as the inputs are.
    fn inputs(
        &self,
        environment: &mut BTreeMap<String, String>,
        phases: &mut Phases,
    ) -> Result<(PathBuf, Option<Kept>), Refused> {
        let (spec, inputs) = (self.spec, Path::new(&self.spec.inputs));
        if spec.cache.is_empty() {
            let directory = self.scratch.join("inputs");
            let copied = phases.time("copy", || copy_writable(inputs, &directory));
            return match copied {
                Ok(()) => Ok((directory, None)),
                Err(error) => {
                    let to = directory.display();
                    Err(self.unmade(format!("the inputs could not be copied to {to}: {error}")))
                }
            };
        }
        let mut kept = || -> io::Result<Kept> {
            let shell = spec.shell.as_ref().map(|s| s.path.as_str());
            let name = spec.cache_slot.as_deref().unwrap_or(&spec.name);
            // Opening waits for the slot's lock, so a wait shows here.
            let slot = phases.time("slot", || Slot::open(self.cache, name, shell, self.flake))?;
            for variable in &spec.cache {
                environment.insert(variable.clone(), slot.cache(variable)?.display().to_string());
            }
            let synced = phases.time("sync", || sync_tree(inputs, &slot.tree()))?;
            Ok(Kept { slot, synced })
        };
        let kept = kept().map_err(|error| {
            let root = self.cache.root.display();
            self.refused(
                "cache_failed",
                format!("its kept folders under {root} could not be used: {error}"),
                json!({ "cache_root": root.to_string() }),
            )
        })?;
        Ok((kept.slot.tree(), Some(kept)))
    }

    /// The empty folder `name` of the scratch folder, and `variable` set to it, when the check
    /// declares one.
    fn empty(
        &self,
        variable: Option<&String>,
        name: &str,
        environment: &mut BTreeMap<String, String>,
    ) -> Result<Option<PathBuf>, Refused> {
        let Some(variable) = variable else {
            return Ok(None);
        };
        let folder = self.scratch.join(name);
        fs::create_dir(&folder).map_err(|error| {
            let folder = folder.display();
            self.unmade(format!("the {name} folder {folder} could not be made: {error}"))
        })?;
        environment.insert(variable.clone(), folder.display().to_string());
        Ok(Some(folder))
    }

    /// Only some tests: named one to a line, in a file beside the inputs' copy. Unset when all
    /// are to run, so a command tells the two apart by the variable alone.
    fn select_tests(&self, environment: &mut BTreeMap<String, String>) -> Result<(), Refused> {
        let selected = &self.spec.selected;
        let Some(variable) = self.spec.select_tests.as_ref().filter(|_| !selected.is_empty()) else {
            return Ok(());
        };
        let file = self.scratch.join(SELECTED_FILE);
        fs::write(&file, selected.join("\n") + "\n").map_err(|error| {
            let file = file.display();
            self.unmade(format!(
                "the file {file} of the tests to run could not be written: {error}"
            ))
        })?;
        environment.insert(variable.clone(), file.display().to_string());
        Ok(())
    }

    /// Why a copy of `from`, a path in the store, could not be made: with what let it go, when
    /// it is no longer there.
    fn uncopied(&self, code: &'static str, why: String, from: &str, error: &io::Error) -> Refused {
        let details = json!({ "from": from, "scratch": self.scratch.display().to_string() });
        let mut refused = self.refused(code, why, details);
        refused.explain(vanished(self.nix.store(), &self.cache.root, from, error));
        refused
    }

    /// The outputs it consumes are read in the store, so read-only: a consumer cannot change
    /// what another consumer reads. A command that writes beside what it reads asks for a copy
    /// of its own, in `copies`.
    fn consumed(&self, environment: &mut BTreeMap<String, String>, phases: &mut Phases) -> Result<(), Refused> {
        for (variable, consumed) in self.consumed {
            if !self.spec.copies.contains(variable) {
                environment.insert(variable.clone(), consumed.path.clone());
                continue;
            }
            let folder = self.scratch.join("consumed");
            let copy = folder.join(variable);
            let copied = phases.time("copy_consumed", || {
                fs::create_dir_all(&folder)?;
                copy_writable(Path::new(&consumed.path), &copy)
            });
            copied.map_err(|error| {
                let why = format!(
                    "{variable}, the outputs of {}, could not be copied to {}: {error}",
                    consumed.check,
                    copy.display()
                );
                self.uncopied("scratch_failed", why, &consumed.path, &error)
            })?;
            environment.insert(variable.clone(), copy.display().to_string());
        }
        Ok(())
    }

    /// A copy holding the member's item and nothing else of the outputs it came from, so the
    /// member reads what its key binds and no other item.
    fn item(&self, environment: &mut BTreeMap<String, String>, phases: &mut Phases) -> Result<(), Refused> {
        let Some(member) = self.member else {
            return Ok(());
        };
        let folder = self.scratch.join("item");
        let item = folder.join(&member.item.name);
        let copied = phases.time("item", || {
            fs::create_dir(&folder)?;
            copy_writable(Path::new(&member.from), &item)
        });
        copied.map_err(|error| {
            let why = format!("its item could not be copied from {}: {error}", member.from);
            self.uncopied("item_unreadable", why, &member.from, &error)
        })?;
        environment.insert(member.item.variable.clone(), item.display().to_string());
        Ok(())
    }

    /// The variables that are provable's to set.
    fn provables_own(
        &self,
        environment: &mut BTreeMap<String, String>,
        tmp: &Path,
        host_home: Option<String>,
    ) -> Result<(), Refused> {
        environment.insert("HOME".into(), self.scratch.display().to_string());
        environment.insert("TMPDIR".into(), tmp.display().to_string());
        // What a program otherwise asks the machine, which no key holds: each is the same on
        // every machine unless the check's shell says its own. A host check is the machine's.
        if !self.spec.host {
            for (variable, value) in PINNED {
                environment.entry((*variable).into()).or_insert((*value).into());
            }
        }
        // Where the command says what changes while it runs: a file of its own to add events
        // to, which is there whoever runs the command, and followed when a step does.
        let channel = crate::events::open(self.scratch).map_err(|error| {
            let scratch = self.scratch.display();
            Refused {
                code: "scratch_unwritable",
                ..self.unmade(format!("its event channel could not be made in {scratch}: {error}"))
            }
        })?;
        environment.insert(provable_events::VARIABLE.into(), channel.display().to_string());
        // A host check uses the machine's own tools, which find a user's settings and
        // credentials through the home folder: the caller's, and the system's `PATH`.
        if let Some(home) = host_home {
            environment.insert("HOME".into(), home);
            environment.insert("PATH".into(), HOST_PATH.into());
        }
        // A shell's compiler wrappers expect the build folder `nix develop` provides (Linux's
        // gcc wrapper fails without it): the check's own temporary folder.
        if self.spec.shell.is_some() {
            environment.insert("NIX_BUILD_TOP".into(), tmp.display().to_string());
        }
        Ok(())
    }

    /// What confines the command, and the folders that are its own. Its scratch folder holds
    /// its home, its temporary folder, its inputs, what it makes and its copies; its slot
    /// holds its kept tree and caches. It may write nowhere else.
    fn confinement(
        &self,
        environment: &mut BTreeMap<String, String>,
        kept: Option<&Kept>,
    ) -> (Confinement, Vec<PathBuf>) {
        let spec = self.spec;
        let mut writable = vec![self.scratch.to_path_buf()];
        writable.extend(kept.map(|kept| kept.slot.dir.clone()));
        // A check that declares a graphics processor has a shader cache of its own, kept with
        // its root: Metal's folders under a per-user cache folder named for it, the only part
        // of that folder it may write (docs/design.md, A graphics processor's shader cache).
        if spec.gpu
            && !spec.host
            && let Some((suffix, folder)) = crate::confine::shader_cache(self.root)
        {
            let caches = crate::confine::SHADER_CACHES.iter().map(|cache| folder.join(cache));
            let made = roots::mark_used(self.root).and_then(|()| caches.clone().try_for_each(fs::create_dir_all));
            // One that cannot be made is no reason not to run: its shaders are compiled again.
            if made.is_ok() {
                environment.insert(crate::confine::USER_DIR_SUFFIX.into(), suffix);
                writable.extend(caches);
            }
        }
        // And of the machine it reads only what `confine` names: the rest is in no key. The
        // store is read wherever it is.
        let readable = [PathBuf::from(self.nix.store())];
        let given = self.scratch.join("given");
        let confinement = Confinement::of(spec.host, &writable, spec.network, spec.gpu, &readable, Some(&given));
        let declared = environment.get(crate::confine::NIX_CONFIG).map(String::as_str);
        if let Some(config) = confinement.nix_config(declared) {
            environment.insert(crate::confine::NIX_CONFIG.into(), config);
        }
        (confinement, writable)
    }
}

impl Refused {
    /// Say what let go of a store path that is no longer there, as [`gone`] tells it.
    fn explain(&mut self, gone: Option<(String, Value)>) {
        if let Some((said, gone)) = gone {
            self.summary.push_str(&said);
            self.details["gone"] = gone;
        }
    }
}

/// Copy `from` (a file, a symbolic link or a directory) to `to`, which must not exist, so
/// that its owner may write everything copied. Symbolic links are copied as links.
fn copy_writable(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::symlink_metadata(from)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if kind.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_writable(&entry.path(), &to.join(entry.file_name()))?;
        }
        fs::set_permissions(to, fs::Permissions::from_mode(meta.permissions().mode() | 0o700))
    } else {
        fs::copy(from, to)?;
        fs::set_permissions(to, fs::Permissions::from_mode(meta.permissions().mode() | 0o600))
    }
}
