//! `provable run`, `provable shell-env` and `provable shell`: a check's environment and a
//! development shell's variables, for a person or an agent working by hand. None records
//! anything; a pass counts only from `provable prove`.

use crate::nix::Nix;
use crate::prepared::{Prepared, Preparing};
use crate::shell::{ShellEnv, quote};
use provable_judgement::declared::ShellRef;
use provable_records::files;
use serde::{Deserialize, Serialize};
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
    /// Where the passes of the checks it consumes from are read.
    pub state: PathBuf,
}

/// The check `options.check` prepared in a fresh scratch folder, which is kept: its program,
/// environment and copied inputs, ready to start.
pub fn prepare_run(nix: &dyn Nix, options: &RunOptions) -> Result<Prepared, String> {
    let system = nix.system()?;
    let specs = nix.checks(&options.flake, &system)?;
    let Some((declared, item)) = provable_judgement::keying::named(&specs, &options.check) else {
        let known: Vec<_> = specs.iter().map(|s| s.name.as_str()).collect();
        return Err(format!(
            "no check named {:?}; the flake declares {known:?}",
            options.check
        ));
    };
    // What it consumes, and for a family its members, come from its producers' passes: run
    // makes no outputs and no pass, and holds nothing.
    provable_judgement::order::order(&specs)?;
    let records = provable_records::DirectoryStore::new(&options.state);
    let first = |why: String| format!("{why}; run `provable prove {}` first", declared.name);
    let member = if declared.each.is_empty() {
        None
    } else {
        let members = provable_judgement::keying::members_from_passes(&records, nix.store(), &specs, &system, declared)
            .map_err(first)?;
        let found = members.iter().find(|member| Some(member.item.name.as_str()) == item);
        let Some(found) = found else {
            let names: Vec<String> = members
                .iter()
                .map(|member| format!("{}.{}", declared.name, member.item.name))
                .collect();
            return Err(format!(
                "{} is a family, one check for each item; name one of {names:?}",
                declared.name
            ));
        };
        Some(found.clone())
    };
    let spec = &match &member {
        Some(member) => provable_judgement::keying::member_spec(declared, member),
        None => declared.clone(),
    };
    let command = if options.command.is_empty() {
        &spec.command
    } else {
        &options.command
    };
    if command.is_empty() {
        return Err(format!("check {:?} has no command", spec.name));
    }
    // A run's id, which no two runs of one process share: two runs within one second were
    // given one folder, and the second removed what it had just been given.
    let scratch = crate::scratch::temporary()
        .join(format!(
            "provable-run-{}",
            provable_steps::runs::run_id(SystemTime::now())
        ))
        .join(&spec.name);
    let flake = options.flake.canonicalize().unwrap_or_else(|_| options.flake.clone());
    // The scratch folder is kept for looking at, one per check: the one the last run of
    // this check kept goes now.
    let kept = crate::scratch::kept_by_run(&options.cache.root, &flake, &spec.name);
    crate::scratch::forget(&kept)
        .and_then(|_| crate::scratch::remember(&kept, &scratch))
        .map_err(|error| format!("{}: {error}", kept.display()))?;
    let root = crate::roots::check_root(&options.cache.root, &flake, &declared.name);
    let consumed = provable_judgement::keying::consumed_from_passes(&records, nix.store(), &specs, &system, declared)
        .map_err(first)?;
    for (variable, outputs) in &consumed {
        if fs::symlink_metadata(&outputs.path).is_err() {
            return Err(format!(
                "{variable}, the outputs of {}, is no longer in the store ({}); run `provable prove {}` first",
                outputs.check, outputs.path, outputs.check
            ));
        }
    }
    if let Some(member) = &member
        && fs::symlink_metadata(&member.from).is_err()
    {
        return Err(format!(
            "{}, item {} of the outputs of {}, is no longer in the store ({}); run `provable prove {}` first",
            member.item.variable, member.item.name, member.item.check, member.from, member.item.check
        ));
    }
    let mut phases = crate::phases::Phases::default();
    crate::prepared::realise(nix, spec, &mut phases)
        .and_then(|()| {
            let preparing = Preparing {
                nix,
                spec,
                consumed: &consumed,
                member: member.as_ref(),
                scratch: &scratch,
                cache: &options.cache,
                flake: &flake,
                root: &root,
            };
            preparing.prepare(command, &mut phases)
        })
        .map_err(|refused| {
            let details = match refused.details {
                serde_json::Value::Object(map) if !map.is_empty() => format!(" {}", serde_json::Value::Object(map)),
                _ => String::new(),
            };
            format!("{} ({}){details}", refused.summary, refused.code)
        })
        .and_then(|mut prepared| {
            // As a recorded step takes them: the machine alone, or shared with all it names.
            let holder = format!("provable run of check {}, in {}", spec.name, flake.display());
            let root = &options.cache.root;
            if spec.alone {
                let machine = crate::locks::machine(root, true, &holder, None)
                    .map_err(|error| format!("{}: the machine could not be held: {error:?}", spec.name))?;
                prepared.machine = Some(machine);
                return Ok(prepared);
            }
            let taken = crate::locks::together(root, &spec.exclusive, &holder, None, &mut || Some(()))
                .map_err(|error| format!("{}: what it holds could not be taken: {error:?}", spec.name))?;
            (prepared.machine, prepared.exclusive) = (Some(taken.machine), taken.exclusive);
            Ok(prepared)
        })
}

