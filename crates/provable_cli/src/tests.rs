use crate::asked::USAGE;
use crate::cache::CacheConfig;
use crate::check::{Options, check};
use crate::nix::{Nix, NixCli};
use crate::run::{RunOptions, last_session, prepare_run, session, stale_shell, start};
use provable_judgement::declared::{ShellRef, Spec};
use provable_records::{DirectoryStore, Store};
use provable_steps::State;
use provable_steps::admission::Came;
use std::cell::RefCell;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

mod ask;
mod attempt;
mod build;
mod cache;
mod change;
mod channel;
mod check;
mod claims;
mod collect;
mod confine;
mod converge;
mod deploy;
mod docs;
mod gate;
mod inputs;
mod library;
mod modules;
mod observe;
mod outputs;
mod recheck;
mod schedule;
mod service;
mod share;
mod shell;
mod status;
mod take;
mod trust;

/// What a fake keeps and changes as it is asked, readable from the threads a run's steps
/// run on: `RefCell`'s `borrow` and `borrow_mut`, over a lock.
#[derive(Default)]
struct Shared<T>(std::sync::RwLock<T>);

impl<T> Shared<T> {
    fn new(value: T) -> Shared<T> {
        Shared(std::sync::RwLock::new(value))
    }
    fn borrow(&self) -> std::sync::RwLockReadGuard<'_, T> {
        self.0.read().unwrap()
    }
    fn borrow_mut(&self) -> std::sync::RwLockWriteGuard<'_, T> {
        self.0.write().unwrap()
    }
}

/// `Cell`'s `get`, `set` and `take`, over a lock, for the same.
#[derive(Default)]
struct SharedCell<T>(std::sync::Mutex<T>);