/// Start `prepared` with the terminal attached and wait for it. It is given the locks held
/// for it, so another check does not start beside it when only this process is killed.
pub fn start(prepared: &Prepared) -> std::io::Result<std::process::ExitStatus> {
    let mut command = prepared.confinement.command(&prepared.program, &prepared.arguments);
    command
        .current_dir(&prepared.directory)
        .env_clear()
        .envs(&prepared.environment);
    provable_supervise::lend(&mut command, prepared.lent()?);
    command.status()
}

/// The folder, in a shell's root, that holds its tool homes.
pub const HOMES: &str = "homes";

/// The default shell attribute on `system`.
pub fn default_shell(system: &str) -> String {
    format!("devShells.{system}.default")
}

/// A development shell loaded for a session: the shell's variables, the session's tool
/// homes, and the shell it came from. `provable shell-env` prints it and `provable shell`
/// starts a command with it, so both give one environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    shell: ShellEnv,
    /// Each tool home the flake declares (`provable.homes`) and its folder.
    homes: Vec<(String, PathBuf)>,
    /// Each variable the flake says names a path under the caller's home folder
    /// (`provable.underHome`), and the path from it.
    under_home: Vec<(String, String)>,
    /// The value of `PROVABLE_SHELL`.
    loaded: String,
}

impl Session {
    /// `export` lines for a POSIX shell: the shell's variables with `PATH` put before the
    /// caller's, each tool home, then `PROVABLE_SHELL`, which lets a later command see the
    /// session's shell is stale.
    pub fn exports(&self) -> String {
        let mut lines = self.shell.exports();
        for (variable, home) in &self.homes {
            lines.push_str(&format!("export {variable}={}\n", quote(&home.display().to_string())));
        }
        // Under the home of whoever evaluates the lines, which is theirs to say.
        for (variable, under) in &self.under_home {
            lines.push_str(&format!("export {variable}=\"$HOME\"/{}\n", quote(under)));
        }
        lines.push_str(&format!("export {SHELL_VARIABLE}={}\n", quote(&self.loaded)));
        lines
    }

    /// Each variable the session sets and its value over `caller`'s environment (a lookup of
    /// the caller's variables): the shell's with `PATH` put before the caller's, the build
    /// folder as [`ShellEnv::exports`] gives it, each tool home, then `PROVABLE_SHELL`.
    pub fn resolved(&self, caller: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
        let mut set = vec![];
        for (name, value) in &self.shell.variables {
            match caller("PATH").filter(|path| name == "PATH" && !path.is_empty()) {
                Some(path) => set.push((name.clone(), format!("{value}:{path}"))),
                None => set.push((name.clone(), value.clone())),
            }
        }
        // The caller's own, else its temporary folder.
        let top = caller("NIX_BUILD_TOP")
            .or_else(|| caller("TMPDIR"))
            .filter(|dir| !dir.is_empty())
            .unwrap_or_else(|| "/tmp".into());
        set.push(("NIX_BUILD_TOP".into(), top));
        for (variable, home) in &self.homes {
            set.push((variable.clone(), home.display().to_string()));
        }
        let home = caller("HOME").unwrap_or_default();
        for (variable, under) in &self.under_home {
            set.push((variable.clone(), format!("{home}/{under}")));
        }
        set.push((SHELL_VARIABLE.into(), self.loaded.clone()));
        set
    }

    /// The same variables set on `command`, over the environment it inherits from `caller`.
    pub fn apply(&self, command: &mut Command, caller: impl Fn(&str) -> Option<String>) {
        for (name, value) in self.resolved(caller) {
            command.env(name, value);
        }
    }

    /// The value of `PROVABLE_SHELL`: the shell's store path, then where it came from.
    pub fn loaded(&self) -> &str {
        &self.loaded
    }
}