impl<T> SharedCell<T> {
    fn new(value: T) -> SharedCell<T> {
        SharedCell(std::sync::Mutex::new(value))
    }
    fn get(&self) -> T
    where
        T: Copy,
    {
        *self.0.lock().unwrap()
    }
    fn set(&self, value: T) {
        *self.0.lock().unwrap() = value;
    }
    fn take(&self) -> T
    where
        T: Default,
    {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// A store that is a temporary directory and checks declared by the test. Realising records
/// what it was asked for and builds nothing. A shell's variables are the JSON the test sets
/// for its derivation, as `nix print-dev-env --json` would print them. Roots are links, made
/// as Nix makes them, and [`collect`] plays Nix's garbage collector over them.
struct FakeNix {
    store: String,
    specs: Shared<Vec<Spec>>,
    realised: Shared<Vec<String>>,
    dev_envs: Shared<std::collections::BTreeMap<String, String>>,
    shells: Shared<std::collections::BTreeMap<String, ShellRef>>,
    /// What `builds` evaluates to.
    builds: Shared<Option<provable_judgement::declared::Builds>>,
    /// The targets, the repository's HEAD, and each reference evaluated, in order.
    targets: Shared<std::collections::BTreeMap<String, provable_judgement::declared::Target>>,
    /// A path that reaches the fake binary cache once it has been asked this many more
    /// times: a build another machine finishes while a gate waits.
    arrives: SharedCell<Option<(usize, String)>>,
    /// The system this machine is.
    system: Shared<String>,
    /// And that system's version.
    system_version: Shared<Option<String>>,
    /// After that many more evaluations of a commit's checks, what another machine shared
    /// (the first folder) is in this machine's cache (the second).
    shares: SharedCell<Option<(usize, PathBuf, PathBuf)>>,
    /// What the flake at a commit gives, for a channel with a source.
    outputs: Shared<crate::nix::Outputs>,
    head: Shared<Option<String>>,
    /// Whether the working tree differs from HEAD.
    dirty: SharedCell<bool>,
    homes: Shared<Vec<String>>,
    /// Whether the flake says its checks run only under provable's own confinement.
    require_confined: SharedCell<bool>,
    under_home: Shared<std::collections::BTreeMap<String, String>>,
    evaluated_at: Shared<Vec<String>>,
    /// The fake binary cache: the paths it holds, and whether their signatures verify.
    cached: Shared<std::collections::BTreeSet<String>>,
    signatures_verify: SharedCell<bool>,
    /// The commit an input's source names when its lock is moved (`update_input`).
    updates_to: Shared<Option<String>>,
    /// What the flake says moves with an input that is taken (`provable.takes`).
    also: Shared<Vec<String>>,
    crates: SharedCell<bool>,
    /// What the flake at each commit has at another version than provable (`provable.differs`).
    differs: Shared<
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, provable_judgement::declared::Differs>>,
    >,
    /// What was signed where the cache holds it, and whether that makes signatures verify:
    /// it does when they failed for lack of this key's signature, not for another reason.
    signed: Shared<Vec<String>>,
    signing_cures: SharedCell<bool>,
    /// What was built and pushed, in order.
    built: Shared<Vec<String>>,
    pushed: Shared<Vec<String>>,
    /// The URL each push was to, in order.
    pushed_to: Shared<Vec<String>>,
    /// What a push fails saying, when it is to fail.
    push_fails: Shared<Option<String>>,
    /// Each time the cache was reached, and as which authority.
    accessed: Shared<Vec<(&'static str, Option<String>)>>,
    /// Every link made a root, and each path deleted, in order.
    links: Shared<Vec<PathBuf>>,
    deleted: Shared<Vec<String>>,
    /// The store's registrations, and those it makes as it is asked: each time it is read,
    /// the next of `registers` is registered first. None: the store cannot be read.
    registrations: Shared<Option<Vec<provable_observation::store::Registered>>>,
    registers: Shared<std::collections::VecDeque<Vec<provable_observation::store::Registered>>>,
    /// The paths a collection takes from the store, each time it is read, after what it
    /// registers.
    collects: Shared<std::collections::VecDeque<Vec<String>>>,
    /// A store path deleted when the first is realised, by something other than provable.
    vanishes: Shared<Option<(String, PathBuf)>>,
    /// Raised as something is realised, which then stops: an interrupt reaches the run and
    /// the Nix it called alike.
    interrupts: Shared<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    /// The cache folder whose roots a garbage collection keeps ([`collect`]).
    collected_under: Shared<Option<PathBuf>>,
    /// A collection asked for of this cache folder as a run realises what it needs, and
    /// what it came to.
    collects_while_realising: Shared<Option<PathBuf>>,
    looked: Shared<Vec<Result<crate::collect::Looked, String>>>,
    /// The checks each commit declares: when set, a flake's HEAD is its folder's real Git
    /// HEAD, and its checks are those of that commit, so a checkout of another commit has
    /// that commit's checks.
    by_commit: Shared<Option<std::collections::BTreeMap<String, Vec<Spec>>>>,
}

impl FakeNix {
    fn new(store: &Path, specs: Vec<Spec>) -> FakeNix {
        FakeNix {
            store: store.to_str().unwrap().into(),
            specs: Shared::new(specs),
            realised: Shared::new(vec![]),
            dev_envs: Default::default(),
            shells: Default::default(),
            builds: Default::default(),
            targets: Default::default(),
            outputs: Default::default(),
            arrives: Default::default(),
            system: Shared::new("test-system".into()),
            system_version: Shared::new(Some("Test 1".into())),
            shares: Default::default(),
            head: Default::default(),
            dirty: Default::default(),
            homes: Default::default(),
            require_confined: Default::default(),
            under_home: Default::default(),
            evaluated_at: Default::default(),
            cached: Default::default(),
            signatures_verify: SharedCell::new(true),
            updates_to: Default::default(),
            also: Default::default(),
            crates: SharedCell::new(false),
            differs: Default::default(),
            signed: Default::default(),
            signing_cures: Default::default(),
            built: Default::default(),
            pushed: Default::default(),
            pushed_to: Default::default(),
            push_fails: Default::default(),
            accessed: Default::default(),
            links: Default::default(),
            deleted: Default::default(),
            registrations: Shared::new(Some(vec![])),
            registers: Default::default(),
            collects: Default::default(),
            vanishes: Default::default(),
            interrupts: Default::default(),
            collected_under: Default::default(),
            collects_while_realising: Default::default(),
            looked: Default::default(),
            by_commit: Default::default(),
        }
    }
}

impl Nix for FakeNix {
    fn registered(&self, after: Option<u64>) -> Result<provable_observation::store::Registrations, String> {
        let mut registrations = self.registrations.borrow_mut();
        let Some(registrations) = registrations.as_mut() else {
            return Err("the store's database could not be read".into());
        };
        if let Some(next) = self.registers.borrow_mut().pop_front() {
            registrations.extend(next);
        }
        if let Some(gone) = self.collects.borrow_mut().pop_front() {
            registrations.retain(|path| !gone.contains(&path.path));
        }
        Ok(provable_observation::store::Registrations {
            newest: registrations.iter().map(|path| path.id).max().unwrap_or(0),
            after: match after {
                Some(after) => registrations.iter().filter(|path| path.id > after).cloned().collect(),
                None => vec![],
            },
            held: provable_observation::store::Held {
                paths: registrations.len() as u64,
                bytes: registrations.iter().map(|path| path.nar_size).sum(),
            },
        })
    }
    fn takes_with(&self, _: &Path, _: &str) -> Result<provable_judgement::declared::TakesWith, String> {
        Ok(provable_judgement::declared::TakesWith {
            also: self.also.borrow().clone(),
            crates: self.crates.get(),
        })
    }
    fn differs(
        &self,
        reference: &str,
    ) -> Result<std::collections::BTreeMap<String, provable_judgement::declared::Differs>, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        let commit = reference.rsplit("rev=").next().unwrap();
        let declared = self.differs.borrow().get(commit).cloned();
        Ok(declared.unwrap_or_default())
    }
    fn update_input(&self, flake: &Path, input: &str) -> Result<(), String> {
        // What the input's source names now, as the test says it.
        let rev = self.updates_to.borrow().clone().ok_or("the input cannot be fetched")?;
        let path = flake.join("flake.lock");
        let mut lock: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let key = lock["nodes"]["root"]["inputs"][input].as_str().unwrap().to_owned();
        lock["nodes"][&key]["locked"]["rev"] = rev.into();
        fs::write(&path, serde_json::to_string_pretty(&lock).unwrap()).unwrap();
        Ok(())
    }
    fn store(&self) -> &str {
        &self.store
    }
    fn system(&self) -> Result<String, String> {
        Ok(self.system.borrow().clone())
    }
    fn system_version(&self) -> Option<String> {
        self.system_version.borrow().clone()
    }
    fn checks(&self, flake: &Path, _: &str) -> Result<Vec<Spec>, String> {
        if let Some(by_commit) = self.by_commit.borrow().as_ref() {
            let head = run_in(flake, "git", &["rev-parse", "HEAD"]).trim().to_owned();
            return by_commit.get(&head).cloned().ok_or(format!("no checks at {head}"));
        }
        Ok(self.specs.borrow().clone())
    }
    fn subject(&self, flake: &Path, of: &crate::subject::Of) -> Result<Option<provable_steps::runs::Subject>, String> {
        // As the fake resolves the folder: a clean one is its commit, a dirty one a snapshot
        // on it, and a commit named is that commit (`HEAD` the fake's own).
        use crate::subject::Of;
        use provable_steps::runs::{Asked, Kind, Subject};
        if let Of::Taken(subject) = of {
            return Ok(Some((**subject).clone()));
        }
        let resolved = self.resolve(flake)?;
        // A commit named needs no `HEAD`; a reference that is no Git one is in no repository.
        let named = match of {
            Of::Rev(rev) if rev != "HEAD" && resolved.reference.starts_with("git+") => Some(rev.clone()),
            _ => None,
        };
        let Some(head) = resolved.head.or(named) else {
            return Ok(None);
        };
        let (asked, kind, commit) = match of {
            Of::Rev(rev) if rev == "HEAD" => (Asked::Commit, Kind::Commit, head.clone()),
            Of::Rev(rev) => (Asked::Commit, Kind::Commit, rev.clone()),
            Of::Staged => (Asked::Index, Kind::Snapshot, format!("{head}-staged")),
            Of::WorkingTree if resolved.dirty => (Asked::WorkingTree, Kind::Snapshot, format!("{head}-snapshot")),
            _ => (Asked::WorkingTree, Kind::Commit, head.clone()),
        };
        Ok(Some(Subject {
            asked,
            kind,
            reference: crate::nix::at_commit(&resolved.reference, &commit),
            tree: format!("{commit}-tree"),
            parent: (kind != Kind::Commit).then_some(head),
            commit,
        }))
    }
    fn checks_of(&self, subject: &provable_steps::runs::Subject, _: &str) -> Result<Vec<Spec>, String> {
        // As `checks`, for the commit the run is of rather than the one `HEAD` names now.
        if let Some(by_commit) = self.by_commit.borrow().as_ref() {
            return by_commit
                .get(&subject.commit)
                .cloned()
                .ok_or(format!("no checks at {}", subject.commit));
        }
        Ok(self.specs.borrow().clone())
    }
    fn realise(&self, installables: &[String]) -> Result<(), String> {
        self.realised.borrow_mut().extend(installables.iter().cloned());
        if let Some(raised) = self.interrupts.borrow().as_ref() {
            raised.store(true, std::sync::atomic::Ordering::SeqCst);
            return Err("error: interrupted by the user".into());
        }
        // Something of the machine's, not provable, deletes a path from the store as this is
        // realised: the moment a step that reads the path starts.
        if let Some((on, path)) = self.vanishes.borrow().as_ref()
            && installables.contains(on)
        {
            let _ = fs::remove_dir_all(path);
        }
        // A garbage collection begins while the run has made what it needs and not yet
        // rooted it.
        let collecting = self.collects_while_realising.borrow().clone();
        if let Some(cache) = collecting {
            let looked = crate::collect::look(self, &cache, true);
            self.looked.borrow_mut().push(looked);
        }
        Ok(())
    }
    fn collect_garbage(&self) -> Result<provable_observation::store::Garbage, String> {
        let cache = self
            .collected_under
            .borrow()
            .clone()
            .ok_or("no cache folder's roots to keep")?;
        let deleted: Vec<String> = collect(Path::new(&self.store), &cache)
            .iter()
            .map(|name| format!("{}/{name}", self.store))
            .collect();
        Ok(provable_observation::store::Garbage {
            said: format!("{} store paths deleted, 0.0 KiB freed", deleted.len()),
            deleted,
        })
    }
    fn shell(&self, _: &Path, attribute: &str) -> Result<ShellRef, String> {
        self.shells
            .borrow()
            .get(attribute)
            .cloned()
            .ok_or(format!("no shell {attribute}"))
    }
    fn dev_env(&self, shell: &ShellRef, profile: Option<&Path>) -> Result<String, String> {
        let json = self
            .dev_envs
            .borrow()
            .get(&shell.drv)
            .cloned()
            .ok_or(format!("no derivation {}", shell.drv))?;
        if let Some(profile) = profile {
            // As Nix does: the environment is a store path, the profile's next generation is
            // a link to it beside the profile, and the profile links to that generation.
            let env = Path::new(&self.store).join(format!("env-{}", shell.drv));
            fs::write(&env, &json).map_err(|e| e.to_string())?;
            let name = profile.file_name().unwrap().to_str().unwrap();
            let generation = (1..)
                .map(|n| format!("{name}-{n}-link"))
                .find(|g| fs::symlink_metadata(profile.with_file_name(g)).is_err())
                .unwrap();
            std::os::unix::fs::symlink(&env, profile.with_file_name(&generation)).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(profile);
            std::os::unix::fs::symlink(&generation, profile).map_err(|e| e.to_string())?;
        }
        Ok(json)
    }
    fn homes(&self, _: &str) -> Result<provable_judgement::declared::Sessions, String> {
        Ok(provable_judgement::declared::Sessions {
            homes: self.homes.borrow().clone(),
            under_home: self.under_home.borrow().clone(),
            require_confined: self.require_confined.get(),
            then_recheck: false,
        })
    }
    fn resolve(&self, flake: &Path) -> Result<crate::nix::Resolved, String> {
        let head = match self.by_commit.borrow().is_some() {
            true => Some(run_in(flake, "git", &["rev-parse", "HEAD"]).trim().to_owned()),
            false => self.head.borrow().clone(),
        };
        Ok(crate::nix::Resolved {
            reference: "git+file:///flake".into(),
            head,
            dirty: self.dirty.get(),
        })
    }
    fn checks_at(&self, reference: &str, _: &str) -> Result<Vec<Spec>, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        match self.shares.take() {
            None => {}
            Some((0, from, to)) => {
                run_in(&from, "cp", &["-R", ".", to.to_str().unwrap()]);
            }
            Some((evaluations, from, to)) => self.shares.set(Some((evaluations - 1, from, to))),
        }
        Ok(self.specs.borrow().clone())
    }
    fn targets(
        &self,
        reference: &str,
    ) -> Result<std::collections::BTreeMap<String, provable_judgement::declared::Target>, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        Ok(self.targets.borrow().clone())
    }
    fn outputs_at(&self, reference: &str) -> Result<crate::nix::Outputs, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        Ok(self.outputs.borrow().clone())
    }
    fn builds(&self, reference: &str, _: &str) -> Result<provable_judgement::declared::Builds, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        self.builds.borrow().clone().ok_or("no builds".into())
    }
    fn build(
        &self,
        installables: &[String],
        _: &Path,
        said: &mut dyn FnMut(provable_observation::building::Building),
    ) -> Result<provable_observation::building::BuildLog, String> {
        self.built.borrow_mut().extend(installables.iter().cloned());
        // As Nix says it while it builds: the derivation started, and a builder's line.
        for installable in installables {
            said(provable_observation::building::Building::Built(
                provable_observation::building::Built {
                    drv: installable.trim_end_matches("^*").to_owned(),
                    machine: None,
                },
            ));
            said(provable_observation::building::Building::Line(format!(
                "building {installable}"
            )));
        }
        Ok(provable_observation::building::BuildLog {
            built: installables
                .iter()
                .map(|i| provable_observation::building::Built {
                    drv: i.trim_end_matches("^*").to_owned(),
                    machine: None,
                })
                .collect(),
            substituted: vec![],
        })
    }
    fn cache_missing(
        &self,
        _: &str,
        paths: &[String],
        with: Option<&provable_trust::Acquired>,
    ) -> Result<Vec<String>, String> {
        self.accessed
            .borrow_mut()
            .push(("ask", with.map(|a| a.authority.clone())));
        match self.arrives.take() {
            Some((0, path)) => {
                self.cached.borrow_mut().insert(path);
            }
            Some((asks, path)) => self.arrives.set(Some((asks - 1, path))),
            None => {}
        }
        let cached = self.cached.borrow();
        Ok(paths.iter().filter(|p| !cached.contains(*p)).cloned().collect())
    }
    fn push(
        &self,
        url: &str,
        key: &Path,
        paths: &[String],
        with: Option<&provable_trust::Acquired>,
    ) -> Result<(), String> {
        self.pushed_to.borrow_mut().push(url.to_owned());
        self.accessed
            .borrow_mut()
            .push(("push", with.map(|a| a.authority.clone())));
        if !key.exists() {
            return Err(format!("{}: no such file", key.display()));
        }
        if let Some(said) = self.push_fails.borrow().clone() {
            return Err(said);
        }
        self.pushed.borrow_mut().extend(paths.iter().cloned());
        self.cached.borrow_mut().extend(paths.iter().cloned());
        Ok(())
    }
    fn sign(&self, _: &str, _: &Path, paths: &[String], _: Option<&provable_trust::Acquired>) -> Result<(), String> {
        self.signed.borrow_mut().extend(paths.iter().cloned());
        if self.signing_cures.get() {
            self.signatures_verify.set(true);
        }
        Ok(())
    }
    fn public_key(&self, secret: &Path) -> Result<String, String> {
        // A fake key pair: name:secret has the public key name:public.
        let secret = fs::read_to_string(secret).map_err(|e| e.to_string())?;
        Ok(secret.trim().replace(":secret", ":public"))
    }
    fn read_back(
        &self,
        _: &str,
        _: &[String],
        paths: &[String],
        with: Option<&provable_trust::Acquired>,
    ) -> Result<(), String> {
        self.accessed
            .borrow_mut()
            .push(("read", with.map(|a| a.authority.clone())));
        let cached = self.cached.borrow();
        match paths.iter().find(|p| !cached.contains(*p)) {
            Some(missing) => Err(format!("path '{missing}' is not valid")),
            None if !self.signatures_verify.get() => Err("path is untrusted".into()),
            None => Ok(()),
        }
    }
    fn add_root(&self, link: &Path, paths: &[String]) -> Result<(), String> {
        for (i, path) in paths.iter().enumerate() {
            let name = match i {
                0 => link.to_path_buf(),
                i => PathBuf::from(format!("{}-{i}", link.display())),
            };
            let target = path.split('^').next().unwrap();
            // As Nix does: a store path that is neither in the store nor in a binary cache, and
            // has no derivation to build it from, cannot be rooted.
            if !path.contains('^') && fs::symlink_metadata(target).is_err() && !self.cached.borrow().contains(path) {
                return Err(format!(
                    "path '{target}' is required, but there is no substituter that can build it"
                ));
            }
            let _ = fs::remove_file(&name);
            std::os::unix::fs::symlink(target, &name).map_err(|e| e.to_string())?;
            self.links.borrow_mut().push(name);
        }
        Ok(())
    }
    fn nar_hash(&self, path: &str) -> Result<String, String> {
        // Stands for the content: the manifest's digest.
        use sha2::Digest as _;
        let manifest = provable_judgement::Manifest::of(Path::new(path)).map_err(|e| e.to_string())?;
        let digest: String = sha2::Sha256::digest(serde_json::to_vec(&manifest).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok(format!("sha256-{digest}"))
    }
    fn nar_hashes(
        &self,
        url: Option<&str>,
        paths: &[String],
        _: Option<&provable_trust::Acquired>,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        // A path that is here hashes as `nar_hash` says; one only the cache holds, by its name.
        let mut found = std::collections::BTreeMap::new();
        for path in paths {
            if Path::new(path).exists() {
                found.insert(path.clone(), self.nar_hash(path)?);
            } else if url.is_some() && self.cached.borrow().contains(path) {
                let name = path.rsplit('/').next().unwrap_or_default();
                found.insert(path.clone(), format!("sha256-of-{name}"));
            }
        }
        Ok(found)
    }
    fn delete(&self, path: &str) -> Result<bool, String> {
        // As Nix does: a path a root still links to is kept, and a path already gone is fine.
        let rooted = |link: &PathBuf| fs::read_link(link).is_ok_and(|target| target == Path::new(path));
        if self.links.borrow().iter().any(rooted) {
            return Ok(false);
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(path).map_err(|e| e.to_string())?,
            Ok(_) => fs::remove_file(path).map_err(|e| e.to_string())?,
            Err(_) => {}
        }
        self.deleted.borrow_mut().push(path.to_owned());
        Ok(true)
    }
    fn add_to_store(&self, name: &str, folder: &Path) -> Result<String, String> {
        // As Nix does: the path is named by the content, so the same bytes give the same one.
        use sha2::Digest as _;
        let manifest = provable_judgement::Manifest::of(folder).map_err(|e| e.to_string())?;
        let digest: String = sha2::Sha256::digest(serde_json::to_vec(&manifest).unwrap())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = Path::new(&self.store).join(format!("{digest}-{name}"));
        if !path.exists() {
            fs::create_dir(&path).map_err(|e| e.to_string())?;
            copy_tree(folder, &path);
        }
        Ok(path.to_str().unwrap().into())
    }
}