/// The file, in a shell's root, that remembers the sessions last loaded from it, each with
/// the key ([`crate::tree::key`]) of the files it was evaluated from and the generation of
/// the root's profile that holds its shell. One per root, of at most [`SESSIONS_KEPT`]
/// sessions, the one used last first; written whole and removed with the root.
pub const SESSION_FILE: &str = "session.json";
const SESSION_SCHEMA: &str = "provable.session.v2";

/// How many states of a project's files a shell's root remembers a session for, and so how
/// many shells it holds: going back to a state, as to another branch and back, evaluates
/// nothing, and the state used longest ago is the one forgotten.
pub const SESSIONS_KEPT: usize = 4;

#[derive(Serialize, Deserialize)]
struct Sessions {
    schema: String,
    sessions: Vec<Remembered>,
}

#[derive(Serialize, Deserialize)]
struct Remembered {
    key: String,
    /// The generation of the root's profile that holds this session's shell: its file name.
    generation: String,
    loaded: String,
    variables: std::collections::BTreeMap<String, String>,
    homes: Vec<(String, PathBuf)>,
    #[serde(default)]
    under_home: Vec<(String, String)>,
}

/// The sessions `root` remembers, the one used last first: none when it has no file, or one
/// of another schema.
fn sessions(root: &Path) -> Vec<Remembered> {
    fs::read_to_string(root.join(SESSION_FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Sessions>(&text).ok())
        .filter(|kept| kept.schema == SESSION_SCHEMA)
        .map(|kept| kept.sessions)
        .unwrap_or_default()
}

/// Write `sessions` as what `root` remembers.
fn keep_sessions(root: &Path, sessions: Vec<Remembered>) -> Result<(), String> {
    let kept = Sessions {
        schema: SESSION_SCHEMA.into(),
        sessions,
    };
    files::replace_json(&root.join(SESSION_FILE), &kept)
}

/// Whether `name` is the file name of a generation of the root's profile.
fn generation(name: &str) -> bool {
    name.strip_prefix(crate::roots::SHELL_PROFILE)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.strip_suffix("-link"))
        .is_some_and(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// The generations `sessions` name.
fn generations(sessions: &[Remembered]) -> Vec<String> {
    sessions.iter().map(|kept| kept.generation.clone()).collect()
}

/// The session `root` remembers under `key`, while Nix still holds its shell: the store has
/// the shell's environment and a generation of the root's profile names it. It is then the
/// one used last.
fn remembered(root: &Path, key: &str) -> Option<Session> {
    let mut all = sessions(root);
    let at = all.iter().position(|kept| kept.key == key)?;
    if !generation(&all[at].generation) {
        return None;
    }
    fs::metadata(root.join(&all[at].generation)).ok()?;
    for (_, home) in &all[at].homes {
        fs::create_dir_all(home).ok()?;
    }
    crate::roots::mark_used(root).ok()?;
    let kept = all.remove(at);
    let session = Session {
        shell: ShellEnv {
            variables: kept.variables.clone(),
        },
        homes: kept.homes.clone(),
        under_home: kept.under_home.clone(),
        loaded: kept.loaded.clone(),
    };
    if at > 0 {
        all.insert(0, kept);
        keep_sessions(root, all).ok()?;
    }
    Some(session)
}

/// Remember `session` in `root` under `key`, as the one used last and held by the generation
/// the root's profile names now. What was remembered under `key` is replaced; beyond
/// [`SESSIONS_KEPT`] the sessions used longest ago are forgotten, and the generations no
/// remembered session names are removed, so their shells may be collected.
fn remember(root: &Path, key: &str, session: &Session) -> Result<(), String> {
    let profile = root.join(crate::roots::SHELL_PROFILE);
    let now = fs::read_link(&profile)
        .ok()
        .and_then(|link| link.file_name().and_then(|name| name.to_str()).map(str::to_owned))
        .ok_or_else(|| format!("{}: names no generation", profile.display()))?;
    let mut all = sessions(root);
    all.retain(|kept| kept.key != key);
    all.insert(
        0,
        Remembered {
            key: key.into(),
            generation: now,
            loaded: session.loaded.clone(),
            variables: session.shell.variables.clone(),
            homes: session.homes.clone(),
            under_home: session.under_home.clone(),
        },
    );
    all.truncate(SESSIONS_KEPT);
    let held = generations(&all);
    keep_sessions(root, all)?;
    crate::roots::prune_profile(&profile, &held).map_err(|error| format!("{}: {error}", profile.display()))
}

/// The shell at `attribute` of `flake` (the default shell when `None`) loaded for a session.
/// The shell's whole environment is first held by a root under `cache`, so a garbage
/// collection cannot take the tools from a session using it; a shell that cannot be held is
/// an error. Each tool home is a folder in that root.
///
/// A flake in a Git repository is evaluated once for each state of its tracked files: the
/// root remembers the session and the files' key, for the [`SESSIONS_KEPT`] states used
/// last, and in one of those the session is read from there, with Nix asked only its system.
///
/// The error says when [`last_session`] has a shell to repair the flake with.
pub fn session(nix: &dyn Nix, flake: &Path, attribute: Option<&str>, cache: &Path) -> Result<Session, String> {
    let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
    // Read before evaluating: a file changed meanwhile then gives another key next time.
    let key = crate::tree::key(&flake);
    session_keyed(nix, &flake, attribute, cache, key).map_err(|error| {
        match last_session(nix, &flake, attribute, cache) {
            Ok(_) => format!(
                "{}\nprovable: to repair it in the shell that last loaded, ask for the same shell with --last, \
                 as in `provable shell --last -- COMMAND`",
                error.trim_end()
            ),
            Err(_) => error,
        }
    })
}

/// The session [`session`] gave last for this flake and attribute, whatever the flake's
/// files say now: for repairing a flake whose shell no longer loads. Nothing is evaluated.
/// It is given only to a caller that asks for it, never in place of a shell that failed.
pub fn last_session(nix: &dyn Nix, flake: &Path, attribute: Option<&str>, cache: &Path) -> Result<Session, String> {
    let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
    let attribute = match attribute {
        Some(attribute) => attribute.to_owned(),
        None => default_shell(&nix.system()?),
    };
    let root = crate::roots::shell_root(cache, &flake, &attribute);
    sessions(&root)
        .iter()
        .find_map(|kept| remembered(&root, &kept.key))
        .ok_or_else(|| {
            format!(
                "no shell that loaded from {}#{attribute} is remembered under {}",
                flake.display(),
                cache.display()
            )
        })
}

/// [`session`] of `flake`, a resolved path, whose files have `key`.
pub(crate) fn session_keyed(
    nix: &dyn Nix,
    flake: &Path,
    attribute: Option<&str>,
    cache: &Path,
    key: Option<String>,
) -> Result<Session, String> {
    let attribute = match attribute {
        Some(attribute) => attribute.to_owned(),
        None => default_shell(&nix.system()?),
    };
    let root = crate::roots::shell_root(cache, flake, &attribute);
    if let Some(session) = key.as_deref().and_then(|key| remembered(&root, key)) {
        return Ok(session);
    }
    // The store, held shared from the evaluation, which writes the shell's derivation
    // unrooted, until its environment is held: no collection runs between.
    let _store = crate::check::held_store(nix.store(), cache, &format!("shell of {}", crate::locks::named(flake)));
    let shell = nix.shell(flake, &attribute)?;
    // The shells the remembered sessions use stay held; `remember` lets go of the rest.
    let held = generations(&sessions(&root));
    let json = crate::roots::rooted_dev_env(nix, &shell, &root, &held).map_err(|error| match error {
        crate::roots::DevEnvError::Unrooted(error) => format!(
            "the shell could not be held from garbage collection under {}: {error}",
            root.display()
        ),
        crate::roots::DevEnvError::Unreadable(error) => error,
    })?;
    let env = ShellEnv::from_dev_env(&json).map_err(|e| e.to_string())?;
    // Tool homes: each declared variable names a folder of the session's own, in the shell's
    // root, so a tool reads nothing from the caller's home through it.
    let mut homes = vec![];
    // A shell of the checkout as it is: its flake as Nix resolves the folder.
    let declared = nix.homes(&nix.resolve(flake)?.reference)?;
    for variable in declared.homes {
        if !crate::prepared::settable(&variable) || env.variables.contains_key(&variable) {
            return Err(format!(
                "provable.homes: {variable:?} cannot be a tool home; a home is an upper-case variable that \
                 neither provable nor the shell sets"
            ));
        }
        let home = root.join(HOMES).join(&variable);
        fs::create_dir_all(&home).map_err(|e| format!("{}: {e}", home.display()))?;
        homes.push((variable, home));
    }
    // Paths under the caller's home folder: the flake says the path, the session says the
    // home, so a shell names a place in whoever's home it is loaded in without a hook.
    let mut under_home = vec![];
    for (variable, under) in declared.under_home {
        let taken = env.variables.contains_key(&variable) || homes.iter().any(|(home, _)| *home == variable);
        if !crate::prepared::settable(&variable) || taken {
            return Err(format!(
                "provable.underHome: {variable:?} cannot be set; it is an upper-case variable that neither \
                 provable nor the shell sets, and no tool home"
            ));
        }
        let inside = !under.is_empty()
            && !under.starts_with('/')
            && under
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !inside || under.chars().any(char::is_control) {
            return Err(format!(
                "provable.underHome: {variable} names {under:?}, which is no path under a home folder (relative, with no `.` or `..`)"
            ));
        }
        under_home.push((variable, under));
    }
    let session = Session {
        loaded: format!("{} {}#{attribute}", shell.path, flake.display()),
        shell: env,
        homes,
        under_home,
    };
    if let Some(key) = &key {
        remember(&root, key, &session)?;
    }
    Ok(session)
}

/// Start `command` (a program and its arguments) in the current directory with `session`'s
/// variables over the caller's own, the terminal attached, and wait for it.
pub fn start_session(session: &Session, command: &[String]) -> std::io::Result<std::process::ExitStatus> {
    let (program, arguments) = command.split_first().expect("a command has a program");
    let mut child = Command::new(program);
    child.args(arguments);
    session.apply(&mut child, |name| std::env::var(name).ok());
    child.status()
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

/// What `provable update` did for one check: each file it generates, by its path in the
/// flake, and whether the working tree's copy was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    pub check: String,
    pub files: Vec<(String, bool)>,
}

/// `provable update`: run each check that declares `generates` (those of `only`, or all)
/// as `provable run` would, and write what it generated into the flake's working tree, at
/// the same places. A file already the same is left alone. Records nothing: the next
/// `provable prove` judges the tree. This is the one command that writes into a source tree.
pub fn update(nix: &dyn Nix, options: &RunOptions, only: &[String]) -> Result<Vec<Updated>, String> {
    use provable_judgement::{Entry, Manifest};
    let system = nix.system()?;
    let specs = nix.checks(&options.flake, &system)?;
    let generating =
        |name: &str| provable_judgement::keying::named(&specs, name).is_some_and(|(spec, _)| spec.generates.is_some());
    let names: Vec<String> = if only.is_empty() {
        specs
            .iter()
            .filter(|spec| spec.generates.is_some())
            .map(|spec| spec.name.clone())
            .collect()
    } else {
        only.to_vec()
    };
    if let Some(name) = names.iter().find(|name| !generating(name)) {
        return Err(format!("{name:?} is not a check that declares `generates`"));
    }
    if names.is_empty() {
        return Err("no check declares `generates`, so there is nothing to update".into());
    }
    let flake = options
        .flake
        .canonicalize()
        .map_err(|e| format!("{}: {e}", options.flake.display()))?;
    let mut updated = vec![];
    for name in names {
        let prepared = prepare_run(
            nix,
            &RunOptions {
                flake: options.flake.clone(),
                check: name.clone(),
                command: vec![],
                cache: options.cache.clone(),
                state: options.state.clone(),
            },
        )?;
        let kept = format!("its scratch folder is kept at {}", prepared.scratch.display());
        let status =
            start(&prepared).map_err(|error| format!("{name}: {} could not be started: {error}", prepared.program))?;
        if !status.success() {
            return Err(format!(
                "{name} ended with {status}, so nothing of it was written; {kept}"
            ));
        }
        let folder = prepared.generated.as_ref().expect("the check declares generates");
        let made = Manifest::of(folder).map_err(|error| format!("{name}: {}: {error}", folder.display()))?;
        let mut files = vec![];
        for (path, entry) in &made.entries {
            match entry {
                Entry::Directory => continue,
                Entry::Link { .. } => {
                    return Err(format!(
                        "{name} generated {path}, a symbolic link; it generates files; {kept}"
                    ));
                }
                Entry::File { .. } => {}
            }
            let (from, to) = (folder.join(path), flake.join(path));
            let bytes = fs::read(&from).map_err(|error| format!("{}: {error}", from.display()))?;
            let written = fs::read(&to).ok().as_deref() != Some(bytes.as_slice());
            if written {
                // Written in place, so a committed file keeps its mode.
                fs::create_dir_all(to.parent().expect("a file in the flake"))
                    .and_then(|()| fs::write(&to, &bytes))
                    .map_err(|error| format!("{}: {error}", to.display()))?;
            }
            files.push((path.clone(), written));
        }
        if files.is_empty() {
            return Err(format!("{name} generated no file; {kept}"));
        }
        let _ = fs::remove_dir_all(&prepared.scratch);
        if let Some(run) = prepared.scratch.parent() {
            let _ = fs::remove_dir(run);
        }
        updated.push(Updated { check: name, files });
    }
    Ok(updated)
}