/// Nix's garbage collection over a fake store: remove each entry of `store` that no link
/// under `<cache>/roots` leads to. Returns the names removed.
fn collect(store: &Path, cache: &Path) -> Vec<String> {
    let mut held = std::collections::BTreeSet::new();
    if let Ok(roots) = fs::read_dir(cache.join("roots")) {
        // Each root folder's links; the release log beside them is no root.
        for root in roots.flatten().filter(|root| root.path().is_dir()) {
            for link in fs::read_dir(root.path()).unwrap().flatten() {
                if let Ok(target) = fs::canonicalize(link.path()) {
                    held.insert(target);
                }
            }
        }
    }
    let mut removed = vec![];
    for entry in fs::read_dir(store).unwrap().flatten() {
        let path = fs::canonicalize(entry.path()).unwrap();
        if !held.contains(&path) {
            if path.is_dir() {
                fs::remove_dir_all(&path).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            removed.push(entry.file_name().to_str().unwrap().to_owned());
        }
    }
    removed.sort();
    removed
}

/// The bytes of a step's record that says what `given` does, and is otherwise one that
/// succeeded.
fn step_record(given: serde_json::Value) -> Vec<u8> {
    let mut record = serde_json::json!({
        "run": "r", "position": 1, "step": "unit", "attempt": 1, "kind": "computation",
        "acts_as": "nobody", "state": "Succeeded", "output": {}, "processes": [], "trust": [],
    });
    for (name, value) in given.as_object().unwrap() {
        record[name] = value.clone();
    }
    let record: provable_steps::StepRecord = serde_json::from_value(record).unwrap();
    provable_records::encode(&record).unwrap()
}

/// On record in `state`: the run `run` of a gate admitted `commit` for `main`, `at` a time,
/// on `requirements`.
fn admitted(
    state: &Path,
    commit: &str,
    (run, at): (&str, &str),
    requirements: Vec<provable_judgement::Requirement>,
) -> PathBuf {
    let folder = state.join("admissions/main").join(commit);
    let admission = provable_judgement::Admission {
        target: "main".into(),
        commit: commit.into(),
        evaluated: String::new(),
        run: run.into(),
        at: at.into(),
        admitted: true,
        requirements,
        require_confined: false,
        channel_keys: None,
        shared: None,
        waited: vec![],
        refusals: vec![],
    };
    fs::create_dir_all(&folder).unwrap();
    let encoded = provable_records::encode(&admission).unwrap();
    fs::write(folder.join(format!("{run}.json")), encoded).unwrap();
    folder
}

/// For checks that declare no cache, which never touch it.
fn no_cache() -> CacheConfig {
    CacheConfig {
        root: PathBuf::from("/nonexistent/provable-cache"),
        budget: Some(0),
        slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
    }
}

/// A cache rooted at `root` with a generous budget, for checks that store outputs or slots.
fn cache_in(root: &Path) -> CacheConfig {
    CacheConfig {
        root: root.into(),
        budget: Some(1 << 30),
        slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
    }
}

/// Options for a run of every check of `.`, with its state in `state` and no cache.
fn plain_options(state: &Path) -> Options {
    Options {
        flake: PathBuf::from("."),
        state: state.into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        observer: None,
        select: Default::default(),
        of: Default::default(),
    }
}

/// Options for a gate run on `flake`'s `main` target, publishing, with its state in `state`
/// and no cache.
fn plain_gate_options(flake: &Path, state: &Path) -> crate::gate::GateOptions {
    crate::gate::GateOptions {
        flake: flake.into(),
        state: state.into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: no_cache().root,
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    }
}

/// The program a test's check runs in place of a script: provable's own test tool (see
/// `src/test_tool.rs`), built beside this test program, copied to `name` in `dir` and told
/// its `steps`. It uses nothing of the machine's, and a step that does not hold says which.
fn acts(dir: &Path, name: &str, steps: &[&str]) -> String {
    let path = test_tool_as(dir, name);
    fs::write(format!("{}.steps", path.display()), steps.join("\n")).unwrap();
    path.to_str().unwrap().into()
}

/// Publish `channel` as a gate does that admitted the commit it names.
fn publish(
    nix: &dyn Nix,
    flake: &Path,
    cache: &Path,
    channel: &provable_observation::channel::Channel,
    message: &str,
    to: &provable_effect::refs::Publication,
) -> Result<provable_effect::channel::Published, String> {
    let may = provable_judgement::judge_landing(&channel.commit, &[]).unwrap();
    crate::channel::publish(nix, flake, cache, may, channel, message, to)
}

/// The program `name` built beside this test binary: the nearest ancestor folder that holds it.
fn built_binary(name: &str) -> PathBuf {
    let built = std::env::current_exe().unwrap();
    built
        .ancestors()
        .map(|folder| folder.join(name))
        .find(|binary| binary.is_file())
        .unwrap_or_else(|| panic!("{name} is in no folder above {}", built.display()))
}

/// The test tool copied to `name` in `dir`, with no steps beside it: for a command a flake
/// declares, which gives the steps as its arguments after `--steps`.
fn test_tool_as(dir: &Path, name: &str) -> PathBuf {
    let tool = built_binary("provable_test_tool");
    let path = dir.join(name);
    fs::copy(&tool, &path).unwrap_or_else(|error| panic!("the test tool {}: {error}", tool.display()));
    path
}

fn spec(name: &str, program: &str, inputs: &Path) -> Spec {
    Spec {
        name: name.into(),
        command: vec![program.into()],
        inputs: inputs.to_str().unwrap().into(),
        realise: vec![format!("{program}.drv^out")],
        shell: None,
        env: Default::default(),
        cache: vec![],
        timeout: None,
        cache_slot: None,
        outputs: None,
        consumes: Default::default(),
        each: Default::default(),
        members: Default::default(),
        copies: vec![],
        needs: vec![],
        reuse: true,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        exclusive: vec![],
        borrows: Default::default(),
        on: Default::default(),
        alone: false,
        not_now: None,
        summary: None,
        test_files: vec![],
        select_tests: None,
        selected: vec![],
    }
}

/// The phases a step record names, in order.
fn phase_names(record: &provable_steps::StepRecord) -> Vec<String> {
    record.output["phases"]
        .as_array()
        .expect("a step names its phases")
        .iter()
        .map(|p| p["phase"].as_str().unwrap().to_owned())
        .collect()
}

fn states(report: &crate::report::Report) -> Vec<(String, State)> {
    report
        .outcomes
        .iter()
        .map(|o| (o.name.clone(), o.record.state))
        .collect()
}

/// `nix print-dev-env --json` for a shell with these exported variables and this shellHook.
fn dev_env(variables: &[(&str, &str)], hook: &str) -> String {
    let mut map = serde_json::Map::new();
    for (name, value) in variables {
        map.insert(
            (*name).into(),
            serde_json::json!({ "type": "exported", "value": value }),
        );
    }
    map.insert(
        "shellHook".into(),
        serde_json::json!({ "type": "exported", "value": hook }),
    );
    map.insert(
        "buildInputs".into(),
        serde_json::json!({ "type": "exported", "value": "" }),
    );
    map.insert("LOCAL_ONLY".into(), serde_json::json!({ "type": "var", "value": "x" }));
    serde_json::json!({ "bashFunctions": {}, "variables": map }).to_string()
}

/// The garbage-collection roots Nix reports for `path`.
fn gc_roots(path: &Path) -> String {
    let output = std::process::Command::new("nix-store")
        .args(["--query", "--roots"])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn mtime(path: &Path) -> std::time::SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// A build entry in the fake store: its derivation, one output, and the same derivation
/// with another revision unless `reads_revision`.
fn entry(name: &str, reads_revision: bool) -> provable_judgement::declared::Entry {
    provable_judgement::declared::Entry {
        name: name.into(),
        drv: format!("/nix/store/{name}.drv"),
        outputs: [("out".to_owned(), format!("/nix/store/{name}"))].into(),
        drv_without_revision: if reads_revision {
            format!("/nix/store/{name}-other.drv")
        } else {
            format!("/nix/store/{name}.drv")
        },
    }
}

/// A channel that offers `offers` on `system`, each a name and what it is, signed by `keys`.
fn offering<'a>(
    system: &str,
    offers: impl IntoIterator<Item = (&'a str, provable_judgement::declared::Offered)>,
    keys: &[&String],
) -> Option<provable_judgement::declared::Channel> {
    let offers = offers.into_iter().map(|(name, offered)| (name.to_owned(), offered));
    Some(provable_judgement::declared::Channel {
        offers: [(system.to_owned(), offers.collect())].into(),
        keys: keys.iter().map(|key| key.to_string()).collect(),
        source: None,
    })
}

/// A channel whose keys are `keys`, and which offers nothing.
fn signed_by(keys: &[&String]) -> Option<provable_judgement::declared::Channel> {
    Some(provable_judgement::declared::Channel {
        keys: keys.iter().map(|key| key.to_string()).collect(),
        ..Default::default()
    })
}

/// The same, of the build entry `tool` of the tests' system.
fn offers_tool(keys: &[&String]) -> Option<provable_judgement::declared::Channel> {
    let tool = provable_judgement::declared::Offered::Build { build: "tool".into() };
    offering("test-system", [("tool", tool)], keys)
}

/// How a machine has the tests' signing authority: the key in `key`, by name.
fn signing(key: &Path) -> crate::binary_cache::CacheOverride {
    // A key in a file is had only when no one but its owner can read it.
    if key.exists() {
        fs::set_permissions(key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    }
    crate::binary_cache::CacheOverride {
        routes: provable_trust::Routes::parse(&format!("signer={}", key.display())).unwrap(),
        ..Default::default()
    }
}

fn builds(
    revision: Option<&str>,
    entries: Vec<provable_judgement::declared::Entry>,
) -> provable_judgement::declared::Builds {
    provable_judgement::declared::Builds {
        source: "/nix/store/source".into(),
        revision: revision.map(str::to_owned),
        dirty_revision: match revision {
            Some(_) => None,
            None => Some("abc-dirty".into()),
        },
        binary_cache: Some(provable_judgement::declared::DeclaredCache {
            url: Some("file:///cache".into()),
            public_keys: vec!["test-1:key".into()],
            substituter: None,
            read_authority: None,
            write_authority: None,
            // The authority whose key signs what the tests push: a machine has it as a key file.
            sign_authority: Some("signer".into()),
            uncompressed: vec![],
        }),
        entries,
    }
}

/// Run `program` with `args` in `dir`; its standard output, or a panic with its error.
fn run_in(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = std::process::Command::new(program)
        .args(args)
        // Git makes up an identity from the host's name where it can, so a commit made
        // without one would pass on one machine and fail on another.
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "user.useConfigOnly")
        .env("GIT_CONFIG_VALUE_0", "true")
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Run `git` in `dir` with the test identity (and no GPG signing), returning its trimmed output.
fn git_in(dir: &Path, args: &[&str]) -> String {
    let mut with = vec![
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgsign=false",
    ];
    with.extend(args);
    run_in(dir, "git", &with).trim().to_owned()
}

/// Run `nix` in `dir` with `nix-command` and `flakes` enabled, returning its full output.
fn nix_in(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new("nix")
        .args(["--extra-experimental-features", "nix-command flakes"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

/// The nixpkgs the tests build with (`PROVABLE_TEST_NIXPKGS`), as the fixture flake in
/// `flake` names it: by its source and content hash, as provable's own `flake.lock` locks
/// it, with that lock written into the fixture's `flake.lock` for `nix flake lock` to keep.
/// Nix then finds it in the store by its hash, fetching and reading nothing. A `path:` input
/// instead names a folder that could change, so every evaluation of a flake with one hashes
/// all of it again: two to three seconds for nixpkgs, each time a configuration is built.
/// And an input that is not locked yet is fetched to be locked, which a check's cut network
/// refuses.
fn nixpkgs_input(flake: &Path) -> String {
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../..");
    let lock: serde_json::Value = serde_json::from_str(&fs::read_to_string(root.join("flake.lock")).unwrap()).unwrap();
    let node = lock["nodes"]["root"]["inputs"]["nixpkgs"]
        .as_str()
        .expect("provable's flake has a nixpkgs");
    let locked = &lock["nodes"][node]["locked"];
    assert_eq!(locked["type"], "github", "{locked}");
    let nar_hash = locked["narHash"].as_str().unwrap();
    // The same content as the tests' nixpkgs, by the store's own record of it, so that a
    // fixture never fetches another one.
    let path = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let info: serde_json::Value = serde_json::from_str(&run_in(
        Path::new("/"),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command",
            "path-info",
            "--json",
            &path,
        ],
    ))
    .unwrap();
    let recorded = info
        .as_object()
        .and_then(|paths| paths.values().next())
        .or_else(|| info.as_array().and_then(|paths| paths.first()))
        .and_then(|entry| entry["narHash"].as_str())
        .unwrap_or_default()
        .to_owned();
    assert_eq!(
        recorded, nar_hash,
        "{path} is not the nixpkgs provable's flake.lock names"
    );
    let original = serde_json::json!({
        "type": "github",
        "owner": locked["owner"],
        "repo": locked["repo"],
        "rev": locked["rev"],
        "narHash": nar_hash,
    });
    let fixture = serde_json::json!({
        "nodes": {
            "nixpkgs": { "locked": locked, "original": original },
            "root": { "inputs": { "nixpkgs": "nixpkgs" } },
        },
        "root": "root",
        "version": 7,
    });
    fs::write(flake.join("flake.lock"), fixture.to_string()).unwrap();
    format!(
        "github:{}/{}/{}?narHash={}",
        locked["owner"].as_str().unwrap(),
        locked["repo"].as_str().unwrap(),
        locked["rev"].as_str().unwrap(),
        nar_hash.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D"),
    )
}

/// Copy the directory `from` into `to`, which exists, dotfiles included.
fn copy_tree(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir(&target).unwrap();
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Set the last use of the root folder `dir` to `age` ago.
fn aged(dir: &Path, age: std::time::Duration) {
    File::options()
        .write(true)
        .open(dir.join("used"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - age)
        .unwrap();
}

/// A folder outside every temporary folder a test is given, as the system names it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const OUTSIDE: &str = if cfg!(target_os = "macos") {
    "/private/tmp"
} else {
    "/tmp"
};

fn registered(id: u64, bytes: u64, built_here: bool, signers: &[&str]) -> provable_observation::store::Registered {
    provable_observation::store::Registered {
        id,
        path: format!("/nix/store/{id:032}-p{id}"),
        nar_size: bytes,
        built_here,
        signers: signers.iter().map(|s| s.to_string()).collect(),
    }
}

/// `crate::admit::admit`, for a caller that keeps no attempt and lands where the target says.
fn admit(
    nix: &dyn Nix,
    options: &crate::admit::AdmitOptions,
    said: &mut dyn FnMut(crate::admit::Step),
) -> Result<Came, String> {
    crate::admit::admit(nix, options, None, &mut |_, _, _| Ok(None), said)
}

/// A git repository with one empty commit for each of `subjects` on its branch, and the
/// commits' ids, in order.
fn commits(repo: &Path, subjects: &[&str]) -> Vec<String> {
    git_in(repo, &["init", "-q", "-b", "main"]);
    subjects.iter().map(|subject| commits_more(repo, subject)).collect()
}

/// A fresh SSH key pair without a passphrase in `dir`, named `name`: the secret key's path
/// and the public key as `<type> <base64>`.
fn ssh_key(dir: &Path, name: &str) -> (PathBuf, String) {
    let key = dir.join(name);
    run_in(
        dir,
        "ssh-keygen",
        &["-q", "-t", "ed25519", "-N", "", "-C", "", "-f", key.to_str().unwrap()],
    );
    let public = provable_effect::signing::public_of(&key).unwrap();
    (key, public)
}

/// A stand-in for a machine's hardware that holds ML-DSA-65 keys, as the Mac's helper does
/// from the Secure Enclave: OpenSSL makes the key and signs, and the "handle" is the key
/// itself. The words, the public key line and the signature are the real helper's. A key
/// made with `presence` has the real helper's handle for one that asks for its holder, and
/// what a signature with it would say to them is written to `said` beside the helper.
fn post_quantum_helper(dir: &Path) -> PathBuf {
    let helper = dir.join("pq-helper");
    fs::write(
        &helper,
        r#"#!/bin/sh
set -eu
public() { openssl pkey -pubout -outform DER | tail -c 1952 | base64 | tr -d '\n'; }
key() { sed 's/^mldsa65-presence://; s/^mldsa65://' "$1" | base64 -d; }
case "$1" in
  make-key)
    [ "${2:-}" = mldsa65 ] || exit 2
    prefix=mldsa65
    [ "${3:-}" = presence ] && prefix=mldsa65-presence
    pem=$(openssl genpkey -algorithm ML-DSA-65)
    printf '{"handle":"%s:%s","public":"mldsa65 %s"}\n' "$prefix" \
      "$(printf '%s\n' "$pem" | base64 | tr -d '\n')" "$(printf '%s\n' "$pem" | public)"
    ;;
  public) printf 'mldsa65 %s\n' "$(key "$2" | public)" ;;
  sign)
    work=$(mktemp -d)
    key "$2" > "$work/key"
    if grep -q '^mldsa65-presence:' "$2"; then printf '%s\n' "${3:-}" >> "$(dirname "$0")/said"; fi
    cat > "$work/message"
    openssl pkeyutl -sign -inkey "$work/key" -rawin -in "$work/message"
    rm -rf "$work"
    ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    helper
}

/// Whether `signature` (base64) is the ML-DSA-65 signature of `message` by the key `public`
/// (base64, raw), as OpenSSL judges it: what a follower runs.
fn ml_dsa_verifies(dir: &Path, public: &str, message: &[u8], signature: &str) -> bool {
    let decoded = |text: &str, to: &str| {
        fs::write(dir.join("encoded"), text).unwrap();
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("base64 -d < encoded > {to}"))
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::read(dir.join(to)).unwrap()
    };
    let mut key = vec![
        0x30, 0x82, 0x07, 0xb2, 0x30, 0x0b, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x12, 0x03,
        0x82, 0x07, 0xa1, 0x00,
    ];
    key.extend(decoded(public, "public.raw"));
    fs::write(dir.join("public.der"), key).unwrap();
    decoded(signature, "signature");
    fs::write(dir.join("message"), message).unwrap();
    std::process::Command::new("openssl")
        .args([
            "pkeyutl",
            "-verify",
            "-pubin",
            "-inkey",
            "public.der",
            "-keyform",
            "DER",
            "-rawin",
        ])
        .args(["-in", "message", "-sigfile", "signature"])
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}

fn deployed_parts(found: &crate::change::Change) -> Vec<crate::change::Part> {
    found
        .stages
        .iter()
        .find(|stage| stage.stage == "deployed")
        .unwrap()
        .parts
        .clone()
}

/// One more empty commit on the current branch of `repo`, and its id.
fn commits_more(repo: &Path, subject: &str) -> String {
    git_in(repo, &["commit", "-q", "--allow-empty", "-m", subject]);
    git_in(repo, &["rev-parse", "HEAD"])
}

/// A Git repository at `dir` with one commit of what is there.
fn committed(dir: &Path) {
    git_in(dir, &["init", "-q", "-b", "main"]);
    git_in(dir, &["add", "-A"]);
    git_in(dir, &["commit", "-q", "-m", "first"]);
}

/// The pass of the check `name` in `state`, if it has one.
fn find_pass_of(state: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(state.join("passes"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|file| fs::read_to_string(file).is_ok_and(|pass| pass.contains(&format!("\"check\":\"{name}\""))))
}

/// A deployment in `root` named `name` that wants `commit` of target `target`, tried once
/// with a command whose body is `script`. One of a configuration's own content names its
/// `repository`; one that asks a channel names none.
fn deploys(root: &Path, name: &str, repository: Option<&Path>, target: &str, commit: &str, script: &str) {
    let bin = root.with_extension("bin");
    fs::create_dir_all(&bin).unwrap();
    let command = bin.join(name);
    fs::write(&command, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&command, PermissionsExt::from_mode(0o755)).unwrap();
    crate::deploy::want(
        root,
        &crate::deploy::Deployment {
            name: name.into(),
            repository: repository.map(|folder| folder.display().to_string()),
            target: target.into(),
            commit: commit.into(),
            path: format!("/nix/store/{name}-{commit}"),
            command: command.display().to_string(),
            log: None,
            timeout: None,
            verify: None,
            retry_interval: None,
            verified_authority: None,
            routes: None,
            verified_remote: None,
            approved_by: vec![],
            approve_authority: None,
            service: None,
            from: None,
            from_authority: None,
            nar_hash: None,
            verify_detached: false,
            state: crate::deploy::STATE,
        },
    )
    .unwrap();
    crate::deploy::run(
        root,
        name,
        &crate::deploy::RunOptions {
            agent: true,
            force: false,
            observer: None,
        },
    )
    .unwrap();
}
