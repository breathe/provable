use crate::cache::CacheConfig;
use crate::check::{Options, check};
use crate::nix::{Nix, NixCli, ShellRef, Spec};
use crate::run::{RunOptions, prepare_run, shell_env, stale_shell, start};
use provable_records::{DirectoryStore, Store};
use provable_steps::State;
use std::cell::RefCell;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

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
    builds: Shared<Option<crate::nix::Builds>>,
    /// The targets, the repository's HEAD, and each reference evaluated, in order.
    targets: Shared<std::collections::BTreeMap<String, crate::nix::Target>>,
    /// A path that reaches the fake binary cache once it has been asked this many more
    /// times: a build another machine finishes while a gate waits.
    arrives: SharedCell<Option<(usize, String)>>,
    /// The system this machine is.
    system: Shared<String>,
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
    registrations: Shared<Option<Vec<crate::nix::Registered>>>,
    registers: Shared<std::collections::VecDeque<Vec<crate::nix::Registered>>>,
    /// The paths a collection takes from the store, each time it is read, after what it
    /// registers.
    collects: Shared<std::collections::VecDeque<Vec<String>>>,
    /// A store path deleted when the first is realised, by something other than provable.
    vanishes: Shared<Option<(String, PathBuf)>>,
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
            collected_under: Default::default(),
            collects_while_realising: Default::default(),
            looked: Default::default(),
            by_commit: Default::default(),
        }
    }
}

impl Nix for FakeNix {
    fn registered(&self, after: Option<u64>) -> Result<crate::nix::Registrations, String> {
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
        Ok(crate::nix::Registrations {
            newest: registrations.iter().map(|path| path.id).max().unwrap_or(0),
            after: match after {
                Some(after) => registrations.iter().filter(|path| path.id > after).cloned().collect(),
                None => vec![],
            },
            held: crate::nix::Held {
                paths: registrations.len() as u64,
                bytes: registrations.iter().map(|path| path.nar_size).sum(),
            },
        })
    }
    fn take_also(&self, _: &Path, _: &str) -> Result<Vec<String>, String> {
        Ok(self.also.borrow().clone())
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
    fn checks(&self, flake: &Path, _: &str) -> Result<Vec<Spec>, String> {
        if let Some(by_commit) = self.by_commit.borrow().as_ref() {
            let head = run_in(flake, "git", &["rev-parse", "HEAD"]).trim().to_owned();
            return by_commit.get(&head).cloned().ok_or(format!("no checks at {head}"));
        }
        Ok(self.specs.borrow().clone())
    }
    fn subject(&self, flake: &Path, of: &crate::subject::Of) -> Result<Option<crate::subject::Subject>, String> {
        // As the fake resolves the folder: a clean one is its commit, a dirty one a snapshot
        // on it, and a commit named is that commit (`HEAD` the fake's own).
        use crate::subject::{Kind, Of, Subject};
        if let Of::Taken(subject) = of {
            return Ok(Some((**subject).clone()));
        }
        let resolved = self.resolve(flake)?;
        let Some(head) = resolved.head else {
            return Ok(None);
        };
        let (kind, commit) = match of {
            Of::Rev(rev) if rev == "HEAD" => (Kind::Commit, head.clone()),
            Of::Rev(rev) => (Kind::Commit, rev.clone()),
            Of::Staged => (Kind::Staged, format!("{head}-staged")),
            Of::WorkingTree if resolved.dirty => (Kind::WorkingTree, format!("{head}-snapshot")),
            _ => (Kind::Commit, head.clone()),
        };
        Ok(Some(Subject {
            kind,
            reference: crate::nix::at_commit(&resolved.reference, &commit),
            tree: format!("{commit}-tree"),
            parent: (kind != Kind::Commit).then_some(head),
            commit,
        }))
    }
    fn checks_of(&self, subject: &crate::subject::Subject, _: &str) -> Result<Vec<Spec>, String> {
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
    fn collect_garbage(&self) -> Result<crate::nix::Garbage, String> {
        let cache = self
            .collected_under
            .borrow()
            .clone()
            .ok_or("no cache folder's roots to keep")?;
        let deleted: Vec<String> = collect(Path::new(&self.store), &cache)
            .iter()
            .map(|name| format!("{}/{name}", self.store))
            .collect();
        Ok(crate::nix::Garbage {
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
    fn homes(&self, _: &str) -> Result<crate::nix::Sessions, String> {
        Ok(crate::nix::Sessions {
            homes: self.homes.borrow().clone(),
            under_home: self.under_home.borrow().clone(),
            require_confined: self.require_confined.get(),
            recheck_after: false,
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
    fn targets(&self, reference: &str) -> Result<std::collections::BTreeMap<String, crate::nix::Target>, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        Ok(self.targets.borrow().clone())
    }
    fn outputs_at(&self, reference: &str) -> Result<crate::nix::Outputs, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        Ok(self.outputs.borrow().clone())
    }
    fn builds(&self, reference: &str, _: &str) -> Result<crate::nix::Builds, String> {
        self.evaluated_at.borrow_mut().push(reference.to_owned());
        self.builds.borrow().clone().ok_or("no builds".into())
    }
    fn build(
        &self,
        installables: &[String],
        _: &Path,
        said: &mut dyn FnMut(crate::nix::Building),
    ) -> Result<crate::nix::BuildLog, String> {
        self.built.borrow_mut().extend(installables.iter().cloned());
        // As Nix says it while it builds: the derivation started, and a builder's line.
        for installable in installables {
            said(crate::nix::Building::Built(crate::nix::Built {
                drv: installable.trim_end_matches("^*").to_owned(),
                machine: None,
            }));
            said(crate::nix::Building::Line(format!("building {installable}")));
        }
        Ok(crate::nix::BuildLog {
            built: installables
                .iter()
                .map(|i| crate::nix::Built {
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

/// For checks that declare no cache, which never touch it.
fn no_cache() -> CacheConfig {
    CacheConfig {
        root: PathBuf::from("/nonexistent/provable-cache"),
        budget: Some(0),
        slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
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

/// The test tool copied to `name` in `dir`, with no steps beside it: for a command a flake
/// declares, which gives the steps as its arguments after `--steps`.
fn test_tool_as(dir: &Path, name: &str) -> PathBuf {
    // This test program is somewhere under the folder Cargo built into, and the tool is in
    // that folder: the nearest one above that holds it.
    let built = std::env::current_exe().unwrap();
    let tool = built
        .ancestors()
        .map(|folder| folder.join("provable_test_tool"))
        .find(|tool| tool.is_file())
        .unwrap_or_else(|| panic!("the test tool is in no folder above {}", built.display()));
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
        cache: vec![],
        timeout: None,
        cache_slot: None,
        outputs: None,
        consumes: Default::default(),
        each: Default::default(),
        copies: vec![],
        needs: vec![],
        always: false,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        exclusive: vec![],
        borrows: Default::default(),
        on: Default::default(),
        alone: false,
        detached: false,
        silent: false,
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

fn states(report: &crate::check::Report) -> Vec<(String, State)> {
    report
        .outcomes
        .iter()
        .map(|o| (o.name.clone(), o.record.state))
        .collect()
}

#[test]
fn a_pass_is_reused_a_failure_runs_again_and_a_changed_input_is_named() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src-1");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The passing check reads its inputs and its environment, and runs in a writable copy of
    // the inputs inside its HOME; the failing one says why.
    let pass = acts(
        store.path(),
        "pass",
        &[
            "file a.txt exists",
            "empty $PROVABLE_INPUTS$PROVABLE_CHECK",
            "same $HOME ..",
            "ends $HOME /unit",
            // What it would otherwise ask the machine is the same on every machine.
            "is $TZ UTC",
            "is $LC_ALL C.UTF-8",
            "is $OPENSSL_CONF /dev/null",
            "append a.txt 1",
            "empty $CARGO_MANIFEST_DIR",
            "say ok",
        ],
    );
    let fail = acts(store.path(), "fail", &["warn broken", "exit 3"]);
    let nix = FakeNix::new(store.path(), vec![spec("lint", &fail, &src), spec("unit", &pass, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // The parent's environment is not passed to a check: the test runner sets this one here,
    // and the passing check requires it to be absent.
    assert!(std::env::var("CARGO_MANIFEST_DIR").is_ok());
    let commit = "1".repeat(40);
    *nix.head.borrow_mut() = Some(commit.clone());

    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("lint".into(), State::Failed), ("unit".into(), State::Succeeded)]
    );
    assert!(!first.all_passed());
    let lint = &first.outcomes[0].record;
    let cause = lint.cause.as_ref().unwrap();
    assert_eq!(cause.code, "check_failed");
    assert_eq!(cause.details["exit_code"], 3);
    // A failed check's scratch is kept and named, outside the state directory; a pass's is gone.
    let kept = PathBuf::from(cause.details["scratch"].as_str().unwrap());
    assert!(kept.is_dir() && !kept.starts_with(state.path()), "{kept:?}");
    let passed_work = PathBuf::from(&first.outcomes[1].record.processes[0].directory);
    assert!(passed_work.ends_with("unit/inputs"), "{passed_work:?}");
    assert!(!passed_work.exists(), "{passed_work:?}");
    assert_eq!(cause.details["log_tail"].as_array().unwrap().last().unwrap(), "broken");
    // The step says its start and its end as events, recorded beside its log and not in
    // it: the start before any output, the end after all of it, with the state its record
    // has. The log holds the header and what the command printed, and nothing else.
    let lint_log = fs::read_to_string(first.run_dir.join("logs/lint.log")).unwrap();
    let events = crate::sample::events(&crate::events::file(&first.run_dir, "lint")).unwrap();
    let said: Vec<(&str, Option<&str>)> = events
        .iter()
        .map(|e| {
            let value = e.value.as_ref().unwrap();
            (value["phase"].as_str().unwrap(), value["state"].as_str())
        })
        .collect();
    assert_eq!(said, [("started", None), ("ended", Some("Failed"))], "{events:?}");
    assert!(events.iter().all(|event| event.by == "provable"));
    let header = lint_log.lines().next().unwrap().len() as u64 + 1;
    assert_eq!(
        (events[0].log_bytes, events[1].log_bytes),
        (header, lint_log.len() as u64)
    );
    assert_eq!(lint_log.trim_end().lines().last().unwrap(), "broken");
    assert_eq!(first.outcomes[1].record.output["reuse_summary"], "ran: no earlier pass");
    assert_eq!(first.outcomes[1].record.processes[0].exit_code, Some(0));
    assert_eq!(nix.realised.borrow().len(), 2, "both checks' programs were realised");

    // The records are in the store under the run.
    let records = DirectoryStore::new(state.path());
    let names = records
        .list(&provable_records::Name::new(format!("runs/{}/steps", first.run)).unwrap())
        .unwrap();
    assert_eq!(names.len(), 2);
    let stored: provable_steps::StepRecord = provable_records::read(&records, &names[1]).unwrap().unwrap();
    assert_eq!(stored, first.outcomes[1].record);
    // The step names the commit it ran from. Its pass names that commit, the provable that
    // ran it and the manifest of its inputs, which is stored.
    assert_eq!(
        stored.output["source"],
        serde_json::json!({ "revision": commit, "dirty": false })
    );
    let stored_pass: serde_json::Value = serde_json::from_slice(
        &fs::read(
            state
                .path()
                .join(format!("verdicts/{}.json", stored.key.as_ref().unwrap())),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(stored_pass["schema"], "provable.pass.v11");
    assert_eq!(stored_pass["key_inputs"]["runner"], crate::check::RUNNER);
    assert_eq!(stored_pass["source"], stored.output["source"]);
    assert!(
        Path::new(stored_pass["provable"].as_str().unwrap()).is_file(),
        "{stored_pass}"
    );
    let manifest =
        provable_judgement::read_manifest(&records, stored_pass["inputs_manifest"].as_str().unwrap()).unwrap();
    assert_eq!(manifest.entries.keys().collect::<Vec<_>>(), [".", "a.txt"]);

    // Again: the pass is reused without running or realising; the failure runs again.
    nix.realised.borrow_mut().clear();
    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        [("lint".into(), State::Failed), ("unit".into(), State::Reused)]
    );
    let unit = &second.outcomes[1].record;
    assert!(unit.processes.is_empty());
    assert_eq!(
        unit.reused_from.as_deref(),
        Some(format!("verdicts/{}.json", unit.key.as_ref().unwrap()).as_str())
    );
    assert_eq!(nix.realised.borrow().len(), 1, "only the failing check was realised");

    // New inputs: the pass misses, and the record names the inputs and the file.
    let src2 = store.path().join("src-2");
    fs::create_dir(&src2).unwrap();
    fs::write(src2.join("a.txt"), "two").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src2)];
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), [("unit".into(), State::Succeeded)]);
    assert_eq!(
        third.outcomes[0].record.output["reuse_summary"],
        "ran: inputs changed since 111111111111 (1 file: ~a.txt)"
    );
    assert_eq!(
        phase_names(&third.outcomes[0].record),
        [
            "key", "realise", "manifest", "explain", "copy", "watch", "command", "marks"
        ]
    );
}

#[test]
fn a_check_outside_the_store_fails_unkeyed_and_an_unknown_name_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                name: "bare".into(),
                command: vec!["sh".into(), "-c".into(), "true".into()],
                inputs: store.path().join("src").to_str().unwrap().into(),
                realise: vec![],
                shell: None,
                cache: vec![],
                timeout: None,
                cache_slot: None,
                outputs: None,
                consumes: Default::default(),
                each: Default::default(),
                copies: vec![],
                needs: vec![],
                always: false,
                generates: None,
                host: false,
                network: false,
                gpu: false,
                exclusive: vec![],
                borrows: Default::default(),
                on: Default::default(),
                alone: false,
                detached: false,
                silent: false,
                not_now: None,
                summary: None,
                test_files: vec![],
                select_tests: None,
                selected: vec![],
            },
            Spec {
                name: "unit".into(),
                command: vec!["/bin/sh".into(), "-c".into(), "true".into()],
                inputs: store.path().join("src").to_str().unwrap().into(),
                realise: vec![],
                shell: None,
                cache: vec![],
                timeout: None,
                cache_slot: None,
                outputs: None,
                consumes: Default::default(),
                each: Default::default(),
                copies: vec![],
                needs: vec![],
                always: false,
                generates: None,
                host: false,
                network: false,
                gpu: false,
                exclusive: vec![],
                borrows: Default::default(),
                on: Default::default(),
                alone: false,
                detached: false,
                silent: false,
                not_now: None,
                summary: None,
                test_files: vec![],
                select_tests: None,
                selected: vec![],
            },
        ],
    );
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // A store path is required of the program, and a bare name needs a shell to be found on.
    let report = check(&nix, &options).unwrap();
    for outcome in &report.outcomes {
        assert_eq!(outcome.record.state, State::Failed);
        assert_eq!(outcome.record.cause.as_ref().unwrap().code, "unkeyable_check");
    }
    assert!(
        report.outcomes[0]
            .record
            .cause
            .as_ref()
            .unwrap()
            .summary
            .contains("no shell")
    );

    // A run says it is beginning before it says what it runs, at a time no later.
    let said = |file: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(report.run_dir.join(file)).unwrap()).unwrap()
    };
    let (beginning, begun) = (said("beginning.json"), said("run.json"));
    assert_eq!(beginning["schema"], "provable.run_beginning.v1");
    assert_eq!(beginning["pid"], std::process::id());
    assert!(beginning["started"].as_str().unwrap() <= begun["started"].as_str().unwrap());
    assert!(!report.run_dir.join("stopped.json").exists());

    // And one that ends with no report says why where a reader finds it, having never said
    // what it runs.
    options.only = vec!["nope".into()];
    let why = check(&nix, &options).unwrap_err();
    assert!(why.contains("no check named"));
    let mut runs: Vec<PathBuf> = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    runs.sort();
    let last = runs.last().unwrap();
    assert!(last.join("beginning.json").is_file() && !last.join("run.json").exists());
    let stopped: serde_json::Value = serde_json::from_slice(&fs::read(last.join("stopped.json")).unwrap()).unwrap();
    assert_eq!(stopped["why"], why.as_str());
}

/// The whole path through the real `nix` command: a flake with no inputs declares a check
/// whose program and inputs are copied to the store at evaluation.
#[test]
fn real_nix_evaluates_runs_and_reuses_a_flake_check() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(states(&first), [("answer".into(), State::Succeeded)], "{first:#?}");
    let command = &first.outcomes[0].record.processes[0].program;
    assert!(command.starts_with("/nix/store/"), "{command}");

    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second), [("answer".into(), State::Reused)]);
}

/// A run takes its source once, at its start, and nothing the checkout does afterwards
/// reaches it (docs/design.md, A run's subject). Through real Git and the real `nix`
/// command: a proof of the working tree is held open while a tracked input, the flake, the
/// index and a document change and a commit is made, and it runs, reports and records
/// exactly the tree it took; the next proof sees the new one. A proof of the index is of the
/// index alone, a partly staged file as staged. A commit whose tree a snapshot was of reuses
/// its pass; a changed input does not.
#[test]
fn real_nix_a_run_is_of_its_source_as_it_was_taken_whatever_the_checkout_does_meanwhile() {
    use crate::subject::{Kind, Of};
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut with = vec![
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    let system = NixCli.system().unwrap();
    test_tool_as(repo.path(), "tool");
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::create_dir(repo.path().join("docs")).unwrap();
    fs::write(repo.path().join("src/value.txt"), "1\n").unwrap();
    fs::write(repo.path().join("docs/notes.md"), "one\n").unwrap();
    // `answer` says the value its inputs hold; `held` also says it started, and waits to be
    // let go; `extra` exists only once the flake is changed.
    let flake = |extra: bool| {
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      answer = {{ command = [ ./tool "--steps" "take value value.txt" "say value=$value" ]; inputs = ./src; }};
      held = {{
        command = [ ./tool "--steps" "say started" "sleep 4" "take value value.txt" "say value=$value" ];
        inputs = ./src;
      }};{extra}
    }};
  }};
}}
"#,
            extra = if extra {
                " extra = { command = [ ./tool ]; inputs = ./docs; };".to_owned()
            } else {
                String::new()
            },
        )
    };
    fs::write(repo.path().join("flake.nix"), flake(false)).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "one"]);
    let first = git(&["rev-parse", "HEAD"]);
    let options = |of: Of, only: &[&str]| Options {
        flake: repo.path().into(),
        state: state.path().into(),
        only: only.iter().map(|name| (*name).to_owned()).collect(),
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of,
    };
    let said = |report: &crate::check::Report, check: &str| {
        fs::read_to_string(report.run_dir.join("logs").join(format!("{check}.log"))).unwrap()
    };
    let state_of = |report: &crate::check::Report, check: &str| {
        report.outcomes.iter().find(|o| o.name == check).unwrap().record.state
    };

    // The working tree, changed and not committed, is proven, and held open while the
    // checkout moves on in every way it can.
    fs::write(repo.path().join("src/value.txt"), "2\n").unwrap();
    let held = std::thread::scope(|scope| {
        let run = scope.spawn(|| check(&NixCli, &options(Of::WorkingTree, &["held"])).unwrap());
        // A confined check writes only its own folders: it says it started in its log.
        let started = || {
            fs::read_dir(state.path().join("runs"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|run| {
                    fs::read_to_string(run.path().join("logs/held.log")).is_ok_and(|log| log.contains("started"))
                })
        };
        let began = std::time::Instant::now();
        while !started() {
            assert!(
                began.elapsed() < std::time::Duration::from_secs(60),
                "the held check never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        fs::write(repo.path().join("src/value.txt"), "3\n").unwrap();
        fs::write(repo.path().join("flake.nix"), flake(true)).unwrap();
        fs::write(repo.path().join("docs/notes.md"), "two\n").unwrap();
        git(&["add", "docs/notes.md"]);
        git(&["commit", "-q", "-m", "two"]);
        // All of that while the check ran: it sleeps before it reads its input, and a
        // confined check reaches nothing of the test's to be told when to go on.
        let moved = provable_steps::timestamp(std::time::SystemTime::now());
        (run.join().unwrap(), moved)
    });
    let (held, moved) = held;
    let ended = held.outcomes[0].record.ended.clone().unwrap();
    assert!(
        moved < ended,
        "the checkout moved at {moved}, after the check ended at {ended}"
    );
    // It ran on what it took, and says and records that, not what the checkout became.
    assert_eq!(state_of(&held, "held"), State::Succeeded, "{held:#?}");
    assert!(said(&held, "held").contains("value=2"), "{}", said(&held, "held"));
    let subject = held.subject.clone().unwrap();
    assert_eq!(
        (subject.kind, subject.parent.as_deref()),
        (Kind::WorkingTree, Some(first.as_str()))
    );
    let record = &held.outcomes[0].record;
    assert_eq!(
        record.output["source"],
        serde_json::json!({ "revision": first, "dirty": true })
    );

    // The next proof is of the checkout as it is now: the new value, and the new check.
    let next = check(&NixCli, &options(Of::WorkingTree, &[])).unwrap();
    assert!(said(&next, "answer").contains("value=3"));
    assert!(next.outcomes.iter().any(|o| o.name == "extra"), "{next:#?}");

    // The index, with a file staged and changed again since: proven as staged.
    fs::write(repo.path().join("src/value.txt"), "4\n").unwrap();
    git(&["add", "src/value.txt"]);
    fs::write(repo.path().join("src/value.txt"), "5\n").unwrap();
    let staged = check(&NixCli, &options(Of::Staged, &["answer"])).unwrap();
    assert_eq!(staged.subject.as_ref().unwrap().kind, Kind::Staged);
    assert!(
        said(&staged, "answer").contains("value=4"),
        "{}",
        said(&staged, "answer")
    );

    // Committed as it was staged, the commit finds the snapshot's pass under its key: no
    // check runs again for it.
    git(&["commit", "-q", "-m", "three"]);
    let committed = check(&NixCli, &options(Of::Rev("HEAD".into()), &["answer"])).unwrap();
    assert_eq!(committed.subject.as_ref().unwrap().kind, Kind::Commit);
    assert_eq!(state_of(&committed, "answer"), State::Reused);
    // The working tree holds what was proven in no run: it runs.
    let changed = check(&NixCli, &options(Of::WorkingTree, &["answer"])).unwrap();
    assert_eq!(state_of(&changed, "answer"), State::Succeeded);
    assert!(said(&changed, "answer").contains("value=5"));
    // And the same snapshot again is the same commit: nothing runs.
    let again = check(&NixCli, &options(Of::WorkingTree, &["answer"])).unwrap();
    assert_eq!(
        again.subject.as_ref().unwrap().commit,
        changed.subject.as_ref().unwrap().commit
    );
    assert_eq!(state_of(&again, "answer"), State::Reused);
}

/// `exclusive` says what a check has to itself: `true` the whole machine, a list the
/// machine-wide locks it names. `quiet = true`, the older name for the whole machine, is
/// read as the same. Through the real `nix` command.
#[test]
fn real_nix_an_exclusive_check_has_the_machine_or_the_locks_it_names() {
    let flake = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      machine = {{ command = [ "true" ]; inputs = ./src; exclusive = true; }};
      older = {{ command = [ "true" ]; inputs = ./src; quiet = true; }};
      screen = {{ command = [ "true" ]; inputs = ./src; exclusive = [ "screen" ]; }};
      plain = {{ command = [ "true" ]; inputs = ./src; }};
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let mut read: Vec<(String, bool, Vec<String>)> = NixCli
        .checks(flake.path(), &system)
        .unwrap()
        .into_iter()
        .map(|spec| (spec.name, spec.alone, spec.exclusive))
        .collect();
    read.sort();
    assert_eq!(
        read,
        [
            ("machine".into(), true, vec![]),
            ("older".into(), true, vec![]),
            ("plain".into(), false, vec![]),
            ("screen".into(), false, vec!["screen".to_owned()]),
        ]
    );
}

/// A flake that says so has every run of its checks start a recheck behind itself, with
/// no flag; one that does not, does not. Through the command, with real Nix.
#[test]
fn real_nix_a_flake_asks_for_a_recheck_behind_every_run() {
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    let declare = |setting: &str| {
        fs::write(
            flake.path().join("flake.nix"),
            format!(
                r#"{{
  outputs = {{ self }}: {{
    {setting}
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
  }};
}}
"#
            ),
        )
        .unwrap();
    };
    let built = std::env::current_exe().unwrap();
    let provable = built
        .ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .expect("the provable command is built beside this test program");
    let checked = || {
        let output = std::process::Command::new(&provable)
            .args(["prove", "--flake"])
            .arg(flake.path())
            .arg("--cache")
            .arg(cache.path())
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{said}");
        said
    };
    declare("");
    let said = checked();
    assert!(!said.contains("recheck: started"), "{said}");
    declare("provable.recheckAfter = true;");
    let said = checked();
    assert!(said.contains("recheck: started behind this run"), "{said}");
    // It ran the pass again and said so in its log, which the run did not wait for.
    let log = flake.path().join(".provable/recheck.log");
    let began = std::time::Instant::now();
    while !fs::read_to_string(&log).is_ok_and(|log| log.contains("passes ran again")) {
        assert!(
            began.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            fs::read_to_string(&log)
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A relative state directory still gives a check absolute HOME and TMPDIR, which hold after
/// the check changes directory. (Found by running provable's own tests as a check.)
#[test]
fn a_check_gets_absolute_paths_from_a_relative_state_directory() {
    let store = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    // nextest runs each test in its own process, so changing directory touches no other test.
    std::env::set_current_dir(cwd.path()).unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let program = acts(
        store.path(),
        "moves",
        &[
            "chdir /",
            "file $HOME exists",
            "file $TMPDIR exists",
            "starts $TMPDIR / || exit 9",
        ],
    );
    let nix = FakeNix::new(store.path(), vec![spec("moves", &program, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: PathBuf::from("state"),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("moves".into(), State::Succeeded)], "{report:#?}");
    assert!(report.run_dir.is_absolute());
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

/// A check with a shell runs its bare program from the shell's PATH with the shell's
/// variables, and nothing of the caller's or the build's; the shell is a key field that
/// explain names; a shellHook and a program missing from the PATH are refused before running.
#[test]
fn a_check_runs_in_its_shell_and_a_shell_hook_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    // A shell is held by a root in the cache folder, so the folder must be writable.
    let cache_root = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let bin = store.path().join("tool/bin");
    fs::create_dir_all(&bin).unwrap();
    acts(
        &bin,
        "tool",
        &[
            // What ran says so on its own output, which is its log: a check may write nowhere
            // else but its own folders.
            "say ran",
            "is $1 arg",
            "is $GREETING hi",
            "empty $LOCAL_ONLY$buildInputs$NIX_ENFORCE_PURITY",
            // The time zone is never the shell's or the machine's. The shell names a locale,
            // which is the command's; it says nothing of OpenSSL's settings, so the command
            // has the same on every machine and none of this one's.
            "is $TZ UTC",
            "is $LC_ALL en_GB.UTF-8",
            "is $OPENSSL_CONF /dev/null",
            "is $NIX_BUILD_TOP $TMPDIR",
            "same $HOME ..",
            &format!("is $PATH {}", bin.display()),
            "write a.txt two",
            "say ok",
        ],
    );
    let shell = |n: &str| ShellRef {
        path: store.path().join(format!("shell-{n}")).to_str().unwrap().into(),
        drv: format!("shell-{n}.drv"),
    };
    let variables = [
        ("PATH", bin.to_str().unwrap()),
        ("GREETING", "hi"),
        ("HOME", "/homeless-shelter"),
        ("TZ", "Elsewhere/Zone"),
        ("LC_ALL", "en_GB.UTF-8"),
        ("NIX_BUILD_TOP", "/build"),
        ("NIX_ENFORCE_PURITY", "1"),
    ];
    let checked = |name: &str, program: &str, shell: ShellRef| Spec {
        name: name.into(),
        command: vec![program.into(), "arg".into()],
        inputs: src.to_str().unwrap().into(),
        realise: vec![],
        shell: Some(shell),
        cache: vec![],
        timeout: None,
        cache_slot: None,
        outputs: None,
        consumes: Default::default(),
        each: Default::default(),
        copies: vec![],
        needs: vec![],
        always: false,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        exclusive: vec![],
        borrows: Default::default(),
        on: Default::default(),
        alone: false,
        detached: false,
        silent: false,
        not_now: None,
        summary: None,
        test_files: vec![],
        select_tests: None,
        selected: vec![],
    };
    let nix = FakeNix::new(store.path(), vec![checked("greets", "tool", shell("1"))]);
    nix.dev_envs
        .borrow_mut()
        .insert("shell-1.drv".into(), dev_env(&variables, ""));
    nix.dev_envs
        .borrow_mut()
        .insert("shell-2.drv".into(), dev_env(&variables, "\n"));
    nix.dev_envs
        .borrow_mut()
        .insert("hooked.drv".into(), dev_env(&variables, "echo hello"));
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache_root.path().into(),
            ..no_cache()
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("greets".into(), State::Succeeded)], "{first:#?}");
    let record = &first.outcomes[0].record;
    assert_eq!(record.processes[0].program, bin.join("tool").to_str().unwrap());
    assert_eq!(record.output["shell"], shell("1").path.as_str());
    assert_eq!(
        fs::read_to_string(src.join("a.txt")).unwrap(),
        "one",
        "the inputs are copied"
    );

    // Another shell (a whitespace-only hook is no hook) runs the check again, naming it.
    *nix.specs.borrow_mut() = vec![checked("greets", "tool", shell("2"))];
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), [("greets".into(), State::Succeeded)]);
    assert_eq!(second.outcomes[0].record.output["reuse_summary"], "ran: shell changed");

    // A shellHook, and a program the shell does not have, fail before anything runs.
    let nothing_ran = |report: &crate::check::Report| {
        fs::read_dir(report.run_dir.join("logs"))
            .map(|logs| {
                logs.flatten()
                    .all(|log| !fs::read_to_string(log.path()).unwrap_or_default().contains("ran"))
            })
            .unwrap_or(true)
    };
    assert!(!nothing_ran(&second), "the command's output is its log");
    let hooked = ShellRef {
        path: store.path().join("hooked").to_str().unwrap().into(),
        drv: "hooked.drv".into(),
    };
    *nix.specs.borrow_mut() = vec![
        checked("hooked", "tool", hooked),
        checked("missing", "absent", shell("1")),
    ];
    let third = check(&nix, &options).unwrap();
    let codes: Vec<_> = third
        .outcomes
        .iter()
        .map(|o| (o.record.state, o.record.cause.as_ref().unwrap().code.as_str()))
        .collect();
    assert_eq!(
        codes,
        [
            (State::Failed, "shell_hook_refused"),
            (State::Failed, "program_not_found")
        ]
    );
    assert_eq!(
        third.outcomes[0].record.cause.as_ref().unwrap().details["shell_hook"],
        "echo hello"
    );
    assert!(nothing_ran(&third), "nothing ran");

    // A shell that cannot be held from garbage collection fails the step, naming where its
    // root would have been; it is never used without its root.
    *nix.specs.borrow_mut() = vec![checked("unheld", "tool", shell("1"))];
    let unwritable = Options {
        cache: no_cache(),
        ..options
    };
    let fourth = check(&nix, &unwritable).unwrap();
    assert_eq!(states(&fourth), [("unheld".into(), State::Failed)]);
    let cause = fourth.outcomes[0].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "shell_unrooted", "{cause:#?}");
    assert!(
        cause
            .summary
            .contains("/nonexistent/provable-cache/roots/check-unheld-"),
        "{cause:#?}"
    );
    assert!(nothing_ran(&fourth), "nothing ran");
}

/// `provable shell-env` prints the shell's variables by the same rule, with PATH before the
/// caller's and the shell it came from; a later command warns when that shell is stale.
/// `provable run` prepares the check's environment and keeps the scratch folder.
#[test]
fn shell_env_exports_the_shell_and_run_reproduces_a_check() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let bin = store.path().join("bin");
    fs::create_dir(&bin).unwrap();
    // A `cat` of the shell's own, for the command the session asks to run in it.
    acts(&bin, "cat", &["take line $1", "say $line"]);
    acts(
        &bin,
        "tool",
        &["is $GREETING it's", "writable a.txt", "write ../ran ran"],
    );
    let shell = ShellRef {
        path: store.path().join("shell").to_str().unwrap().into(),
        drv: "shell.drv".into(),
    };
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            name: "unit".into(),
            command: vec!["tool".into()],
            inputs: src.to_str().unwrap().into(),
            realise: vec![],
            shell: Some(shell.clone()),
            cache: vec![],
            timeout: None,
            cache_slot: None,
            outputs: None,
            consumes: Default::default(),
            each: Default::default(),
            copies: vec![],
            needs: vec![],
            always: false,
            generates: None,
            host: false,
            network: false,
            gpu: false,
            exclusive: vec![],
            borrows: Default::default(),
            on: Default::default(),
            alone: false,
            detached: false,
            silent: false,
            not_now: None,
            summary: None,
            test_files: vec![],
            select_tests: None,
            selected: vec![],
        }],
    );
    nix.dev_envs.borrow_mut().insert(
        "shell.drv".into(),
        dev_env(
            &[("PATH", bin.to_str().unwrap()), ("GREETING", "it's"), ("HOME", "/h")],
            "",
        ),
    );
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());

    let cache = tempfile::tempdir().unwrap();
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    let flake_path = flake.path().canonicalize().unwrap();
    assert_eq!(
        lines,
        format!(
            "export GREETING='it'\\''s'\nexport PATH='{}':\"$PATH\"\n\
             export NIX_BUILD_TOP=\"${{NIX_BUILD_TOP:-${{TMPDIR:-/tmp}}}}\"\n\
             export PROVABLE_SHELL='{} {}#devShells.test-system.default'\n",
            bin.display(),
            shell.path,
            flake_path.display()
        )
    );
    let from = format!("{}#devShells.test-system.default", flake_path.display());
    assert_eq!(stale_shell(&nix, Some(&format!("{} {from}", shell.path))), None);
    let warning = stale_shell(&nix, Some(&format!("/nix/store/old-shell {from}"))).unwrap();
    assert!(
        warning.contains("out of date") && warning.contains(&shell.path),
        "{warning}"
    );
    assert_eq!(stale_shell(&nix, None), None);
    assert_eq!(stale_shell(&nix, Some("no-attribute")), None);

    // A declared tool home is set to a folder of the session's own, in the shell's root. One
    // provable or the shell already sets is refused.
    *nix.homes.borrow_mut() = vec!["CARGO_HOME".into()];
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    let home =
        crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default").join("homes/CARGO_HOME");
    assert!(
        lines.contains(&format!(
            "export CARGO_HOME='{}'\nexport PROVABLE_SHELL=",
            home.display()
        )),
        "{lines}"
    );
    assert!(home.is_dir());
    // `provable shell` starts a command with the same variables, over the caller's own.
    let session = crate::run::session(&nix, flake.path(), None, cache.path()).unwrap();
    assert_eq!(session.exports(), lines);
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args([
            "-c",
            "echo \"$GREETING|$CARGO_HOME|$PATH|$NIX_BUILD_TOP|$KEPT|$PROVABLE_SHELL\"",
        ])
        .env_clear()
        .env("KEPT", "mine");
    session.apply(&mut command, |name| match name {
        "PATH" => Some("/caller/bin".into()),
        "TMPDIR" => Some("/caller/tmp".into()),
        _ => None,
    });
    let printed = String::from_utf8(command.output().unwrap().stdout).unwrap();
    assert_eq!(
        printed,
        format!(
            "it's|{}|{}:/caller/bin|/caller/tmp|mine|{} {from}\n",
            home.display(),
            bin.display(),
            shell.path
        )
    );
    for refused in ["HOME", "GREETING", "lower"] {
        *nix.homes.borrow_mut() = vec![refused.into()];
        let error = shell_env(&nix, flake.path(), None, cache.path()).unwrap_err();
        assert!(error.contains("provable.homes") && error.contains(refused), "{error}");
    }
    nix.homes.borrow_mut().clear();

    // A variable may name a path under the home of whoever loads the shell
    // (`provable.underHome`): the flake says the path, the session's caller the home, so a
    // shell needs no hook, and names nobody's home, to say "my configuration is there".
    nix.under_home
        .borrow_mut()
        .insert("TOOL_CONFIG".into(), ".config/tool".into());
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        lines.contains("export TOOL_CONFIG=\"$HOME\"/'.config/tool'\n"),
        "{lines}"
    );
    let session = crate::run::session(&nix, flake.path(), None, cache.path()).unwrap();
    let set = session.resolved(|name| (name == "HOME").then(|| "/home/someone".to_owned()));
    assert!(
        set.contains(&("TOOL_CONFIG".to_owned(), "/home/someone/.config/tool".to_owned())),
        "{set:?}"
    );
    // A path that leaves the home folder, or a variable the shell sets, is refused.
    for (variable, under) in [
        ("TOOL_CONFIG", "../elsewhere"),
        ("TOOL_CONFIG", "/etc/tool"),
        ("GREETING", "x"),
    ] {
        *nix.under_home.borrow_mut() = [(variable.to_owned(), under.to_owned())].into();
        let error = shell_env(&nix, flake.path(), None, cache.path()).unwrap_err();
        assert!(error.contains("provable.underHome"), "{error}");
    }
    nix.under_home.borrow_mut().clear();

    // The check's own command, then another one, each in a kept scratch folder.
    let run_cache = tempfile::tempdir().unwrap();
    let mut options = RunOptions {
        flake: flake.path().into(),
        check: "unit".into(),
        command: vec![],
        state: run_cache.path().join("state"),
        // Its own folder: run holds the check's shell, which would keep the shell the session
        // moves away from below.
        cache: CacheConfig {
            root: run_cache.path().into(),
            ..no_cache()
        },
    };
    let prepared = prepare_run(&nix, &options).unwrap();
    assert!(start(&prepared).unwrap().success());
    assert_eq!(fs::read_to_string(prepared.scratch.join("ran")).unwrap(), "ran\n");
    options.command = vec!["cat".into(), "a.txt".into()];
    let prepared = prepare_run(&nix, &options).unwrap();
    assert_eq!(prepared.program, bin.join("cat").to_str().unwrap());
    assert!(start(&prepared).unwrap().success());
    assert!(prepared.directory.join("a.txt").is_file());
    options.check = "nope".into();
    assert!(prepare_run(&nix, &options).unwrap_err().contains("no check named"));

    // The shell's environment is held by a root: a collection takes what nothing holds and
    // leaves the environment.
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    let profile = root.join(crate::roots::SHELL_PROFILE);
    let env = store.path().join("env-shell.drv");
    assert_eq!(fs::canonicalize(&profile).unwrap(), env.canonicalize().unwrap());
    fs::write(store.path().join("unheld"), "").unwrap();
    let mut removed = collect(store.path(), cache.path());
    removed.retain(|name| name == "unheld" || name == "env-shell.drv");
    assert_eq!(removed, ["unheld"]);

    // A new shell replaces the root: one generation is left, and the old shell may go.
    let newer = ShellRef {
        path: store.path().join("shell2").to_str().unwrap().into(),
        drv: "shell2.drv".into(),
    };
    let json = nix.dev_envs.borrow()["shell.drv"].clone();
    nix.dev_envs.borrow_mut().insert("shell2.drv".into(), json);
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), newer.clone());
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        lines.contains(&format!("export PROVABLE_SHELL='{} ", newer.path)),
        "{lines}"
    );
    let warning = stale_shell(&nix, Some(&format!("{} {from}", shell.path))).unwrap();
    assert!(warning.contains(&newer.path), "{warning}");
    let generations: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with("-link"))
        .collect();
    assert_eq!(generations.len(), 1, "{generations:?}");
    assert!(collect(store.path(), cache.path()).contains(&"env-shell.drv".to_owned()));
    assert!(store.path().join("env-shell2.drv").exists());
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());

    // A cache folder that cannot be written is an error that names it: no shell is printed
    // without its root.
    let error = shell_env(&nix, flake.path(), None, Path::new("/nonexistent/cache")).unwrap_err();
    assert!(
        error.contains("could not be held from garbage collection under /nonexistent/cache"),
        "{error}"
    );
}

/// Real Nix with a shell: a fixture flake on the development shell's own nixpkgs declares a
/// check whose bare program comes from its shell, and one whose shell has a shellHook.
/// `provable shell-env` reads the same shell.
#[test]
fn real_nix_runs_a_check_in_its_shell_and_refuses_a_shell_hook() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    let system = NixCli.system().unwrap();
    // nixpkgs is locked; a small folder is not, until the test locks it. A folder, so that
    // Nix locks it without the network a check does not have.
    let nixpkgs_input = nixpkgs_input(flake.path());
    let extra = tempfile::tempdir().unwrap();
    fs::write(extra.path().join("note"), "unlocked\n").unwrap();
    let extra = extra.path().display();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.extra = {{ url = "path:{extra}"; flake = false; }};
  outputs = {{ self, nixpkgs, extra }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      shell = pkgs.mkShellNoCC {{ packages = [ pkgs.gitMinimal ]; ANSWER = "42"; }};
      check = s: {{
        shell = s;
        inputs = ./src;
        command = [ "bash" "-c" "git --version && read v < value.txt && test $v = $ANSWER && echo 43 > value.txt" ];
      }};
    in {{
      devShells.{system:?}.default = shell;
      provable.homes = [ "TOOL_HOME" ];
      provable.checks.{system:?} = {{
        answer = check shell;
        hooked = check (shell.overrideAttrs {{ shellHook = "export ANSWER=42"; }});
      }};
    }};
}}
"#
        ),
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let options = Options {
        flake: flake.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    // An input the flake does not lock is refused, and provable leaves flake.lock as it was:
    // the project locks it.
    let lock = fs::read_to_string(flake.path().join("flake.lock")).unwrap();
    let unlocked = check(&NixCli, &options).unwrap_err();
    assert!(
        unlocked.contains("does not lock every input") && unlocked.contains("run `nix flake lock`"),
        "{unlocked}"
    );
    assert_eq!(fs::read_to_string(flake.path().join("flake.lock")).unwrap(), lock);
    run_in(flake.path(), "nix", &["flake", "lock"]);

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first),
        [("answer".into(), State::Succeeded), ("hooked".into(), State::Failed)],
        "{first:#?}"
    );
    let answer = &first.outcomes[0].record;
    assert!(answer.processes[0].program.starts_with("/nix/store/"), "{answer:#?}");
    // This machine's store was read for what each phase gained: its database is Nix's own.
    let gained = &answer.output["store"];
    assert!(
        gained.get("unread").is_none()
            && ["realise", "prepare", "command"]
                .iter()
                .all(|phase| gained[phase].is_object()),
        "{gained}"
    );
    assert!(answer.output["shell"].as_str().unwrap().starts_with("/nix/store/"));
    let hooked = first.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(hooked.code, "shell_hook_refused", "{hooked:#?}");
    assert_eq!(
        phase_names(answer),
        [
            "key", "realise", "manifest", "explain", "shell", "copy", "watch", "command", "marks"
        ]
    );
    // A refused step is timed as far as it got.
    assert_eq!(
        phase_names(&first.outcomes[1].record),
        ["key", "realise", "manifest", "explain", "shell"]
    );

    // Nix itself names the check's shell environment as held; a pass holds nothing.
    let flake_dir = flake.path().canonicalize().unwrap();
    let root = crate::roots::check_root(cache.path(), &flake_dir, "answer");
    let env = fs::canonicalize(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    assert!(gc_roots(&env).contains(&root.display().to_string()), "{env:?}");
    assert_eq!(answer.output["roots"].get("pass"), None);

    // What failed runs first now; the pass is reused after it.
    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second)[0], ("hooked".into(), State::Failed));
    assert_eq!(states(&second)[1], ("answer".into(), State::Reused));
    assert_eq!(phase_names(&second.outcomes[1].record), ["key"]);

    let lines = shell_env(&NixCli, flake.path(), None, cache.path()).unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_dir, &format!("devShells.{system}.default"));
    let env = fs::canonicalize(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    assert!(gc_roots(&env).contains(&root.display().to_string()), "{env:?}");
    assert!(lines.contains("export ANSWER='42'\n"), "{lines}");
    assert!(lines.contains(&format!(
        "export PROVABLE_SHELL='{} ",
        answer.output["shell"].as_str().unwrap()
    )));
    assert!(!lines.contains("export HOME="), "{lines}");
    // The flake's declared tool home, as real Nix evaluates it.
    assert!(lines.contains("/homes/TOOL_HOME'\n"), "{lines}");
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

/// Syncing a kept tree writes only what differs, keeps the times of what does not, removes
/// what the inputs no longer hold, and puts back what a command changed in it.
#[test]
fn a_kept_tree_is_synced_by_writing_only_what_differs() {
    use crate::cache::{Synced, sync_tree};
    let dir = tempfile::tempdir().unwrap();
    let (one, two, tree) = (dir.path().join("one"), dir.path().join("two"), dir.path().join("tree"));
    for (root, b) in [(&one, "b"), (&two, "B")] {
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.rs"), "a").unwrap();
        fs::write(root.join("sub/b.rs"), b).unwrap();
    }
    // Dated 1970 and read-only, as in the store.
    let epoch = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
    for path in ["one/a.rs", "one/sub/b.rs", "two/a.rs", "two/sub/b.rs"] {
        let path = dir.path().join(path);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(epoch)
            .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    }
    fs::write(one.join("gone.rs"), "x").unwrap();
    std::os::unix::fs::symlink("a.rs", two.join("link")).unwrap();

    let first = sync_tree(&one, &tree).unwrap();
    assert_eq!(first.written, 3);
    let a_time = mtime(&tree.join("a.rs"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    // A command wrote into the tree; the next sync takes it out.
    fs::write(tree.join("sub/built.o"), "o").unwrap();
    fs::write(tree.join("a.rs"), "edited").unwrap();

    let before_second = std::time::SystemTime::now();
    let second = sync_tree(&two, &tree).unwrap();
    assert_eq!(
        second,
        Synced {
            kept: 0,
            written: 3,
            removed: 2
        },
        "a.rs and b.rs rewritten, the link added; gone.rs and built.o removed"
    );
    let third = sync_tree(&two, &tree).unwrap();
    assert_eq!(third.written + third.removed, 0, "{third:?}");
    assert!(mtime(&tree.join("a.rs")) > a_time);
    let b_time = mtime(&tree.join("sub/b.rs"));
    assert!(
        b_time >= before_second,
        "a rewritten file is dated now, not as its source"
    );
    sync_tree(&two, &tree).unwrap();
    assert_eq!(
        mtime(&tree.join("sub/b.rs")),
        b_time,
        "an unchanged file keeps its time"
    );
    assert_eq!(fs::read_to_string(tree.join("a.rs")).unwrap(), "a");
    assert!(!tree.join("gone.rs").exists() && !tree.join("sub/built.o").exists());
    assert_eq!(fs::read_link(tree.join("link")).unwrap(), Path::new("a.rs"));
    // Writable by its owner, so a command may write and the next sync may replace.
    assert_eq!(
        fs::metadata(tree.join("a.rs")).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

/// A check that declares a cache runs in its kept tree with its kept folder, both surviving
/// a pass; the cache is not part of the key; a second holder of a slot waits; the budget
/// evicts the least recently used slot, never one in use, and the record names it.
#[test]
fn a_cached_check_keeps_its_tree_and_folder_and_the_budget_evicts_old_slots() {
    use crate::cache::Slot;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let (src1, src2) = (store.path().join("src-1"), store.path().join("src-2"));
    for (src, b) in [(&src1, "one"), (&src2, "two")] {
        fs::create_dir(src).unwrap();
        fs::write(src.join("a.txt"), "same").unwrap();
        fs::write(src.join("b.txt"), b).unwrap();
    }
    // Counts its runs in the kept folder, and leaves a file in the tree the sync removes.
    let program = acts(
        store.path(),
        "build",
        &[
            "file left.txt absent",
            "append $BUILD_CACHE/runs x",
            "write left.txt left",
            "file a.txt exists",
        ],
    );
    let cached = |name: &str, src: &Path| Spec {
        cache: vec!["BUILD_CACHE".into()],
        ..spec(name, &program, src)
    };
    let nix = FakeNix::new(store.path(), vec![cached("unit", &src1)]);
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache_root.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    let record = &first.outcomes[0].record;
    let slot = PathBuf::from(record.output["cache"]["slot"].as_str().unwrap());
    // One slot for the check, its shell and the checkout it ran from.
    let here = PathBuf::from(".").canonicalize().unwrap();
    assert_eq!(slot, Slot::folder(&options.cache, "unit", None, &here));
    assert_eq!(
        fs::read_to_string(slot.join("checkout")).unwrap(),
        here.to_str().unwrap()
    );
    let elsewhere = Slot::folder(&options.cache, "unit", None, Path::new("/another/checkout"));
    assert_ne!(slot, elsewhere);
    assert_eq!(PathBuf::from(&record.processes[0].directory), slot.join("tree"));
    // Each part of the step is timed, in the order it ran, and the run's evaluation is named.
    assert_eq!(
        phase_names(record),
        [
            "key", "realise", "manifest", "explain", "slot", "sync", "watch", "command", "marks", "evict"
        ]
    );
    assert!(record.output["evaluation_seconds"].as_f64().unwrap() >= 0.0);
    assert!(first.evaluated.is_some());
    let a_time = mtime(&slot.join("tree/a.txt"));

    // New inputs miss; the kept folder carries over, the unchanged file keeps its time.
    *nix.specs.borrow_mut() = vec![cached("unit", &src2)];
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), [("unit".into(), State::Succeeded)], "{second:#?}");
    assert_eq!(second.outcomes[0].record.output["cache"]["synced"]["written"], 1);
    assert_eq!(
        fs::read_to_string(slot.join("cache/BUILD_CACHE/runs")).unwrap(),
        "x\nx\n"
    );
    assert_eq!(mtime(&slot.join("tree/a.txt")), a_time);

    // The cache is not a key field: the same check without one is reused.
    *nix.specs.borrow_mut() = vec![spec("unit", &program, &src2)];
    assert_eq!(
        states(&check(&nix, &options).unwrap()),
        [("unit".into(), State::Reused)]
    );

    // A second holder waits for the first: it has the slot only after the first let it go.
    let held = Slot::open(&options.cache, "unit", None, &here).unwrap();
    let (config, checkout) = (options.cache.clone(), here.clone());
    let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let second = {
        let released = released.clone();
        std::thread::spawn(move || {
            let slot = Slot::open(&config, "unit", None, &checkout).unwrap();
            let after = released.load(std::sync::atomic::Ordering::SeqCst);
            drop(slot);
            after
        })
    };
    // Long enough that a second holder that did not wait would have the slot by now.
    std::thread::sleep(std::time::Duration::from_millis(300));
    released.store(true, std::sync::atomic::Ordering::SeqCst);
    drop(held);
    assert!(
        second.join().unwrap(),
        "the second holder had the slot while the first held it"
    );

    // Over budget: another check's run evicts the older slot, not a busy one, not its own.
    let busy = Slot::open(&options.cache, "busy", None, &here).unwrap();
    fs::write(busy.dir.join("cache/big"), vec![0u8; 4096]).unwrap();
    options.cache.budget = Some(1);
    *nix.specs.borrow_mut() = vec![cached("other", &src1)];
    let third = check(&nix, &options).unwrap();
    let evicted = third.outcomes[0].record.output["cache"]["evicted"].as_array().unwrap();
    assert_eq!(evicted.len(), 1, "{evicted:?}");
    assert_eq!(evicted[0]["slot"], slot.to_str().unwrap());
    assert!(!slot.exists() && busy.dir.exists());
    assert!(Slot::folder(&options.cache, "other", None, &here).exists());

    // A variable provable sets itself cannot be a cache.
    *nix.specs.borrow_mut() = vec![Spec {
        cache: vec!["HOME".into()],
        ..spec("bad", &program, &src1)
    }];
    let refused = check(&nix, &options).unwrap();
    assert_eq!(refused.outcomes[0].record.cause.as_ref().unwrap().code, "cache_refused");
}

/// A check past its timeout, and one that is interrupted, have their process groups
/// stopped, background jobs included; after an interrupt, later checks are recorded as not
/// started; a check that exits leaving a background job passes, with the stray named.
#[test]
fn checks_are_supervised_timeout_interrupt_and_strays() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    // Each leaves a background sleep and says its pid on its own output (its log, the one
    // place besides its folders a check may write), then waits or exits.
    let hang = acts(store.path(), "hang", &["leave 100", "sleep 100"]);
    let leave = acts(store.path(), "leave", &["leave 100"]);
    let timed = |name: &str, program: &str, timeout: Option<u64>| Spec {
        timeout,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![timed("a_slow", &hang, Some(1)), timed("b_strays", &leave, None)],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let gone = |report: &crate::check::Report, name: &str| {
        // In a process namespace of its own (Linux), the job's id as the command says it
        // names a process only there: nothing here can be asked about it by that number.
        // What says it is gone is the step's own record, which the caller reads, and the
        // namespace, whose processes all end with the one that made it.
        let record = &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
        if cfg!(target_os = "linux") && record.output["confined"] == "provable" {
            return record.output["supervision"]["gone"] == true;
        }
        let log = fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap();
        let said = log
            .lines()
            .find_map(|line| line.strip_prefix("pid "))
            .expect("the command says its job's pid");
        let pid: i32 = said.trim().parse().unwrap();
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(2) {
            // Asked of the system, with no signal sent: no such process.
            let process = rustix::process::Pid::from_raw(pid).unwrap();
            if rustix::process::test_kill_process(process) == Err(rustix::io::Errno::SRCH) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("a_slow".into(), State::Failed), ("b_strays".into(), State::Succeeded)],
        "{first:#?}"
    );
    let slow = &first.outcomes[0].record;
    assert_eq!(slow.cause.as_ref().unwrap().code, "timed_out");
    assert_eq!(slow.output["supervision"]["reason"], "timed_out");
    assert_eq!(slow.output["supervision"]["gone"], true);
    // How the run was held is in its record: followed with kqueue on macOS, the group
    // alone elsewhere.
    let containment = if cfg!(target_os = "macos") { "followed" } else { "group" };
    assert_eq!(slow.output["supervision"]["containment"], containment);
    assert!(
        gone(&first, "a_slow"),
        "the timed-out check's background job is stopped"
    );
    let strays = &first.outcomes[1].record;
    // A stray is found and stopped by the supervisor. In a process namespace of its own
    // (Linux, under provable's confinement) there may be none left to find: the namespace's
    // processes all end when the command that began it does, before anyone looks.
    if !(cfg!(target_os = "linux") && strays.output["confined"] == "provable") {
        assert_eq!(strays.output["supervision"]["strays"], true);
    }
    assert!(gone(&first, "b_strays"), "a passing check's stray is stopped");
    assert!(!first.interrupted);

    // An interrupt while the first check runs: it fails, the next is not started.
    *nix.specs.borrow_mut() = vec![timed("a_slow", &hang, None), timed("b_strays", &leave, None)];
    let raise = std::sync::Arc::clone(&options.interrupted);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        raise.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let second = check(&nix, &options).unwrap();
    assert!(second.interrupted);
    let codes: Vec<_> = second
        .outcomes
        .iter()
        .map(|o| (o.record.state, o.record.cause.as_ref().unwrap().code.as_str()))
        .collect();
    assert_eq!(
        codes,
        [(State::Failed, "interrupted"), (State::NotStarted, "interrupted")]
    );
    assert!(gone(&second, "a_slow"));
}

/// Each `prefix`-started word in `text`: the prefix and the characters `allowed` accepts after it.
fn words(text: &str, prefix: &str, allowed: fn(char) -> bool) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(prefix) {
        let tail = &rest[at + prefix.len()..];
        let end = tail.find(|c| !allowed(c)).unwrap_or(tail.len());
        if tail[..end].starts_with(|c: char| c.is_ascii_alphabetic()) {
            found.insert(format!("{prefix}{}", &tail[..end]));
        }
        rest = &tail[end..];
    }
    found
}

/// docs/reference.md lists exactly the options, `PROVABLE_` variables and check attributes
/// the code has: one missing from either side fails.
#[test]
fn the_reference_names_every_option_variable_and_attribute() {
    let reference = include_str!("../../../docs/reference.md");
    let main = include_str!("main.rs");
    let usage = &main[main.find("const USAGE").unwrap()..];
    let usage = &usage[..usage.find("\";").unwrap()];
    let code = [
        main,
        // The variable a program is given its event channel in is named by the crate it
        // sends with.
        include_str!("../../provable_events/src/lib.rs"),
        include_str!("check.rs"),
        include_str!("run.rs"),
        include_str!("shell.rs"),
        include_str!("hook.rs"),
        include_str!("cache.rs"),
        include_str!("nix.rs"),
        include_str!("deploy.rs"),
        include_str!("hold.rs"),
        include_str!("confine.rs"),
        include_str!("machine.rs"),
        include_str!("recheck.rs"),
        include_str!("service.rs"),
    ]
    .concat();
    let option = |c: char| c.is_ascii_lowercase() || c == '-';
    let variable = |c: char| c.is_ascii_uppercase() || c == '_';

    let options = words(usage, "--", option);
    assert!(options.len() >= 4, "{options:?}");
    // Options are documented under Commands and options; elsewhere `--` may be another tool's.
    let commands = &reference[..reference.find("## Environment variables").unwrap()];
    let documented = words(commands, "--", option);
    assert_eq!(options, documented, "options in USAGE against docs/reference.md");

    // Every variable the code names is documented; every documented one is named somewhere,
    // the test-only one in these tests.
    let mut named = words(&code, "PROVABLE_", variable);
    named.extend(words(include_str!("tests.rs"), "PROVABLE_TEST_", variable));
    let documented = words(reference, "PROVABLE_", variable);
    assert_eq!(
        named, documented,
        "PROVABLE_ variables in the code against docs/reference.md"
    );

    let nix = include_str!("nix.rs");
    let apply = &nix[nix.find("const APPLY").unwrap()..];
    let attributes: std::collections::BTreeSet<String> = words(&apply[..apply.find("\"#;").unwrap()], "check.", |c| {
        c.is_ascii_alphabetic()
    })
    .into_iter()
    .map(|w| w.trim_start_matches("check.").to_owned())
    .collect();
    assert_eq!(attributes.len(), 26, "{attributes:?}");
    // provable.lib.check accepts exactly those.
    let lib = include_str!("../../../nix/lib.nix");
    let known = &lib[lib.find("known = [").unwrap()..];
    let known: std::collections::BTreeSet<String> = known[..known.find("];").unwrap()]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        attributes, known,
        "check attributes read by the evaluation against nix/lib.nix"
    );
    let table = &reference[reference.find("### Checks").unwrap()..reference.find("### Builds").unwrap()];
    let rows: std::collections::BTreeSet<String> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_owned)
        .collect();
    assert_eq!(
        attributes, rows,
        "check attributes read by the evaluation against docs/reference.md"
    );

    // The build attributes the evaluation reads are the rows of the Builds table.
    let builds = &nix[nix.find("const BUILDS").unwrap()..];
    let builds = &builds[..builds.find("\"#;").unwrap()];
    let table = &reference[reference.find("### Builds").unwrap()..reference.find("### Targets").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.builds.<system>.<name>",
            "provable.binaryCache.url",
            "provable.binaryCache.publicKeys",
            "provable.binaryCache.substituter",
            "provable.binaryCache.readAuthority",
            "provable.binaryCache.writeAuthority",
            "provable.binaryCache.signAuthority",
            "provable.binaryCache.uncompressed"
        ]
    );
    assert!(builds.contains(".builds.${system}") && builds.contains("provable.binaryCache"));
    assert!(nix.contains("pub url: String") && nix.contains("rename = \"publicKeys\""));

    // A target's attributes are the fields of nix::Target, read from provable.targets.
    let table = &reference[reference.find("### Targets").unwrap()..reference.find("### Sessions").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.targets.<name>.checks.<system>",
            "provable.targets.<name>.builds.<system>",
            "provable.targets.<name>.channel.<system>",
            "provable.targets.<name>.channelRemote",
            "provable.targets.<name>.channelKeys",
            "provable.targets.<name>.channelAuthority",
            "provable.targets.<name>.channelCosigner",
            "provable.targets.<name>.channelSource",
            "provable.targets.<name>.wait",
            "provable.targets.<name>.recheckAfter",
            "provable.targets.<name>.land",
            "provable.targets.<name>.on.branch",
            "provable.targets.<name>.requireConfined",
            "provable.targets.<name>.authorities",
            "provable.targets.<name>.claims",
            "provable.targets.<name>.passKeys",
            "provable.targets.<name>.passAuthority"
        ]
    );
    assert!(nix.contains("rename = \"channelRemote\"") && nix.contains("rename = \"channelSource\""));
    assert!(
        nix.contains("pub wait: Option<u64>")
            && nix.contains("rename = \"recheckAfter\"")
            && nix.contains("pub land: Option<Land>")
            && nix.contains("pub claims: Option<ClaimsRequired>")
    );
    let target = &nix[nix.find("pub struct Target").unwrap()..];
    let target = &target[..target.find('}').unwrap()];
    assert!(target.contains("pub checks:") && target.contains("pub builds:") && target.contains("pub channel:"));
    assert!(nix.contains(".provable or {{ }}).targets or {{ }}"));

    // A session's one attribute is read from provable.homes.
    let table = &reference[reference.find("### Sessions").unwrap()..reference.find("## Files").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.homes",
            "provable.underHome",
            "provable.checkedBy",
            "provable.requireConfined",
            "provable.takes.<input>.also",
            "provable.recheckAfter"
        ]
    );
    assert!(nix.contains(".provable or {{ }}).takes or {{ }})") && nix.contains(".also or [ ]"));
    assert!(nix.contains("recheckAfter = declared.recheckAfter or false"));
    assert!(nix.contains("declared.homes or [ ]") && nix.contains("declared.underHome or {{ }}"));
}

/// The front pages say what the code does. The README names every command the usage text
/// has, and no other; SECURITY.md names every word the code writes for how a step was
/// confined, what its network was and what it could read, and no other in those lists.
#[test]
fn the_front_pages_name_the_commands_and_the_confinement_the_code_has() {
    use std::collections::BTreeSet;
    let main = include_str!("main.rs");
    let usage = &main[main.find("const USAGE").unwrap()..];
    let usage = &usage[..usage.find("\";").unwrap()];
    // A machine's upkeep command is named by the word after `machine`, which is one too.
    let commands: BTreeSet<&str> = usage
        .lines()
        .filter_map(|line| line.split_once("provable ").map(|(_, rest)| rest))
        .flat_map(|rest| {
            let mut words = rest.split_whitespace();
            let first = words.next();
            first
                .into_iter()
                .chain(words.next().filter(|_| first == Some("machine")))
        })
        .filter(|word| !word.starts_with('-'))
        .collect();
    assert!(commands.contains("prove") && commands.contains("take"), "{commands:?}");
    // Read when the test runs, not when it is built: a change to a front page then runs
    // the tests again and builds nothing.
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../..");
    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    let security = fs::read_to_string(root.join("SECURITY.md")).unwrap();
    let (readme, security) = (readme.as_str(), security.as_str());
    let opening = &readme[readme.find("Built today").unwrap()..readme.find("Designed and not built").unwrap()];
    // Commands are named in the lines' parentheses: `provable prove`, `run`, …
    let named: BTreeSet<&str> = opening
        .split('(')
        .skip(1)
        .filter_map(|part| part.split(')').next())
        .flat_map(|inside| inside.split('`'))
        .map(|word| word.trim_start_matches("provable "))
        .filter(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .collect();
    assert_eq!(named, commands, "the README's opening against the usage text");

    let confine = include_str!("confine.rs");
    let said = |field: &str| -> BTreeSet<&str> {
        // "`output.<field>` is `a`, `b` or `c`", to the end of its clause, which may be
        // on the next line: the words in code style there.
        let begins = format!("`output.{field}` is");
        let from = security
            .find(&begins)
            .unwrap_or_else(|| panic!("SECURITY.md does not say what output.{field} is"));
        let clause = &security[from + begins.len()..];
        let clause = &clause[..clause.find([';', '.']).unwrap()];
        clause.split('`').skip(1).step_by(2).collect()
    };
    let written = |function: &str| -> BTreeSet<&str> {
        let body = &confine[confine.find(&format!("pub fn {function}(")).unwrap()..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        body.split("Some(\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect()
    };
    assert_eq!(said("confined"), written("by"));
    assert_eq!(said("network"), written("network"));
    assert_eq!(said("reads"), written("reads"));
}

/// A pass holds nothing in the Nix store: its inputs may be collected, and a later miss still
/// names the files that changed, from the pass's manifest. A reuse keeps the check's root
/// folder in use, and roots unused past the TTL go, named in the step that removed them.
#[test]
fn a_pass_holds_no_store_paths_and_unused_roots_expire() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let inputs = |n: u32| {
        let dir = store.path().join(format!("src{n}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), n.to_string()).unwrap();
        dir
    };
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &inputs(1))]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let root = crate::roots::check_root(cache.path(), &PathBuf::from(".").canonicalize().unwrap(), "unit");
    let held = |report: &crate::check::Report| report.outcomes[0].record.output["roots"].clone();

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    assert_eq!(held(&first)["root"], root.display().to_string().as_str());
    let links: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(links, ["used"], "a pass holds no store path");

    // A root unused past the TTL is removed and named; one in use is kept even when its
    // last use was long ago, because using it marks it now.
    let long_ago = std::time::SystemTime::now() - crate::roots::TTL - std::time::Duration::from_secs(60);
    let stale = cache.path().join("roots/check-gone-0000");
    fs::create_dir_all(&stale).unwrap();
    let age = |dir: &Path| {
        File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("used"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap()
    };
    age(&stale);
    age(&root);
    fs::create_dir_all(cache.path().join("roots/not_ours")).unwrap();
    let reused = check(&nix, &options).unwrap();
    assert_eq!(states(&reused), [("unit".into(), State::Reused)]);
    let expired = held(&reused)["expired"].clone();
    assert_eq!(expired.as_array().unwrap().len(), 1, "{expired}");
    assert_eq!(expired[0]["root"], stale.display().to_string().as_str());
    assert!(!stale.exists());
    assert!(root.exists() && cache.path().join("roots/not_ours").exists());

    // A collection takes the passing inputs. New inputs then miss, and the files that
    // changed are still named, from the earlier pass's manifest.
    let removed = collect(store.path(), cache.path());
    assert!(removed.contains(&"src1".to_owned()), "{removed:?}");
    let pass = acts(store.path(), "pass", &[]);
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &inputs(2))];
    let after = check(&nix, &options).unwrap();
    assert_eq!(states(&after), [("unit".into(), State::Succeeded)], "{after:#?}");
    assert_eq!(
        after.outcomes[0].record.output["reuse_summary"],
        "ran: inputs changed (1 file: ~a.txt)"
    );
}

/// A build entry in the fake store: its derivation, one output, and the same derivation
/// with another revision unless `reads_revision`.
fn entry(name: &str, reads_revision: bool) -> crate::nix::Entry {
    crate::nix::Entry {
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

/// How a machine has the tests' signing authority: the key in `key`, by name.
fn signing(key: &Path) -> crate::nix::CacheOverride {
    // A key in a file is had only when no one but its owner can read it.
    if key.exists() {
        fs::set_permissions(key, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    }
    crate::nix::CacheOverride {
        routes: provable_trust::Routes::parse(&format!("signer={}", key.display())).unwrap(),
        ..Default::default()
    }
}

fn builds(revision: Option<&str>, entries: Vec<crate::nix::Entry>) -> crate::nix::Builds {
    crate::nix::Builds {
        source: "/nix/store/source".into(),
        revision: revision.map(str::to_owned),
        dirty_revision: match revision {
            Some(_) => None,
            None => Some("abc-dirty".into()),
        },
        binary_cache: Some(crate::nix::DeclaredCache {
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

/// Entries absent from the cache are built, pushed and read back; present ones are reused
/// with nothing built; a lock is written at a commit and confirmed by the same build again.
#[test]
fn a_build_pushes_what_the_cache_lacks_and_locks_a_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("tool", false)]));
    nix.cached.borrow_mut().insert("/nix/store/tool".into());
    let options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    let first = build(&nix, &options).unwrap();
    assert_eq!(
        states(&first.report),
        [("app".into(), State::Succeeded), ("tool".into(), State::Reused)]
    );
    assert_eq!(*nix.built.borrow(), ["/nix/store/app.drv^*"]);
    assert_eq!(*nix.pushed.borrow(), ["/nix/store/app"]);
    // Pushed to the cache as it is named: compressed as that cache compresses.
    assert_eq!(*nix.pushed_to.borrow(), ["file:///cache"]);
    let app = &first.report.outcomes[0].record;
    assert_eq!(app.kind, provable_steps::Kind::Build);
    assert_eq!(app.output["read_back"], "verified");
    assert_eq!(app.output["pushed"], true);
    let LockOutcome::Written(name) = &first.lock else {
        panic!("{:?}", first.lock)
    };
    assert_eq!(name.as_str(), "locks/c0ffee/test-system.json");
    let lock: serde_json::Value = serde_json::from_slice(&fs::read(state.path().join(name.as_str())).unwrap()).unwrap();
    assert_eq!(lock["schema"], "provable.lock.v1");
    assert_eq!(lock["entries"]["app"]["outputs"]["out"], "/nix/store/app");

    // An entry's step is read as a check's is: the run says what it is, what Nix printed
    // is the log, and what was done is among the events, in order.
    let sampled = |entry: &str| {
        crate::sample::sample(&crate::sample::Asked {
            state: state.path().into(),
            check: entry.into(),
            run: None,
            selector: crate::sample::Selector {
                kind: None,
                after: 0,
                lines: 20,
                wait: None,
            },
        })
        .unwrap()
    };
    let said = |sampled: &serde_json::Value| -> Vec<String> {
        sampled["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| {
                let event = &event["event"];
                format!(
                    "{} {}",
                    event["kind"].as_str().unwrap(),
                    event["phase"].as_str().unwrap_or_default()
                )
            })
            .collect()
    };
    let app = sampled("app");
    assert_eq!(
        (&app["run"], &app["state"]),
        (&first.report.run.clone().into(), &"Succeeded".into()),
        "{app}"
    );
    assert_eq!(
        said(&app),
        [
            "step started",
            "build cache_asked",
            "build building",
            "build built",
            "build pushed",
            "step ended"
        ],
        "{app}"
    );
    assert_eq!(app["events"][2]["event"]["drv"], "/nix/store/app.drv", "{app}");
    assert_eq!(
        app["tail"],
        serde_json::json!(["building /nix/store/app.drv^*"]),
        "{app}"
    );
    let record = &first.report.outcomes[0].record;
    assert!(
        record.output["quiet_seconds"].is_number() && record.processes.len() == 1,
        "{record:?}"
    );
    // What the cache held says at once that nothing is built here.
    let tool = sampled("tool");
    assert_eq!(tool["step"], "reused", "{tool}");
    assert_eq!(
        said(&tool),
        ["step started", "build cache_asked", "reused ", "step ended"],
        "{tool}"
    );

    // Everything is in the cache now: nothing is built, and the same lock is confirmed.
    let second = build(&nix, &options).unwrap();
    assert!(states(&second.report).iter().all(|(_, s)| *s == State::Reused));
    assert_eq!(nix.built.borrow().len(), 1);
    assert!(matches!(second.lock, LockOutcome::Confirmed(_)), "{:?}", second.lock);

    // The same commit evaluating to other paths is refused, not overwritten.
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app2", false)]));
    nix.cached.borrow_mut().insert("/nix/store/app2".into());
    let third = build(&nix, &options).unwrap();
    assert!(matches!(third.lock, LockOutcome::Conflict(_)), "{:?}", third.lock);
}

/// A flake may say which of its build entries do not compress (a model's weights, an
/// archive already compressed). Such an entry is pushed to the cache as it is, by Nix's own
/// setting for the store it writes to; the others are pushed as the cache compresses.
#[test]
fn an_entry_that_does_not_compress_is_pushed_as_it_is() {
    use crate::build::{BuildOptions, build};
    use crate::nix::uncompressed;
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut declared = builds(Some("c0ffee"), vec![entry("app", false), entry("weights", false)]);
    declared.binary_cache.as_mut().unwrap().uncompressed = vec!["weights".into()];
    *nix.builds.borrow_mut() = Some(declared);
    let built = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: signing(&key),
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(
        states(&built.report),
        [("app".into(), State::Succeeded), ("weights".into(), State::Succeeded)]
    );
    assert_eq!(
        *nix.pushed_to.borrow(),
        ["file:///cache", "file:///cache?compression=none"]
    );
    // Read back from the cache as it is named: how it was written is the push's alone.
    assert_eq!(built.report.outcomes[1].record.output["read_back"], "verified");

    // A cache whose address has settings of its own takes one more. One that says how it
    // compresses says so for everything else: what the flake says does not compress is
    // still pushed as it is, and the address's other settings stay.
    assert_eq!(
        uncompressed("s3://bucket?region=here"),
        "s3://bucket?region=here&compression=none"
    );
    assert_eq!(
        uncompressed("file:///cache?compression=zstd"),
        "file:///cache?compression=none"
    );
    assert_eq!(
        uncompressed("s3://bucket?compression=zstd&region=here&profile=me"),
        "s3://bucket?region=here&profile=me&compression=none"
    );
}

/// An object store refuses a file over 5 GiB sent as one request, so what is pushed to one
/// is pushed in parts; and what Nix says of a push that fails is in the step's log, where a
/// step's failure is read.
#[test]
fn a_push_to_an_object_store_is_in_parts_and_a_failed_one_is_in_the_log() {
    use crate::build::{BuildOptions, build};
    use crate::nix::in_parts;
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut declared = builds(Some("c0ffee"), vec![entry("weights", false)]);
    let cache = declared.binary_cache.as_mut().unwrap();
    cache.url = Some("s3://bucket?region=here".into());
    cache.uncompressed = vec!["weights".into()];
    *nix.builds.borrow_mut() = Some(declared);
    *nix.push_fails.borrow_mut() = Some("EntityTooLarge: the upload exceeds the maximum".into());
    let cache = signing(&key);
    let built = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache,
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(states(&built.report), [("weights".into(), State::Failed)]);
    assert_eq!(
        *nix.pushed_to.borrow(),
        ["s3://bucket?region=here&compression=none&multipart-upload=true&multipart-chunk-size=67108864"]
    );
    let log = fs::read_to_string(crate::events::log(&built.report.run_dir, "weights")).unwrap();
    assert!(log.contains("push to s3://bucket?region=here: EntityTooLarge"), "{log}");

    // A store that is a folder has no such setting, and an address that already says how
    // it sends large files is left to say it.
    assert_eq!(in_parts("file:///cache"), "file:///cache");
    assert_eq!(
        in_parts("s3://bucket"),
        "s3://bucket?multipart-upload=true&multipart-chunk-size=67108864"
    );
    assert_eq!(
        in_parts("s3://bucket?multipart-upload=false"),
        "s3://bucket?multipart-upload=false"
    );
}

/// An entry that reads the revision is refused and not built; a snapshot with uncommitted
/// changes builds but locks nothing; without a signing key only what the cache holds passes;
/// a cache whose signatures do not verify has its paths pushed again and, if they still do
/// not verify, fails the read-back.
#[test]
fn a_build_refuses_revision_readers_and_locks_only_a_whole_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    *nix.builds.borrow_mut() = Some(builds(
        Some("c0ffee"),
        vec![entry("app", false), entry("stamped", true)],
    ));
    let report = build(&nix, &options).unwrap();
    assert_eq!(
        states(&report.report),
        [("app".into(), State::Succeeded), ("stamped".into(), State::Failed)]
    );
    let stamped = report.report.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(stamped.code, "reads_revision");
    assert!(!nix.built.borrow().iter().any(|i| i.contains("stamped")));
    assert_eq!(report.lock, LockOutcome::Incomplete);

    // Asking for some entries only locks nothing either.
    options.only = vec!["app".into()];
    assert_eq!(build(&nix, &options).unwrap().lock, LockOutcome::Incomplete);
    options.only = vec!["nope".into()];
    assert!(build(&nix, &options).is_err());
    options.only = vec![];

    // Uncommitted changes: built and pushed, no lock.
    *nix.builds.borrow_mut() = Some(builds(None, vec![entry("app", false), entry("lib", false)]));
    let dirty = build(&nix, &options).unwrap();
    assert!(dirty.report.all_passed());
    assert_eq!(
        dirty.lock,
        LockOutcome::NotACommit {
            dirty_revision: Some("abc-dirty".into())
        }
    );

    // A machine that has no key for the flake's signing authority: what the cache holds is
    // reused, what it lacks fails, saying the authority it lacks.
    options.cache = Default::default();
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("new", false)]));
    let keyless = build(&nix, &options).unwrap();
    assert_eq!(
        states(&keyless.report),
        [("app".into(), State::Reused), ("new".into(), State::Failed)]
    );
    assert_eq!(
        keyless.report.outcomes[1].record.cause.as_ref().unwrap().code,
        "no_authority"
    );

    // Signatures that do not verify: pushed again, then the read-back fails.
    options.cache = signing(&key);
    nix.signatures_verify.set(false);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let pushes = nix.pushed.borrow().len();
    let unverified = build(&nix, &options).unwrap();
    let app = &unverified.report.outcomes[0].record;
    assert_eq!(app.cause.as_ref().unwrap().code, "read_back_failed", "{app:#?}");
    assert!(app.output.contains_key("read_back_before_push"));
    assert_eq!(nix.pushed.borrow().len(), pushes + 1);
    // It was signed where the cache holds it and read back again before failing.
    assert_eq!(*nix.signed.borrow(), ["/nix/store/app"]);
    assert!(app.cause.as_ref().unwrap().details["before_signing"].is_string());

    // A path another writer left in the cache without this key's signature: the push
    // skips it, signing it where it lies cures it, and the record says so.
    nix.signing_cures.set(true);
    let cured = build(&nix, &options).unwrap();
    let app = &cured.report.outcomes[0].record;
    assert_eq!(app.state, State::Succeeded, "{app:#?}");
    assert_eq!(app.output["signed_in_place"], true);
    assert!(app.output.contains_key("read_back_after_push"));

    // A flake that declares no binary cache is refused before anything runs.
    let mut no_cache = builds(Some("c0ffee"), vec![entry("app", false)]);
    no_cache.binary_cache = None;
    *nix.builds.borrow_mut() = Some(no_cache);
    assert!(build(&nix, &options).unwrap_err().contains("binaryCache"));
}

/// Run `program` with `args` in `dir`; its standard output, or a panic with its error.
fn run_in(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = std::process::Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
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

/// Real Nix: a fixture flake in a Git repository declares build entries and a local binary
/// cache. An entry reading the revision is refused; at a clean commit the rest is built,
/// pushed with a generated key, read back and locked; again, it is all reused and the lock
/// confirmed; uncommitted changes lock nothing; and a public key that did not sign the
/// cache's paths fails the read-back.
#[test]
fn real_nix_builds_pushes_reads_back_and_locks_a_commit() {
    use crate::build::{BuildOptions, LockOutcome, build};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    let secret = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "test-1"]);
    fs::write(&key, &secret).unwrap();
    let public = {
        let mut child = std::process::Command::new("nix")
            .args(["key", "convert-secret-to-public"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), secret.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let system = NixCli.system().unwrap();
    let flake = |stamped: bool, public: &str| {
        let stamped = if stamped {
            r#"stamped = entry "stamped" (self.shortRev or self.dirtyShortRev or "none");"#
        } else {
            ""
        };
        // Nix's built-in builder needs no nixpkgs and runs in any build sandbox; its output
        // refers to the manifest, so the read-back covers a closure of two paths.
        format!(
            r#"{{
  outputs = {{ self }}:
    let
      entry = name: text: derivation {{
        inherit name;
        system = {system:?};
        builder = "builtin:buildenv";
        derivations = [ ];
        manifest = builtins.toFile "manifest" text;
      }};
    in {{
      provable.binaryCache = {{ url = "file://{cache}"; publicKeys = [ "{public}" ]; signAuthority = "signer"; }};
      provable.builds.{system:?} = {{
        greeting = entry "greeting" "hello from a build entry {nonce}";
        {stamped}
      }};
    }};
}}
"#,
            cache = cache.path().display(),
            nonce = cache.path().file_name().unwrap().to_str().unwrap()
        )
    };
    let git = |args: &[&str]| run_in(repo.path(), "git", args);
    git(&["init", "-q"]);
    let commit = |message: &str| {
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            message,
        ]);
        git(&["rev-parse", "HEAD"]).trim().to_owned()
    };
    fs::write(repo.path().join("flake.nix"), flake(true, &public)).unwrap();
    git(&["add", "flake.nix"]);
    run_in(repo.path(), "nix", &["flake", "lock"]);
    commit("with a stamped entry");
    let options = BuildOptions {
        flake: repo.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };

    let first = build(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first.report),
        [("greeting".into(), State::Succeeded), ("stamped".into(), State::Failed)],
        "{first:#?}"
    );
    assert_eq!(
        first.report.outcomes[1].record.cause.as_ref().unwrap().code,
        "reads_revision"
    );
    assert_eq!(first.lock, LockOutcome::Incomplete);
    let greeting = first.report.outcomes[0].record.output["outputs"]["out"]
        .as_str()
        .unwrap()
        .to_owned();
    // Nix's log says what it built and where: here, the entry, on this machine.
    let built = &first.report.outcomes[0].record.output["built"];
    let drv = first.report.outcomes[0].record.output["drv"].as_str().unwrap();
    assert!(
        built
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["drv"] == drv && b["machine"].is_null()),
        "{built}"
    );
    let hash = greeting.trim_start_matches("/nix/store/").split('-').next().unwrap();
    let narinfo = fs::read_to_string(cache.path().join(format!("{hash}.narinfo"))).unwrap();
    assert!(narinfo.contains("Sig: test-1:"), "{narinfo}");

    // Without the stamped entry, at a clean commit: reused from the cache, and locked.
    fs::write(repo.path().join("flake.nix"), flake(false, &public)).unwrap();
    let head = commit("without it");
    let second = build(&NixCli, &options).unwrap();
    assert_eq!(
        states(&second.report),
        [("greeting".into(), State::Reused)],
        "{second:#?}"
    );
    let LockOutcome::Written(name) = &second.lock else {
        panic!("{:?}", second.lock)
    };
    assert_eq!(name.as_str(), format!("locks/{head}/{system}.json"));
    let lock: serde_json::Value = serde_json::from_slice(&fs::read(state.path().join(name.as_str())).unwrap()).unwrap();
    assert_eq!(lock["entries"]["greeting"]["outputs"]["out"], greeting.as_str());
    let third = build(&NixCli, &options).unwrap();
    assert!(matches!(third.lock, LockOutcome::Confirmed(_)), "{:?}", third.lock);

    // Uncommitted changes: built (here, reused) but not locked.
    fs::write(repo.path().join("notes.txt"), "draft\n").unwrap();
    git(&["add", "notes.txt"]);
    let dirty = build(&NixCli, &options).unwrap();
    assert!(dirty.report.all_passed(), "{dirty:#?}");
    assert!(matches!(dirty.lock, LockOutcome::NotACommit { .. }), "{:?}", dirty.lock);

    // A public key that signed nothing there: the read-back fails, even after pushing again.
    let other = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "other-1"]);
    let other_key = state.path().join("other.key");
    fs::write(&other_key, &other).unwrap();
    let other_public = {
        let mut child = std::process::Command::new("nix")
            .args(["key", "convert-secret-to-public"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), other.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    fs::write(repo.path().join("flake.nix"), flake(false, &other_public)).unwrap();
    commit("trusts another key");
    let untrusted = build(&NixCli, &options).unwrap();
    let record = &untrusted.report.outcomes[0].record;
    assert_eq!(record.cause.as_ref().unwrap().code, "read_back_failed", "{record:#?}");

    // A cache URL that carries a secret key, as a Nix store URL may, is refused: a key that
    // signs is had by name, and the refusal says how.
    let carried = BuildOptions {
        cache: crate::nix::CacheOverride {
            url: Some(format!(
                "file://{}?secret-key={}",
                cache.path().display(),
                key.display()
            )),
            public_keys: vec![],
            routes: Default::default(),
        },
        ..options
    };
    let refused = build(&NixCli, &carried).unwrap_err();
    assert!(
        refused.contains("names a secret key") && refused.contains("signAuthority"),
        "{refused}"
    );
}

/// A target may require something of the commit's claims (`claims`): `uncontradicted`, that
/// no claim's verdict is `not_borne_out`, or `borne_out`, that each is. The gate that
/// publishes judges them before it decides, and they are a requirement of the admission
/// like a check's: unmet, the commit is refused, saying which claim and why. A gate that
/// only answers for its system leaves them to the gate that publishes.
#[test]
fn a_target_that_requires_its_claims_refuses_a_commit_they_do_not_hold_for() {
    use crate::gate::{GateOptions, gate};
    use crate::nix::ClaimsRequired;
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tests = acts(store.path(), "tests", &["event test name=old outcome=passed"]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tests, &src)]);
    let require = |claims: Option<ClaimsRequired>| {
        nix.targets.borrow_mut().insert(
            "main".into(),
            crate::nix::Target {
                checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
                claims,
                ..Default::default()
            },
        );
    };
    let options = |publish: bool| GateOptions {
        flake: repo.path().into(),
        state: state.clone(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish,
        hints: vec![],
    };
    // Commit, run the check there, and gate.
    let gated = |message: &str, publish: bool| {
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        *nix.head.borrow_mut() = Some(git(&["rev-parse", "HEAD"]));
        check(
            &nix,
            &Options {
                flake: repo.path().into(),
                state: state.clone(),
                only: vec![],
                cache: no_cache(),
                interrupted: Default::default(),
                recheck: false,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap();
        gate(&nix, &options(publish)).unwrap()
    };
    let claims_requirement = |report: &crate::gate::GateReport| {
        report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "claims")
            .map(|r| (r.name.clone(), r.met, r.why.clone().unwrap_or_default()))
    };
    require(Some(ClaimsRequired::Uncontradicted));
    // Claiming nothing contradicts nothing.
    let start = gated("Start", true);
    assert!(start.admission.admitted);
    assert_eq!(
        claims_requirement(&start),
        Some(("uncontradicted".into(), true, String::new()))
    );

    // A fix whose named test did not run here: contradicted, and refused for it.
    let unrun = gated("Guard\n\nChange: fix\nRule: r\nTest: guards", true);
    assert!(!unrun.admission.admitted, "{:?}", unrun.admission.requirements);
    let (_, met, why) = claims_requirement(&unrun).unwrap();
    assert!(!met && why == "fix: guards did not run at this commit", "{why}");
    let judged = unrun.claims.clone().unwrap().unwrap();
    assert_eq!(judged.verdicts[0].bearing, crate::claims::Bearing::NotBorneOut);
    // A gate that only answers for its system does not judge them: its system's part is met.
    let answering = gate(&nix, &options(false)).unwrap();
    assert!(answering.admission.admitted && claims_requirement(&answering).is_none());

    // A feature naming no test is not contradicted, and not borne out either.
    let feature = gated("Add\n\nChange: feature", true);
    assert!(feature.admission.admitted);
    require(Some(ClaimsRequired::BorneOut));
    let strict = gate(&nix, &options(true)).unwrap();
    assert!(!strict.admission.admitted);
    assert_eq!(
        claims_requirement(&strict),
        Some(("borne_out".into(), false, "feature: it names no test (Test:)".into()))
    );
    // Not required: admitted, and the claims judged and said as before.
    require(None);
    let free = gate(&nix, &options(true)).unwrap();
    assert!(free.admission.admitted && claims_requirement(&free).is_none());
    assert_eq!(free.claims.unwrap().unwrap().verdicts[0].kind, "feature");
}

/// The gate evaluates at the commit, runs nothing, and admits only on evidence: a pass under
/// each required check's key and each required build held in the binary cache. A refusal
/// says why, and every answer is recorded; the lock comes from the same evaluation.
#[test]
fn the_gate_admits_a_commit_on_evidence_alone() {
    use crate::build::LockOutcome;
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let mut options = GateOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let why = |report: &crate::gate::GateReport, name: &str| {
        let r = report.admission.requirements.iter().find(|r| r.name == name).unwrap();
        (r.met, r.why.clone().unwrap_or_default())
    };

    // Nothing has run and nothing is cached: refused, saying why, and recorded.
    let first = gate(&nix, &options).unwrap();
    assert!(!first.admission.admitted);
    assert!(
        nix.evaluated_at
            .borrow()
            .iter()
            .all(|r| r == "git+file:///flake?rev=c0ffee")
    );
    let (met, reason) = why(&first, "unit");
    assert!(!met && reason.contains("no pass"), "{reason}");
    assert!(reason.contains("it has never passed"), "{reason}");
    // The same check required of a system this machine is not: its passes are made on a
    // machine of that system, and the gate says so, not that it never passed.
    let elsewhere = {
        let mut targets = nix.targets.borrow_mut();
        let kept = targets["main"].clone();
        let mut other = kept.clone();
        other.checks = [("other-system".to_owned(), vec!["unit".to_owned()])].into();
        other.builds = Default::default();
        targets.insert("main".into(), other);
        drop(targets);
        let report = gate(&nix, &options).unwrap();
        nix.targets.borrow_mut().insert("main".into(), kept);
        report
    };
    let (met, reason) = why(&elsewhere, "unit");
    assert!(
        !met && reason.contains("no pass here") && reason.contains("a machine of that system"),
        "{reason}"
    );
    let (met, reason) = why(&first, "app");
    assert!(!met && reason.contains("provable prove --builds"), "{reason}");
    assert_eq!(first.locks, [("test-system".to_owned(), LockOutcome::Incomplete)]);
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(first.record.as_str())).unwrap()).unwrap();
    assert_eq!(recorded["schema"], "provable.admission.v7");
    // A gate that waited for nothing says nothing of waiting.
    assert!(recorded.get("waited").is_none());
    assert_eq!(recorded["admitted"], false);
    assert!(
        nix.realised.borrow().is_empty() && nix.built.borrow().is_empty(),
        "the gate runs nothing"
    );

    // The check passes and the build is in the cache: admitted, and the lock written.
    let checked = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(checked.all_passed());
    nix.cached.borrow_mut().insert("/nix/store/app".into());
    let second = gate(&nix, &options).unwrap();
    assert!(second.admission.admitted, "{:#?}", second.admission);
    assert!(
        matches!(second.locks[0].1, LockOutcome::Written(_)),
        "{:?}",
        second.locks
    );
    // The lock is a requirement like the others, and the decision is of the record's own
    // requirements: read back, they give the answer the record states.
    let lock = second.admission.requirements.iter().find(|r| r.kind == "lock").unwrap();
    assert!(
        lock.met && lock.evidence.as_deref().unwrap().starts_with("locks/c0ffee/"),
        "{lock:?}"
    );
    let decided = |report: &crate::gate::GateReport| {
        let recorded: serde_json::Value =
            serde_json::from_slice(&fs::read(state.path().join(report.record.as_str())).unwrap()).unwrap();
        let met = recorded["requirements"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["met"] == true);
        assert_eq!(recorded["admitted"], met, "{recorded:#}");
        assert_eq!(provable_judgement::admits(&report.admission.requirements), met);
        met
    };
    assert!(decided(&second) && !decided(&first));
    // A pass says how the run that made it was confined, and a target may take only passes
    // made under provable's own confinement: one made inside a sandbox around provable, or
    // where nothing confines, is then no evidence for it, and the gate says where it was
    // made and what to do.
    let pass_of = second.admission.requirements[0].evidence.clone().unwrap();
    let pass_file = state.path().join(pass_of.split_whitespace().next().unwrap());
    let made: serde_json::Value = serde_json::from_slice(&fs::read(pass_file).unwrap()).unwrap();
    let confined = made["confined"].as_str().unwrap().to_owned();
    assert!(
        ["provable", "inherited", "none"].contains(&confined.as_str()),
        "{confined}"
    );
    assert!(["cut", "open"].contains(&made["network"].as_str().unwrap()));
    nix.targets.borrow_mut().get_mut("main").unwrap().require_confined = true;
    let held = gate(&nix, &options).unwrap();
    assert_eq!(held.admission.admitted, confined == "provable", "{:#?}", held.admission);
    if confined != "provable" {
        let (met, reason) = why(&held, "unit");
        assert!(!met && reason.contains("requireConfined"), "{reason}");
    }
    nix.targets.borrow_mut().get_mut("main").unwrap().require_confined = false;
    // The same commit evaluating to other paths contradicts its lock: every check and build
    // is met, and the commit is refused by the one requirement that says why.
    let mut other = entry("app", false);
    other.drv = "/nix/store/app-again.drv".into();
    other.drv_without_revision = other.drv.clone();
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![other]));
    let contradicted = gate(&nix, &options).unwrap();
    let unmet: Vec<_> = contradicted.admission.requirements.iter().filter(|r| !r.met).collect();
    assert_eq!(unmet.len(), 1, "{unmet:#?}");
    assert!(
        unmet[0].kind == "lock" && unmet[0].why.as_deref().unwrap().contains("already holds another lock"),
        "{unmet:#?}"
    );
    assert!(!contradicted.admission.admitted && !decided(&contradicted));
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));

    // Another commit whose inputs changed: refused, naming the changed file.
    let src2 = store.path().join("src2");
    fs::create_dir(&src2).unwrap();
    fs::write(src2.join("a.txt"), "two").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &src2)];
    options.commit = Some("beef".into());
    let third = gate(&nix, &options).unwrap();
    assert!(!third.admission.admitted);
    assert_eq!(nix.evaluated_at.borrow().last().unwrap(), "git+file:///flake?rev=beef");
    let (met, reason) = why(&third, "unit");
    assert!(!met && reason.contains("a.txt"), "{reason}");

    // An unknown target, and a flake with no commit, are refused before anything is read.
    options.target = "nope".into();
    assert!(gate(&nix, &options).unwrap_err().contains("no target named"));
    options.target = "main".into();
    options.commit = None;
    *nix.head.borrow_mut() = None;
    assert!(gate(&nix, &options).unwrap_err().contains("Git"));
}

/// `provable admit` takes a commit to its target in one step: the target's checks run, its
/// entries are built and pushed, and the gate judges HEAD. The first step that does not
/// succeed ends it, and a working tree that is not a commit is refused before any.
#[test]
fn admit_checks_builds_and_gates_in_one_step() {
    use crate::admit::{AdmitOptions, Ended, Step, admit};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let fail = acts(store.path(), "fail", &["exit 1"]);
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    // `other` is not required by the target, and is not run.
    let nix = FakeNix::new(
        store.path(),
        vec![spec("other", &fail, &src), spec("unit", &fail, &src)],
    );
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false)]));
    let options = AdmitOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        cache: no_cache(),
        binary_cache: signing(&key),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        of: Default::default(),
    };
    let run = || {
        let mut steps = vec![];
        let ended = admit(&nix, &options, &mut |step| {
            steps.push(match step {
                Step::Checked(report) => format!("checked {}", report.outcomes.len()),
                Step::Built(built) => format!("built {}", built.report.outcomes.len()),
                Step::Gated(report) => format!("gated {}", report.admission.admitted),
            })
        });
        (ended, steps)
    };

    // The required check fails: nothing is built or judged.
    assert_eq!(
        run(),
        (Ok(Ended::Checks { interrupted: false }), vec!["checked 1".to_owned()])
    );
    assert!(nix.built.borrow().is_empty());

    // It passes: built, pushed, admitted.
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &pass, &src)];
    let (ended, steps) = run();
    assert_eq!(ended, Ok(Ended::Admitted));
    assert_eq!(steps, ["checked 1", "built 1", "gated true"]);
    assert_eq!(*nix.pushed.borrow(), ["/nix/store/app"]);
    // Again: the same answer, from what is there.
    assert_eq!(run().0, Ok(Ended::Admitted));
    assert_eq!(nix.pushed.borrow().len(), 1);

    // Changes that are not committed are no part of it: `HEAD` is what is admitted, from the
    // same evidence, with nothing built or pushed again (docs/design.md, A run's subject).
    nix.dirty.set(true);
    let (ended, steps) = run();
    assert_eq!(ended, Ok(Ended::Admitted));
    assert_eq!(steps, ["checked 1", "built 1", "gated true"]);
    assert_eq!(nix.pushed.borrow().len(), 1);
    nix.dirty.set(false);
    let unknown = AdmitOptions {
        target: "nope".into(),
        ..options
    };
    assert!(
        admit(&nix, &unknown, &mut |_| {})
            .unwrap_err()
            .contains("no target named")
    );

    // With more than one job the checks and the builds run at once, the gate after both. A
    // check that fails still ends it unjudged; the build begun beside it ran to its end.
    let beside = AdmitOptions {
        jobs: 2,
        of: Default::default(),
        target: "main".into(),
        ..unknown
    };
    *nix.head.borrow_mut() = Some("beef00".into());
    *nix.builds.borrow_mut() = Some(builds(Some("beef00"), vec![entry("app", false)]));
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &fail, &src)];
    let mut steps = vec![];
    let ended = admit(&nix, &beside, &mut |step| {
        steps.push(match step {
            Step::Checked(_) => "checked",
            Step::Built(_) => "built",
            Step::Gated(_) => "gated",
        })
    });
    assert_eq!(ended, Ok(Ended::Checks { interrupted: false }));
    steps.sort();
    assert_eq!(steps, ["built", "checked"]);
    *nix.specs.borrow_mut() = vec![spec("other", &fail, &src), spec("unit", &pass, &src)];
    let mut steps = vec![];
    let ended = admit(&nix, &beside, &mut |step| {
        steps.push(match step {
            Step::Checked(_) => "checked",
            Step::Built(_) => "built",
            Step::Gated(_) => "gated",
        })
    });
    assert_eq!(ended, Ok(Ended::Admitted));
    assert_eq!(steps.last(), Some(&"gated"));
    assert_eq!(steps.len(), 3);
}

/// What an object store says for a path it lacks, as Nix 2.35 reported it against an
/// S3-compatible store: the whole question fails. It reads as "lacking", not as a cache
/// that could not be asked; any other failure stays one.
#[test]
fn a_store_that_fails_the_question_for_a_lacking_path_is_read_as_lacking_it() {
    use crate::nix::says_absent;
    let reported = "env -u AWS_PROFILE \"nix\" \"path-info\" \"--store\" \"s3://cache?endpoint=http://host:9000\" \"/nix/store/aaa-app\" exited with exit status: 1: don't know how to build these paths:\n  /nix/store/aaa-app\nerror: path '/nix/store/aaa-app' is not valid";
    assert!(says_absent(reported));
    assert!(!says_absent(
        "error: unable to download 'http://host:9000/cache/nix-cache-info': Could not connect to server"
    ));
    assert!(!says_absent(
        "error: AWS error fetching 'nix-cache-info': Access Denied"
    ));
    assert!(!says_absent(
        "don't know how to build these paths:\n  /nix/store/aaa-app"
    ));
}

/// A flake names the authorities its binary cache needs; a machine says how it has them.
/// The cache is then read as the one and written as the other, each use on the step's
/// record; a machine with no route is refused before anything runs, and one that can only
/// read is refused the push, saying which authority it lacks.
#[test]
fn the_binary_cache_is_reached_as_named_authorities() {
    use crate::build::{BuildOptions, build};
    use crate::gate::{GateOptions, gate};
    use crate::nix::CacheOverride;
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let signing = state.path().join("signing.key");
    fs::write(&signing, "test-1:secret").unwrap();
    let key = |name: &str| {
        let file = keys.path().join(name);
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        format!("{name}={}", file.display())
    };
    let (reader, writer) = (key("cache-reader"), key("cache-writer"));
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let mut declared = builds(Some("c0ffee"), vec![entry("app", false)]);
    let cache = declared.binary_cache.as_mut().unwrap();
    cache.read_authority = Some("cache-reader".into());
    cache.write_authority = Some("cache-writer".into());
    // A store that asks for credentials: a folder asks for none (below).
    cache.url = Some("s3://shared?endpoint=http://store.invalid".into());
    *nix.builds.borrow_mut() = Some(declared);
    // The key that signs is had by name too, on every machine here.
    fs::set_permissions(&signing, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let signer = format!("signer={}", signing.display());
    let with = |routes: &[&String]| CacheOverride {
        routes: provable_trust::Routes::parse(
            &routes
                .iter()
                .map(|r| r.as_str())
                .chain([signer.as_str()])
                .collect::<Vec<_>>()
                .join(","),
        )
        .unwrap(),
        ..Default::default()
    };
    // A folder given for the run is reached with neither authority, on a machine that has
    // neither: only the store the flake shares asks for them.
    let shared = nix.builds.borrow().as_ref().unwrap().binary_cache.clone();
    let folder = CacheOverride {
        url: Some("file:///mine".into()),
        ..Default::default()
    }
    .apply(shared, &nix)
    .unwrap();
    assert!(folder.cache.reads.is_none() && matches!(folder.cache.writes, Ok(None)));
    let building = |routes: &[&String]| {
        build(
            &nix,
            &BuildOptions {
                flake: PathBuf::from("."),
                state: state.path().into(),
                only: vec![],
                cache: with(routes),
                roots: None,
                of: Default::default(),
            },
        )
    };

    // No route for the reader: nothing is asked of the cache.
    let refused = building(&[]).unwrap_err();
    assert!(
        refused.contains("no route for the authority \"cache-reader\""),
        "{refused}"
    );
    assert!(nix.accessed.borrow().is_empty());

    // A machine that may only read: it asks, as the reader, and may not push.
    let report = building(&[&reader]).unwrap();
    let record = &report.report.outcomes[0].record;
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "no_authority");
    assert!(
        cause.details["refusal"].as_str().unwrap().contains("cache-writer"),
        "{cause:?}"
    );
    assert_eq!(*nix.accessed.borrow(), [("ask", Some("cache-reader".to_owned()))]);
    assert!(nix.pushed.borrow().is_empty());

    // With both: asked and read back as the reader, pushed as the writer, and the record
    // names each authority used and no key.
    nix.accessed.borrow_mut().clear();
    let report = building(&[&reader, &writer]).unwrap();
    assert!(report.report.all_passed(), "{report:#?}");
    assert_eq!(
        *nix.accessed.borrow(),
        [
            ("ask", Some("cache-reader".to_owned())),
            ("push", Some("cache-writer".to_owned())),
            ("read", Some("cache-reader".to_owned())),
        ]
    );
    let trust = &report.report.outcomes[0].record.trust;
    // Each authority it acted as: to read, to sign (with what), to write.
    assert_eq!(trust.len(), 3, "{trust:?}");
    assert!(
        trust[0].starts_with("cache-reader ")
            && trust[1].starts_with("signer ")
            && trust[1].ends_with("signing with ed25519")
            && trust[2].starts_with("cache-writer "),
        "{trust:?}"
    );

    // A path the cache does not answer for may be one this machine's key does not open:
    // the gate says both, naming the authority.
    nix.targets.borrow_mut().insert(
        "main".into(),
        crate::nix::Target {
            builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
            ..Default::default()
        },
    );
    let held = std::mem::take(&mut *nix.cached.borrow_mut());
    let judging = || {
        gate(
            &nix,
            &GateOptions {
                flake: PathBuf::from("."),
                state: state.path().into(),
                target: "main".into(),
                commit: None,
                cache: with(&[&reader]),
                cache_root: PathBuf::from("/nonexistent/provable-cache"),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let why = judging().admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("run provable prove --builds") && why.contains("read as cache-reader"),
        "{why}"
    );
    *nix.cached.borrow_mut() = held;

    // The key that signs may be an authority too, and a sealed one: it is unsealed for the
    // build, used, named on the record, and gone when the build ends.
    let sealed = keys.path().join("build.sealed");
    fs::write(&sealed, "box:test-1:secret").unwrap();
    let helper = keys.path().join("helper");
    fs::write(
        &helper,
        "#!/bin/sh\n[ \"$1\" = open ] || exit 2\nprintf '%s' \"$(cat \"$2\" | cut -c5-)\"\n",
    )
    .unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let written = keys.path().join("routes.json");
    let route = |file: &Path, form: &str| serde_json::json!({ "domain": "home", "form": form, "source": file });
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "cache-reader": route(&keys.path().join("cache-reader"), "file"),
                "cache-writer": route(&keys.path().join("cache-writer"), "file"),
                "build-key": route(&sealed, "sealed"),
            },
        })
        .to_string(),
    )
    .unwrap();
    let mut signed = builds(Some("c0ffee"), vec![entry("fresh", false)]);
    let cache = signed.binary_cache.as_mut().unwrap();
    cache.read_authority = Some("cache-reader".into());
    cache.write_authority = Some("cache-writer".into());
    cache.sign_authority = Some("build-key".into());
    *nix.builds.borrow_mut() = Some(signed);
    let by_authority = build(
        &nix,
        &BuildOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: CacheOverride {
                routes: provable_trust::Routes::read(&written).unwrap(),
                ..Default::default()
            },
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(by_authority.report.all_passed(), "{by_authority:#?}");
    let trust = &by_authority.report.outcomes[0].record.trust;
    assert!(
        trust.contains(&format!(
            "home: build-key (sealed in {}), signing with ed25519",
            sealed.display()
        )),
        "{trust:?}"
    );
    // The fake pushed with a key it could read where it was unsealed; nothing is left there.
    let left: Vec<_> = fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("provable-authority-{}-", std::process::id()))
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
    *nix.builds.borrow_mut() = Some({
        let mut again = builds(Some("c0ffee"), vec![entry("app", false)]);
        let cache = again.binary_cache.as_mut().unwrap();
        cache.read_authority = Some("cache-reader".into());
        cache.write_authority = Some("cache-writer".into());
        cache.url = Some("s3://shared?endpoint=http://store.invalid".into());
        again
    });

    // The gate only reads: the reader's route is enough.
    nix.accessed.borrow_mut().clear();
    nix.targets.borrow_mut().insert(
        "main".into(),
        crate::nix::Target {
            builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
            ..Default::default()
        },
    );
    let judged = gate(
        &nix,
        &GateOptions {
            flake: PathBuf::from("."),
            state: state.path().into(),
            target: "main".into(),
            commit: None,
            cache: with(&[&reader]),
            cache_root: PathBuf::from("/nonexistent/provable-cache"),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: true,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(judged.admission.admitted, "{:#?}", judged.admission);
    assert!(
        nix.accessed
            .borrow()
            .iter()
            .all(|(_, as_whom)| as_whom.as_deref() == Some("cache-reader"))
    );
}

/// Real Nix, the property the gate exists for: a check and a build made from uncommitted
/// work count for the commit that holds exactly that work, with nothing run again; a commit
/// that changes what the check reads is refused, naming the file.
#[test]
fn real_nix_gate_admits_a_commit_from_work_done_before_it() {
    use crate::build::{BuildOptions, LockOutcome, build};
    use crate::gate::{GateOptions, gate};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let secret = run_in(repo.path(), "nix", &["key", "generate-secret", "--key-name", "test-1"]);
    let key = state.path().join("signing.key");
    fs::write(&key, &secret).unwrap();
    let public = {
        let mut child = std::process::Command::new("nix")
            .args(["key", "convert-secret-to-public"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), secret.as_bytes()).unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    let system = NixCli.system().unwrap();
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/value.txt"), "42\n").unwrap();
    test_tool_as(repo.path(), "tool");
    fs::write(
        repo.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "is $value 42" ];
      inputs = ./src;
    }};
    provable.binaryCache = {{ url = "file://{cache}"; publicKeys = [ "{public}" ]; signAuthority = "signer"; }};
    provable.builds.{system:?}.greeting = derivation {{
      name = "greeting";
      system = {system:?};
      builder = "builtin:buildenv";
      derivations = [ ];
      manifest = builtins.toFile "manifest" "hello";
    }};
    provable.targets.main = {{
      checks.{system:?} = [ "answer" ];
      builds.{system:?} = [ "greeting" ];
    }};
    # A package named provable, as provable's own flake has: <flake>#provable finds it
    # first, so the targets must be read from the attribute itself.
    packages.{system:?}.provable = builtins.toFile "not-the-attribute" "";
  }};
}}
"#,
            cache = cache.path().display()
        ),
    )
    .unwrap();
    let git = |args: &[&str]| run_in(repo.path(), "git", args);
    let commit = |message: &str| {
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            message,
        ]);
        git(&["rev-parse", "HEAD"]).trim().to_owned()
    };
    git(&["init", "-q"]);
    commit("the flake");

    // Uncommitted work: checked and built before it is committed.
    fs::write(repo.path().join("src/notes.txt"), "draft\n").unwrap();
    git(&["add", "-A"]);
    let checked = check(
        &NixCli,
        &Options {
            flake: repo.path().into(),
            state: state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(states(&checked), [("answer".into(), State::Succeeded)], "{checked:#?}");
    let built = build(
        &NixCli,
        &BuildOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            only: vec![],
            cache: signing(&key),
            roots: None,
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(built.report.all_passed(), "{built:#?}");
    assert!(matches!(built.lock, LockOutcome::NotACommit { .. }));

    // Committed exactly as it was checked: admitted on that evidence, and locked.
    let head = commit("the notes");
    let options = GateOptions {
        flake: repo.path().into(),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let admitted = gate(&NixCli, &options).unwrap();
    assert_eq!(admitted.admission.commit, head);
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    assert!(
        matches!(admitted.locks[0].1, LockOutcome::Written(_)),
        "{:?}",
        admitted.locks
    );

    // A commit that changes what the check reads, never checked: refused, naming the file.
    fs::write(repo.path().join("src/notes.txt"), "final\n").unwrap();
    commit("the final notes");
    let refused = gate(&NixCli, &options).unwrap();
    assert!(!refused.admission.admitted);
    let answer = &refused.admission.requirements[0];
    assert!(
        !answer.met && answer.why.as_deref().unwrap_or("").contains("notes.txt"),
        "{answer:#?}"
    );

    // The earlier commit is still admitted when named.
    let again = gate(
        &NixCli,
        &GateOptions {
            commit: Some(head),
            ..options
        },
    )
    .unwrap();
    assert!(again.admission.admitted, "{:#?}", again.admission);
}

/// Checks that name the same cache slot share its kept folders, so one can build what the
/// next uses; a slot that names no folder, or a check with no cache, is refused.
#[test]
fn checks_naming_one_cache_slot_share_its_folders() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/artifact built"]);
    let use_it = acts(store.path(), "use", &["file $OUT/artifact holds built"]);
    let shared = |name: &str, program: &str, slot: Option<&str>| Spec {
        cache: vec!["OUT".into()],
        cache_slot: slot.map(str::to_owned),
        outputs: None,
        consumes: Default::default(),
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            shared("a_make", &make, Some("work")),
            shared("b_use", &use_it, Some("work")),
        ],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache_root.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(
        states(&report),
        [("a_make".into(), State::Succeeded), ("b_use".into(), State::Succeeded)],
        "{report:#?}"
    );
    let here = PathBuf::from(".").canonicalize().unwrap();
    let work = crate::cache::Slot::folder(&options.cache, "work", None, &here);
    assert!(work.join("cache/OUT/artifact").is_file());

    // Without the shared slot, the second check has its own empty folder and fails.
    *nix.specs.borrow_mut() = vec![shared("c_use", &use_it, None)];
    let alone = check(&nix, &options).unwrap();
    assert_eq!(states(&alone), [("c_use".into(), State::Failed)]);

    // A slot that names no folder, or a check with no cache, is refused before it runs.
    let mut bad = shared("d_bad", &make, Some("../escape"));
    let mut cacheless = shared("e_cacheless", &make, Some("work"));
    cacheless.cache = vec![];
    bad.name = "d_bad".into();
    *nix.specs.borrow_mut() = vec![bad, cacheless];
    let refused = check(&nix, &options).unwrap();
    let codes: Vec<_> = refused
        .outcomes
        .iter()
        .map(|o| o.record.cause.as_ref().unwrap().code.as_str())
        .collect();
    assert_eq!(codes, ["cache_refused", "cache_refused"]);
}

/// The cache folder is kept predictable: a slot unused for a week is removed whatever the
/// folder's size; a slot over its limit is emptied before its next run; each is recorded.
/// With no budget given, the budget is at most 20 GiB and a quarter of the free space.
#[test]
fn unused_slots_expire_and_a_slot_over_its_limit_is_emptied() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let inputs = |n: u32| {
        let dir = store.path().join(format!("src{n}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("a.txt"), n.to_string()).unwrap();
        dir
    };
    // Passes only in an empty kept folder, then fills it.
    let fill = acts(
        store.path(),
        "fill",
        &["file $OUT/artifact absent", "fill $OUT/artifact 100"],
    );
    let cached = |src: &Path| Spec {
        cache: vec!["OUT".into()],
        ..spec("unit", &fill, src)
    };
    let nix = FakeNix::new(store.path(), vec![cached(&inputs(1))]);
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache_root.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    // A slot nobody has used for eight days goes, though the folder is far under budget.
    let old = cache_root.path().join("old-no_shell");
    fs::create_dir_all(old.join("cache")).unwrap();
    fs::write(old.join("lock"), "").unwrap();
    fs::write(old.join("used"), "long ago").unwrap();
    let eight_days = std::time::Duration::from_secs(8 * 24 * 60 * 60);
    File::options()
        .write(true)
        .open(old.join("used"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() - eight_days)
        .unwrap();
    // A slot whose checkout is gone goes at once, however recently it was used: removing a
    // worktree frees its build folder.
    let worktree = tempfile::tempdir().unwrap();
    let orphan = crate::cache::Slot::open(&options.cache, "unit", None, worktree.path())
        .unwrap()
        .dir
        .clone();
    drop(worktree);
    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    let cache = &first.outcomes[0].record.output["cache"];
    assert_eq!(cache["evicted"][0]["reason"], "checkout_gone", "{cache}");
    assert_eq!(cache["evicted"][0]["slot"], orphan.display().to_string().as_str());
    assert_eq!(cache["evicted"][1]["reason"], "unused", "{cache}");
    assert_eq!(cache["evicted"][1]["slot"], old.display().to_string().as_str());
    assert!(!old.exists() && !orphan.exists());
    let budget = cache["budget"].as_u64().unwrap();
    assert!(budget > 0 && budget <= crate::cache::DEFAULT_BUDGET, "{budget}");

    // Within its limit the slot is kept, so the second run finds the artifact and fails.
    *nix.specs.borrow_mut() = vec![cached(&inputs(2))];
    let kept = check(&nix, &options).unwrap();
    assert_eq!(states(&kept), [("unit".into(), State::Failed)]);
    assert!(kept.outcomes[0].record.output["cache"].get("reset").is_none());

    // Over its limit it is emptied first, recorded, and the run starts clean.
    options.cache.slot_limit = 50;
    *nix.specs.borrow_mut() = vec![cached(&inputs(3))];
    let reset = check(&nix, &options).unwrap();
    assert_eq!(states(&reset), [("unit".into(), State::Succeeded)], "{reset:#?}");
    let cache = &reset.outcomes[0].record.output["cache"];
    assert!(cache["reset"]["bytes"].as_u64().unwrap() >= 100, "{cache}");
    assert_eq!(cache["slot_limit"], 50);
}

/// A binary cache and its keys belong to a machine: given for a run, they stand over what the
/// flake declares, or stand in when it declares none. A cache with no key to read it back
/// with is refused.
#[test]
fn a_binary_cache_given_for_a_run_stands_over_the_flakes() {
    use crate::build::{BuildOptions, build};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{CacheOverride, DeclaredCache};
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let declared = DeclaredCache {
        url: Some("file:///declared".into()),
        public_keys: vec!["declared-1:k".into()],
        substituter: None,
        read_authority: None,
        write_authority: None,
        sign_authority: None,
        uncompressed: vec![],
    };
    let given = |url: Option<&str>, keys: &[&str]| CacheOverride {
        url: url.map(str::to_owned),
        public_keys: keys.iter().map(|k| k.to_string()).collect(),
        routes: Default::default(),
    };
    let own = given(None, &[]).apply(Some(declared.clone()), &nix).unwrap().cache;
    assert_eq!(
        (own.url.as_str(), own.public_keys.clone()),
        ("file:///declared", vec!["declared-1:k".to_owned()])
    );
    // A flake may declare only who signs, as `{ publicKeys = [ … ]; }` evaluates: each
    // machine then names its cache, and without one the run says so.
    let signers: DeclaredCache = serde_json::from_str(r#"{ "publicKeys": ["declared-1:k"] }"#).unwrap();
    let named = given(Some("file:///mine"), &[])
        .apply(Some(signers.clone()), &nix)
        .unwrap()
        .cache;
    assert_eq!(
        (named.url.as_str(), named.public_keys.clone()),
        ("file:///mine", vec!["declared-1:k".to_owned()])
    );
    assert!(
        given(None, &[])
            .apply(Some(signers), &nix)
            .unwrap_err()
            .contains("--binary-cache")
    );
    let mine = given(Some("file:///mine"), &[])
        .apply(Some(declared.clone()), &nix)
        .unwrap()
        .cache;
    assert_eq!(
        (mine.url.as_str(), mine.public_keys.clone()),
        ("file:///mine", vec!["declared-1:k".to_owned()])
    );
    let keyed = given(Some("file:///mine"), &["mine-1:k"])
        .apply(Some(declared), &nix)
        .unwrap()
        .cache;
    assert_eq!(keyed.public_keys, ["mine-1:k"]);
    assert!(
        given(Some("file:///mine"), &[])
            .apply(None, &nix)
            .unwrap_err()
            .contains("--public-key")
    );
    assert!(
        given(None, &[])
            .apply(None, &nix)
            .unwrap_err()
            .contains("--binary-cache")
    );

    // A cache URL may carry a signing key, as Nix store URLs do: provable finds it there to
    // refuse it, since a key that signs is had by name.
    assert_eq!(
        crate::nix::split_cache_url("file:///c?compression=zstd&secret-key=/k/one.sec"),
        (
            "file:///c?compression=zstd".to_owned(),
            Some(PathBuf::from("/k/one.sec"))
        )
    );
    assert_eq!(crate::nix::split_cache_url("file:///c"), ("file:///c".to_owned(), None));
    let keys = tempfile::tempdir().unwrap();
    let secret = keys.path().join("one.sec");
    fs::write(&secret, "one-1:secret").unwrap();
    let carried = given(
        Some(&format!("file:///mine?secret-key={}", secret.display())),
        &["one-1:public"],
    )
    .apply(None, &nix)
    .unwrap_err();
    assert!(
        carried.contains("names a secret key") && carried.contains("--authority NAME=FILE"),
        "{carried}"
    );

    // A flake that declares no cache builds and gates with one given for the run.
    let state = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "mine-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    // The flake says who signs, and no more: where the cache is belongs to the machine.
    let mut undeclared = builds(Some("c0ffee"), vec![entry("app", false)]);
    if let Some(declared) = undeclared.binary_cache.as_mut() {
        declared.url = None;
        declared.public_keys.clear();
    }
    *nix.builds.borrow_mut() = Some(undeclared);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: Default::default(),
        builds: [("test-system".to_owned(), vec!["app".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: None,
        of: Default::default(),
    };
    assert!(build(&nix, &options).unwrap_err().contains("--binary-cache"));
    options.cache = crate::nix::CacheOverride {
        routes: signing(&key).routes,
        ..given(Some("file:///mine"), &["mine-1:k"])
    };
    let built = build(&nix, &options).unwrap();
    assert!(built.report.all_passed(), "{built:#?}");
    assert_eq!(built.report.outcomes[0].record.output["binary_cache"], "file:///mine");
    let mut judged = GateOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let refused = gate(&nix, &judged).unwrap();
    assert!(!refused.admission.admitted);
    assert!(
        refused.admission.requirements[0]
            .why
            .as_deref()
            .unwrap()
            .contains("--binary-cache")
    );
    judged.cache = given(Some("file:///mine"), &["mine-1:k"]);
    assert!(gate(&nix, &judged).unwrap().admission.admitted);

    // A flake that says only who signs and which key reads back, and a machine that gives
    // the cache for the run and has the signing key by name: built, signed and recorded.
    *nix.builds.borrow_mut() = Some({
        let mut b = builds(Some("c0ffee"), vec![entry("fresh", false)]);
        if let Some(declared) = b.binary_cache.as_mut() {
            declared.url = None;
        }
        b
    });
    options.cache = crate::nix::CacheOverride {
        url: Some("file:///mine".into()),
        ..signing(&secret)
    };
    let signed = build(&nix, &options).unwrap();
    assert!(signed.report.all_passed(), "{signed:#?}");
    assert_eq!(signed.report.outcomes[0].record.output["binary_cache"], "file:///mine");
    assert!(nix.pushed.borrow().contains(&"/nix/store/fresh".to_owned()));
}

/// Real Nix: a Cargo workspace's test binary is of its source alone, not of how it was built
/// before or where. A comment reworded since the last build compiles the same binary, so its
/// tests are not run again; and a second checkout of the same source, built in a slot of its
/// own, makes the same binary and so gives its tests the same keys.
#[test]
fn real_nix_a_cargo_test_binary_is_of_its_source_alone() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let lib_rs = |said: &str| {
        format!(
            "/// {said}\npub fn answer() -> u32 {{\n    positive(42)\n}}\n\n\
             include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n\n\
             #[test]\nfn it_answers() {{\n    assert_eq!(answer(), 42);\n}}\n"
        )
    };
    // A project at `dir`: the crate, and the data its tests read apart from it, so that a
    // change to the crate alone keys its tests by the binary only. Part of the crate is
    // written by its build script into the target folder, in the slot, and rustc is given
    // that file by its whole path: its panic's location is in the binary.
    let project = |dir: &Path| {
        let krate = dir.join("crate");
        fs::create_dir_all(krate.join("src")).unwrap();
        let manifest = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        fs::write(krate.join("Cargo.toml"), manifest).unwrap();
        fs::write(
            krate.join("build.rs"),
            "fn main() {\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(\n        \
             format!(\"{out}/made.rs\"),\n        \
             \"pub fn positive(n: u32) -> u32 { assert!(n > 0, \\\"not positive\\\"); n }\\n\",\n    )\n    \
             .unwrap();\n}\n",
        )
        .unwrap();
        fs::write(
            krate.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(krate.join("src/lib.rs"), lib_rs("The answer.")).unwrap();
        fs::create_dir(dir.join("data")).unwrap();
        fs::write(dir.join("data/Cargo.toml"), manifest).unwrap();
        fs::write(
            dir.join("flake.nix"),
            format!(
                r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
        data = ./data;
      }};
    }};
}}
"#,
                nixpkgs_input = nixpkgs_input(dir),
                helpers = helpers.display(),
                crates = crates.display()
            ),
        )
        .unwrap();
        run_in(dir, "nix", &["flake", "lock"]);
    };
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (state_one, state_two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let options = |flake: &Path, state: &Path| Options {
        flake: flake.into(),
        state: state.into(),
        only: vec!["compile".into(), "tests".into()],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let step = |report: &crate::check::Report, name: &str| {
        report
            .outcomes
            .iter()
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("no {name}: {report:#?}"))
            .record
            .clone()
    };
    project(one.path());
    let first = check(&NixCli, &options(one.path(), state_one.path())).unwrap();
    assert!(first.all_passed(), "{first:#?}");
    let tests = step(&first, "tests.sample");
    assert_eq!(tests.state, State::Succeeded);

    // The comment reworded: compiled again, in the same slot, to the same binary.
    fs::write(one.path().join("crate/src/lib.rs"), lib_rs("The answer, said again.")).unwrap();
    let reworded = check(&NixCli, &options(one.path(), state_one.path())).unwrap();
    assert_eq!(step(&reworded, "compile").state, State::Succeeded, "{reworded:#?}");
    let again = step(&reworded, "tests.sample");
    assert_eq!(again.state, State::Reused, "{reworded:#?}");
    assert_eq!(again.key, tests.key);

    // Another checkout of the first source, in a slot of its own: the same keys.
    project(two.path());
    let elsewhere = check(&NixCli, &options(two.path(), state_two.path())).unwrap();
    assert!(elsewhere.all_passed(), "{elsewhere:#?}");
    let slots = fs::read_dir(cache.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("workspace-")
        })
        .count();
    assert_eq!(slots, 2);
    assert_eq!(step(&elsewhere, "tests.sample").key, tests.key, "{elsewhere:#?}");
}

/// Real Nix, provable used by another project: a tiny Rust crate's flake takes provable's
/// Nix helpers as an input and declares its checks with `lib.cargo`; provable compiles and
/// tests it, the tests finding what the compile built. `lib.check` refuses a misspelt
/// attribute that provable itself would read past.
#[test]
fn real_nix_another_project_declares_its_checks_with_provables_lib() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let krate = project.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("src/lib.rs"),
        "pub fn answer() -> u32 {\n    42\n}\n\n#[test]\nfn it_answers() {\n    assert_eq!(answer(), 42);\n}\n\n#[test]\nfn it_is_even() {\n    assert_eq!(answer() % 2, 0);\n}\n\n#[test]\nfn slow_it_is_positive() {\n    assert!(answer() > 0);\n}\n\n#[test]\nfn noted_it_reads_its_note() {\n    let folder = std::env::var(\"CARGO_MANIFEST_DIR\").unwrap();\n    let note = std::fs::read_to_string(format!(\"{folder}/note.txt\")).unwrap();\n    assert_eq!(note, \"kept apart\\n\");\n}\n",
    )
    .unwrap();
    // What one family of tests reads when it runs, and the others do not: a folder laid
    // out as the workspace is, with the note its test reads, which the crate does not hold.
    let noted = project.path().join("noted");
    fs::create_dir(&noted).unwrap();
    fs::copy(krate.join("Cargo.toml"), noted.join("Cargo.toml")).unwrap();
    fs::write(noted.join("note.txt"), "kept apart\n").unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
        apart.slow = {{ filter = "test(/slow_/)"; gpu = true; }};
        apart.noted = {{ filter = "test(/noted_/)"; data = ./noted; }};
      }};
      misspelt = plib.check {{ command = [ "true" ]; inputs = ./crate; timout = 5; }};
    }};
}}
"#,
            helpers = helpers.display(),
            crates = crates.display()
        ),
    )
    .unwrap();
    run_in(project.path(), "nix", &["flake", "lock"]);

    let mut options = Options {
        flake: project.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&NixCli, &options).unwrap();
    let mut ended = states(&report);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [
            ("clippy".into(), State::Succeeded),
            ("compile".into(), State::Succeeded),
            ("fmt".into(), State::Succeeded),
            ("tests-noted.sample".into(), State::Succeeded),
            ("tests-slow.sample".into(), State::Succeeded),
            ("tests.sample".into(), State::Succeeded)
        ],
        "{report:#?}"
    );
    // The tests set apart (`apart`) ran in a check of their own, and nowhere else.
    let apart = |family: &str| -> Vec<String> {
        fs::read_to_string(report.run_dir.join(format!("events/{family}.sample.jsonl")))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|sent| sent["event"]["kind"] == "test")
            .map(|sent| {
                format!(
                    "{} {}",
                    sent["event"]["name"].as_str().unwrap(),
                    sent["event"]["outcome"]
                )
            })
            .collect()
    };
    let slow = apart("tests-slow");
    assert!(
        slow.len() == 1 && slow[0].ends_with("slow_it_is_positive \"passed\""),
        "{slow:?}"
    );
    // A family given its own `data` ran in a copy of that and not of the workspace's: its
    // test read the note only that folder holds, and the step's inputs are that folder.
    let noted_family = apart("tests-noted");
    assert!(
        noted_family.len() == 1 && noted_family[0].ends_with("noted_it_reads_its_note \"passed\""),
        "{noted_family:?}"
    );
    let spec_inputs = |name: &str| -> String {
        NixCli
            .checks(project.path(), &system)
            .unwrap()
            .into_iter()
            .find(|spec| spec.name == name)
            .unwrap()
            .inputs
    };
    assert!(Path::new(&spec_inputs("tests-noted")).join("note.txt").is_file());
    assert!(!Path::new(&spec_inputs("tests")).join("note.txt").exists());
    assert_ne!(spec_inputs("tests-noted"), spec_inputs("tests-slow"));
    // A family that says it uses the graphics processor declares it, and no other does.
    let declares_gpu: Vec<String> = NixCli
        .checks(project.path(), &system)
        .unwrap()
        .into_iter()
        .filter(|spec| spec.gpu)
        .map(|spec| spec.name)
        .collect();
    assert_eq!(declares_gpu, ["tests-slow"]);
    // One slot, shared by clippy and compile; the tests ran the binary compile made.
    let slots: Vec<_> = fs::read_dir(cache.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("workspace-"))
        .collect();
    assert_eq!(slots.len(), 1, "{slots:?}");
    let log = fs::read_to_string(report.run_dir.join("logs/tests.sample.log")).unwrap();
    assert!(log.contains("it_answers"), "{log}");
    // Each test's end is an event, named as nextest names it.
    let ended = |run: &Path| -> Vec<String> {
        fs::read_to_string(run.join("events/tests.sample.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|sent| sent["event"]["kind"] == "test")
            .map(|sent| sent["event"]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let names = ended(&report.run_dir);
    assert_eq!(names.len(), 2, "{names:?}");
    // Told to run one of them (`selectTests`), it runs that one alone, under a key of its own.
    let one = names.iter().find(|n| n.ends_with("it_answers")).unwrap().clone();
    options.select = [("tests.sample".to_owned(), vec![one.clone()])].into();
    options.only = vec!["tests.sample".into()];
    let selected = check(&NixCli, &options).unwrap();
    let step = selected.outcomes.iter().find(|o| o.name == "tests.sample").unwrap();
    assert_eq!(step.record.state, State::Succeeded, "{selected:#?}");
    assert_eq!(step.record.output["selected"], serde_json::json!([one.clone()]));
    assert_eq!(ended(&selected.run_dir), [one]);

    let misspelt = std::process::Command::new("nix")
        .args([
            "eval",
            "--raw",
            &format!("{}#misspelt.command", project.path().display()),
        ])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&misspelt.stderr);
    assert!(
        !misspelt.status.success() && error.contains("unknown attribute timout"),
        "{error}"
    );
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

/// Real Nix: a project made from provable's cargo template is checked, committed and admitted
/// by the gate from its first commit. Its `provable` input is a local stand-in for a published
/// provable: the real Nix helpers and a placeholder package, which the checks never build.
#[test]
fn real_nix_a_project_from_the_template_is_checked_and_admitted() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let repository =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
            .join("../..")
            .canonicalize()
            .unwrap();
    let system = NixCli.system().unwrap();

    let stand_in = tempfile::tempdir().unwrap();
    fs::create_dir(stand_in.path().join("nix")).unwrap();
    fs::copy(repository.join("nix/lib.nix"), stand_in.path().join("nix/lib.nix")).unwrap();
    let nixpkgs_input = nixpkgs_input(stand_in.path());
    fs::write(
        stand_in.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  outputs = {{ self, nixpkgs }}: {{
    lib = import ./nix/lib.nix {{ lib = nixpkgs.lib; }};
    packages.{system:?}.provable = builtins.derivation {{
      name = "provable-stand-in"; system = {system:?}; builder = "builtin:buildenv";
      derivations = [ ]; manifest = builtins.toFile "manifest" "";
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    run_in(stand_in.path(), "nix", &["flake", "lock"]);

    let project = tempfile::tempdir().unwrap();
    copy_tree(&repository.join("templates/cargo"), project.path());
    let flake = fs::read_to_string(project.path().join("flake.nix")).unwrap();
    let flake = flake
        .replace(
            r#"provable.url = "github:breathe/provable";"#,
            &format!(r#"provable.url = "path:{}";"#, stand_in.path().display()),
        )
        .replace("mainSystems = systems;", &format!("mainSystems = [ {system:?} ];"));
    fs::write(project.path().join("flake.nix"), flake).unwrap();
    let hook = fs::read_to_string(project.path().join(".claude/settings.json")).unwrap();
    assert!(hook.contains("provable#provable -- shell-env"), "{hook}");

    let git = |args: &[&str]| run_in(project.path(), "git", args);
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    run_in(
        project.path(),
        "nix",
        &[
            "flake",
            "lock",
            "--override-input",
            "nixpkgs",
            &format!("path:{nixpkgs}"),
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let checked = check(
        &NixCli,
        &Options {
            flake: project.path().into(),
            state: state.path().into(),
            only: vec![],
            cache: CacheConfig {
                root: cache.path().into(),
                budget: None,
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(
        states(&checked),
        [
            ("clippy".into(), State::Succeeded),
            ("compile".into(), State::Succeeded),
            ("fmt".into(), State::Succeeded),
            ("tests.example".into(), State::Succeeded)
        ],
        "{checked:#?}"
    );
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "from the template",
    ]);
    let gated = crate::gate::gate(
        &NixCli,
        &crate::gate::GateOptions {
            flake: project.path().into(),
            state: state.path().into(),
            target: "main".into(),
            commit: None,
            cache: Default::default(),
            cache_root: PathBuf::from("/nonexistent/provable-cache"),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: true,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(gated.admission.admitted, "{:#?}", gated.admission);
}

/// Nix's machine-readable build log gives what was built and on which machine, what was
/// fetched and from where, and the error messages; other lines are kept as messages.
#[test]
fn nix_build_logs_name_the_machine_that_built() {
    let stderr = concat!(
        r#"@nix {"action":"start","id":1,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/a-x.drv","",1,1]}"#,
        "\n",
        r#"@nix {"action":"start","id":2,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/b-y.drv","ssh-ng://builder",1,1]}"#,
        "\n",
        r#"@nix {"action":"start","id":3,"level":4,"parent":0,"text":"copying","type":108,"fields":["/nix/store/c-z","https://cache.example"]}"#,
        "\n",
        r#"@nix {"action":"msg","level":0,"msg":"error: builder failed"}"#,
        "\n",
        r#"@nix {"action":"msg","level":3,"msg":"chatter"}"#,
        "\nwarning: plain text\n"
    );
    let (log, messages) = crate::nix::parse_build_log(stderr);
    assert_eq!(
        log.built,
        [
            crate::nix::Built {
                drv: "/nix/store/a-x.drv".into(),
                machine: None
            },
            crate::nix::Built {
                drv: "/nix/store/b-y.drv".into(),
                machine: Some("ssh-ng://builder".into())
            },
        ]
    );
    assert_eq!(
        log.substituted,
        [crate::nix::Substituted {
            path: "/nix/store/c-z".into(),
            from: "https://cache.example".into()
        }]
    );
    assert_eq!(messages, ["error: builder failed", "warning: plain text"]);
}

/// The newest lock's outputs are held from garbage collection, one root folder per flake and
/// system: a later commit's lock replaces the earlier one's links; no lock, no hold.
#[test]
fn the_newest_locks_outputs_are_held() {
    use crate::build::{BuildOptions, build};
    let state = tempfile::tempdir().unwrap();
    let cache_root = tempfile::tempdir().unwrap();
    let key = state.path().join("signing.key");
    fs::write(&key, "test-1:secret").unwrap();
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let mut options = BuildOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: signing(&key),
        roots: Some(cache_root.path().into()),
        of: Default::default(),
    };
    let dir = crate::roots::lock_root(
        cache_root.path(),
        &PathBuf::from(".").canonicalize().unwrap(),
        "test-system",
    );
    let links = || {
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("lock-"))
            .collect();
        names.sort();
        names
    };

    *nix.builds.borrow_mut() = Some(builds(Some("c0ffee"), vec![entry("app", false), entry("lib", false)]));
    let first = build(&nix, &options).unwrap();
    assert_eq!(first.held.as_ref().unwrap().as_ref().unwrap(), &dir);
    assert_eq!(links(), ["lock-c0ffee", "lock-c0ffee-1"]);
    assert_eq!(
        fs::read_link(dir.join("lock-c0ffee")).unwrap(),
        PathBuf::from("/nix/store/app")
    );

    *nix.builds.borrow_mut() = Some(builds(Some("beef"), vec![entry("app2", false)]));
    let second = build(&nix, &options).unwrap();
    assert!(second.held.unwrap().is_ok());
    assert_eq!(links(), ["lock-beef"]);

    // Uncommitted work writes no lock, so holds nothing new.
    *nix.builds.borrow_mut() = Some(builds(None, vec![entry("app3", false)]));
    assert!(build(&nix, &options).unwrap().held.is_none());
    assert_eq!(links(), ["lock-beef"]);
    options.roots = None;
    *nix.builds.borrow_mut() = Some(builds(Some("cafe"), vec![entry("app4", false)]));
    assert!(build(&nix, &options).unwrap().held.is_none());
}

/// Run ids are unique within a process, however fast runs follow each other.
#[test]
fn run_ids_are_unique_within_a_process() {
    let now = std::time::SystemTime::now();
    let ids: Vec<String> = (0..20).map(|_| crate::check::run_id(now)).collect();
    let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
    assert!(ids.windows(2).all(|w| w[0] < w[1]), "{ids:?}");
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

/// A check that declares `outputs` fills an empty folder; a pass adds it to the store by its
/// content, holds it by a root of its own and names it. A hit holds the outputs again. They
/// are released and deleted after 7 days unused, or as soon as the check makes others, and
/// are made again only when asked for.
#[test]
fn a_checks_latest_outputs_are_held_and_the_ones_it_lets_go_are_deleted() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    // Everything a collection takes and the next run needs is made again, the same.
    let sources = || {
        let _ = fs::create_dir(&src);
        fs::write(src.join("a.txt"), "one\n").unwrap();
        // `same` makes the same outputs every time; `stamp` names its scratch folder in
        // them, which no two runs share.
        let same = acts(
            store.path(),
            "same",
            &[
                "file $OUT exists",
                "is $OUT $HOME/outputs",
                "take line a.txt",
                "write $OUT/copy.txt $line",
            ],
        );
        let stamp = acts(
            store.path(),
            "stamp",
            &["write $OUT/fixed.txt fixed", "write $OUT/where.txt $HOME"],
        );
        let producing = |name: &str, program: &str| Spec {
            outputs: Some("OUT".into()),
            ..spec(name, program, &src)
        };
        vec![producing("same", &same), producing("stamp", &stamp)]
    };
    let nix = FakeNix::new(store.path(), sources());
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let outputs = |report: &crate::check::Report, index: usize| report.outcomes[index].record.output["outputs"].clone();
    let path = |report: &crate::check::Report, index: usize| {
        PathBuf::from(
            outputs(report, index)["path"]
                .as_str()
                .expect("the step names its outputs"),
        )
    };

    // A pass: the folder is in the store under the check's name, held, and named by the
    // step and by the pass, with its manifest.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{first:#?}"
    );
    let made = path(&first, 0);
    assert!(made.starts_with(store.path()) && made.to_str().unwrap().ends_with("-same-outputs"));
    assert_eq!(fs::read_to_string(made.join("copy.txt")).unwrap(), "one\n");
    assert!(phase_names(&first.outcomes[0].record).contains(&"outputs".to_owned()));
    let key = first.outcomes[0].record.key.clone().unwrap();
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let root = crate::roots::outputs_root(cache.path(), &flake, "same");
    assert_eq!(outputs(&first, 0)["root"], root.display().to_string().as_str());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), made);
    let stored_pass = |key: &str| -> serde_json::Value {
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key}.json"))).unwrap()).unwrap()
    };
    let pass = stored_pass(&key);
    assert_eq!(pass["schema"], "provable.pass.v11");
    assert_eq!(pass["key_inputs"]["outputs"], "OUT");
    assert_eq!(pass["outputs"]["path"], made.to_str().unwrap());
    let manifest = fs::read_to_string(state.path().join(pass["outputs"]["manifest"].as_str().unwrap())).unwrap();
    assert!(manifest.contains("copy.txt"), "{manifest}");
    assert_eq!(pass["outputs"]["manifest"], outputs(&first, 0)["manifest"]);
    // The scratch folder, which held the outputs folder, is gone: the store has them.
    let scratch = PathBuf::from(&first.outcomes[0].record.processes[0].directory);
    assert!(!scratch.parent().unwrap().exists());

    // A collection leaves held outputs alone. A hit names the same outputs and marks them
    // used, without running anything.
    let stamped = path(&first, 1);
    let removed = collect(store.path(), cache.path());
    assert!(made.exists() && stamped.exists(), "{removed:?}");
    assert!(removed.contains(&"src".to_owned()), "{removed:?}");
    *nix.specs.borrow_mut() = sources();
    aged(&root, std::time::Duration::from_secs(6 * 24 * 60 * 60));
    let reused = check(&nix, &options).unwrap();
    assert_eq!(
        states(&reused),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{reused:#?}"
    );
    assert_eq!(path(&reused, 0), made);
    let since_use = fs::metadata(root.join("used"))
        .unwrap()
        .modified()
        .unwrap()
        .elapsed()
        .unwrap();
    assert!(since_use < std::time::Duration::from_secs(60), "{since_use:?}");

    // Unused for more than 7 days, the outputs are released and deleted from the store,
    // named by the step that let them go; a check's own root, unused as long, is not. The
    // passes stand without them: nothing consumes these outputs, so nothing makes them again.
    let week = crate::roots::OUTPUTS_TTL + std::time::Duration::from_secs(60);
    let check_root = crate::roots::check_root(cache.path(), &flake, "stamp");
    let stamp_root = crate::roots::outputs_root(cache.path(), &flake, "stamp");
    aged(&root, week);
    aged(&stamp_root, week);
    aged(&check_root, week);
    let released = check(&nix, &options).unwrap();
    assert_eq!(
        states(&released),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{released:#?}"
    );
    let expired = released.outcomes[0].record.output["roots"]["expired"].clone();
    assert_eq!(expired.as_array().unwrap().len(), 2, "{expired}");
    assert_eq!(expired[0]["root"], root.display().to_string().as_str());
    assert_eq!(expired[0]["unused_days"], 7);
    assert_eq!(
        expired[0]["released"],
        serde_json::json!({ "path": made.to_str().unwrap(), "deleted": true })
    );
    assert!(check_root.exists() && !root.exists());
    assert!(!made.exists() && !stamped.exists());
    assert_eq!(
        outputs(&released, 0),
        serde_json::json!({ "path": made.to_str().unwrap(), "manifest": pass["outputs"]["manifest"], "held": false })
    );

    // Named on the command line, a check makes the outputs of its pass again, and says why.
    // The same bytes give the same path, held again.
    let stamp_key = first.outcomes[1].record.key.clone().unwrap();
    let named = Options {
        only: vec!["same".into(), "stamp".into()],
        cache: options.cache.clone(),
        flake: options.flake.clone(),
        state: options.state.clone(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let remade = check(&nix, &named).unwrap();
    assert_eq!(
        states(&remade),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{remade:#?}"
    );
    let same = &remade.outcomes[0].record;
    assert_eq!(same.key.as_deref(), Some(key.as_str()));
    assert_eq!(same.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(
        same.output["reuse_summary"],
        format!(
            "ran: the outputs of its pass are needed and are no longer in the store ({})",
            made.display()
        )
        .as_str()
    );
    assert_eq!(path(&remade, 0), made);
    assert!(made.join("copy.txt").exists() && same.output["outputs"].get("differs_from_pass").is_none());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), made);

    // Outputs that are not the same when made again: the step holds what it made and says
    // how it differs from what the pass names, file by file. The pass is kept as it was.
    let differs = outputs(&remade, 1)["differs_from_pass"].clone();
    assert_ne!(path(&remade, 1), stamped);
    assert!(path(&remade, 1).join("where.txt").exists());
    assert_eq!(differs["path"], stamped.to_str().unwrap());
    assert_eq!(differs["pass"], format!("verdicts/{stamp_key}.json").as_str());
    assert_eq!(
        differs["files"]["changed"],
        serde_json::json!(["where.txt"]),
        "{differs}"
    );
    assert_eq!(stored_pass(&stamp_key)["outputs"]["path"], stamped.to_str().unwrap());
    assert_eq!(fs::read_link(stamp_root.join("outputs")).unwrap(), path(&remade, 1));

    // The pass is not rewritten, so what its outputs are from now on is recorded beside
    // it. A later run reuses the pass with the outputs made again, which the store has:
    // a pass whose first outputs are gone is not left naming them for good.
    let now_named = path(&remade, 1);
    assert_eq!(outputs(&remade, 1)["remade"]["earlier"], stamped.to_str().unwrap());
    assert_eq!(
        outputs(&remade, 1)["remade"]["record"],
        format!("remade/{stamp_key}/{}.json", remade.run).as_str()
    );
    let after = check(&nix, &options).unwrap();
    assert_eq!(
        states(&after),
        [("same".into(), State::Reused), ("stamp".into(), State::Reused)],
        "{after:#?}"
    );
    assert_eq!(path(&after, 1), now_named);
    assert!(outputs(&after, 1).get("held").is_none() && now_named.exists());

    // A recheck tries a pass again and leaves its outputs as they are: a check whose
    // outputs do not repeat passes again, what it made instead is named, and the count
    // says so. The outputs the pass names are still held.
    let again = check(
        &nix,
        &Options {
            only: vec![],
            cache: options.cache.clone(),
            flake: options.flake.clone(),
            state: options.state.clone(),
            interrupted: Default::default(),
            recheck: true,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(
        states(&again),
        [("same".into(), State::Succeeded), ("stamp".into(), State::Succeeded)],
        "{again:#?}"
    );
    assert!(outputs(&again, 0).get("made_again").is_none());
    assert_eq!(again.outcomes[0].record.output["recheck"]["agreed"], true);
    assert_eq!(path(&again, 1), now_named);
    let instead = outputs(&again, 1)["made_again"].clone();
    assert_eq!(instead["path"], now_named.to_str().unwrap());
    assert_eq!(
        instead["files"]["changed"],
        serde_json::json!(["where.txt"]),
        "{instead}"
    );
    assert_eq!(fs::read_link(stamp_root.join("outputs")).unwrap(), now_named);
    assert!(now_named.join("where.txt").exists());
    let (this_run, _) = again.rechecked.unwrap();
    assert_eq!(
        (this_run.rechecked, this_run.contradicted, this_run.outputs_differed),
        (2, 0, 1)
    );
    assert_eq!(path(&check(&nix, &options).unwrap(), 1), now_named);

    // A check holds its latest outputs only: when it makes others, the ones it held are
    // let go and deleted at once, named by the step.
    let other = store.path().join("src2");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a.txt"), "two\n").unwrap();
    let mut moved = sources();
    moved[0].inputs = other.to_str().unwrap().into();
    *nix.specs.borrow_mut() = moved;
    let replaced = check(&nix, &options).unwrap();
    assert_eq!(states(&replaced)[0], ("same".into(), State::Succeeded));
    let latest = path(&replaced, 0);
    assert_ne!(latest, made);
    assert_eq!(
        outputs(&replaced, 0)["released"],
        serde_json::json!({ "path": made.to_str().unwrap(), "deleted": true })
    );
    assert!(!made.exists() && latest.exists());
    assert_eq!(fs::read_link(root.join("outputs")).unwrap(), latest);
    assert!(nix.deleted.borrow().contains(&made.to_str().unwrap().to_owned()));

    // Back at the earlier source, whose pass names outputs that are gone: the pass stands,
    // and the outputs held stay the latest made.
    *nix.specs.borrow_mut() = sources();
    let back = check(&nix, &options).unwrap();
    assert_eq!(states(&back)[0], ("same".into(), State::Reused));
    assert_eq!(outputs(&back, 0)["held"], false);
    assert!(latest.exists());
}

/// Outputs that cannot be stored and held make no pass, and say why: a folder the command
/// removed, a root that cannot be made, a variable provable sets itself or keeps as a cache.
/// A failed check adds nothing to the store. `provable run` gives the same empty folder.
#[test]
fn outputs_that_cannot_be_stored_and_held_make_no_pass() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let producing = |name: &str, steps: &[&str], variable: &str| Spec {
        outputs: Some(variable.into()),
        ..spec(name, &acts(store.path(), name, steps), &src)
    };
    let specs = vec![
        producing("a_removed", &["remove-folder $OUT"], "OUT"),
        producing("b_failed", &["write $OUT/half.txt half", "exit 1"], "OUT"),
        producing("c_home", &[], "HOME"),
        Spec {
            cache: vec!["KEPT".into()],
            ..producing("d_cache", &[], "KEPT")
        },
        producing("e_good", &["write $OUT/ok.txt ok"], "OUT"),
    ];
    let nix = FakeNix::new(store.path(), specs);
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let in_store = || {
        let mut names: Vec<_> = fs::read_dir(store.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with("-outputs"))
            .collect();
        names.sort();
        names
    };

    let report = check(&nix, &options).unwrap();
    let causes: Vec<_> = report
        .outcomes
        .iter()
        .map(|o| o.record.cause.as_ref().map(|c| c.code.as_str()))
        .collect();
    assert_eq!(
        causes,
        [
            Some("outputs_missing"),
            Some("check_failed"),
            Some("outputs_refused"),
            Some("outputs_refused"),
            None
        ],
        "{report:#?}"
    );
    // The command passed, so only the cause says what is wrong and where to look.
    let removed = report.outcomes[0].record.cause.as_ref().unwrap();
    assert!(removed.summary.contains("left no folder at"), "{removed:?}");
    assert!(Path::new(removed.details["scratch"].as_str().unwrap()).is_dir());
    assert!(
        !state
            .path()
            .join(format!(
                "verdicts/{}.json",
                report.outcomes[0].record.key.as_ref().unwrap()
            ))
            .exists()
    );
    // Only the passing check's outputs reached the store.
    assert_eq!(in_store().len(), 1, "{:?}", in_store());
    assert!(in_store()[0].ends_with("-e_good-outputs"));

    // A root that cannot be made: the check ran and passed, and still has no pass.
    options.cache.root = PathBuf::from("/nonexistent/provable-cache");
    options.only = vec!["e_good".into()];
    options.state = tempfile::tempdir().unwrap().keep();
    let unrooted = check(&nix, &options).unwrap();
    let record = &unrooted.outcomes[0].record;
    let cause = record.cause.as_ref().unwrap();
    assert_eq!((record.state, cause.code.as_str()), (State::Failed, "outputs_unrooted"));
    assert!(
        cause.summary.contains(
            "could not be held from garbage collection under /nonexistent/provable-cache/roots/outputs-e_good-"
        ),
        "{cause:?}"
    );
    assert!(
        !options
            .state
            .join(format!("verdicts/{}.json", record.key.as_ref().unwrap()))
            .exists()
    );

    // `provable run` sets the same variable to an empty folder in the scratch it keeps.
    let prepared = prepare_run(
        &nix,
        &RunOptions {
            flake: PathBuf::from("."),
            check: "e_good".into(),
            command: vec![],
            state: state.path().into(),
            cache: CacheConfig {
                root: cache.path().into(),
                budget: Some(1 << 30),
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
        },
    )
    .unwrap();
    let folder = prepared.outputs.clone().unwrap();
    assert_eq!(prepared.environment["OUT"], folder.to_str().unwrap());
    assert_eq!(folder, prepared.scratch.join("outputs"));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    assert!(start(&prepared).unwrap().success());
    assert!(folder.join("ok.txt").exists());
    assert_eq!(in_store().len(), 1, "run adds nothing to the store");
    fs::remove_dir_all(prepared.scratch.parent().unwrap()).unwrap();
}

/// Real Nix: a flake check's outputs are added to the store by content, held by a root Nix
/// reports and reused; outputs the check lets go are deleted from the store, and made again,
/// at the same path, when the check is named.
#[test]
fn real_nix_stores_holds_and_remakes_a_checks_outputs() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    // Unique to this run, so the outputs are in no store before it.
    let value = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?}.answer = {{
      command = [ ./tool "--steps" "take value value.txt" "write $OUT/value.txt $value" "fill $OUT/empty 0" ];
      inputs = ./src;
      outputs = "OUT";
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(states(&first), [("answer".into(), State::Succeeded)], "{first:#?}");
    let made = first.outcomes[0].record.output["outputs"].clone();
    let path = PathBuf::from(made["path"].as_str().unwrap());
    assert!(path.starts_with("/nix/store") && path.to_str().unwrap().ends_with("-answer-outputs"));
    assert_eq!(
        fs::read_to_string(path.join("value.txt")).unwrap(),
        format!("{value}\n")
    );
    let root = PathBuf::from(made["root"].as_str().unwrap());
    let link = format!("{}/outputs -> ", root.file_name().unwrap().to_str().unwrap());
    assert!(gc_roots(&path).contains(&link), "{}", gc_roots(&path));

    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second), [("answer".into(), State::Reused)], "{second:#?}");
    assert_eq!(second.outcomes[0].record.output["outputs"]["path"], made["path"]);

    // Nix refuses to delete outputs a root holds.
    assert_eq!(NixCli.delete(path.to_str().unwrap()), Ok(false));
    assert!(path.exists());

    // Other outputs: the root holds them, and the earlier ones are deleted from the store.
    fs::write(flake.path().join("src/value.txt"), format!("{value} again\n")).unwrap();
    let third = check(&NixCli, &options).unwrap();
    assert_eq!(states(&third), [("answer".into(), State::Succeeded)], "{third:#?}");
    let latest = third.outcomes[0].record.output["outputs"].clone();
    assert_ne!(latest["path"], made["path"]);
    assert_eq!(
        latest["released"],
        serde_json::json!({ "path": made["path"], "deleted": true })
    );
    assert!(!path.exists());

    // Back at the earlier source: its pass stands though its outputs are gone, and the
    // latest outputs stay held.
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    let fourth = check(&NixCli, &options).unwrap();
    assert_eq!(states(&fourth), [("answer".into(), State::Reused)], "{fourth:#?}");
    assert_eq!(
        fourth.outcomes[0].record.output["outputs"],
        serde_json::json!({ "path": made["path"], "manifest": made["manifest"], "held": false })
    );
    assert!(Path::new(latest["path"].as_str().unwrap()).exists());

    // Named, it makes them again, at the same path.
    let named = Options {
        only: vec!["answer".into()],
        flake: options.flake.clone(),
        state: options.state.clone(),
        cache: options.cache.clone(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let fifth = check(&NixCli, &named).unwrap();
    assert_eq!(states(&fifth), [("answer".into(), State::Succeeded)], "{fifth:#?}");
    let record = &fifth.outcomes[0].record;
    assert_eq!(record.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(record.output["outputs"]["path"], made["path"]);
    assert_eq!(record.output["outputs"]["released"]["path"], latest["path"]);
    assert!(record.output["outputs"].get("differs_from_pass").is_none() && path.join("empty").exists());
    // Let go of what this test made.
    fs::remove_dir_all(&root).unwrap();
}

/// A check that declares `consumes` runs after the checks it names, with each variable set
/// to the store path of that check's outputs, which its key binds. So a producer that ran
/// again and made the same outputs leaves the consumer's pass standing, and outputs that
/// differ run it, naming the files. The gate and `provable run` read the producer's pass.
#[test]
fn a_check_consumes_another_checks_outputs_and_runs_again_only_when_they_differ() {
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, a: &str, note: &str| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), a).unwrap();
        fs::write(src.join("note.txt"), note).unwrap();
        src
    };
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    // The producer's outputs hold a.txt alone, so note.txt changes its key and not what it makes.
    let compile = acts(
        store.path(),
        "compile",
        &["take line a.txt", "write $OUT/copy.txt $line"],
    );
    let link = acts(
        store.path(),
        "link",
        &["take line $OBJECTS/copy.txt", "say linked $line"],
    );
    // Named so that the consumer sorts first: it still runs second.
    let producer = |src: &Path| Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &compile, src)
    };
    let consumer = || Spec {
        consumes: [("OBJECTS".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_link", &link, &data)
    };
    let nix = FakeNix::new(store.path(), vec![consumer(), producer(&source("src1", "one\n", "x"))]);
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let log = |report: &crate::check::Report, name: &str| {
        fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap()
    };

    // The producer first, then the consumer on what it made.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("z_compile".into(), State::Succeeded),
            ("a_link".into(), State::Succeeded)
        ],
        "{first:#?}"
    );
    assert!(log(&first, "a_link").contains("linked one"));
    let made = first.outcomes[0].record.output["outputs"].clone();
    let consumed = &first.outcomes[1].record.output["consumes"]["OBJECTS"];
    assert_eq!(consumed["check"], "z_compile");
    assert_eq!(
        (&consumed["path"], &consumed["manifest"]),
        (&made["path"], &made["manifest"])
    );
    assert_eq!(consumed["step"], first.outcomes[0].record_name.as_str());
    let key = first.outcomes[1].record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v11");
    assert_eq!(pass["key_inputs"]["consumes"]["OBJECTS"]["path"], made["path"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        [("z_compile".into(), State::Reused), ("a_link".into(), State::Reused)]
    );

    // The producer's inputs change and its outputs do not: it runs, the consumer does not.
    *nix.specs.borrow_mut() = vec![consumer(), producer(&source("src2", "one\n", "y"))];
    let third = check(&nix, &options).unwrap();
    assert_eq!(
        states(&third),
        [("z_compile".into(), State::Succeeded), ("a_link".into(), State::Reused)],
        "{third:#?}"
    );
    assert_eq!(third.outcomes[0].record.output["outputs"]["path"], made["path"]);
    assert_eq!(third.outcomes[1].record.key.as_deref(), Some(key.as_str()));

    // The outputs differ: the consumer runs, and says which outputs and which files.
    let changed = vec![consumer(), producer(&source("src3", "two\n", "y"))];
    *nix.specs.borrow_mut() = changed.clone();
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(
        states(&fourth),
        [
            ("z_compile".into(), State::Succeeded),
            ("a_link".into(), State::Succeeded)
        ],
        "{fourth:#?}"
    );
    assert!(log(&fourth, "a_link").contains("linked two"));
    let record = &fourth.outcomes[1].record;
    assert_eq!(record.output["reuse"]["changed"], serde_json::json!(["consumes"]));
    let change = &record.output["reuse"]["consumed"][0];
    assert_eq!(change["earlier"], made["path"]);
    assert_eq!(change["now"], fourth.outcomes[0].record.output["outputs"]["path"]);
    assert_eq!(change["files"]["changed"], serde_json::json!(["copy.txt"]));
    assert_eq!(
        record.output["reuse_summary"],
        "ran: consumes changed; OBJECTS, the outputs of z_compile (1 file: ~copy.txt)"
    );

    // Naming the consumer alone brings its producer with it.
    options.only = vec!["a_link".into()];
    let named = check(&nix, &options).unwrap();
    assert_eq!(
        states(&named),
        [("z_compile".into(), State::Reused), ("a_link".into(), State::Reused)]
    );
    options.only = vec![];

    // The gate runs nothing: the consumer's key follows from the producer's pass.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["a_link".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = GateOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let realised = nix.realised.borrow().len();
    let admitted = gate(&nix, &gate_options).unwrap();
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    assert_eq!(nix.realised.borrow().len(), realised, "the gate runs nothing");
    // And `provable run` gives the consumer the same outputs.
    let run = |nix: &FakeNix| {
        prepare_run(
            nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: "a_link".into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
    };
    let prepared = run(&nix).unwrap();
    assert_eq!(
        prepared.environment["OBJECTS"],
        fourth.outcomes[0].record.output["outputs"]["path"].as_str().unwrap()
    );
    fs::remove_dir_all(&prepared.scratch).unwrap();

    // A producer with no pass as it is now: the gate says so, and run says what to do.
    let failing = acts(store.path(), "failing", &["exit 1"]);
    let unmade = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &failing, &source("src4", "three\n", "y"))
    };
    *nix.specs.borrow_mut() = vec![consumer(), unmade];
    let refused = gate(&nix, &gate_options).unwrap();
    let requirement = &refused.admission.requirements[0];
    let why = requirement.why.clone().unwrap();
    assert!(
        !requirement.met && why.contains("z_compile, whose outputs a_link consumes, has no pass"),
        "{why}"
    );
    let error = run(&nix).unwrap_err();
    assert!(
        error.contains("has no pass") && error.contains("run `provable prove a_link` first"),
        "{error}"
    );

    // A producer that fails: the consumer does not start, and says whose outputs it lacks.
    let failed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&failed),
        [
            ("z_compile".into(), State::Failed),
            ("a_link".into(), State::NotStarted)
        ]
    );
    let cause = failed.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "producer_not_passed");
    assert_eq!(cause.details["producer"], "z_compile");
    assert!(!failed.all_passed());

    // Declarations that cannot be ordered are refused before anything runs.
    let declared = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        check(&nix, &options).unwrap_err()
    };
    let error = declared(vec![consumer()]);
    assert!(error.contains("\"z_compile\", which is not declared"), "{error}");
    let error = declared(vec![consumer(), spec("z_compile", &compile, &data)]);
    assert!(error.contains("declares no outputs"), "{error}");
    let circular = Spec {
        consumes: [("LINKED".to_owned(), "a_link".to_owned())].into(),
        ..producer(&data)
    };
    let error = declared(vec![
        Spec {
            outputs: Some("OUT".into()),
            ..consumer()
        },
        circular,
    ]);
    assert!(error.contains("in a circle"), "{error}");

    // A variable provable sets itself, or the check's own outputs, cannot name what it consumes.
    for (variable, outputs) in [("HOME", None), ("OUT", Some("OUT")), ("objects", None)] {
        *nix.specs.borrow_mut() = vec![
            Spec {
                consumes: [(variable.to_owned(), "z_compile".to_owned())].into(),
                outputs: outputs.map(str::to_owned),
                ..spec("a_link", &link, &data)
            },
            changed[1].clone(),
        ];
        let report = check(&nix, &options).unwrap();
        let cause = report.outcomes[1].record.cause.as_ref().expect(variable);
        assert_eq!(cause.code, "consumes_refused", "{variable}");
    }
}

/// Real Nix: a flake's check consumes another's outputs by their store path, and a change
/// the producer's outputs do not carry reruns the producer and not the consumer.
#[test]
fn real_nix_a_check_consumes_outputs_and_is_reused_when_they_are_the_same() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::create_dir(flake.path().join("data")).unwrap();
    // Unique to this run, so the outputs are in no store before it.
    let value = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    fs::write(flake.path().join("src/value.txt"), format!("{value}\n")).unwrap();
    fs::write(flake.path().join("src/note.txt"), "first\n").unwrap();
    fs::write(flake.path().join("data/expected.txt"), format!("{value}\n")).unwrap();
    // One program for the four commands, each told its steps in the flake:
    // - `link`: the outputs are in the store, so they cannot be written; the consumer reads
    //   them beside its own inputs.
    // - `pin`: a host check that generates a committed file.
    // - `tests`: a member is given a copy of its item, outside the store.
    test_tool_as(flake.path(), "tool");
    let system = NixCli.system().unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    provable.checks.{system:?} = {{
      compile = {{
        command = [ ./tool "--steps" "take value value.txt" "write $OUT/value.txt $value" ];
        inputs = ./src;
        outputs = "OUT";
      }};
      link = {{
        command = [
          ./tool "--steps"
          "starts $OBJECTS /nix/store/ && ends $OBJECTS -compile-outputs || exit 3"
          "write $OBJECTS/written x && exit 4 || say it cannot be written"
          "take made $OBJECTS/value.txt" "take expected expected.txt" "is $made $expected"
        ];
        inputs = ./data;
        consumes = {{ OBJECTS = "compile"; }};
      }};
      tests = {{
        command = [
          ./tool "--steps"
          "starts $ITEM /nix/store/ && exit 5 || say it is a copy"
          "ends $ITEM /item/value.txt || exit 6"
          "take made $ITEM" "take expected expected.txt" "is $made $expected"
        ];
        inputs = ./data;
        each = {{ ITEM = "compile"; }};
        needs = [ "pin" ];
      }};
      pin = {{
        command = [ ./tool "--steps" "take line expected.txt" "write $GENERATED/expected.txt $line" ];
        inputs = ./data;
        generates = "GENERATED";
        always = true;
        host = true;
      }};
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    let options = Options {
        flake: flake.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("compile".into(), State::Succeeded),
            ("link".into(), State::Succeeded),
            ("pin".into(), State::Succeeded),
            ("tests.value.txt".into(), State::Succeeded)
        ],
        "{first:#?}"
    );
    let made = first.outcomes[0].record.output["outputs"]["path"].clone();
    assert_eq!(first.outcomes[1].record.output["consumes"]["OBJECTS"]["path"], made);

    // A file the outputs do not carry: the producer runs and makes the same store path.
    fs::write(flake.path().join("src/note.txt"), "second\n").unwrap();
    let second = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&second),
        [
            ("compile".into(), State::Succeeded),
            ("link".into(), State::Reused),
            ("pin".into(), State::Succeeded),
            ("tests.value.txt".into(), State::Reused)
        ],
        "{second:#?}"
    );
    assert_eq!(second.outcomes[0].record.output["outputs"]["path"], made);
    assert_eq!(
        second.outcomes[0].record.output["reuse"]["files"]["changed"],
        serde_json::json!(["note.txt"])
    );
    // Let go of what this test made.
    fs::remove_dir_all(first.outcomes[0].record.output["outputs"]["root"].as_str().unwrap()).unwrap();
}

/// Outputs a step reads that vanish from the store before it reads them: the step says the
/// store no longer has them, and whether a root of provable's let them go (which process,
/// when and why) or nothing of provable's did, so something else deleted them. Every
/// release a root makes is recorded in the roots folder for this.
#[test]
fn a_step_whose_input_vanished_says_whether_provable_released_it() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let test = acts(store.path(), "test", &["take line $BINARY", "say tested $line"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
                ..spec("a_tests", &test, &data)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, &src)
            },
        ],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        [
            ("z_compile".to_owned(), State::Succeeded),
            ("a_tests.a".to_owned(), State::Succeeded)
        ]
    );
    let outputs = PathBuf::from(first.outcomes[0].record.output["outputs"]["path"].as_str().unwrap());
    let member = |report: &crate::check::Report| {
        let outcome = report.outcomes.iter().find(|o| o.name == "a_tests.a").unwrap();
        assert_eq!(outcome.record.state, State::Failed);
        outcome.record.cause.clone().unwrap()
    };

    // The member runs again (its command changed), and as it starts something other than
    // provable deletes the outputs it reads.
    let test = acts(store.path(), "test2", &["take line $BINARY", "say tested again $line"]);
    nix.specs.borrow_mut()[0] = Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &test, &data)
    };
    *nix.vanishes.borrow_mut() = Some((format!("{test}.drv^out"), outputs.clone()));
    let second = check(&nix, &options).unwrap();
    let cause = member(&second);
    assert_eq!(cause.code, "item_unreadable");
    assert!(
        cause.summary.ends_with(&format!(
            "the store no longer has {}, and no root of provable's on this machine released it, so something else deleted it",
            outputs.display()
        )),
        "{}",
        cause.summary
    );
    assert_eq!(cause.details["gone"]["released"], serde_json::json!([]));

    // A root of provable's let them go: the step names the process, when and why.
    crate::roots::release(&nix, &cache.path().join("roots"), &outputs, "evicted");
    let third = check(&nix, &options).unwrap();
    let cause = member(&third);
    let released = &cause.details["gone"]["released"];
    assert_eq!(released.as_array().unwrap().len(), 1, "{cause:?}");
    assert_eq!(released[0]["pid"], std::process::id());
    assert_eq!(released[0]["why"], "evicted");
    assert!(
        cause.summary.contains(&format!(
            "the store no longer has {}, which process {} (",
            outputs.display(),
            std::process::id()
        )) && cause.summary.ends_with("(evicted)"),
        "{}",
        cause.summary
    );
}

/// Nix's own store is one for the machine, and is collected only with the lock every run
/// holds, under the machine's cache folder: a collection asked for with another folder is
/// refused, and inside a step of provable's (which has a home and cache of its own) one is
/// never made. A real turn of a gate inside provable's own tests, which runs what is due in
/// a fresh cache folder, once collected the machine's store beside the run, and deleted a
/// shell's derivation two of its tests then read (time_to_explain.md, case 47).
#[test]
fn the_machines_store_is_collected_only_with_the_machines_cache_folder() {
    let nix = FakeNix::new(Path::new("/nix/store"), vec![]);
    let elsewhere = tempfile::tempdir().unwrap();
    let refused = crate::collect::look(&nix, elsewhere.path(), true).unwrap_err();
    match std::env::var_os(provable_events::VARIABLE) {
        Some(_) => assert!(refused.contains("is a step of provable's"), "{refused}"),
        None => assert!(
            refused.ends_with(&format!("{} is another", elsewhere.path().display())),
            "{refused}"
        ),
    }
    // Nothing was let go or written there.
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
}

/// A check that declares a graphics processor has a shader cache of its own on macOS:
/// Metal's folders under a per-user cache folder named for the check's root, which it may
/// write, given by the suffix macOS names a program's per-user folders with. What it keeps
/// there is there for its next run, the step says where it is, and it goes when the
/// check's root expires. On another system there is none.
#[test]
fn a_check_on_a_graphics_processor_keeps_its_shaders_in_a_cache_of_its_own() {
    use crate::confine::{SHADER_CACHES, USER_DIR_SUFFIX, shader_cache};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let root = crate::roots::check_root(cache.path(), &Path::new(".").canonicalize().unwrap(), "shaders");
    let own = shader_cache(&root);
    let steps = match &own {
        Some((_, folder)) => vec![
            format!("say suffix=${USER_DIR_SUFFIX}"),
            format!(
                "empty ${USER_DIR_SUFFIX} || append {} compiled",
                folder.join(SHADER_CACHES[0]).join("probe").display()
            ),
        ],
        None => vec![format!("say suffix=${USER_DIR_SUFFIX}")],
    };
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();
    let program = acts(store.path(), "shaders", &steps);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            gpu: true,
            always: true,
            ..spec("shaders", &program, &src)
        }],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let run = || {
        let report = check(&nix, &options).unwrap();
        let record = report.outcomes[0].record.clone();
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
        let log = fs::read_to_string(report.run_dir.join("logs/shaders.log")).unwrap();
        (record, log)
    };
    let (first, log) = run();
    let Some((suffix, folder)) = own else {
        // No such cache here: the variable is not set, and the step names none.
        assert!(
            log.contains("suffix=\n") || log.trim_end().ends_with("suffix="),
            "{log}"
        );
        assert!(first.output["gpu"]["shader_cache"].is_null());
        return;
    };
    // Run as a check of provable's own, these tests are confined, and may not make a folder
    // in the user's cache folder: then the check runs with none, as it would wherever one
    // cannot be made, and says none.
    if std::env::var_os(provable_events::VARIABLE).is_some() && !folder.exists() {
        assert!(!log.contains(&format!("suffix={suffix}")), "{log}");
        assert!(first.output["gpu"]["shader_cache"].is_null());
        return;
    }
    // Its own suffix, its own folders, written; and the step says where they are.
    assert!(log.contains(&format!("suffix={suffix}")), "{log}");
    assert_eq!(first.output["gpu"]["shader_cache"], folder.display().to_string());
    let probe = folder.join(SHADER_CACHES[0]).join("probe");
    assert_eq!(fs::read_to_string(&probe).unwrap(), "compiled\n");
    // Kept for the next run, which adds to what the first left.
    run();
    assert_eq!(fs::read_to_string(&probe).unwrap(), "compiled\ncompiled\n");
    // Gone with the check's root, once that is unused for its time to live.
    let later = std::time::SystemTime::now() + crate::roots::TTL + std::time::Duration::from_secs(60);
    crate::roots::expire(&nix, cache.path(), later).unwrap();
    assert!(!folder.exists(), "{}", folder.display());
}

/// A binary cache keeps what a gate's holds file names and everything that references,
/// and a collection deletes the rest once it is older than the grace: a record before its
/// archive, each deletion a line. Until holds files have been seen for as long as one
/// lapses, it deletes nothing and says what it would have; with no holds file, or one it
/// cannot read, it deletes nothing; and a holds file not written for that long holds
/// nothing.
#[test]
fn a_binary_cache_keeps_what_its_channels_hold_and_collects_the_rest() {
    use crate::holds::{GRACE, Holds, LAPSE, SCHEMA, collect, object};
    use std::time::{Duration, SystemTime};
    let cache = tempfile::tempdir().unwrap();
    let bucket = tempfile::tempdir().unwrap();
    let objects = crate::objects::Objects::Folder(bucket.path().into());
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 60 * 60);
    let hash = |letter: char| letter.to_string().repeat(32);
    // A path pushed `age` ago, referencing others: its record, and its archive.
    let push = |letter: char, references: &[char], age: Duration| {
        let refs: Vec<String> = references.iter().map(|r| format!("{}-dep", hash(*r))).collect();
        let narinfo = format!(
            "StorePath: /nix/store/{}-{letter}\nURL: nar/{}.nar\nCompression: none\nFileSize: 100\nReferences: {}\n",
            hash(letter),
            hash(letter),
            refs.join(" ")
        );
        for (name, text) in [
            (format!("{}.narinfo", hash(letter)), narinfo),
            (format!("nar/{}.nar", hash(letter)), "archive".into()),
        ] {
            let file = bucket.path().join(&name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, text).unwrap();
            fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(now - age)
                .unwrap();
        }
    };
    let holds = |paths: &[char], written: SystemTime| {
        let held = Holds {
            schema: SCHEMA.into(),
            repository: "git+https://example.invalid/app".into(),
            target: "main".into(),
            at: "c0ffee".into(),
            written: provable_steps::timestamp(written),
            paths: paths.iter().map(|p| format!("/nix/store/{}-{p}", hash(*p))).collect(),
        };
        let name = object(&held.repository, &held.target);
        objects
            .replace(&name, &serde_json::to_vec(&held).unwrap(), None)
            .unwrap();
    };
    let there = |letter: char| bucket.path().join(format!("{}.narinfo", hash(letter))).exists();
    // a is held and references b, which references c; d is old and held by nothing; e is
    // held by nothing and young.
    push('a', &['b'], 20 * day);
    push('b', &['c'], 20 * day);
    push('c', &[], 20 * day);
    push('d', &[], 20 * day);
    push('e', &[], day);

    // No holds file: nothing says what to keep, so nothing is deleted.
    let first = collect(cache.path(), "file:///bucket", &objects, None, now).unwrap();
    assert!(!first.deleting && first.holds_since.is_none());
    assert!(['a', 'b', 'c', 'd', 'e'].iter().all(|l| there(*l)));

    // Holds files seen for less than a lapse: what would go is said, and nothing goes.
    holds(&['a'], now);
    let second = collect(cache.path(), "file:///bucket", &objects, None, now).unwrap();
    assert_eq!(
        (second.held, second.young, second.collectable),
        (3, 1, 1),
        "{second:#?}"
    );
    assert!(!second.deleting && there('d'));

    // Once they have been seen that long: the old path nothing holds goes, its record and
    // its archive; what is held, and what it references, and what is young, stay.
    let later = now + LAPSE;
    holds(&['a'], later);
    let third = collect(cache.path(), "file:///bucket", &objects, None, later).unwrap();
    assert!(third.deleting && third.errors.is_empty(), "{third:#?}");
    assert_eq!(third.collectable, 2);
    assert!(!there('d') && !bucket.path().join(format!("nar/{}.nar", hash('d'))).exists());
    assert!(['a', 'b', 'c'].iter().all(|l| there(*l)));
    // e is past the grace by now, and held by nothing: gone too.
    assert!(later.duration_since(now - day).unwrap() > GRACE && !there('e'));
    let log = fs::read_to_string(crate::holds::folder(cache.path(), "file:///bucket").join("collected.jsonl")).unwrap();
    assert!(log.contains(&format!("/nix/store/{}-d", hash('d'))), "{log}");

    // A holds file that cannot be read: nothing is deleted.
    push('f', &[], 20 * day);
    fs::write(bucket.path().join("provable/holds/broken/main.json"), "not json").ok();
    fs::create_dir_all(bucket.path().join("provable/holds/broken")).unwrap();
    fs::write(bucket.path().join("provable/holds/broken/main.json"), "not json").unwrap();
    let fourth = collect(cache.path(), "file:///bucket", &objects, None, later).unwrap();
    assert!(
        !fourth.deleting && !fourth.errors.is_empty() && there('f'),
        "{fourth:#?}"
    );
    fs::remove_file(bucket.path().join("provable/holds/broken/main.json")).unwrap();

    // A holds file not written for a lapse holds nothing: what it named goes.
    let much_later = later + LAPSE + day;
    let fifth = collect(cache.path(), "file:///bucket", &objects, None, much_later).unwrap();
    assert!(fifth.holds[0].lapsed && fifth.deleting, "{fifth:#?}");
    assert!(!there('a') && !there('b') && !there('c') && !there('f'));
}

/// A check whose shell cannot be read says, when the store no longer has the shell's
/// derivation, what let it go: a collection of provable's that deleted it, or that nothing
/// of provable's did. A shell whose derivation is there says only that it could not be read.
#[test]
fn a_shell_whose_derivation_is_gone_says_what_let_it_go() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let drv = store.path().join("abc-shell.drv");
    let shell = ShellRef {
        path: store.path().join("abc-shell").display().to_string(),
        drv: drv.display().to_string(),
    };
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            shell: Some(shell),
            ..spec("app", &acts(store.path(), "app", &["say hi"]), &src)
        }],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let cause = || {
        let report = check(&nix, &options).unwrap();
        let record = &report.outcomes[0].record;
        assert_eq!(record.state, State::Failed, "{record:?}");
        record.cause.clone().unwrap()
    };

    // Gone, and nothing of provable's let it go.
    let first = cause();
    assert_eq!(first.code, "shell_unreadable");
    assert!(
        first.summary.ends_with("so something else deleted it"),
        "{}",
        first.summary
    );
    assert_eq!(first.details["gone"]["path"], drv.display().to_string());

    // A collection of provable's deleted it: the step says when, and which process.
    crate::roots::note(
        &cache.path().join("collections/collected.jsonl"),
        &serde_json::json!({ "at": "2026-12-20T08:23:54.467Z", "path": drv.display().to_string(), "pid": 17499 })
            .to_string(),
        1 << 20,
    )
    .unwrap();
    let second = cause();
    assert!(
        second
            .summary
            .ends_with("and provable's garbage collection at 2026-12-20T08:23:54.467Z (process 17499) deleted it"),
        "{}",
        second.summary
    );
    assert_eq!(second.details["gone"]["collected"].as_array().unwrap().len(), 1);

    // There, and still not readable: nothing is said of what let it go.
    fs::write(&drv, "Derive(...)").unwrap();
    let third = cause();
    assert_eq!(third.summary, "the shell of app could not be read");
    assert!(third.details.get("gone").is_none(), "{:?}", third.details);
}

/// A garbage collection is due when none has run here, or when a root was let go since the
/// newest: a judgement over the records alone. It never runs while a run of provable's
/// holds the store, and waits for none: it says which runs held it, and the next look
/// collects. Each collection leaves a record, and the paths it deleted a line each.
#[test]
fn a_collection_is_due_once_roots_are_let_go_and_never_runs_while_a_run_holds_the_store() {
    use crate::collect::{Due, Looked, due, look};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    let roots = cache.path().join("roots");
    let made = |name: &str| {
        let path = store.path().join(name);
        fs::write(&path, name).unwrap();
        path
    };
    let kept = made("kept");
    crate::roots::hold(&nix, &roots.join("held"), "link", "link", &[kept.display().to_string()]).unwrap();
    let junk = made("junk");

    // None has run here: one is due, and collects what no root holds.
    assert_eq!(due(cache.path()), Due::First);
    let Looked::Collected(first) = look(&nix, cache.path(), false).unwrap() else {
        panic!("the first look collects")
    };
    assert_eq!(
        (first.why.as_str(), first.deleted, first.error.clone()),
        ("first", 1, None)
    );
    assert!(!junk.exists() && kept.exists());
    assert_eq!(crate::collect::last(cache.path()).as_ref(), Some(&*first));
    assert_eq!(
        crate::collect::collections_of(cache.path(), &junk.display().to_string()).len(),
        1
    );

    // Nothing let go since: not due, and nothing is deleted.
    let stray = made("stray");
    assert!(matches!(
        look(&nix, cache.path(), false).unwrap(),
        Looked::NotDue { .. }
    ));
    assert!(stray.exists());

    // A root let go: due.
    let replaced = made("replaced");
    crate::roots::release(&nix, &roots, &replaced, "replaced");
    assert!(matches!(due(cache.path()), Due::Released { releases: 1, .. }));

    // A run holds the store: not now, saying which, and nothing is deleted.
    let run = crate::roots::store(cache.path(), "run r1 in /repo").unwrap();
    match look(&nix, cache.path(), false).unwrap() {
        Looked::NotNow { due, held_by } => {
            assert!(matches!(due, Due::Released { releases: 1, .. }));
            assert_eq!(held_by, ["run r1 in /repo"]);
        }
        other => panic!("a held store is not collected: {other:?}"),
    }
    assert!(stray.exists());

    // While a collection holds it, a run waits for it to end before it begins.
    drop(run);
    let collecting = crate::roots::collecting(cache.path(), "a collection").unwrap().unwrap();
    let began = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waiting = {
        let (cache, began) = (cache.path().to_path_buf(), began.clone());
        std::thread::spawn(move || {
            let held = crate::roots::store(&cache, "run r2 in /repo").unwrap();
            began.store(true, std::sync::atomic::Ordering::SeqCst);
            drop(held);
        })
    };
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        !began.load(std::sync::atomic::Ordering::SeqCst),
        "a run began during a collection"
    );
    drop(collecting);
    waiting.join().unwrap();
    assert!(began.load(std::sync::atomic::Ordering::SeqCst));

    // The next look collects, for the release, and the release is then covered.
    let Looked::Collected(second) = look(&nix, cache.path(), false).unwrap() else {
        panic!("a released root makes the next look collect")
    };
    assert_eq!(
        (second.why.as_str(), second.released, second.deleted),
        ("released", 1, 1)
    );
    assert!(!stray.exists() && kept.exists());
    assert!(matches!(due(cache.path()), Due::Not { .. }));

    // Asked for (`provable machine gc`), it collects though nothing is due.
    let Looked::Collected(asked) = look(&nix, cache.path(), true).unwrap() else {
        panic!("asked, it collects")
    };
    assert_eq!((asked.why.as_str(), asked.deleted), ("asked", 0));
    // One after another in one process, some in one millisecond: each has a record of its
    // own, written create-only.
    for _ in 0..20 {
        assert!(matches!(look(&nix, cache.path(), true).unwrap(), Looked::Collected(_)));
    }
    let records = fs::read_dir(cache.path().join("collections"))
        .unwrap()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_str().unwrap().ends_with(".json"))
        .count();
    assert_eq!(records, 23);
}

/// A `provable prove --due` look is three steps of the scheduler: the checks that are due, the
/// readings a claim lacks on a parent's code, then the store's collection, which follows
/// them. A collection that does something is a step of a run in the repository's state
/// folder, `gc`, whose record says what it did and what the store registered and removed
/// while it ran; one held off by another run is `NotStarted`, saying which; a look that
/// found nothing to collect leaves no run.
#[test]
fn a_due_look_collects_the_store_as_a_step_after_its_checks() {
    use crate::collect::Looked as Collection;
    use crate::due::{Due, look};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            on: crate::nix::On {
                every: Some(3600),
                ..Default::default()
            },
            ..spec("hourly", &pass, &src)
        }],
    );
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // Each gc step recorded in the state folder, oldest first.
    let gc_steps = || -> Vec<serde_json::Value> {
        let mut runs: Vec<PathBuf> = fs::read_dir(state.path().join("runs"))
            .unwrap()
            .flatten()
            .map(|run| run.path())
            .collect();
        runs.sort();
        runs.iter()
            .filter_map(|run| fs::read(run.join("steps/01_gc.json")).ok())
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .collect()
    };

    // The check is due, and no collection has run here: both, the collection after.
    let first = look(&nix, &options);
    assert!(matches!(first.checks, Ok(Due::Ran(_))));
    assert!(first.readings.is_empty());
    assert!(matches!(first.collection, Some(Ok(Collection::Collected(_)))));
    let steps = gc_steps();
    assert_eq!(steps.len(), 1);
    assert_eq!(
        (steps[0]["state"].as_str(), steps[0]["kind"].as_str()),
        (Some("Succeeded"), Some("change"))
    );
    assert_eq!(steps[0]["output"]["collection"]["why"], "first");
    assert!(steps[0]["output"]["store"]["collect"].is_object(), "{}", steps[0]);

    // Nothing due, nothing let go: no run for it.
    let second = look(&nix, &options);
    assert!(matches!(second.checks, Ok(Due::Nothing(_))));
    assert!(matches!(second.collection, Some(Ok(Collection::NotDue { .. }))));
    assert_eq!(gc_steps().len(), 1);

    // A root let go while another run holds the store: the step did not start, and says
    // which run held it.
    let gone = store.path().join("gone");
    fs::write(&gone, "x").unwrap();
    crate::roots::release(&nix, &cache.path().join("roots"), &gone, "replaced");
    let held = crate::roots::store(cache.path(), "run r9 in /elsewhere").unwrap();
    let third = look(&nix, &options);
    assert!(matches!(third.collection, Some(Ok(Collection::NotNow { .. }))));
    drop(held);
    let steps = gc_steps();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[1]["state"], "NotStarted");
    assert_eq!(steps[1]["cause"]["code"], "store_held");
    assert_eq!(
        steps[1]["output"]["held_by"],
        serde_json::json!(["run r9 in /elsewhere"])
    );
}

/// The race of a collection against a run: what a run has made and not yet rooted is held
/// by the store's lock, which the run takes before it evaluates. A collection begun while
/// the run realises what it needs does not run, and names the run.
#[test]
fn a_collection_begun_during_a_run_waits_for_the_next_look() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            outputs: Some("OUT".into()),
            ..spec("compile", &compile, &src)
        }],
    );
    *nix.collected_under.borrow_mut() = Some(cache.path().into());
    *nix.collects_while_realising.borrow_mut() = Some(cache.path().into());
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("compile".to_owned(), State::Succeeded)]);
    let looked = nix.looked.borrow();
    match looked.as_slice() {
        [Ok(crate::collect::Looked::NotNow { held_by, .. })] => {
            assert_eq!(held_by.len(), 1, "{held_by:?}");
            assert!(
                held_by[0].starts_with("run ") && held_by[0].ends_with(" in ."),
                "{held_by:?}"
            );
        }
        other => panic!("a collection during a run does not run: {other:?}"),
    }
    assert!(crate::collect::last(cache.path()).is_none());
    // Once the run has ended, its outputs are rooted and the store is free.
    assert!(crate::roots::store_held(cache.path()).is_empty());
    fs::remove_dir_all(report.outcomes[0].record.output["outputs"]["root"].as_str().unwrap()).unwrap();
}

/// What else collects the store is read from the machine's own files: Determinate's daemon
/// unless its configuration disables its collector, NixOS's timer, and Nix's `min-free`.
/// Each wants a person, and the status says so; a status made with no root reads none.
#[test]
fn status_names_what_else_collects_the_store() {
    use crate::collect::outside_collectors;
    let root = tempfile::tempdir().unwrap();
    let put = |file: &str, text: &str| {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());

    put("Library/LaunchDaemons/systems.determinate.nix-daemon.plist", "");
    let found = outside_collectors(root.path());
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("Determinate's daemon collects the store of itself"),
        "{found:?}"
    );
    put(
        "etc/determinate/config.json",
        r#"{"garbageCollector":{"strategy":"automatic"}}"#,
    );
    assert!(outside_collectors(root.path())[0].contains("says \"automatic\""));
    put(
        "etc/determinate/config.json",
        r#"{"garbageCollector":{"strategy":"disabled"}}"#,
    );
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());

    put("etc/nix/nix.conf", "min-free = 0\nmax-jobs = 4\n");
    assert_eq!(outside_collectors(root.path()), Vec::<String>::new());
    put("etc/nix/nix.custom.conf", "min-free = 1G\n");
    put("etc/systemd/system/nix-gc.timer", "");
    let found = outside_collectors(root.path());
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("a timer collects the store"), "{found:?}");
    assert!(found[1].contains("min-free = 1G"), "{found:?}");

    let cache = tempfile::tempdir().unwrap();
    let now = 1_700_000_000_000;
    let status = crate::status::status_of(&[], Some(cache.path()), None, Some(root.path()), now);
    assert_eq!(status.level, crate::status::Level::Attention);
    assert_eq!(status.machine.outside_collectors, found);
    assert_eq!(status.reasons.len(), 2, "{:?}", status.reasons);
    let collection = status.machine.collection.as_ref().unwrap();
    assert_eq!(collection.due.as_deref(), Some("none has run here"));
    let said = crate::status::said(&status);
    assert!(
        said.contains(&"garbage collection: none yet; due: none has run here".to_owned()),
        "{said:?}"
    );
    let unread = crate::status::status_of(&[], Some(cache.path()), None, None, now);
    assert_eq!(unread.level, crate::status::Level::Ok);
}

/// What `nix store gc` says is read for the paths it deleted and its total; the links
/// folder's entries, and anything not a store path, are not paths.
#[test]
fn what_nix_says_of_a_collection_is_read_for_the_paths_it_deleted() {
    let said = "finding garbage collector roots...\ndeleting garbage...\n\
        deleting '/nix/store/aaa-one'\ndeleting '/nix/store/bbb-two.drv'\n\
        deleting '/nix/store/.links/xyz'\ndeleting '/nix/store/trash/ccc'\ndeleting unused links...\n\
        note: hard linking is currently saving 0.0 KiB\n2 store paths deleted, 1.5 MiB freed\n";
    let garbage = crate::nix::garbage("/nix/store", said);
    assert_eq!(garbage.deleted, ["/nix/store/aaa-one", "/nix/store/bbb-two.drv"]);
    assert_eq!(garbage.said, "2 store paths deleted, 1.5 MiB freed");
}

/// A family: a check with `each` is one step for each item at the top of its producer's
/// outputs, named `<check>.<item>` and keyed by that item alone, so an item that did not
/// change keeps its pass when another did. The gate requires every member, from the
/// producer's pass, and `provable run` takes one member by name.
#[test]
fn a_family_is_one_step_for_each_item_and_each_runs_again_only_when_its_item_differs() {
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, files: &[(&str, &str)]| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        for (file, text) in files {
            fs::write(src.join(file), text).unwrap();
        }
        src
    };
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    // Each .txt file becomes one item; note.md changes the producer's key and no item.
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    // A member reads its item, and says what else is in the folder that holds it.
    let test = acts(
        store.path(),
        "test",
        &[
            "take line $BINARY",
            "say tested $line",
            "parent beside $BINARY",
            "each $beside/* say sees $name",
        ],
    );
    // Named so that the family sorts first: it still runs second.
    let producer = |src: &Path| Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &compile, src)
    };
    let family = || Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &test, &data)
    };
    let both = [("a.txt", "one\n"), ("b.txt", "two\n"), ("note.md", "x")];
    let nix = FakeNix::new(store.path(), vec![family(), producer(&source("src1", &both))]);
    let mut options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let log = |report: &crate::check::Report, name: &str| {
        fs::read_to_string(report.run_dir.join(format!("logs/{name}.log"))).unwrap()
    };
    let all = |compile: State, a: State, b: State| {
        vec![
            ("z_compile".to_owned(), compile),
            ("a_tests.a".to_owned(), a),
            ("a_tests.b".to_owned(), b),
        ]
    };

    // The producer, then one step for each item it made, each on its own item alone.
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        all(State::Succeeded, State::Succeeded, State::Succeeded),
        "{first:#?}"
    );
    let seen = log(&first, "a_tests.a");
    assert!(
        seen.contains("tested one") && seen.contains("sees a") && !seen.contains("sees b"),
        "{seen}"
    );
    assert!(log(&first, "a_tests.b").contains("tested two"));
    let member = &first.outcomes[1];
    assert_eq!(
        member.record_name.as_str(),
        format!("runs/{}/steps/02_a_tests.a.json", first.run)
    );
    let item = &member.record.output["item"];
    assert_eq!(
        (&item["variable"], &item["check"], &item["name"]),
        (&"BINARY".into(), &"z_compile".into(), &"a".into())
    );
    assert_eq!(item["step"], first.outcomes[0].record_name.as_str());
    let key_a = member.record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key_a}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v11");
    assert_eq!(pass["key_inputs"]["check"], "a_tests.a");
    assert_eq!(pass["key_inputs"]["item"]["manifest"], item["manifest"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), all(State::Reused, State::Reused, State::Reused));

    // One item differs: the producer runs, that member runs and names the item, the other
    // keeps its pass though the outputs that hold its item are other outputs.
    let changed = [("a.txt", "one\n"), ("b.txt", "TWO\n"), ("note.md", "x")];
    *nix.specs.borrow_mut() = vec![family(), producer(&source("src2", &changed))];
    let third = check(&nix, &options).unwrap();
    assert_eq!(
        states(&third),
        all(State::Succeeded, State::Reused, State::Succeeded),
        "{third:#?}"
    );
    assert_ne!(
        third.outcomes[0].record.output["outputs"]["path"],
        first.outcomes[0].record.output["outputs"]["path"]
    );
    assert_eq!(third.outcomes[1].record.key.as_deref(), Some(key_a.as_str()));
    let record = &third.outcomes[2].record;
    assert_eq!(record.output["reuse"]["changed"], serde_json::json!(["item"]));
    assert_eq!(record.output["reuse"]["item"]["name"], "b");
    assert_eq!(
        record.output["reuse_summary"],
        "ran: item changed; BINARY, item b of z_compile (1 file: ~.)"
    );
    assert!(log(&third, "a_tests.b").contains("tested TWO"));

    // A new item is a new member, and the others keep their passes.
    let three = [
        ("a.txt", "one\n"),
        ("b.txt", "TWO\n"),
        ("c.txt", "three\n"),
        ("note.md", "x"),
    ];
    let grown = vec![family(), producer(&source("src3", &three))];
    *nix.specs.borrow_mut() = grown.clone();
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(
        states(&fourth),
        [
            ("z_compile".to_owned(), State::Succeeded),
            ("a_tests.a".to_owned(), State::Reused),
            ("a_tests.b".to_owned(), State::Reused),
            ("a_tests.c".to_owned(), State::Succeeded),
        ],
        "{fourth:#?}"
    );
    assert_eq!(
        fourth.outcomes[3].record.output["reuse_summary"],
        "ran: no earlier pass"
    );

    // One member by name brings the producer and no other member; the family's name is all
    // of them; an item the outputs do not hold is one failed step that lists them.
    options.only = vec!["a_tests.b".into()];
    let one = check(&nix, &options).unwrap();
    assert_eq!(
        states(&one),
        [
            ("z_compile".to_owned(), State::Reused),
            ("a_tests.b".to_owned(), State::Reused)
        ]
    );
    options.only = vec!["a_tests.b".into(), "a_tests".into()];
    assert_eq!(check(&nix, &options).unwrap().outcomes.len(), 4);
    options.only = vec!["a_tests.d".into()];
    let absent = check(&nix, &options).unwrap();
    assert_eq!(
        states(&absent),
        [
            ("z_compile".to_owned(), State::Reused),
            ("a_tests".to_owned(), State::Failed)
        ]
    );
    let cause = absent.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "no_such_item");
    assert_eq!(cause.details["items"], serde_json::json!(["a", "b", "c"]));
    options.only = vec![];

    // The gate runs nothing: the members are the items the producer's pass lists, and the
    // family is required member by member.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["a_tests".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = GateOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let realised = nix.realised.borrow().len();
    let admitted = gate(&nix, &gate_options).unwrap();
    assert!(admitted.admission.admitted, "{:#?}", admitted.admission);
    let required: Vec<&str> = admitted
        .admission
        .requirements
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(required, ["a_tests.a", "a_tests.b", "a_tests.c"]);
    assert_eq!(nix.realised.borrow().len(), realised, "the gate runs nothing");

    // `provable run` takes one member, and gives it a copy of its item alone.
    let run = |nix: &FakeNix, check: &str| {
        prepare_run(
            nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: check.into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
    };
    let error = run(&nix, "a_tests").unwrap_err();
    assert!(
        error.contains("name one of [\"a_tests.a\", \"a_tests.b\", \"a_tests.c\"]"),
        "{error}"
    );
    let prepared = run(&nix, "a_tests.c").unwrap();
    let item = Path::new(&prepared.environment["BINARY"]);
    assert_eq!(fs::read_to_string(item).unwrap(), "three\n");
    assert_eq!(item, prepared.scratch.join("item/c"));
    fs::remove_dir_all(&prepared.scratch).unwrap();

    // A member with no pass: the gate names that member, and the others stand.
    let moved = [
        ("a.txt", "ONE\n"),
        ("b.txt", "TWO\n"),
        ("c.txt", "three\n"),
        ("note.md", "x"),
    ];
    let failing = acts(store.path(), "failing", &["take line $BINARY", "differs $line ONE"]);
    let fails_on_a = || Spec {
        each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
        ..spec("a_tests", &failing, &data)
    };
    *nix.specs.borrow_mut() = vec![fails_on_a(), producer(&source("src4", &moved))];
    let partly = check(&nix, &options).unwrap();
    assert_eq!(
        states(&partly)[1..],
        [
            ("a_tests.a".to_owned(), State::Failed),
            ("a_tests.b".to_owned(), State::Succeeded),
            ("a_tests.c".to_owned(), State::Succeeded),
        ],
        "{partly:#?}"
    );
    let refused = gate(&nix, &gate_options).unwrap();
    let met: Vec<(&str, bool)> = refused
        .admission
        .requirements
        .iter()
        .map(|r| (r.name.as_str(), r.met))
        .collect();
    assert_eq!(met, [("a_tests.a", false), ("a_tests.b", true), ("a_tests.c", true)]);
    assert!(!refused.admission.admitted);

    // A producer with no pass as it is now: the members cannot be known, and the gate says so.
    let broken = acts(store.path(), "broken", &["exit 1"]);
    let unmade = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &broken, &source("src5", &both))
    };
    *nix.specs.borrow_mut() = vec![family(), unmade];
    let refused = gate(&nix, &gate_options).unwrap();
    let requirement = &refused.admission.requirements[0];
    let why = requirement.why.clone().unwrap();
    assert_eq!(requirement.name, "a_tests");
    assert!(
        why.contains("z_compile, whose outputs a_tests consumes, has no pass"),
        "{why}"
    );
    // And when it fails, the family is one step that did not start.
    let failed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&failed),
        [
            ("z_compile".to_owned(), State::Failed),
            ("a_tests".to_owned(), State::NotStarted)
        ]
    );
    assert_eq!(
        failed.outcomes[1].record.cause.as_ref().unwrap().code,
        "producer_not_passed"
    );

    // Outputs that hold nothing, an item that cannot name a step, and a member named as a
    // declared check is: each is one failed step, never a family that passes with no member.
    let nothing = acts(store.path(), "nothing", &[]);
    let refusal = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        let report = check(&nix, &options).unwrap();
        let outcome = report
            .outcomes
            .iter()
            .find(|o| o.name == "a_tests")
            .expect("the family's step");
        assert_eq!(outcome.record.state, State::Failed);
        outcome.record.cause.clone().unwrap().code
    };
    let empty = Spec {
        outputs: Some("OUT".into()),
        ..spec("z_compile", &nothing, &data)
    };
    assert_eq!(refusal(vec![family(), empty]), "no_items");
    let spaced = producer(&source("src6", &[("x y.txt", "one\n")]));
    assert_eq!(refusal(vec![family(), spaced]), "item_refused");
    let taken = spec("a_tests.a", &nothing, &data);
    assert_eq!(refusal(vec![family(), taken, grown[1].clone()]), "item_refused");

    // A variable provable sets itself cannot name the item.
    *nix.specs.borrow_mut() = vec![
        Spec {
            each: [("HOME".to_owned(), "z_compile".to_owned())].into(),
            ..spec("a_tests", &test, &data)
        },
        grown[1].clone(),
    ];
    let report = check(&nix, &options).unwrap();
    assert_eq!(report.outcomes[1].record.cause.as_ref().unwrap().code, "each_refused");

    // Declarations refused before anything runs: two variables, and consuming from a family.
    let declared = |specs: Vec<Spec>| {
        *nix.specs.borrow_mut() = specs;
        check(&nix, &options).unwrap_err()
    };
    let two = Spec {
        each: [
            ("A".to_owned(), "z_compile".to_owned()),
            ("B".to_owned(), "z_compile".to_owned()),
        ]
        .into(),
        ..family()
    };
    let error = declared(vec![two, grown[1].clone()]);
    assert!(error.contains("names 2 variables in `each`"), "{error}");
    let from_family = Spec {
        consumes: [("TESTED".to_owned(), "a_tests".to_owned())].into(),
        ..spec("b_report", &nothing, &data)
    };
    let producing_family = Spec {
        outputs: Some("RESULT".into()),
        ..family()
    };
    let error = declared(vec![producing_family, from_family, grown[1].clone()]);
    assert!(error.contains("which is a family"), "{error}");
}

/// A pass whose outputs the store no longer has stands as it is, and the checks that
/// consume those outputs are keyed by what the pass names. The producer makes them again
/// only when a check that reads them is to run.
#[test]
fn outputs_that_are_gone_are_made_again_only_when_a_check_that_reads_them_runs() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let source = |name: &str, a: &str| {
        let src = store.path().join(name);
        let _ = fs::create_dir(&src);
        fs::write(src.join("a.txt"), a).unwrap();
        src
    };
    let data = |name: &str| {
        let dir = store.path().join(name);
        let _ = fs::create_dir(&dir);
        dir
    };
    let compile = acts(store.path(), "compile", &["take line a.txt", "write $OUT/copy $line"]);
    let link = acts(store.path(), "link", &["take line $OBJECTS/copy", "say linked $line"]);
    let test = acts(store.path(), "test", &["take line $BINARY", "say tested $line"]);
    let specs = |src: &Path, link_data: &str| {
        vec![
            Spec {
                consumes: [("OBJECTS".to_owned(), "z_compile".to_owned())].into(),
                ..spec("a_link", &link, &data(link_data))
            },
            Spec {
                each: [("BINARY".to_owned(), "z_compile".to_owned())].into(),
                ..spec("b_tests", &test, &data("data"))
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, src)
            },
        ]
    };
    let one = source("src1", "one\n");
    let nix = FakeNix::new(store.path(), specs(&one, "data"));
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let all = |compile: State, link: State, test: State| {
        vec![
            ("z_compile".to_owned(), compile),
            ("a_link".to_owned(), link),
            ("b_tests.copy".to_owned(), test),
        ]
    };
    let first = check(&nix, &options).unwrap();
    assert_eq!(
        states(&first),
        all(State::Succeeded, State::Succeeded, State::Succeeded),
        "{first:#?}"
    );
    let made = first.outcomes[0].record.output["outputs"]["path"]
        .as_str()
        .unwrap()
        .to_owned();

    // Other outputs replace the first, which are deleted.
    *nix.specs.borrow_mut() = specs(&source("src2", "two\n"), "data");
    let second = check(&nix, &options).unwrap();
    assert_eq!(
        states(&second),
        all(State::Succeeded, State::Succeeded, State::Succeeded)
    );
    assert!(!Path::new(&made).exists());

    // Back at the first source: every pass stands, the consumers keyed by the outputs the
    // producer's pass names, and nothing runs to make them.
    *nix.specs.borrow_mut() = specs(&one, "data");
    let realised = nix.realised.borrow().len();
    let back = check(&nix, &options).unwrap();
    assert_eq!(
        states(&back),
        all(State::Reused, State::Reused, State::Reused),
        "{back:#?}"
    );
    assert_eq!(back.outcomes[0].record.output["outputs"]["held"], false);
    assert_eq!(
        back.outcomes[1].record.output["consumes"]["OBJECTS"]["path"],
        made.as_str()
    );
    assert_eq!(nix.realised.borrow().len(), realised);
    assert!(!Path::new(&made).exists());

    // `provable run` needs the bytes, and says which check makes them.
    let error = prepare_run(
        &nix,
        &RunOptions {
            flake: PathBuf::from("."),
            check: "a_link".into(),
            command: vec![],
            state: state.path().into(),
            cache: options.cache.clone(),
        },
    )
    .unwrap_err();
    assert!(error.contains("run `provable prove z_compile` first"), "{error}");

    // A consumer that is to run needs them: the producer makes them first, and says why;
    // the member, whose pass stands, does not run.
    *nix.specs.borrow_mut() = specs(&one, "other-data");
    let needed = check(&nix, &options).unwrap();
    assert_eq!(
        states(&needed),
        all(State::Succeeded, State::Succeeded, State::Reused),
        "{needed:#?}"
    );
    let producer = &needed.outcomes[0].record;
    assert_eq!(producer.output["reuse"]["outcome"], "outputs_gone");
    assert_eq!(producer.output["outputs"]["path"], made.as_str());
    assert!(Path::new(&made).exists());
}

/// Nothing large accrues with each run: a failed check keeps one scratch folder, its latest
/// failure's, which its next step removes; a pass leaves none, nor its run's folder; a
/// scratch folder whose check never runs again goes after 7 days; and `provable run` keeps
/// one per check.
#[test]
fn a_check_keeps_one_scratch_folder_and_a_pass_keeps_none() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let failing = acts(store.path(), "failing", &["exit 1"]);
    let passing = acts(store.path(), "passing", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &failing, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let scratch = |report: &crate::check::Report| report.outcomes[0].record.output["scratch"].clone();
    let kept = |report: &crate::check::Report| PathBuf::from(scratch(report)["kept"].as_str().expect("a kept folder"));

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("unit".into(), State::Failed)]);
    let one = kept(&first);
    assert!(one.join("inputs/a.txt").exists());
    assert_eq!(
        first.outcomes[0].record.cause.as_ref().unwrap().details["scratch"],
        one.to_str().unwrap()
    );

    // The next failure keeps its own and removes the earlier one, with its run's folder.
    let second = check(&nix, &options).unwrap();
    let two = kept(&second);
    assert_eq!(scratch(&second)["removed"], one.to_str().unwrap());
    assert!(!one.parent().unwrap().exists() && two.exists());

    // A pass removes it and keeps none: its run's folder is gone too.
    *nix.specs.borrow_mut() = vec![spec("unit", &passing, &src)];
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), [("unit".into(), State::Succeeded)]);
    assert_eq!(scratch(&third), serde_json::json!({ "removed": two.to_str().unwrap() }));
    assert!(!two.parent().unwrap().exists());
    let run_folder = std::env::temp_dir().join(format!("provable-{}", third.run));
    assert!(!run_folder.exists());
    assert!(fs::read_dir(cache.path().join("scratch")).unwrap().next().is_none());

    // A check that fails and never runs again: another check's step removes its scratch
    // folder once it is 7 days old.
    *nix.specs.borrow_mut() = vec![spec("gone", &failing, &src)];
    let left = kept(&check(&nix, &options).unwrap());
    let named = crate::scratch::kept(cache.path(), &PathBuf::from(".").canonicalize().unwrap(), "gone");
    assert_eq!(fs::read_to_string(&named).unwrap(), left.to_str().unwrap());
    File::options()
        .write(true)
        .open(&named)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - crate::scratch::TTL - std::time::Duration::from_secs(60))
        .unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &passing, &src)];
    let later = check(&nix, &options).unwrap();
    assert_eq!(
        scratch(&later)["expired"],
        serde_json::json!([{ "scratch": left.to_str().unwrap(), "unused_days": 7 }])
    );
    assert!(!left.exists() && !named.exists());

    // `provable run` keeps the scratch folder of its last run of a check, and no more.
    let run = || {
        prepare_run(
            &nix,
            &RunOptions {
                flake: PathBuf::from("."),
                check: "unit".into(),
                command: vec![],
                state: state.path().into(),
                cache: options.cache.clone(),
            },
        )
        .unwrap()
    };
    let earlier = run().scratch;
    let latest = run().scratch;
    assert!(!earlier.exists() && latest.exists());
    fs::remove_dir_all(latest.parent().unwrap()).unwrap();
}

/// Outputs let go for the cache budget are never those of another checkout in which a run
/// is going on: that run holds them to read them (time to explain, case 38: a run in one
/// repository evicted what a run in another had made a moment before). Once that run has
/// ended, they go.
#[test]
fn outputs_of_a_checkout_whose_run_is_going_on_are_not_evicted_by_another() {
    use crate::roots::{evict_outputs, hold_outputs, outputs_root, run_lock};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let made = |name: &str| {
        let path = store.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("made"), name).unwrap();
        path.display().to_string()
    };
    let (here, there) = (Path::new("/checkouts/here"), Path::new("/checkouts/there"));
    // Another checkout's run holds its compile's outputs, and is going on.
    let theirs = made("theirs-compile-outputs");
    let their_root = outputs_root(cache.path(), there, "compile");
    let (running, _) = run_lock(cache.path(), there, "run-there").unwrap();
    hold_outputs(&nix, &their_root, &theirs).unwrap();
    // This checkout's run makes outputs, and is over the budget by everything held.
    let ours = made("ours-compile-outputs");
    let our_root = outputs_root(cache.path(), here, "compile");
    hold_outputs(&nix, &our_root, &ours).unwrap();
    let evicted = evict_outputs(&nix, cache.path(), &our_root, u64::MAX).unwrap();
    assert!(evicted.is_empty(), "{evicted:?}");
    assert!(Path::new(&theirs).exists() && their_root.exists());
    // Their run ended: now they go.
    drop(running);
    let evicted = evict_outputs(&nix, cache.path(), &our_root, u64::MAX).unwrap();
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].released.path, theirs);
    assert!(!Path::new(&theirs).exists() && Path::new(&ours).exists());
}

/// The outputs checks hold count toward the cache budget: when it is passed, the least
/// recently used outputs of other checks are let go and deleted, never the ones just made,
/// and their passes stand.
#[test]
fn outputs_count_toward_the_cache_budget_and_the_least_recently_used_go_first() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/made 0123456789 $0"]);
    let producing = |name: &str| Spec {
        outputs: Some("OUT".into()),
        ..spec(name, &make, &src)
    };
    let nix = FakeNix::new(store.path(), vec![producing("a"), producing("b"), producing("c")]);
    // Room for two of the three outputs, which are the same size.
    let size = 11 + make.len() as u64 + 1;
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(2 * size),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let outputs = |index: usize| report.outcomes[index].record.output["outputs"].clone();
    let path = |index: usize| PathBuf::from(outputs(index)["path"].as_str().unwrap());
    assert_eq!(crate::roots::outputs_bytes(cache.path()), 2 * size);
    // The third pushed the first out; the second and third are held.
    let evicted = outputs(2)["evicted"].clone();
    assert_eq!(evicted.as_array().unwrap().len(), 1, "{evicted}");
    assert_eq!(evicted[0]["root"], outputs(0)["root"]);
    assert_eq!(evicted[0]["bytes"], size);
    assert_eq!(
        evicted[0]["released"],
        serde_json::json!({ "path": path(0).to_str().unwrap(), "deleted": true })
    );
    assert!(!path(0).exists() && path(1).exists() && path(2).exists());
    assert!(outputs(0).get("evicted").is_none() && outputs(1).get("evicted").is_none());

    // The pass whose outputs went stands.
    let again = check(&nix, &options).unwrap();
    assert_eq!(
        states(&again),
        [
            ("a".into(), State::Reused),
            ("b".into(), State::Reused),
            ("c".into(), State::Reused)
        ]
    );
    assert_eq!(again.outcomes[0].record.output["outputs"]["held"], false);
}

/// Committed content that a command generates, such as a pin of the machine's tools: the
/// check passes only when what it generates is what is committed, says which lines differ
/// when it is not, and `provable update` writes the generated files into the working tree.
/// With `always` it runs every time, so a machine that changed is noticed; a check that
/// `needs` it does not start when it failed; and the gate still reads its pass.
#[test]
fn generated_content_must_be_what_is_committed_and_update_writes_it() {
    use crate::gate::{GateOptions, gate};
    use crate::run::update;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    // A fact of the machine, outside every key. It is in the store's folder, and no input,
    // because a check reads nothing of the home folder, and where a check runs these tests
    // every temporary folder is inside its home.
    let fact = store.path().join("tool_version");
    fs::write(&fact, "1\n").unwrap();
    let source = |name: &str, pin: Option<&str>| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), "one").unwrap();
        if let Some(pin) = pin {
            fs::write(src.join("pin.txt"), pin).unwrap();
        }
        src
    };
    let observe = acts(
        store.path(),
        "observe",
        &[
            &format!("take version {}", fact.display()),
            "write $GENERATED/pin.txt tool $version",
        ],
    );
    let build = acts(store.path(), "build", &[]);
    let specs = |src: &Path| {
        vec![
            Spec {
                needs: vec!["z_pin".into()],
                ..spec("a_build", &build, src)
            },
            Spec {
                generates: Some("GENERATED".into()),
                always: true,
                ..spec("z_pin", &observe, src)
            },
        ]
    };
    let one = source("src1", Some("tool 1\n"));
    let nix = FakeNix::new(store.path(), specs(&one));
    let options = Options {
        flake: tree.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let both = |pin: State, build: State| vec![("z_pin".to_owned(), pin), ("a_build".to_owned(), build)];

    // What it generates is what is committed: it passes, and the check that needs it runs.
    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), both(State::Succeeded, State::Succeeded), "{first:#?}");
    let pin = &first.outcomes[0].record;
    assert_eq!(pin.output["generated"], serde_json::json!({ "files": ["pin.txt"] }));
    let key = pin.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["schema"], "provable.pass.v11");
    assert_eq!(pass["key_inputs"]["generates"], "GENERATED");

    // It runs every time, pass or no pass, and says so; the other check is reused.
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), both(State::Succeeded, State::Reused));
    assert_eq!(
        second.outcomes[0].record.output["reuse_summary"],
        "ran: it runs every time (always)"
    );

    // Naming a check alone brings the checks it needs with it.
    let alone = Options {
        only: vec!["a_build".into()],
        flake: options.flake.clone(),
        state: options.state.clone(),
        cache: options.cache.clone(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    assert_eq!(
        states(&check(&nix, &alone).unwrap()),
        both(State::Succeeded, State::Reused)
    );

    // The machine changes: the check fails, names the lines and the command that fixes it,
    // and the check that needs it does not start, though it has a pass.
    fs::write(&fact, "2\n").unwrap();
    let third = check(&nix, &options).unwrap();
    assert_eq!(states(&third), both(State::Failed, State::NotStarted), "{third:#?}");
    let cause = third.outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "generated_differs");
    assert_eq!(
        cause.summary,
        "z_pin: what is committed is not what it generates (pin.txt: -tool 1 +tool 2); run `provable update z_pin`"
    );
    assert_eq!(
        cause.details["files"],
        serde_json::json!([{ "path": "pin.txt", "committed": true, "lines": ["-tool 1", "+tool 2"] }])
    );
    let waiting = third.outcomes[1].record.cause.clone().unwrap();
    assert_eq!(waiting.code, "needed_not_passed");
    assert_eq!(waiting.details["needs"], "z_pin");

    // The gate runs nothing and reads the commit: the pin it holds did pass.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["z_pin".to_owned(), "a_build".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gate_options = GateOptions {
        flake: PathBuf::from("."),
        state: state.path().into(),
        target: "main".into(),
        commit: None,
        cache: Default::default(),
        cache_root: PathBuf::from("/nonexistent/provable-cache"),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    assert!(gate(&nix, &gate_options).unwrap().admission.admitted);

    // `provable update` writes what is generated into the working tree, and nothing when it
    // is already there.
    let run_options = RunOptions {
        flake: tree.path().into(),
        check: String::new(),
        command: vec![],
        state: state.path().into(),
        cache: options.cache.clone(),
    };
    fs::write(tree.path().join("pin.txt"), "tool 1\n").unwrap();
    let updated = update(&nix, &run_options, &[]).unwrap();
    assert_eq!(updated.len(), 1);
    assert_eq!(
        (updated[0].check.as_str(), &updated[0].files),
        ("z_pin", &vec![("pin.txt".to_owned(), true)])
    );
    assert_eq!(fs::read_to_string(tree.path().join("pin.txt")).unwrap(), "tool 2\n");
    let again = update(&nix, &run_options, &["z_pin".into()]).unwrap();
    assert_eq!(again[0].files, [("pin.txt".to_owned(), false)]);
    let error = update(&nix, &run_options, &["a_build".into()]).unwrap_err();
    assert!(error.contains("not a check that declares `generates`"), "{error}");

    // Committed as updated: everything passes, the build under a key that holds the new pin.
    *nix.specs.borrow_mut() = specs(&source("src2", Some("tool 2\n")));
    let fourth = check(&nix, &options).unwrap();
    assert_eq!(states(&fourth), both(State::Succeeded, State::Succeeded), "{fourth:#?}");
    assert_eq!(
        fourth.outcomes[1].record.output["reuse"]["changed"],
        serde_json::json!(["inputs"])
    );

    // A generated file that is not in the inputs, and a command that generates nothing.
    *nix.specs.borrow_mut() = specs(&source("src3", None));
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert!(
        cause.summary.contains("pin.txt is not in its inputs"),
        "{}",
        cause.summary
    );
    let mut silent = specs(&one);
    silent[1].command = vec![build.clone()];
    *nix.specs.borrow_mut() = silent;
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "generated_nothing");

    // A check that needs one the flake does not declare is refused before anything runs.
    *nix.specs.borrow_mut() = vec![specs(&one).remove(0)];
    let error = check(&nix, &options).unwrap_err();
    assert!(error.contains("needs \"z_pin\", which is not declared"), "{error}");
}

/// A host check takes its tools from the machine: its program may be outside the store, and
/// it is given the caller's home folder and the system's `PATH`, which the step records.
/// Without `host`, a program outside the store cannot be keyed; with a shell, it is refused.
#[test]
fn a_host_check_runs_a_program_of_the_machine_with_the_callers_home() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let machine = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let home = std::env::var("HOME").unwrap();
    // HOME is the caller's, not the scratch folder, and PATH the system's.
    let tool = acts(
        machine.path(),
        "tool",
        &[
            "is $HOME $1",
            &format!("is $PATH {}", crate::check::HOST_PATH),
            // The machine's own time zone, locale and OpenSSL settings: nothing is pinned.
            "empty $TZ$LC_ALL$OPENSSL_CONF",
            "take line a.txt",
            "say $line",
        ],
    );
    let on_host = |host: bool| Spec {
        host,
        command: vec![tool.clone(), home.clone()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![on_host(true)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    assert_eq!(
        record.output["host"],
        serde_json::json!({ "home": home, "path": crate::check::HOST_PATH })
    );
    let key = record.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["key_inputs"]["host"], true);
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);

    *nix.specs.borrow_mut() = vec![on_host(false)];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "unkeyable_check");
    assert!(cause.summary.contains("not a host check"), "{}", cause.summary);

    let shell = ShellRef {
        path: format!("{}/shell", store.path().display()),
        drv: "shell.drv".into(),
    };
    *nix.specs.borrow_mut() = vec![Spec {
        shell: Some(shell),
        ..on_host(true)
    }];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "host_refused");
}

/// A consumer that writes beside what it reads names the variable in `copies`: it is given
/// a writable copy in its scratch folder, and the outputs in the store are left as they were.
#[test]
fn a_consumer_may_take_a_writable_copy_of_what_it_consumes() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let compile = acts(store.path(), "compile", &["take line a.txt", "write $OUT/copy $line"]);
    // Writes beside what it reads, which the store would refuse.
    let test = acts(
        store.path(),
        "test",
        &[
            "take line $BUILD/copy",
            "write $BUILD/result result $line",
            "say at $BUILD",
        ],
    );
    let specs = |copies: &[&str]| {
        vec![
            Spec {
                consumes: [("BUILD".to_owned(), "z_compile".to_owned())].into(),
                copies: copies.iter().map(|c| c.to_string()).collect(),
                ..spec("a_test", &test, &src)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("z_compile", &compile, &src)
            },
        ]
    };
    let nix = FakeNix::new(store.path(), specs(&["BUILD"]));
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let consumer = &report.outcomes[1].record;
    let made = PathBuf::from(report.outcomes[0].record.output["outputs"]["path"].as_str().unwrap());
    // The record names the outputs consumed; the command was given a copy, and wrote to it.
    assert_eq!(consumer.output["consumes"]["BUILD"]["path"], made.to_str().unwrap());
    let log = fs::read_to_string(report.run_dir.join("logs/a_test.log")).unwrap();
    assert!(
        log.contains("/consumed/BUILD") && !log.contains(made.to_str().unwrap()),
        "{log}"
    );
    assert!(phase_names(consumer).contains(&"copy_consumed".to_owned()));
    assert!(!made.join("result").exists());
    let key = consumer.key.clone().unwrap();
    let pass: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("verdicts/{key}.json"))).unwrap()).unwrap();
    assert_eq!(pass["key_inputs"]["copies"], serde_json::json!(["BUILD"]));

    // Taking a copy or not is a key field, and a variable it does not consume is refused.
    *nix.specs.borrow_mut() = specs(&[]);
    let plain = check(&nix, &options).unwrap();
    assert_eq!(
        plain.outcomes[1].record.output["reuse"]["changed"],
        serde_json::json!(["copies"])
    );
    *nix.specs.borrow_mut() = specs(&["OTHER"]);
    let cause = check(&nix, &options).unwrap().outcomes[1].record.cause.clone().unwrap();
    assert_eq!(cause.code, "consumes_refused");
}

/// A folder outside every temporary folder a test is given, as the system names it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
const OUTSIDE: &str = if cfg!(target_os = "macos") {
    "/private/tmp"
} else {
    "/tmp"
};

fn registered(id: u64, bytes: u64, built_here: bool, signers: &[&str]) -> crate::nix::Registered {
    crate::nix::Registered {
        id,
        path: format!("/nix/store/{id:032}-p{id}"),
        nar_size: bytes,
        built_here,
        signers: signers.iter().map(|s| s.to_string()).collect(),
    }
}

/// What the store gained while a step ran is observed phase by phase, from the store's own
/// numbering: what its inputs, its shell and its command had Nix fetch or build, by where
/// each came from. The rule: what Nix did for a step after a garbage collection is
/// evidence, not something a cut network hides.
#[test]
fn a_step_says_what_the_store_gained_while_it_ran() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(store.path(), "tool", &["say ran"]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            realise: vec![],
            ..spec("unit", &tool, &src)
        }],
    );
    // Before anything, the store had registered one path; then its inputs were built here,
    // its shell was fetched, and the command had two paths fetched or copied in.
    *nix.registrations.borrow_mut() = Some(vec![registered(1, 9, true, &[])]);
    nix.registers.borrow_mut().extend([
        vec![],
        vec![registered(2, 100, true, &[])],
        vec![registered(3, 5000, false, &["cache.example-1", "other-1"])],
        vec![
            registered(4, 3, false, &["cache.example-1"]),
            registered(5, 7, false, &[]),
        ],
    ]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let said = &report.outcomes[0].record.output["store"];
    assert_eq!(
        said["realise"],
        serde_json::json!({"paths": 1, "bytes": 100, "from": {"built_here": {"paths": 1, "bytes": 100}},
            "largest": [{"path": registered(2, 0, true, &[]).path, "bytes": 100, "from": "built_here"}],
            "removed": {"paths": 0, "bytes": 0}, "held": {"paths": 2, "bytes": 109}})
    );
    // A path is said to come from the first key that signed it.
    assert_eq!(
        said["prepare"]["from"],
        serde_json::json!({"cache.example-1": {"paths": 1, "bytes": 5000}})
    );
    assert_eq!(
        (&said["command"]["paths"], &said["command"]["bytes"]),
        (&2.into(), &10.into())
    );
    assert_eq!(
        said["command"]["from"]["unsigned"],
        serde_json::json!({"paths": 1, "bytes": 7})
    );
    // Largest first.
    assert_eq!(said["command"]["largest"][0]["bytes"], 7);
    assert!(said.get("unread").is_none(), "{said}");

    // Reused, the step runs nothing and fetches nothing, and reads no store.
    let again = check(&nix, &options).unwrap();
    assert_eq!(states(&again), [("unit".into(), State::Reused)]);
    assert!(!again.outcomes[0].record.output.contains_key("store"));

    // A store that cannot be read is said so, and the step is what it would have been.
    *nix.registrations.borrow_mut() = None;
    let other = acts(store.path(), "other", &["say ran"]);
    *nix.specs.borrow_mut() = vec![Spec {
        realise: vec![],
        ..spec("unit", &other, &src)
    }];
    let unread = check(&nix, &options).unwrap();
    assert_eq!(states(&unread), [("unit".into(), State::Succeeded)]);
    assert_eq!(
        unread.outcomes[0].record.output["store"],
        serde_json::json!({"unread": "the store's database could not be read"})
    );

    // A collection: the command took two paths from the store, which the phase says as
    // removed, by how many and their bytes, beside what the store holds after.
    let (kept, gone_a, gone_b) = (
        registered(10, 1000, true, &[]),
        registered(11, 1000, true, &[]),
        registered(12, 500, true, &[]),
    );
    *nix.registrations.borrow_mut() = Some(vec![kept, gone_a.clone(), gone_b.clone()]);
    nix.collects
        .borrow_mut()
        .extend([vec![], vec![], vec![], vec![gone_a.path, gone_b.path]]);
    let collector = acts(store.path(), "collector", &["say collected"]);
    *nix.specs.borrow_mut() = vec![Spec {
        realise: vec![],
        ..spec("unit", &collector, &src)
    }];
    let collected = check(&nix, &options).unwrap();
    let said = &collected.outcomes[0].record.output["store"];
    assert_eq!(
        said["command"]["removed"],
        serde_json::json!({"paths": 2, "bytes": 1500}),
        "{said}"
    );
    assert_eq!(said["command"]["held"], serde_json::json!({"paths": 1, "bytes": 1000}));
    assert_eq!(said["prepare"]["removed"], serde_json::json!({"paths": 0, "bytes": 0}));
}

/// The store's database is read as Nix lays it out: rows numbered in the order they are
/// registered, whether each was built here, and the keys that signed it. Another layout is
/// not read.
#[test]
fn the_stores_database_says_what_was_registered_after_a_point() {
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(state.path().join("db")).unwrap();
    fs::write(state.path().join("db/schema"), "10").unwrap();
    let db = rusqlite::Connection::open(state.path().join("db/db.sqlite")).unwrap();
    // The table as Nix 2 makes it (`src/libstore/schema.sql`).
    db.execute_batch(
        "CREATE TABLE ValidPaths (
            id integer primary key autoincrement not null,
            path text unique not null,
            hash text not null,
            registrationTime integer not null,
            deriver text,
            narSize integer,
            ultimate integer,
            sigs text,
            ca text
        );
        INSERT INTO ValidPaths (path, hash, registrationTime, narSize, ultimate, sigs) VALUES
            ('/nix/store/a', 'h', 1, 10, NULL, NULL),
            ('/nix/store/b', 'h', 2, 20, 1, ''),
            ('/nix/store/c', 'h', 3, NULL, 0, 'cache.example-1:AAAA other-1:BBBB');",
    )
    .unwrap();
    drop(db);
    let read = crate::nix::registered_in(state.path(), None).unwrap();
    assert_eq!((read.newest, read.after.len()), (3, 0));
    let read = crate::nix::registered_in(state.path(), Some(1)).unwrap();
    assert_eq!(
        read.after,
        [
            registered_at(2, "/nix/store/b", 20, true, &[]),
            registered_at(3, "/nix/store/c", 0, false, &["cache.example-1", "other-1"])
        ]
    );
    assert!(
        crate::nix::registered_in(state.path(), Some(3))
            .unwrap()
            .after
            .is_empty()
    );

    fs::write(state.path().join("db/schema"), "11").unwrap();
    let refused = crate::nix::registered_in(state.path(), Some(0)).unwrap_err();
    assert!(
        refused.contains("says version 11, and only version 10 is read"),
        "{refused}"
    );

    // A phase that added more than are named names the largest.
    let many: Vec<crate::nix::Registered> = (1..=25).map(|id| registered(id, id * 10, true, &[])).collect();
    let added = crate::nix::Added::of(&many);
    assert_eq!((added.paths, added.largest.len()), (25, crate::nix::ADDED_LARGEST));
    assert_eq!((added.largest[0].bytes, added.largest[19].bytes), (250, 60));
}

fn registered_at(id: u64, path: &str, bytes: u64, built_here: bool, signers: &[&str]) -> crate::nix::Registered {
    crate::nix::Registered {
        path: path.into(),
        ..registered(id, bytes, built_here, signers)
    }
}

/// A check whose network provable cut is started with Nix told to substitute, and no other
/// check is told anything.
#[test]
fn a_check_whose_network_is_cut_still_has_the_nix_daemon_substitute() {
    // The rule: the Nix daemon is left reachable so that a confined check gets from Nix
    // what it asks for. Nix's command, finding no network of its own, turned the daemon's
    // fetching off, so on a machine whose garbage had been collected every check that
    // asked Nix for a build failed: what was gone had to be built from source, offline.
    use crate::confine::Confinement;
    let cut = Confinement::Provable {
        start: vec![],
        network_cut: true,
        home_hidden: true,
    };
    assert_eq!(cut.nix_config(None).as_deref(), Some("substitute = true"));
    // Said first, so a setting the check's own shell gives still decides.
    assert_eq!(
        cut.nix_config(Some("substitute = false\nsandbox = true")).as_deref(),
        Some("substitute = true\nsubstitute = false\nsandbox = true")
    );
    // Nothing is said where provable cut nothing: Nix finds the network as it is.
    let open = Confinement::Provable {
        start: vec![],
        network_cut: false,
        home_hidden: true,
    };
    let inherited = Confinement::Inherited {
        why: "a sandbox".into(),
    };
    for nothing_cut in [open, inherited, Confinement::Host, Confinement::None] {
        assert_eq!(nothing_cut.nix_config(Some("a = b")), None, "{nothing_cut:?}");
    }

    // And a check's command is started with it, when provable's confinement cut its
    // network: the step's log has what its environment held.
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let tool = acts(store.path(), "tool", &["say given:$NIX_CONFIG"]);
    let declared = |network: bool| Spec {
        realise: vec![],
        network,
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let log = fs::read_to_string(report.run_dir.join("logs/unit.log")).unwrap();
    let network = report.outcomes[0].record.output["network"].as_str().unwrap().to_owned();
    let given = match network.as_str() {
        "cut" => "given:substitute = true",
        _ => "given:",
    };
    assert!(log.lines().any(|line| line == given), "{network}: {log}");
    // A check that declares its network is given nothing.
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    let log = fs::read_to_string(report.run_dir.join("logs/unit.log")).unwrap();
    assert!(log.lines().any(|line| line == "given:"), "{log}");
}

/// A check that is not a host check writes only in the folders provable gave it and signals
/// only what it started; a host check is not confined. Provable's own sandbox is applied
/// unless provable already runs in one that forbids it, and the record says which.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_is_confined_to_its_folders_and_a_host_check_is_not() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Outside every folder a sandbox around this test could allow, and beside this test's
    // own folders, which only provable's own profile denies.
    let far = PathBuf::from(format!("{}/provable_escape_{}", OUTSIDE, std::process::id()));
    let near = elsewhere.path().join("escaped");
    let mut bystander = std::process::Command::new(test_tool_as(elsewhere.path(), "bystander"))
        .args(["--wait", "60"])
        .spawn()
        .unwrap();
    let bystander_id = bystander.id().to_string();
    // Its own folders take writes; the rest is attempted, and the command passes either way.
    let tool = acts(
        store.path(),
        "tool",
        &[
            "write $TMPDIR/in in && write here in && write /dev/null in || exit 1",
            "write $1 out || say refused",
            "write $2 out || say refused",
            "signal $3 || say refused",
        ],
    );
    let declared = |host: bool| Spec {
        host,
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            bystander_id.clone(),
        ],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    let by = record.output["confined"].as_str().unwrap().to_owned();
    // `none`: a provable built where there was nothing to confine with (Linux, without
    // bubblewrap), which confines nothing and says so.
    assert!(["provable", "inherited", "none"].contains(&by.as_str()), "{by}");
    if by != "none" {
        assert!(!far.exists(), "a write outside every allowed folder went through");
    }
    // Provable's own confinement denies what a sandbox around this test allows.
    assert_eq!(near.exists(), by != "provable");
    if by == "provable" {
        assert!(bystander.try_wait().unwrap().is_none(), "another process was signalled");
    }

    // The same command as a host check: nothing of provable's confines it.
    let _ = fs::remove_file(&near);
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    assert_eq!(states(&report), [("unit".into(), State::Succeeded)], "{report:#?}");
    assert!(!report.outcomes[0].record.output.contains_key("confined"));
    assert!(near.exists());

    // A flake may say its checks run only under provable's own confinement. Where provable
    // gives it the check runs as before; where it cannot (inside another sandbox, or built
    // without the means) the check does not run, and says why and where to run it. A host
    // check is the declared exception either way.
    nix.require_confined.set(true);
    let again = Spec {
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            "0".into(),
        ],
        ..declared(false)
    };
    *nix.specs.borrow_mut() = vec![again];
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    if by == "provable" {
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
    } else {
        assert_eq!(record.state, State::Failed);
        let cause = record.cause.as_ref().unwrap();
        assert_eq!(cause.code, "not_confined");
        assert!(
            cause.summary.contains("provable.requireConfined") && cause.summary.contains("outside that sandbox"),
            "{}",
            cause.summary
        );
        assert_eq!(cause.details["confined"], by.as_str());
    }
    let host = Spec {
        command: vec![
            tool.clone(),
            far.display().to_string(),
            near.display().to_string(),
            "1".into(),
        ],
        ..declared(true)
    };
    *nix.specs.borrow_mut() = vec![host];
    assert!(check(&nix, &options).unwrap().all_passed());
    nix.require_confined.set(false);
    let _ = fs::remove_file(&far);
    let _ = bystander.kill();
    let _ = bystander.wait();
}

/// The profile allows writes under the given folders and a few devices, denies the rest,
/// and denies signals to processes outside the sandbox. Asked to cut the network, it
/// denies that too, operation by operation, but for loopback, the check's own folders and
/// the sockets it is told to keep.
#[test]
fn the_sandbox_profile_names_only_the_checks_folders() {
    let folders = [PathBuf::from("/scratch/a \"b\""), PathBuf::from("/slot")];
    let profile = crate::confine::profile(&folders, None, None);
    // With a folder hidden: nothing in it is read but the check's own folders there and
    // what is excepted, and the folders on the way to those are passed through, not listed.
    let hidden = crate::confine::Hidden {
        folder: PathBuf::from("/home/someone"),
        but: vec![PathBuf::from("/home/someone/store")],
    };
    let inside = [
        PathBuf::from("/home/someone/work/.provable/scratch"),
        PathBuf::from("/slot"),
    ];
    let without = crate::confine::profile(&inside, None, None);
    let with = crate::confine::profile(&inside, None, Some(&hidden));
    assert!(with.starts_with(&without));
    assert_eq!(
        &with[without.len()..],
        "(deny file-read* (subpath \"/home/someone\"))\n\
         (allow file-read* (subpath \"/home/someone/work/.provable/scratch\") (subpath \"/home/someone/store\"))\n\
         (allow file-read-metadata (literal \"/home/someone\") (literal \"/home/someone/work\") \
         (literal \"/home/someone/work/.provable\"))\n"
    );
    assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
    assert!(profile.contains(r#"(subpath "/scratch/a \"b\"") (subpath "/slot") (literal "/dev/null")"#));
    assert!(profile.ends_with("(deny signal)\n(allow signal (target self) (target same-sandbox))\n"));
    assert!(!profile.contains("network"));

    let cut = crate::confine::profile(&folders, Some(&[PathBuf::from("/run/daemon.socket")]), None);
    assert!(cut.starts_with(&profile));
    assert_eq!(
        &cut[profile.len()..],
        "(deny network*)\n(allow network-bind (local ip \"*:*\"))\n\
         (allow network-inbound (local ip \"localhost:*\"))\n\
         (allow network-outbound (remote ip \"localhost:*\"))\n\
         (allow network-bind network-inbound network-outbound (subpath \"/scratch/a \\\"b\\\"\") (subpath \"/slot\"))\n\
         (allow network-outbound (literal \"/run/daemon.socket\"))\n"
    );
    // No rule gives the whole network to a local address: an outbound connection's local
    // end is unbound, and such a rule lets every one through.
    assert!(!cut.contains("(allow network* "));
}

/// A check reaches no network unless it declares one: under provable's profile, a service
/// of the machine outside its folders does not answer it, while its own loopback does, and
/// the same command with `network = true` reaches both. The record says which it was, and
/// the declaration is in the key.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_reaches_no_network_unless_it_declares_one() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    // Outside every temporary folder a sandbox around this test would give the check.
    let outside = PathBuf::from(format!("{}/provable_service_{}.sock", OUTSIDE, std::process::id()));
    let _ = fs::remove_file(&outside);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // A service of the machine, as a socket outside the check's folders; and a listener on
    // loopback, as a test's own server is.
    let service = std::os::unix::net::UnixListener::bind(&outside);
    let own = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = own.local_addr().unwrap().port().to_string();
    // 3: loopback did not answer. Otherwise: whether the service did, said as a tool says it.
    let tool = acts(
        store.path(),
        "tool",
        &[
            "reach tcp 127.0.0.1:$2 || exit 3",
            "reach unix $1 || fail 6 tool: (6) Could not resolve host: api.example",
        ],
    );
    let declared = |network: bool| Spec {
        network,
        command: vec![tool.clone(), outside.display().to_string(), port.clone()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared(false)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    let said = record.output["network"].as_str().unwrap().to_owned();
    match (record.output["confined"].as_str().unwrap(), service.is_ok()) {
        // In namespaces of its own (Linux), a check has a loopback of its own: the test's
        // listener, on the machine's loopback, does not answer it. The service's socket is
        // a file, which namespaces do not hide, so it is never reached for here.
        ("provable", _) if cfg!(target_os = "linux") => {
            assert_eq!(said, "cut");
            assert_eq!(record.state, State::Failed, "{record:#?}");
            assert_eq!(record.cause.as_ref().unwrap().details["exit_code"], 3, "{record:#?}");
        }
        // Provable's own profile (macOS): the service is cut off, and loopback answered
        // (not 3).
        ("provable", true) => {
            assert_eq!(said, "cut");
            assert_eq!(record.state, State::Failed, "{record:#?}");
            let cause = record.cause.as_ref().unwrap();
            assert_eq!(cause.details["exit_code"], 6, "{record:#?}");
            // The log names a host; the summary says why it did not answer and what to declare.
            assert!(
                cause.summary.contains("reached for a network, which is cut")
                    && cause.summary.contains("`network = true`")
                    && cause.summary.contains("Could not resolve host: api.example"),
                "{}",
                cause.summary
            );
            assert_eq!(
                cause.details["network_refused"][0],
                "tool: (6) Could not resolve host: api.example"
            );
        }
        // A sandbox around this test, which provable cannot add to: the record says the
        // network is not cut by provable, whatever that sandbox allows.
        _ => assert_eq!(said, "open"),
    }

    // Declared: the same command reaches both, the record says so, and the key differs.
    *nix.specs.borrow_mut() = vec![declared(true)];
    let report = check(&nix, &options).unwrap();
    let record = &report.outcomes[0].record;
    assert_eq!(record.output["network"], "declared");
    if record.output["confined"] == "provable" && service.is_ok() {
        assert_eq!(record.state, State::Succeeded, "{record:#?}");
    }
    let key = |network: bool| {
        crate::check::key_inputs(&declared(network), "test-system", Default::default(), None)
            .key(nix.store())
            .unwrap()
    };
    assert_ne!(key(false), key(true));
    let _ = fs::remove_file(&outside);
}

/// A run whose checks make or read outputs holds its checkout's lock to its end: a second
/// such run in the checkout waits, says how long, and a run without outputs takes no lock.
#[test]
fn one_run_at_a_time_makes_or_reads_outputs_in_a_checkout() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let make = acts(store.path(), "make", &["write $OUT/made.txt made"]);
    let plain = acts(store.path(), "plain", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                outputs: Some("OUT".into()),
                ..spec("make", &make, &src)
            },
            spec("plain", &plain, &src),
        ],
    );
    let options = |only: &[&str]| Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: only.iter().map(|name| name.to_string()).collect(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let locks = cache.path().join("locks");

    // A run of a check without outputs takes no lock.
    let report = check(&nix, &options(&["plain"])).unwrap();
    assert_eq!(states(&report), [("plain".into(), State::Succeeded)], "{report:#?}");
    assert!(!locks.exists());

    // Another run holds the checkout's lock until this one has begun (it writes that it
    // began just before it asks for the lock), and for a while more: so this one waits for
    // it, however slow the machine is, then runs.
    let (held, waited) = crate::roots::run_lock(cache.path(), &flake, "earlier").unwrap();
    assert_eq!(waited, None);
    let runs = state.path().join("runs");
    let begun = move || {
        fs::read_dir(&runs)
            .map(|runs| {
                runs.flatten()
                    .filter(|run| run.path().join("run.json").exists())
                    .count()
            })
            .unwrap_or(0)
    };
    let before = begun();
    let holder = std::thread::spawn(move || {
        while begun() == before {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
    });
    let report = check(&nix, &options(&["make"])).unwrap();
    holder.join().unwrap();
    assert_eq!(states(&report), [("make".into(), State::Succeeded)], "{report:#?}");
    let seconds = report.outcomes[0].record.output["waited_for_run_seconds"]
        .as_f64()
        .unwrap();
    assert!(seconds >= 0.2, "{seconds}");
    // The lock names the run that held it last, and is free again.
    let named = fs::read_to_string(fs::read_dir(&locks).unwrap().next().unwrap().unwrap().path()).unwrap();
    assert_eq!(named, format!("{} {}\n", report.run, std::process::id()));
    let report = check(&nix, &options(&["make"])).unwrap();
    assert_eq!(states(&report), [("make".into(), State::Reused)], "{report:#?}");
    assert!(!report.outcomes[0].record.output.contains_key("waited_for_run_seconds"));
}

/// A check that names a machine-wide lock holds it while its command runs: a second check
/// naming it, in any checkout, waits, and its record says how long and for whom. The wait
/// is no part of the command's timeout, and an interrupt ends it.
#[test]
fn a_check_holds_the_machine_wide_locks_it_names() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let tool = acts(store.path(), "tool", &[]);
    let locking = |names: &[&str]| Spec {
        exclusive: names.iter().map(|name| name.to_string()).collect(),
        // Shorter than the wait below: waiting for a lock does not use it up.
        timeout: Some(1),
        ..spec("measure", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![locking(&["screen", "app"])]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };

    // Another check holds one of the locks until this check has taken the lock before it
    // (they are taken in sorted order, and a lock taken names its holder), and for a
    // while longer than this check's timeout after that: so this check waits for `screen`
    // past its timeout however slow the machine is.
    let held = crate::roots::exclusive(
        cache.path(),
        &["screen".into()],
        "run earlier, check other, in /elsewhere",
        None,
    )
    .unwrap();
    let before = cache.path().join("locks/exclusive-app");
    let holder = std::thread::spawn(move || {
        while fs::read_to_string(&before).unwrap_or_default().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(1200));
        drop(held);
    });
    let report = check(&nix, &options).unwrap();
    holder.join().unwrap();
    assert_eq!(states(&report), [("measure".into(), State::Succeeded)], "{report:#?}");
    let record = &report.outcomes[0].record;
    // In sorted order: `app` was free, `screen` was waited for.
    let taken = record.output["exclusive"].as_array().unwrap();
    assert_eq!(
        taken[0],
        serde_json::json!({ "name": "app", "waited_seconds": null, "holder": null })
    );
    assert_eq!(taken[1]["name"], "screen");
    assert!(taken[1]["waited_seconds"].as_f64().unwrap() >= 1.0, "{taken:?}");
    assert_eq!(taken[1]["holder"], "run earlier, check other, in /elsewhere");
    assert!(phase_names(record).contains(&"exclusive".to_string()));
    // The lock names who held it last, and is not in the key: the pass is reused.
    let named = fs::read_to_string(cache.path().join("locks/exclusive-screen")).unwrap();
    assert!(
        named.starts_with(&format!("run {}, check measure, in ", report.run)),
        "{named}"
    );
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);
    *nix.specs.borrow_mut() = vec![locking(&["screen"])];
    assert_eq!(check(&nix, &options).unwrap().outcomes[0].record.state, State::Reused);

    // An interrupt while waiting: the check, changed so that it has no pass, did not start.
    *nix.specs.borrow_mut() = vec![Spec {
        command: vec![tool.clone(), "again".into()],
        ..locking(&["screen"])
    }];
    let held = crate::roots::exclusive(cache.path(), &["screen".into()], "another", None).unwrap();
    let flag = options.interrupted.clone();
    let interrupter = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let report = check(&nix, &options).unwrap();
    interrupter.join().unwrap();
    drop(held);
    assert_eq!(states(&report), [("measure".into(), State::NotStarted)], "{report:#?}");
    assert_eq!(report.outcomes[0].record.cause.as_ref().unwrap().code, "interrupted");

    // A name that cannot name a lock is refused.
    options.interrupted.store(false, std::sync::atomic::Ordering::SeqCst);
    *nix.specs.borrow_mut() = vec![Spec {
        command: vec![tool.clone(), "again".into()],
        ..locking(&["../screen"])
    }];
    let cause = check(&nix, &options).unwrap().outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "exclusive_refused");
}

/// A git repository with one empty commit for each of `subjects` on its branch, and the
/// commits' ids, in order.
fn commits(repo: &Path, subjects: &[&str]) -> Vec<String> {
    let git = |args: &[&str]| run_in(repo, "git", args);
    git(&["init", "-q", "-b", "main"]);
    subjects
        .iter()
        .map(|subject| {
            git(&[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                subject,
            ]);
            git(&["rev-parse", "HEAD"]).trim().to_owned()
        })
        .collect()
}

/// A target's channel offers the outputs of a check it requires. The gate publishes an
/// admitted commit to a ref that is no branch, forward only; holds what the channel names
/// now and named before; and deletes what it no longer holds.
#[test]
fn an_admitted_commit_moves_the_targets_channel_forward() {
    use crate::channel::{Channel, Offer, Published};
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two", "three"]);
    // A commit beside the others, which none of them is after.
    run_in(repo.path(), "git", &["checkout", "-q", "-b", "side", &ids[0]]);
    let side = commits_more(repo.path(), "aside");
    run_in(repo.path(), "git", &["checkout", "-q", "main"]);

    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    // Each version of the check makes other outputs.
    let release = |version: &str| Spec {
        outputs: Some("OUT".into()),
        command: vec![
            acts(store.path(), "release", &["write $OUT/app.txt $1"]),
            version.into(),
        ],
        ..spec("release", "unused", &src)
    };
    let plain = acts(store.path(), "plain", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("plain", &plain, &src), release("v1")]);
    let target = |offers: &[(&str, &str)]| crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["release".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            offers
                .iter()
                .map(|(name, check)| (name.to_string(), crate::nix::Offered::Check(check.to_string())))
                .collect(),
        )]
        .into(),
        ..Default::default()
    };
    nix.targets
        .borrow_mut()
        .insert("main".into(), target(&[("app", "release")]));
    let checked = Options {
        flake: repo.path().into(),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let gated = |commit: &str| {
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(commit.into()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let named = || -> Channel {
        let json = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:channel.json"]);
        Channel::decode(json.as_bytes()).unwrap()
    };
    let links = || -> Vec<(String, PathBuf)> {
        let root = fs::read_dir(cache.path().join("roots"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.file_name().unwrap().to_str().unwrap().starts_with("channel-main-"))
            .unwrap();
        let mut links: Vec<_> = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter_map(|p| Some((p.file_name()?.to_str()?.to_owned(), fs::read_link(&p).ok()?)))
            .collect();
        links.sort();
        links
    };

    // No pass yet: the offer is not met, the commit not admitted, nothing published.
    let report = gated(&ids[0]);
    assert!(!report.admission.admitted && report.channel.is_none());
    let offer = report
        .admission
        .requirements
        .iter()
        .find(|r| r.kind == "channel")
        .unwrap();
    assert!(offer.why.as_ref().unwrap().contains("has no pass"), "{offer:?}");

    // Passed and admitted: the ref names the commit and the exact outputs.
    assert!(check(&nix, &checked).unwrap().all_passed());
    let report = gated(&ids[0]);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let Some(Ok(Published::Moved {
        reference,
        before: None,
        released,
        ..
    })) = &report.channel
    else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(reference, "refs/provable/channel/main");
    assert!(released.is_empty());
    let first = named();
    assert_eq!(
        (first.target.as_str(), first.commit.as_str()),
        ("main", ids[0].as_str())
    );
    let v1 = first.systems["test-system"].offers["app"].clone();
    let Offer::Check {
        check: of,
        nar_hash,
        pass,
        ..
    } = &v1
    else {
        panic!("{v1:?}")
    };
    assert_eq!(of, "release");
    assert_eq!(
        fs::read_to_string(Path::new(v1.path()).join("app.txt")).unwrap(),
        "v1\n"
    );
    assert!(nar_hash.starts_with("sha256-") && pass.starts_with("verdicts/"));
    let flake = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:flake.nix"]);
    assert_eq!(flake, crate::channel::FLAKE);
    // No branch: only a ref of provable's own.
    assert_eq!(run_in(repo.path(), "git", &["branch", "--list", "*channel*"]), "");
    assert_eq!(
        links(),
        [("current-test-system-app".to_owned(), PathBuf::from(&v1.path()))]
    );
    // The same commit again changes nothing.
    assert!(matches!(gated(&ids[0]).channel, Some(Ok(Published::Unchanged { .. }))));

    // A later commit with other outputs: the channel moves, and holds the ones before too.
    // The check's own root let v1 go, but the channel holds it, so it is not deleted.
    *nix.specs.borrow_mut() = vec![spec("plain", &plain, &src), release("v2")];
    assert!(check(&nix, &checked).unwrap().all_passed());
    assert!(matches!(
        gated(&ids[1]).channel,
        Some(Ok(Published::Moved { before: Some(_), .. }))
    ));
    let v2 = named().systems["test-system"].offers["app"].clone();
    assert_eq!(
        fs::read_to_string(Path::new(&v2.path()).join("app.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        links(),
        [
            ("current-test-system-app".to_owned(), PathBuf::from(&v2.path())),
            ("previous-test-system-app".to_owned(), PathBuf::from(&v1.path())),
        ]
    );
    assert!(Path::new(&v1.path()).exists());
    // What the channel needs kept in a binary cache is the same two, on every system, and
    // a gate with no binary cache says why it said nothing there.
    let (at, held) = crate::channel::held(repo.path(), "main").unwrap().unwrap();
    let mut both = vec![v1.path().clone(), v2.path().clone()];
    both.sort();
    assert_eq!(held, both);
    let report = gated(&ids[1]);
    assert!(
        matches!(&report.holds, Some(Err(why)) if why.contains("no binary cache")),
        "{:?}",
        report.holds
    );
    // Written to a cache, it says the channel's commit and those paths, under the
    // repository and target.
    let folder = tempfile::tempdir().unwrap();
    let objects = crate::objects::Objects::Folder(folder.path().into());
    let name = crate::holds::write(repo.path(), "git+https://example.invalid/app", "main", &objects, None)
        .unwrap()
        .unwrap();
    assert_eq!(name, crate::holds::object("git+https://example.invalid/app", "main"));
    let written: crate::holds::Holds = serde_json::from_slice(&objects.get(&name, None).unwrap().unwrap()).unwrap();
    assert_eq!(
        (written.at, written.paths, written.target),
        (at, both, "main".to_owned())
    );

    // A commit the channel's is not an ancestor of, and an earlier one: it stays.
    for behind in [&side, &ids[0]] {
        let report = gated(behind);
        assert!(report.admission.admitted);
        assert!(matches!(&report.channel, Some(Ok(Published::NotAfter { names, .. })) if *names == ids[1]));
    }
    assert_eq!(named().commit, ids[1]);

    // Once more forward: what the channel named two moves ago is let go and deleted.
    *nix.specs.borrow_mut() = vec![spec("plain", &plain, &src), release("v3")];
    assert!(check(&nix, &checked).unwrap().all_passed());
    let report = gated(&ids[2]);
    let Some(Ok(Published::Moved { released, .. })) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(released.len(), 1);
    assert_eq!(
        (released[0].path.as_str(), released[0].deleted),
        (v1.path().as_str(), true)
    );
    assert!(!Path::new(&v1.path()).exists() && Path::new(&v2.path()).exists());
    // The channel's history is its commits: one for each move.
    let log = run_in(
        repo.path(),
        "git",
        &["log", "--format=%s", "refs/provable/channel/main"],
    );
    assert_eq!(log.lines().count(), 3, "{log}");

    // An offer of a check the target does not require, or one without outputs, is not met.
    nix.targets
        .borrow_mut()
        .insert("main".into(), target(&[("app", "plain")]));
    let report = gated(&ids[2]);
    assert!(!report.admission.admitted && report.channel.is_none());
    let offer = report
        .admission
        .requirements
        .iter()
        .find(|r| r.kind == "channel")
        .unwrap();
    assert!(offer.why.as_ref().unwrap().contains("does not require"), "{offer:?}");
}

/// A channel may also offer a build entry the target requires: its output `out`, as the
/// commit evaluates it, once the binary cache holds it and it is in this machine's store.
#[test]
fn a_channel_offers_a_build_entry_the_target_requires() {
    use crate::channel::{Offer, Published, current};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out.clone())].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool, entry("other", false)]));
    let target = |required: &str, offered: &str| Target {
        builds: [("test-system".to_owned(), vec![required.to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [(
                "tool".to_owned(),
                Offered::Build {
                    build: offered.to_owned(),
                },
            )]
            .into(),
        )]
        .into(),
        ..Default::default()
    };
    let gated = |required: &str, offered: &str| {
        nix.targets
            .borrow_mut()
            .insert("main".into(), target(required, offered));
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let refused = |report: &crate::gate::GateReport| {
        assert!(!report.admission.admitted && report.channel.is_none(), "{report:#?}");
        let offer = report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "channel")
            .unwrap();
        offer.why.clone().unwrap()
    };

    // Not in the binary cache: the offer is not met, for the build's own reason.
    let why = refused(&gated("tool", "tool"));
    assert!(
        why.contains("not held") && why.contains("provable prove --builds"),
        "{why}"
    );
    // In the cache but not in this machine's store, which is what the channel's flake names.
    nix.cached.borrow_mut().insert(out.clone());
    let why = refused(&gated("tool", "tool"));
    assert!(why.contains("nix copy --from file:///cache"), "{why}");
    // An entry the target does not require, and one the flake does not declare.
    fs::create_dir(&out).unwrap();
    let why = refused(&gated("tool", "other"));
    assert!(why.contains("does not require"), "{why}");
    let why = refused(&gated("absent", "absent"));
    assert!(why.contains("no build entry \"absent\""), "{why}");

    // Held and here: admitted, and the channel names the entry's output and holds it.
    let report = gated("tool", "tool");
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{report:#?}"
    );
    let kinds: Vec<_> = report.admission.requirements.iter().map(|r| r.kind).collect();
    assert_eq!(kinds, ["channel", "build"]);
    let (_, named) = current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(
        named.systems["test-system"].offers["tool"],
        Offer::Build {
            build: "tool".into(),
            path: out.clone(),
            drv: "/nix/store/tool.drv".into(),
            // Where this gate read the cache is this machine's own word for it, and no
            // part of what is published: a machine that follows says where it fetches from.
            binary_cache: String::new(),
            // What the path holds, from this machine's own store, for what fetches it to
            // compare with.
            nar_hash: nix.nar_hash(&out).unwrap(),
        }
    );
    let json = run_in(repo.path(), "git", &["show", "refs/provable/channel/main:channel.json"]);
    let record: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(record["schema"], "provable.channel.v5");
    assert_eq!(record["systems"]["test-system"]["offers"]["tool"]["of"], "build");
    assert!(
        !json.contains("file:///cache") && !json.contains("binary_cache"),
        "{json}"
    );
    // A record written before, which names the cache its gate read, is still read.
    let before = json.replace("provable.channel.v5", "provable.channel.v2").replace(
        "\"build\":\"tool\"",
        "\"binary_cache\":\"file:///cache\",\"build\":\"tool\"",
    );
    let read = crate::channel::Channel::decode(before.as_bytes()).unwrap();
    assert!(
        matches!(&read.systems["test-system"].offers["tool"], Offer::Build { binary_cache, .. } if binary_cache == "file:///cache"),
        "{read:?}"
    );
    // The record names what the path holds; one written before it did is read, naming none.
    let hash = record["systems"]["test-system"]["offers"]["tool"]["nar_hash"]
        .as_str()
        .unwrap();
    assert!(hash.starts_with("sha256-"), "{json}");
    let unhashed = json
        .replace("provable.channel.v5", "provable.channel.v4")
        .replace(&format!(",\"nar_hash\":\"{hash}\""), "");
    let read = crate::channel::Channel::decode(unhashed.as_bytes()).unwrap();
    assert_eq!(
        read.systems["test-system"].offers["tool"].nar_hash(),
        None,
        "{unhashed}"
    );
    assert!(
        nix.links
            .borrow()
            .iter()
            .any(|link| link.ends_with("current-test-system-tool") && fs::read_link(link).unwrap() == Path::new(&out))
    );
    assert!(nix.built.borrow().is_empty(), "the gate builds nothing");
}

/// A build entry for a system this machine is not is offered on the binary cache's word
/// alone: its output is not in this store, and nothing here holds it.
#[test]
fn a_channel_offers_another_systems_build_entry_from_the_cache() {
    use crate::channel::{Offer, Published, current};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    // Never made here: only the cache has it.
    let out = store.path().join("tool-out").display().to_string();
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out.clone())].into(),
        ..entry("tool", false)
    };
    let mut declared = builds(Some(&ids[0]), vec![tool]);
    // Pushed to at one URL, read by followers at another: the record names the second.
    declared.binary_cache.as_mut().unwrap().substituter = Some("http://cache.example/nix".into());
    *nix.builds.borrow_mut() = Some(declared);
    let offered = Offered::Build { build: "tool".into() };
    let target = Target {
        builds: [("other-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [("other-system".to_owned(), [("tool".to_owned(), offered)].into())].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    // The cache lacks it: refused, as a build of this system would be.
    let report = gated();
    assert!(!report.admission.admitted && report.channel.is_none(), "{report:#?}");

    nix.cached.borrow_mut().insert(out.clone());
    let report = gated();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{report:#?}"
    );
    let (_, named) = current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(named.systems["other-system"].offers["tool"].path(), &out);
    // What it holds, as the cache records it, since this machine has not got it.
    let name = out.rsplit('/').next().unwrap();
    assert_eq!(
        named.systems["other-system"].offers["tool"].nar_hash(),
        Some(format!("sha256-of-{name}").as_str())
    );
    assert!(matches!(
        &named.systems["other-system"].offers["tool"],
        Offer::Build { binary_cache, .. } if binary_cache == "http://cache.example/nix"
    ));
    assert!(!Path::new(&out).exists());
    assert!(nix.links.borrow().is_empty(), "{:?}", nix.links.borrow());
    assert!(nix.built.borrow().is_empty() && nix.realised.borrow().is_empty());
}

/// A channel an earlier provable published holds the record as it was then
/// (`provable.channel.v1`, every offer a check's outputs): it is still read, and moved on.
#[test]
fn a_channel_published_with_the_earlier_record_is_read_and_moved() {
    use crate::channel::{Channel, Offer, Published, System, current, publish};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two"]);
    let old = store.path().join("old-outputs");
    fs::create_dir(&old).unwrap();
    let record = serde_json::json!({
        "schema": "provable.channel.v1",
        "target": "main",
        "commit": ids[0],
        "systems": { "test-system": { "offers": { "app": {
            "check": "release", "path": old, "nar_hash": "sha256-old", "pass": "verdicts/0.json",
        } } } },
    });
    fs::write(repo.path().join("channel.json"), record.to_string()).unwrap();
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    git(&["add", "channel.json"]);
    let tree = git(&["write-tree"]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    let at = git(&[&identity[..], &["commit-tree", &tree, "-m", "main at one"]].concat());
    git(&["update-ref", "refs/provable/channel/main", &at]);

    let (found, named) = current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(found, at);
    assert_eq!(named.commit, ids[0]);
    let offer = |path: &Path| Offer::Check {
        check: "release".into(),
        path: path.display().to_string(),
        nar_hash: "sha256-old".into(),
        pass: "verdicts/0.json".into(),
    };
    assert_eq!(named.systems["test-system"].offers["app"], offer(&old));

    // The next admitted commit moves it, with the record as it is now.
    let new = store.path().join("new-outputs");
    fs::create_dir(&new).unwrap();
    let channel = Channel {
        target: "main".into(),
        commit: ids[1].clone(),
        source: None,
        systems: [(
            "test-system".to_owned(),
            System {
                offers: [("app".to_owned(), offer(&new))].into(),
            },
        )]
        .into(),
    };
    let nix = FakeNix::new(store.path(), vec![]);
    let published = publish(
        &nix,
        repo.path(),
        cache.path(),
        &channel,
        "main at two",
        &Default::default(),
    )
    .unwrap();
    assert!(
        matches!(&published, Published::Moved { before: Some(before), .. } if *before == at),
        "{published:?}"
    );
    assert_eq!(current(repo.path(), "main").unwrap().unwrap().1, channel);
}

/// A target may name a Git remote for its channel. The gate pushes the channel's ref there
/// before it moves the repository's own, so what is woken by this ref finds the commit
/// there; a push that fails leaves the channel where it was, and the same gate again
/// pushes again.
#[test]
fn the_gate_pushes_the_channel_to_its_remote_before_moving_it() {
    use crate::channel::Published;
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let target = Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        channel_remote: Some(remote.display().to_string()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let named = |repository: &Path| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/channel/main"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };

    // No such remote: admitted, but the channel is not published, here either.
    let report = gated();
    assert!(report.admission.admitted);
    let Some(Err(why)) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert!(
        why.contains("could not be pushed to") && why.contains("remote.git"),
        "{why}"
    );
    assert_eq!(named(repo.path()), "");

    // The remote is there: pushed, then moved, and both name the same commit.
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let report = gated();
    let Some(Ok(Published::Moved { at, pushed, .. })) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(pushed.as_deref(), Some(remote.to_str().unwrap()));
    assert_eq!((named(repo.path()), named(&remote)), (at.clone(), at.clone()));
    // No branch reached the remote, and nothing but the channel's own commits.
    assert_eq!(
        run_in(&remote, "git", &["for-each-ref", "--format=%(refname)"]).trim(),
        "refs/provable/channel/main"
    );

    // A remote that lost the ref gets it again from the same gate.
    run_in(&remote, "git", &["update-ref", "-d", "refs/provable/channel/main"]);
    let report = gated();
    assert!(
        matches!(&report.channel, Some(Ok(Published::Unchanged { pushed: Some(_), .. }))),
        "{:#?}",
        report.channel
    );
    assert_eq!(named(&remote), *at);

    // Another machine that gates moved the channel on the remote since this checkout
    // looked: the gate takes what the remote names before it publishes, where publishing on
    // top of what it last saw would be refused. Nobody fetches by hand.
    let tree = run_in(repo.path(), "git", &["rev-parse", &format!("{at}^{{tree}}")]);
    let theirs = run_in(
        repo.path(),
        "git",
        &[
            "-c",
            "user.name=other",
            "-c",
            "user.email=other@example.invalid",
            "commit-tree",
            tree.trim(),
            "-p",
            at,
            "-m",
            "moved by another machine",
        ],
    );
    let theirs = theirs.trim();
    run_in(
        repo.path(),
        "git",
        &[
            "push",
            "--quiet",
            remote.to_str().unwrap(),
            &format!("{theirs}:refs/provable/channel/main"),
        ],
    );
    assert_eq!((named(repo.path()), named(&remote)), (at.clone(), theirs.to_owned()));
    let report = gated();
    assert!(
        matches!(&report.channel, Some(Ok(Published::Unchanged { pushed: Some(_), .. }))),
        "{:#?}",
        report.channel
    );
    assert_eq!(
        (named(repo.path()), named(&remote)),
        (theirs.to_owned(), theirs.to_owned())
    );

    // A target that says where an admitted commit lands: once the channel names the commit,
    // it is pushed to that branch of that remote, by the gate, and the report says so. A
    // branch that cannot be pushed is said, and the gate's answer is then no success.
    let landing = |branch: &str| {
        let mut targets = nix.targets.borrow_mut();
        let declared = targets.get_mut("main").unwrap();
        declared.land = Some(crate::nix::Land {
            remote: remote.display().to_string(),
            branch: branch.into(),
        });
    };
    landing("main");
    let report = gated();
    assert_eq!(
        report.landed,
        Some(Ok(format!("refs/heads/main of {}", remote.display())))
    );
    assert_eq!(run_in(&remote, "git", &["rev-parse", "refs/heads/main"]).trim(), ids[0]);
    landing("not a branch name");
    let report = gated();
    let Some(Err(why)) = &report.landed else {
        panic!("{:#?}", report.landed)
    };
    assert!(why.contains("could not be pushed"), "{why}");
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
    let public = crate::channel::public_of(&key).unwrap();
    (key, public)
}

/// A target may list the keys its channel is signed by. The gate then signs the channel's
/// commit with one of them or does not publish; a channel published before, unsigned, is
/// published again, signed; and Git itself tells whose signature a commit has.
#[test]
fn the_gate_signs_the_channel_with_one_of_the_targets_keys() {
    use crate::channel::{Published, signed_by};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, other_public) = ssh_key(keys.path(), "other");
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let target = |keys: &[&String]| Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        // As a public key file has it, with a comment.
        channel_keys: keys.iter().map(|key| format!("{key} someone@somewhere")).collect(),
        ..Default::default()
    };
    // A key signs by name: the target's authority, which the machine has as a key file.
    let gated = |keys: &[&String], with: Option<&Path>| {
        let mut declared = target(keys);
        declared.channel_authority = with.map(|_| "channel".to_owned());
        let routes = match with {
            Some(key) => provable_trust::Routes::parse(&format!("channel={}", key.display())).unwrap(),
            None => Default::default(),
        };
        nix.targets.borrow_mut().insert("main".into(), declared);
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: crate::nix::CacheOverride {
                    routes,
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let tip = || {
        run_in(repo.path(), "git", &["rev-parse", "refs/provable/channel/main"])
            .trim()
            .to_owned()
    };

    // A machine that only makes its system's part of the evidence judges and publishes
    // nothing: the commit is admitted, and no channel names it.
    nix.targets.borrow_mut().insert("main".into(), target(&[]));
    let judged = gate(
        &nix,
        &GateOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            commit: Some(ids[0].clone()),
            cache: Default::default(),
            cache_root: cache.path().into(),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: false,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(judged.admission.admitted && judged.channel.is_none(), "{judged:#?}");
    assert!(
        !std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/channel/main"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Published without a key, as before: no signature.
    let report = gated(&[], None);
    assert!(
        matches!(&report.channel, Some(Ok(Published::Moved { signed: None, .. }))),
        "{:#?}",
        report.channel
    );
    let unsigned = tip();
    assert!(!signed_by(repo.path(), &unsigned, std::slice::from_ref(&public)).unwrap());

    // The target now lists a key: no key given, or another's, publishes nothing.
    let report = gated(&[&public], None);
    assert!(report.admission.admitted);
    let Some(Err(why)) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert!(why.contains("channelAuthority"), "{why}");
    let Some(Err(why)) = &gated(&[&public], Some(&other)).channel else {
        panic!("another's key signed")
    };
    assert!(why.contains("is not one of the target's channelKeys"), "{why}");
    assert_eq!(tip(), unsigned);

    // The listed key: the same record is published again, signed, after the unsigned one.
    let report = gated(&[&public], Some(&key));
    let Some(Ok(Published::Moved { at, before, signed, .. })) = &report.channel else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(
        (before.as_deref(), signed.as_deref()),
        (Some(unsigned.as_str()), Some(public.as_str()))
    );
    assert_eq!(tip(), *at);
    assert!(signed_by(repo.path(), at, std::slice::from_ref(&public)).unwrap());
    assert!(!signed_by(repo.path(), at, std::slice::from_ref(&other_public)).unwrap());
    // Signed already: the same gate changes nothing.
    assert!(matches!(
        gated(&[&public], Some(&key)).channel,
        Some(Ok(Published::Unchanged { .. }))
    ));
    assert_eq!(tip(), *at);
}

/// The way from a quantum-vulnerable channel key to a post-quantum one, a step at a time.
/// The gate says the next step at every judgement: with only the old key pinned, to add a
/// post-quantum one beside it; with both pinned, to sign with the new one, which it does
/// with a key kept sealed (no hardware holds that algorithm as an SSH key) and Git verifies;
/// with only the new one pinned, nothing more.
#[test]
fn a_channel_moves_to_a_post_quantum_key_a_step_at_a_time() {
    use crate::channel::{Published, public_of, signed_by};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{CacheOverride, Offered, Target};
    use provable_trust::algorithms::SSH_POST_QUANTUM;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (_, old_public) = ssh_key(keys.path(), "old");
    // The new key, as `ssh-keygen -t mldsa44-ed25519` makes one, kept "sealed": the helper
    // that stands in for the machine's hardware opens the box by handing back what is in it.
    let sealed = keys.path().join("channel.sealed");
    run_in(
        keys.path(),
        "ssh-keygen",
        &[
            "-q",
            "-t",
            "mldsa44-ed25519",
            "-N",
            "",
            "-C",
            "",
            "-f",
            sealed.to_str().unwrap(),
        ],
    );
    let new_public = public_of(&sealed).unwrap();
    assert!(new_public.starts_with(SSH_POST_QUANTUM), "{new_public}");
    let helper = keys.path().join("helper");
    fs::write(&helper, "#!/bin/sh\n[ \"$1\" = open ] || exit 2\ncat \"$2\"\n").unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let written = keys.path().join("routes.json");
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": { "channel-key": { "domain": "home", "form": "sealed", "source": sealed } },
        })
        .to_string(),
    )
    .unwrap();

    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let gated = |pinned: &[&String], authority: Option<&str>| {
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_keys: pinned.iter().map(|key| key.to_string()).collect(),
            channel_authority: authority.map(str::to_owned),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: CacheOverride {
                    routes: provable_trust::Routes::read(&written).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let said = |report: &crate::gate::GateReport, words: &str| report.trust.iter().any(|next| next.contains(words));

    // Only the old key pinned: the gate says to add a post-quantum one beside it. (No key
    // is given, so nothing is published; what it says of the keys does not wait on that.)
    let first = gated(&[&old_public], None);
    assert!(
        said(&first, "Step 1 of 3") && said(&first, "provable.targets.main.channelKeys"),
        "{:#?}",
        first.trust
    );
    // A build's key has nothing to move to yet, and the gate says that too.
    assert!(said(&first, "provable.binaryCache.publicKeys") && said(&first, "Nothing to do now"));

    // Both pinned, and the authority the sealed new key: the channel's commit is signed
    // with it, Git verifies that, and the next step is to drop the old one.
    let second = gated(&[&old_public, &new_public], Some("channel-key"));
    let Some(Ok(Published::Moved { at, signed, .. })) = &second.channel else {
        panic!("{:#?}", second.channel)
    };
    assert_eq!(signed.as_deref(), Some(new_public.as_str()));
    assert!(signed_by(repo.path(), at, std::slice::from_ref(&new_public)).unwrap());
    assert!(!signed_by(repo.path(), at, std::slice::from_ref(&old_public)).unwrap());
    assert!(said(&second, "Step 2 of 3"), "{:#?}", second.trust);
    // The key was unsealed for that publication only.
    let left: Vec<_> = fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(&format!("provable-authority-{}-", std::process::id()))
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Only the new key pinned: nothing more is said of the channel's keys.
    let third = gated(&[&new_public], Some("channel-key"));
    assert!(
        matches!(third.channel, Some(Ok(Published::Unchanged { .. }))),
        "{:#?}",
        third.channel
    );
    assert!(!said(&third, "channelKeys"), "{:#?}", third.trust);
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

/// A request to prove is asked as the channel is signed: its commit by an SSH key the
/// target pins, and, where the target pins a co-signing key, its record by that key too
/// (`wanted.sig`), over what is not a channel's. A machine that proves for the gate builds
/// what such a request names and nothing else: not a request another key signed, nor one
/// without the co-signature its keys name, nor one whose record names another commit or
/// target.
#[test]
fn a_request_to_prove_is_co_signed_as_its_channel_is() {
    use crate::channel::{Publication, requested, want};
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let ids = commits(repo.path(), &["one", "two"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, other_public) = ssh_key(keys.path(), "other");
    let helper = post_quantum_helper(keys.path());
    let (handle, cosigner) = provable_trust::hardware::Helper {
        program: helper.clone(),
    }
    .make_key_of("mldsa65")
    .unwrap();
    let kept = keys.path().join("cosigner.handle");
    fs::write(&kept, handle).unwrap();
    let both = [public.clone(), cosigner.clone()];
    let classical = [public.clone()];
    let remote = remote.to_str().unwrap();
    let ask = |commit: &str, with: &Path, keys: &[String], cosign: bool| {
        want(
            repo.path(),
            "main",
            commit,
            &Publication {
                remote: Some(remote),
                key: Some(with),
                keys,
                cosign: cosign.then_some((helper.as_path(), kept.as_path())),
                ..Default::default()
            },
        )
    };

    // Asked with both keys: a machine that names both builds the commit asked for, and so
    // does one that names only the SSH key.
    let at = ask(&ids[0], &key, &both, true).unwrap();
    assert_eq!(requested(repo.path(), "main", &at, &both), Ok(ids[0].clone()));
    assert_eq!(requested(repo.path(), "main", &at, &classical), Ok(ids[0].clone()));
    // Asked as the same request again: nothing is signed, nothing moves.
    assert_eq!(ask(&ids[0], &key, &both, true).unwrap(), at);
    // Of another target, the co-signature is not over it, and the record names another.
    assert!(requested(repo.path(), "other", &at, &both).is_err());

    // Asked with the SSH key alone: a machine that names the co-signing key builds nothing.
    let unsigned = ask(&ids[1], &key, &classical, false).unwrap();
    assert_eq!(
        requested(repo.path(), "main", &unsigned, &classical),
        Ok(ids[1].clone())
    );
    let refused = requested(repo.path(), "main", &unsigned, &both).unwrap_err();
    assert!(
        refused.contains("not co-signed by a co-signing key named for it"),
        "{refused}"
    );
    // A target that pins a co-signing key is not asked without one.
    let refused = ask(&ids[1], &key, &both, false).unwrap_err();
    assert!(refused.contains("names no channelCosigner"), "{refused}");

    // Signed by a key the target does not pin: refused, whatever it holds.
    let forged = ask(&ids[1], &other, &[other_public], false).unwrap();
    let refused = requested(repo.path(), "main", &forged, &both).unwrap_err();
    assert!(refused.contains("not signed by a key named for it"), "{refused}");
}

/// A channel may be signed twice: its commit by an SSH key, as ever, and its record by a
/// post-quantum key the machine's hardware holds (`channelCosigner`, an `mldsa65` key in
/// `channelKeys`). The second signature is over the record, the generated flake and the
/// count of the channel's moves, and verifies with a tool that knows nothing of provable.
/// A target that pins such a key is not published without it, and with it the channel's
/// keys have nowhere further to migrate.
#[test]
fn a_channel_is_co_signed_by_a_post_quantum_key_the_hardware_holds() {
    use crate::channel::{Published, cosignature, cosigned};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{CacheOverride, Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    let (handle, cosigner) = made.make_key_of("mldsa65").unwrap();
    assert!(cosigner.starts_with("mldsa65 "), "{cosigner}");
    let kept = keys.path().join("cosigner.handle");
    fs::write(&kept, handle).unwrap();
    fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let written = keys.path().join("routes.json");
    fs::write(
        &written,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "channel": { "domain": "home", "form": "file", "source": key },
                "channel-pq": { "domain": "home", "form": "hardware", "source": kept },
            },
        })
        .to_string(),
    )
    .unwrap();

    let first = commits(repo.path(), &["one"])[0].clone();
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    let gated = |commit: &str, pinned: &[&String], cosigner: Option<&str>| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        let target = Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_keys: pinned.iter().map(|key| key.to_string()).collect(),
            channel_authority: Some("channel".into()),
            channel_cosigner: cosigner.map(str::to_owned),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(commit.into()),
                cache: CacheOverride {
                    routes: provable_trust::Routes::read(&written).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let held = |at: &str| {
        let show = |file: &str| run_in(repo.path(), "git", &["show", &format!("{at}:{file}")]).into_bytes();
        let signature = cosignature(repo.path(), at).unwrap();
        let message = cosigned("main", signature.moves, &show("channel.json"), &show("flake.nix"));
        (signature, message)
    };

    // A co-signing key is pinned and the target names no co-signer: not published.
    let refused = gated(&first, &[&public, &cosigner], None);
    assert!(
        matches!(&refused.channel, Some(Err(why)) if why.contains("is co-signed") && why.contains("channelCosigner")),
        "{:#?}",
        refused.channel
    );

    // With the co-signer: both signatures, and the second verifies by OpenSSL alone.
    let report = gated(&first, &[&public, &cosigner], Some("channel-pq"));
    let Some(Ok(Published::Moved {
        at,
        signed,
        cosigned: by,
        ..
    })) = &report.channel
    else {
        panic!("{:#?}", report.channel)
    };
    assert_eq!(
        (signed.as_deref(), by.as_deref()),
        (Some(public.as_str()), Some(cosigner.as_str()))
    );
    assert!(crate::channel::signed_by(repo.path(), at, std::slice::from_ref(&public)).unwrap());
    let (signature, message) = held(at);
    assert_eq!((signature.algorithm.as_str(), signature.moves), ("mldsa65", 1));
    assert_eq!(format!("mldsa65 {}", signature.public), cosigner);
    assert!(ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &message,
        &signature.signature
    ));
    // Not over anything else: another count of moves, or another record, does not verify.
    let other = cosigned("main", 2, b"another record", crate::channel::FLAKE.as_bytes());
    assert!(!ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &other,
        &signature.signature
    ));
    // Both kinds pinned, both required: the keys have nowhere further to go.
    assert!(
        !report.trust.iter().any(|next| next.contains("channelKeys")),
        "{:#?}",
        report.trust
    );
    // The same again changes nothing; the next move counts one more.
    assert!(matches!(
        gated(&first, &[&public, &cosigner], Some("channel-pq")).channel,
        Some(Ok(Published::Unchanged { .. }))
    ));
    let second = commits_more(repo.path(), "two");
    let Some(Ok(Published::Moved { at, .. })) = gated(&second, &[&public, &cosigner], Some("channel-pq")).channel
    else {
        panic!()
    };
    let (signature, message) = held(&at);
    assert_eq!(signature.moves, 2);
    assert!(ml_dsa_verifies(
        keys.path(),
        &signature.public,
        &message,
        &signature.signature
    ));

    // A second machine that may gate, with keys of its own that the target pins too, and
    // its own name for the binary cache: the channel names the commit already, signed and
    // co-signed by pinned keys, so it leaves it as the first machine published it.
    let (other_key, other_public) = ssh_key(keys.path(), "other-channel");
    let (other_handle, other_cosigner) = made.make_key_of("mldsa65").unwrap();
    let other_kept = keys.path().join("other-cosigner.handle");
    fs::write(&other_kept, other_handle).unwrap();
    fs::set_permissions(&other_kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let other_routes = keys.path().join("other-routes.json");
    fs::write(
        &other_routes,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "helper": helper,
            "authorities": {
                "channel": { "domain": "home", "form": "file", "source": other_key },
                "channel-pq": { "domain": "home", "form": "hardware", "source": other_kept },
            },
        })
        .to_string(),
    )
    .unwrap();
    let both = [&public, &cosigner, &other_public, &other_cosigner];
    let Some(Ok(Published::Unchanged { at: stays, .. })) = gated(&second, &both, Some("channel-pq")).channel else {
        panic!()
    };
    assert_eq!(stays, at);
    let other_state = tempfile::tempdir().unwrap();
    let elsewhere = gate(
        &nix,
        &GateOptions {
            flake: repo.path().into(),
            state: other_state.path().into(),
            target: "main".into(),
            commit: Some(second.clone()),
            cache: CacheOverride {
                url: Some("file:///the/same/cache/by/another/name".into()),
                routes: provable_trust::Routes::read(&other_routes).unwrap(),
                ..Default::default()
            },
            cache_root: cache.path().into(),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: true,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(
        matches!(&elsewhere.channel, Some(Ok(Published::Unchanged { at: stays, .. })) if *stays == at),
        "{:#?} {:#?}",
        elsewhere.channel,
        elsewhere.admission.requirements
    );
    assert_eq!(cosignature(repo.path(), &at).unwrap().moves, 2);

    // A deployment that reads what it wants from this channel, pinning both keys, accepts
    // the move: the admitted commit and the offer's path, as the record names them.
    let reads = |keys: &[&String]| crate::offered::From {
        url: repo.path().display().to_string(),
        target: "main".into(),
        offer: "tool".into(),
        system: "test-system".into(),
        signed_by: keys.iter().map(|key| key.to_string()).collect(),
    };
    let both_pinned = tempfile::tempdir().unwrap();
    let offered = crate::offered::read(both_pinned.path(), &reads(&[&public, &cosigner]))
        .unwrap()
        .unwrap();
    assert_eq!(
        (offered.commit.as_str(), offered.at.as_str(), offered.path.as_str()),
        (
            second.as_str(),
            at.as_str(),
            store.path().join("tool-out").to_str().unwrap()
        )
    );
    // Whoever can write the ref, and has broken or taken the first key, offers the first
    // move's record again, with the co-signature it had, on a commit after the newest. The
    // co-signature is a real one and the commit comes after the one accepted; the count of
    // moves it was signed with does not, and it is not accepted.
    let co_pinned = tempfile::tempdir().unwrap();
    crate::offered::read(co_pinned.path(), &reads(&[&cosigner]))
        .unwrap()
        .unwrap();
    let channel_ref = crate::channel::reference("main");
    let again = run_in(
        repo.path(),
        "git",
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit-tree",
            &format!("{at}~1^{{tree}}"),
            "-p",
            &at,
            "-m",
            "an earlier record again",
        ],
    );
    let again = again.trim();
    run_in(repo.path(), "git", &["update-ref", &channel_ref, again]);
    let refused = crate::offered::read(co_pinned.path(), &reads(&[&cosigner])).unwrap_err();
    assert!(
        refused.contains("co-signed as move 1") && refused.contains("move 2 was accepted already"),
        "{refused}"
    );
    // With the first key pinned too, it is refused sooner: nobody's key signed the commit.
    let refused = crate::offered::read(both_pinned.path(), &reads(&[&public, &cosigner])).unwrap_err();
    assert!(refused.contains("is not signed by a key named for it"), "{refused}");
    // A co-signing key that did not co-sign it is no co-signature.
    let refused = crate::offered::read(co_pinned.path(), &reads(&[&other_cosigner])).unwrap_err();
    assert!(refused.contains("is not co-signed"), "{refused}");
    run_in(repo.path(), "git", &["update-ref", &channel_ref, &at]);

    // A co-signer whose key the target does not pin does not co-sign.
    let third = commits_more(repo.path(), "three");
    let unpinned = gated(&third, &[&public], Some("channel-pq"));
    assert!(
        matches!(&unpinned.channel, Some(Err(why)) if why.contains("is not one of the target's channelKeys")),
        "{:#?}",
        unpinned.channel
    );
}

/// A required build for a system this machine is not is made elsewhere. Told how long to
/// wait, the gate asks for it where the channel is published (a signed request that names
/// the commit and carries its source), waits for the output paths its evaluation names,
/// and then judges: admitted when they arrive, refused when they do not, and either way
/// its record says it waited and for what. Without a wait it judges at once, as before.
#[test]
fn the_gate_asks_for_and_waits_for_another_systems_builds() {
    use crate::channel::{Wanted, signed_by};
    use crate::gate::{GateOptions, gate};
    use crate::nix::Target;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let tool = entry("tool", false);
    let out = tool.outputs["out"].clone();
    let gated = |commit: &str, pinned: &[&String], wait: u64| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        let target = Target {
            // The machine is test-system: this build is another system's.
            builds: [("other-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel_remote: Some(remote.display().to_string()),
            channel_keys: pinned.iter().map(|key| key.to_string()).collect(),
            channel_authority: Some("channel".into()),
            ..Default::default()
        };
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(commit.into()),
                cache: crate::nix::CacheOverride {
                    routes: provable_trust::Routes::parse(&format!("channel={}", key.display())).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: std::time::Duration::from_millis(wait),
                wait_poll: std::time::Duration::from_millis(10),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let wanted = || {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args(["rev-parse", "--verify", "--quiet", "refs/provable/wanted/main"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let build = |report: &crate::gate::GateReport| {
        report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "build")
            .unwrap()
            .clone()
    };

    // No wait: refused at once, and no one is asked.
    let report = gated(&ids[0], &[&public], 0);
    assert!(!report.admission.admitted && report.waited.is_empty());
    assert_eq!(wanted(), "");

    // A wait, and the build arrives during it: the request is where the channel is
    // published, signed by the channel's key, naming the commit and carrying it; the
    // commit is admitted, and the record says what was waited for.
    nix.arrives.set(Some((3, out.clone())));
    let report = gated(&ids[0], &[&public], 30_000);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let [waited] = &report.waited[..] else {
        panic!("{:#?}", report.waited)
    };
    assert!(waited.held && waited.system == "other-system", "{waited:?}");
    let asked = waited.asked.clone().unwrap();
    assert_eq!(wanted(), asked);
    assert!(signed_by(&remote, &asked, std::slice::from_ref(&public)).unwrap());
    let parent = run_in(&remote, "git", &["rev-parse", &format!("{asked}^")]);
    assert_eq!(parent.trim(), ids[0]);
    let record = run_in(&remote, "git", &["show", &format!("{asked}:wanted.json")]);
    let record: Wanted = provable_records::decode(record.as_bytes()).unwrap();
    assert_eq!(
        (record.target.as_str(), record.commit.as_str()),
        ("main", ids[0].as_str())
    );
    let evidence = build(&report).evidence.unwrap();
    assert!(
        evidence.contains("after waiting") && evidence.contains("other-system"),
        "{evidence}"
    );
    // Held now: the same gate again waits for nothing.
    assert!(gated(&ids[0], &[&public], 30_000).waited.is_empty());

    // The next commit's build never arrives: the wait ends, the commit is refused, and the
    // newest request has taken the place of the one before.
    nix.cached.borrow_mut().clear();
    let report = gated(&ids[1], &[&public], 60);
    assert!(!report.admission.admitted);
    assert!(!report.waited[0].held);
    let why = build(&report).why.unwrap();
    assert!(why.contains("lacks") && why.contains("after waiting"), "{why}");
    assert_ne!(wanted(), asked);
    let parent = run_in(&remote, "git", &["rev-parse", &format!("{}^", wanted())]);
    assert_eq!(parent.trim(), ids[1]);
    // The same gate looks again, the build still not there: the request it made stands,
    // and it makes no other.
    let standing = wanted();
    let report = gated(&ids[1], &[&public], 60);
    assert!(!report.admission.admitted);
    assert_eq!(report.waited[0].asked.clone().unwrap(), standing);
    assert_eq!(wanted(), standing);

    // A target that pins no key asks no one: nothing would tell a builder who asked. It
    // still waits, for a machine told another way, and says no request was made.
    let before = wanted();
    let report = gated(&ids[1], &[], 60);
    let refused = report.waited[0].asked.clone().unwrap_err();
    assert!(refused.contains("is not asked unsigned"), "{refused}");
    assert_eq!(wanted(), before);
    assert!(build(&report).why.unwrap().contains("none was asked"));
}

/// Real Nix and Git: the program that builds what a gate elsewhere waits on. It builds the
/// commit a signed request names, from a checkout of its own, once; builds only the newest
/// request; does not try again one whose build failed; and builds nothing that a key the
/// configuration names did not ask for.
#[test]
fn real_nix_a_builder_builds_what_a_signed_request_asks_for() {
    use crate::channel::{Publication, want};
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let publisher = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let stub = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().canonicalize().unwrap().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let (key, public) = ssh_key(keys.path(), "channel");
    let (other, _) = ssh_key(keys.path(), "other");
    let ids = commits(publisher.path(), &["one", "two", "three", "four", "five"]);
    let pinned = [public.clone()];
    let ask = |commit: &str, with: &Path| {
        let to = Publication {
            remote: Some(remote.to_str().unwrap()),
            key: Some(with),
            keys: if with == key { &pinned } else { &[] },
            ..Default::default()
        };
        // A request by a key the target does not pin is one only a forger makes: made here
        // by hand, as whoever can write the ref could.
        match want(publisher.path(), "main", commit, &to) {
            Ok(at) => at,
            Err(_) => {
                let git = |args: &[&str]| run_in(publisher.path(), "git", args).trim().to_owned();
                let signer = format!("user.signingkey={}", with.display());
                let tree = git(&["rev-parse", "refs/provable/wanted/main^{tree}"]);
                let at = git(&[
                    "-c",
                    "user.name=test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "gpg.format=ssh",
                    "-c",
                    &signer,
                    "commit-tree",
                    &tree,
                    "-S",
                    "-m",
                    "forged",
                    "-p",
                    commit,
                ]);
                git(&[
                    "push",
                    "--quiet",
                    "--force",
                    remote.to_str().unwrap(),
                    &format!("{at}:refs/provable/wanted/main"),
                ]);
                at
            }
        }
    };

    // What stands for provable: it says what it was asked to do and from which commit, and
    // ends as it is told to, for all it is asked or for one command. Asked for a job's
    // turn, it gives it: the command after `--` is run.
    fs::create_dir(stub.path().join("bin")).unwrap();
    let calls = stub.path().join("calls");
    fs::write(
        stub.path().join("bin/provable"),
        format!(
            "#!/bin/sh\nif [ \"$1 $2\" = \"machine request\" ]; then while [ $# -gt 0 ]; do case $1 in --repository) repo=$2;; --at) at=$2;; esac; shift; done; if [ -f {status}.request ]; then cat {status}.request >&2; exit 1; fi; git -C \"$repo\" rev-parse \"$at^\"; exit 0; fi\nif [ \"$1 $2 $3 $4\" = \"machine turn prove-app --asked\" ]; then while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"; fi\nword=\nif [ \"$1\" = job ]; then word=\"job \"; shift; fi\ncommand=$1\nif [ \"$2\" = --only-judge ]; then word=\"$word$1 \"; shift; fi\nif [ \"$2\" = --builds ]; then word=\"$word$1 \"; command=$2; shift; fi\necho \"$word$1 $2 $(git -C \"$3\" rev-parse HEAD) $4 routes=$PROVABLE_AUTHORITIES cache=$PROVABLE_BINARY_CACHE\" >> {calls}\nshift 5\necho \"  $*\" >> {calls}\nexit \"$(cat {status}.$command 2>/dev/null || cat {status} 2>/dev/null || echo 0)\"\n",
            calls = calls.display(),
            status = stub.path().join("status").display()
        ),
    )
    .unwrap();
    fs::set_permissions(
        stub.path().join("bin/provable"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let expression = format!(
        r#"let pkgs = import {nixpkgs} {{ system = {system:?}; }}; in
           import {helpers}/prove.nix {{ inherit pkgs; lib = pkgs.lib; }} {{
             name = "app"; url = "{remote}"; signedBy = [ "{public} someone" ];
             provable = "{stub}"; routes = "/routes.json"; binaryCache = "file:///cache";
           }}"#,
        helpers = helpers.display(),
        remote = remote.display(),
        stub = stub.path().display()
    );
    let program = run_in(
        publisher.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    let program = Path::new(program.trim()).join("bin/provable-prove-app");
    let build = || {
        let output = std::process::Command::new(&program)
            .env("HOME", home.path())
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{said}");
        said
    };
    let state = home.path().join(".local/state/provable-prove");
    let read = |file: &str| fs::read_to_string(state.join(file)).map(|text| text.trim().to_owned());
    let called = || fs::read_to_string(&calls).unwrap_or_default();

    // Nothing asked for: nothing said, nothing built.
    assert_eq!(build(), "");
    assert_eq!(called(), "");

    // Two requests before the builder looks: only the newest is built, from a checkout of
    // that commit that is gone afterwards, as this machine (its routes, its cache).
    ask(&ids[0], &key);
    let second = ask(&ids[1], &key);
    let said = build();
    assert!(
        said.contains(&format!("building {}", ids[1])) && said.contains("built"),
        "{said}"
    );
    // Built, then the checks the target requires of this system, then judged here to
    // share their passes, with no channel moved: each from the commit asked for, as this
    // machine.
    let line = called();
    let lines: Vec<&str> = line.lines().collect();
    assert_eq!(lines.len(), 8, "{line}");
    // First of all it says that it took the request, for the gate that waits on it.
    assert!(
        lines[0].starts_with(&format!("admit --only-judge --flake {} --state", ids[1])),
        "{line}"
    );
    assert_eq!(lines[1].trim(), format!("--rev {} --taking main", ids[1]), "{line}");
    assert!(
        lines[2].starts_with(&format!("prove --builds --flake {} --state", ids[1])),
        "{line}"
    );
    assert!(lines[2].contains("routes=/routes.json cache=file:///cache"), "{line}");
    assert!(
        lines[4].starts_with(&format!("prove --flake {} --state", ids[1])),
        "{line}"
    );
    assert_eq!(lines[5].trim(), "--target main", "{line}");
    assert!(
        lines[6].starts_with(&format!("admit --only-judge --flake {} --state", ids[1])),
        "{line}"
    );
    assert_eq!(lines[7].trim(), format!("--rev {} --no-channel main", ids[1]), "{line}");
    assert!(lines[6].contains("routes=/routes.json cache=file:///cache"), "{line}");
    assert_eq!(read("app.built").unwrap(), second);
    assert!(!state.join("app.checkout").exists());
    // Answered: nothing more is done for it.
    assert_eq!(build(), "");
    assert_eq!(called().lines().count(), 8);

    // A build that fails is said, with where its records are, and not tried again until
    // something else is asked for.
    fs::write(stub.path().join("status"), "1").unwrap();
    let third = ask(&ids[2], &key);
    let said = build();
    assert!(said.contains("ended with 1"), "{said}");
    assert_eq!(read("app.failed").unwrap(), third);
    assert!(read("app.refused").unwrap().contains("app.records"));
    assert_eq!(build(), "");
    // A commit that did not build is not checked, and is judged all the same: the gate
    // answers the one that asked, which stops waiting for this machine.
    assert_eq!(called().lines().count(), 14);
    assert!(
        called()
            .lines()
            .nth(12)
            .unwrap()
            .starts_with("admit --only-judge --flake")
    );
    fs::remove_file(stub.path().join("status")).unwrap();

    // A request provable finds was not asked by a key named for it (another key signed it,
    // whoever could write the ref) is not built, and why is what provable said
    // (`channel::requested`, its own test).
    fs::write(
        stub.path().join("status.request"),
        "provable machine request: it is not signed by a key named for it",
    )
    .unwrap();
    ask(&ids[3], &other);
    let said = build();
    assert!(
        said.contains(
            "which provable does not build (provable machine request: it is not signed by a key named for it)"
        ),
        "{said}"
    );
    fs::remove_file(stub.path().join("status.request")).unwrap();
    assert_eq!(called().lines().count(), 14);
    // The same commit asked for by the channel's key is. That it is not admitted here is
    // no failure: the machine that asked has passes this one has not been given yet.
    fs::write(stub.path().join("status.admit"), "1").unwrap();
    let fourth = ask(&ids[3], &key);
    let said = build();
    assert!(said.contains(&format!("built {}", ids[3])), "{said}");
    assert_eq!(read("app.built").unwrap(), fourth);
    assert!(read("app.refused").is_err());
    assert_eq!(called().lines().count(), 22);

    // A check that fails here is said, after what did pass was judged and shared, and the
    // commit is not tried again.
    fs::write(stub.path().join("status.prove"), "1").unwrap();
    let fifth = ask(&ids[4], &key);
    let said = build();
    assert!(
        said.contains(&format!("provable prove of {}", ids[4])) && said.contains("ended with 1"),
        "{said}"
    );
    assert_eq!(read("app.failed").unwrap(), fifth);
    let line = called();
    assert_eq!(line.lines().count(), 30, "{line}");
    assert!(
        line.lines().nth(28).unwrap().starts_with("admit --only-judge --flake"),
        "{line}"
    );
}

/// A deployment with a key publishes what its verify command proved: a signed ref of its
/// own that holds the channel's record for that commit and the proof, moves only forward,
/// and is pushed where it is told to. Nothing is published for what the channel never
/// offered, or without a key.
#[test]
fn what_a_deployment_qualifies_is_published_signed() {
    use crate::channel::{Channel, Offer, Qualified as Proven, QualifiedRef, System, publish, signed_by};
    use crate::deploy::{Deployment, Proof, Qualified, RunOptions, STATE, qualify, run, want};
    let home = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let remote = elsewhere.path().join("remote.git");
    let (key, public) = ssh_key(home.path(), "ring");
    let root = home.path().join("state/provable-deploy");
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    // The channel offers a path of its own at each commit.
    let offer = |commit: &str, name: &str| {
        let path = store.path().join(name);
        fs::create_dir(&path).unwrap();
        let path = path.display().to_string();
        let offer = Offer::Check {
            check: "release".into(),
            path: path.clone(),
            nar_hash: "sha256-x".into(),
            pass: "verdicts/0.json".into(),
        };
        let channel = Channel {
            target: "main".into(),
            commit: commit.into(),
            source: None,
            systems: [(
                "test-system".to_owned(),
                System {
                    offers: [("app".to_owned(), offer)].into(),
                },
            )]
            .into(),
        };
        publish(
            &nix,
            repo.path(),
            cache.path(),
            &channel,
            "admitted",
            &Default::default(),
        )
        .unwrap();
        path
    };
    let first = offer(&ids[0], "app-1");
    let pass = home.path().join("pass");
    fs::write(&pass, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&pass, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let wanting = |commit: &str, path: &str, key: Option<&Path>, remote: Option<&Path>| Deployment {
        name: "phones".into(),
        repository: Some(repo.path().display().to_string()),
        target: "main".into(),
        commit: commit.into(),
        path: path.into(),
        command: pass.display().to_string(),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: Some(pass.display().to_string()),
        // The key is had by name: the machine has it as a key file.
        qualified_authority: key.map(|_| "ring".to_owned()),
        routes: key.map(|key| {
            let written = key.with_extension("routes.json");
            fs::write(
                &written,
                serde_json::json!({
                    "schema": "provable.routes.v1",
                    "authorities": { "ring": { "form": "file", "source": key } },
                })
                .to_string(),
            )
            .unwrap();
            written.display().to_string()
        }),
        qualified_remote: remote.map(|remote| remote.display().to_string()),
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let proven = |wanted: Deployment| {
        want(&root, &wanted).unwrap();
        run(&root, "phones", &by_hand).unwrap();
        match qualify(&root, "phones", false).unwrap() {
            Qualified::Attempted {
                outcome: Proof::Qualified,
                published,
                ..
            } => published,
            other => panic!("{other:?}"),
        }
    };
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    let reference = "refs/provable/qualified/main/phones";

    // Without a key the proof stays the deployment's own.
    assert_eq!(proven(wanting(&ids[0], &first, None, None)), None);
    assert_eq!(
        git(&["for-each-ref", "--format=%(refname)", "refs/provable/qualified"]),
        ""
    );

    // With one: a signed commit after the channel's, holding its record and the proof.
    let Some(Ok(QualifiedRef::Moved { at, pushed, .. })) = proven(wanting(&ids[0], &first, Some(&key), None)) else {
        panic!("not published")
    };
    assert_eq!(pushed, None);
    assert_eq!(git(&["rev-parse", reference]), at);
    assert!(signed_by(repo.path(), &at, std::slice::from_ref(&public)).unwrap());
    let offered = git(&["rev-parse", "refs/provable/channel/main"]);
    assert_eq!(git(&["rev-parse", &format!("{at}^1")]), offered);
    assert_eq!(
        git(&["ls-tree", "--name-only", &at]),
        "channel.json\nflake.nix\nqualification.json"
    );
    assert_eq!(
        git(&["show", &format!("{at}:channel.json")]),
        git(&["show", &format!("{offered}:channel.json")])
    );
    let record: Proven =
        provable_records::decode(git(&["show", &format!("{at}:qualification.json")]).as_bytes()).unwrap();
    assert_eq!(
        (record.commit.as_str(), record.path.as_str(), record.deployment.as_str()),
        (ids[0].as_str(), first.as_str(), "phones")
    );
    assert_eq!(record.channel, offered);
    assert!(root.join("phones/qualifications").join(&record.record).exists());
    // Proven again: the ref stays.
    assert!(matches!(
        proven(wanting(&ids[0], &first, Some(&key), None)),
        Some(Ok(QualifiedRef::Unchanged { .. }))
    ));
    assert_eq!(git(&["rev-parse", reference]), at);

    // The channel moves and the new path is proven: the ref moves after its last, and is
    // pushed where the deployment says.
    let second = offer(&ids[1], "app-2");
    let Some(Ok(QualifiedRef::Moved { at: next, pushed, .. })) =
        proven(wanting(&ids[1], &second, Some(&key), Some(&remote)))
    else {
        panic!("not published")
    };
    assert_eq!(pushed.as_deref(), remote.to_str());
    assert_eq!(git(&["rev-parse", &format!("{next}^1")]), at);
    assert_eq!(run_in(&remote, "git", &["rev-parse", reference]).trim(), next);
    // Going back to the earlier commit proves it here, and leaves the ref where it is.
    assert!(matches!(
        proven(wanting(&ids[0], &first, Some(&key), None)),
        Some(Ok(QualifiedRef::NotAfter { .. }))
    ));
    assert_eq!(git(&["rev-parse", reference]), next);
    // A path the channel never offered at that commit is not published.
    let stray = store.path().join("stray");
    fs::create_dir(&stray).unwrap();
    let Some(Err(why)) = proven(wanting(&ids[1], stray.to_str().unwrap(), Some(&key), None)) else {
        panic!("a stray path was published")
    };
    assert!(why.contains("cannot be published as qualified"), "{why}");

    // On a machine without the channel's repository the deployment still deploys and
    // proves; it cannot publish the proof, and `wait --commit` knows only the commit itself.
    let mut away = wanting(&ids[1], &second, Some(&key), None);
    away.repository = None;
    let Some(Err(why)) = proven(away) else {
        panic!("published without a repository")
    };
    assert!(why.contains("not on this machine"), "{why}");
    let reached = |commit: &str| {
        crate::deploy::wait(
            &root,
            "phones",
            &crate::deploy::WaitOptions {
                commit: Some(commit.into()),
                qualified: false,
                timeout: std::time::Duration::from_millis(300),
                poll: std::time::Duration::from_millis(50),
            },
        )
        .unwrap()
        .is_ok()
    };
    assert!(reached(&ids[1]) && !reached(&ids[0]));
}

/// A channel's commit is signed by a key the machine's hardware holds: Git made the commit,
/// the hardware's helper signed it, and the signed commit is one Git itself verifies. The
/// signature here is one a Mac's Secure Enclave made for exactly this commit; the helper
/// is stood in for and gives it back.
#[test]
fn a_hardware_key_signs_a_commit_git_verifies() {
    use crate::channel::{sign_commit, signed_by};
    let public = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBE7z/UhlMmA3UlSiB8OATVP7QSoy0Ph1bHbO0Vf+lBNBVLJKKGscxMwCFUpC7ZfjlRmeBWdx6nAKtDFYabcOf5Y=";
    let raw_hex = "6cfe194f99e4a78c329fd33896bb852de0e337e52b2a14da76983d7105dc43bc6ea60344ca9376c9fec3351ee328233e86f9675501793559105ecf21309336da";
    let raw: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&raw_hex[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir(&repo).unwrap();
    // The commit the signature was made for: the same tree, people and time.
    run_in(&repo, "git", &["init", "-q", "-b", "main"]);
    fs::write(repo.join("channel.json"), "{\"fixture\":true}\n").unwrap();
    run_in(&repo, "git", &["add", "channel.json"]);
    let tree = run_in(&repo, "git", &["write-tree"]);
    let made = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["commit-tree", tree.trim(), "-m", "a channel commit"])
        .env("GIT_AUTHOR_NAME", "provable")
        .env("GIT_AUTHOR_EMAIL", "provable@localhost")
        .env("GIT_COMMITTER_NAME", "provable")
        .env("GIT_COMMITTER_EMAIL", "provable@localhost")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .output()
        .unwrap();
    let unsigned = String::from_utf8(made.stdout).unwrap().trim().to_owned();
    assert_eq!(unsigned, "5dd9bfe2e0822d2b6d5fa08a2818af112aec8192");

    // The helper: the key's public key, and the signature it made, for the handle it knows.
    fs::write(dir.path().join("signature"), &raw).unwrap();
    fs::write(dir.path().join("handle"), "opaque").unwrap();
    let helper = dir.path().join("helper");
    fs::write(
        &helper,
        format!(
            "#!/bin/sh\n[ \"$(cat \"$2\")\" = opaque ] || {{ echo 'helper: not a handle' >&2; exit 1; }}\ncase \"$1\" in\n  public) echo '{public}' ;;\n  sign) cat > /dev/null; cat {} ;;\nesac\n",
            dir.path().join("signature").display()
        ),
    )
    .unwrap();
    fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let helper = provable_trust::hardware::Helper { program: helper };

    let signed = sign_commit(&repo, &unsigned, &helper, &dir.path().join("handle")).unwrap();
    assert_ne!(signed, unsigned);
    // Git's own check, with that key as the only one allowed, and with another.
    assert!(signed_by(&repo, &signed, &[public.to_owned()]).unwrap());
    let (_, other) = ssh_key(dir.path(), "other");
    assert!(!signed_by(&repo, &signed, &[other]).unwrap());
    assert!(!signed_by(&repo, &unsigned, &[public.to_owned()]).unwrap());
    // The same commit otherwise: its tree, and its message.
    let show = |commit: &str, format: &str| run_in(&repo, "git", &["log", "-1", &format!("--format={format}"), commit]);
    assert_eq!(show(&signed, "%T %an %at %s"), show(&unsigned, "%T %an %at %s"));
    // A handle the helper does not know is its refusal, kept.
    fs::write(dir.path().join("stray"), "nonsense").unwrap();
    let refused = sign_commit(&repo, &unsigned, &helper, &dir.path().join("stray")).unwrap_err();
    assert!(refused.contains("not a handle"), "{refused}");
}

/// A target may have its channel give the admitted commit's own flake outputs too
/// (`channelSource`). The gate then names the commit's source in the record, pinned by its
/// hash, with what its flake gives: every output's name, each package's derivation, and
/// what stands for the rest. The commit is carried to a ref of its own where the channel is
/// published, before the channel names it. A channel without a source is the record it was.
#[test]
fn a_channel_gives_the_admitted_commits_own_outputs() {
    use crate::channel::{Channel, Published, flake_url};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{ChannelSource, Offered, Outputs, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let remote = elsewhere.path().join("remote.git");
    run_in(elsewhere.path(), "git", &["init", "-q", "--bare", "remote.git"]);
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    let given = Outputs {
        nar_hash: "sha256-source".into(),
        names: vec!["lib".into(), "templates".into()],
        packages: [(
            "test-system".to_owned(),
            [("tool".to_owned(), "/nix/store/tool.drv".to_owned())].into(),
        )]
        .into(),
    };
    *nix.outputs.borrow_mut() = given.clone();
    let target = |source: Option<ChannelSource>, remote: Option<&Path>| Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        channel_remote: remote.map(|remote| remote.display().to_string()),
        channel_source: source,
        ..Default::default()
    };
    let gated = |commit: &str, declared: Target| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        nix.targets.borrow_mut().insert("main".into(), declared);
        let report = gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(commit.into()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap();
        assert!(report.admission.admitted, "{:#?}", report.admission);
        report.channel.unwrap()
    };
    let record = |repository: &Path| -> serde_json::Value {
        let json = run_in(repository, "git", &["show", "refs/provable/channel/main:channel.json"]);
        serde_json::from_str(&json).unwrap()
    };
    let names = |repository: &Path, reference: &str| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(repository)
            .args(["rev-parse", "--verify", "--quiet", reference])
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };

    // Without `channelSource`: the record a channel always was, and no ref for the source.
    assert!(matches!(
        gated(&ids[0], target(None, None)),
        Ok(Published::Moved { .. })
    ));
    assert_eq!(record(repo.path())["schema"], "provable.channel.v5");
    assert!(record(repo.path()).get("source").is_none());
    assert_eq!(names(repo.path(), "refs/provable/source/main"), "");

    // With it, at the same commit: published again, now naming the source. With no remote
    // the source is the repository itself, and with no `code` the source's hash stands for
    // every output but the packages.
    let published = gated(&ids[0], target(Some(ChannelSource::default()), None));
    assert!(matches!(published, Ok(Published::Moved { .. })), "{published:?}");
    let named = record(repo.path());
    assert_eq!(named["schema"], "provable.channel.v5");
    let here = format!("git+file://{}", repo.path().canonicalize().unwrap().display());
    assert_eq!(
        named["source"],
        serde_json::json!({
            "url": here,
            "ref": "refs/provable/source/main",
            "nar_hash": "sha256-source",
            "code": "sha256-source",
            "outputs": ["lib", "templates"],
            "packages": { "test-system": { "tool": "/nix/store/tool.drv" } },
        })
    );
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[0]);
    // The outputs were named from the commit itself.
    assert!(
        nix.evaluated_at
            .borrow()
            .last()
            .unwrap()
            .ends_with(&format!("rev={}", ids[0]))
    );
    // The same again changes nothing.
    assert!(matches!(
        gated(&ids[0], target(Some(ChannelSource::default()), None)),
        Ok(Published::Unchanged { .. })
    ));
    // It is read back as it was written.
    let (_, read) = crate::channel::current(repo.path(), "main").unwrap().unwrap();
    assert_eq!(read.source.as_ref().unwrap().outputs, given.names);
    assert_eq!(Channel::decode(&read.encode().unwrap()).unwrap(), read);

    // A later commit, with a remote and what the flake says its other outputs are made of:
    // the remote has the commit on the source's ref and the channel that names it, and the
    // record says where.
    let code = Some("/nix/store/code".to_owned());
    let published = gated(&ids[1], target(Some(ChannelSource { code }), Some(&remote)));
    assert!(matches!(published, Ok(Published::Moved { .. })), "{published:?}");
    let named = record(&remote);
    assert_eq!(named["commit"], ids[1].as_str());
    assert_eq!(named["source"]["code"], "/nix/store/code");
    assert_eq!(
        named["source"]["url"],
        format!("git+file://{}", remote.display()).as_str()
    );
    assert_eq!(names(&remote, "refs/provable/source/main"), ids[1]);
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[1]);
    // The source's ref is no branch either.
    assert_eq!(run_in(&remote, "git", &["branch", "--list"]), "");

    // A remote that cannot take the commit: neither ref moves, here or there.
    let gone = elsewhere.path().join("gone.git");
    let third = commits_more(repo.path(), "three");
    let refused = gated(&third, target(Some(ChannelSource::default()), Some(&gone)));
    assert!(
        refused
            .as_ref()
            .is_err_and(|why| why.contains("refs/provable/source/main")),
        "{refused:?}"
    );
    assert_eq!(names(repo.path(), "refs/provable/source/main"), ids[1]);
    assert_eq!(record(repo.path())["commit"], ids[1].as_str());

    // A target that offers nothing and gives its source has a channel all the same: the
    // record names the source and no system, and the keys the target pins are the
    // admission's.
    let fourth = commits_more(repo.path(), "four");
    let only_source = Target {
        channel_source: Some(ChannelSource::default()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), only_source.clone());
    *nix.builds.borrow_mut() = Some(builds(Some(&fourth), vec![]));
    let options = |commit: &str| GateOptions {
        flake: repo.path().into(),
        state: state.path().into(),
        target: "main".into(),
        commit: Some(commit.into()),
        cache: Default::default(),
        cache_root: cache.path().into(),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: true,
        hints: vec![],
    };
    let report = gate(&nix, &options(&fourth)).unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(
        matches!(report.channel, Some(Ok(Published::Moved { .. }))),
        "{:?}",
        report.channel
    );
    assert_eq!(report.no_channel, None);
    assert_eq!(report.admission.channel_keys, Some(vec![]));
    let named = record(repo.path());
    assert_eq!(named["commit"], fourth.as_str());
    assert_eq!(named["systems"], serde_json::json!({}));
    assert_eq!(named["source"]["nar_hash"], "sha256-source");
    assert_eq!(names(repo.path(), "refs/provable/source/main"), fourth);

    // A target that names who signs a channel and where it goes, and neither offers
    // anything nor gives its source, has none: the commit is admitted, nothing is
    // published, and the gate says which attributes name a channel that is not there.
    let fifth = commits_more(repo.path(), "five");
    let declared_only = Target {
        channel_authority: Some("channel".into()),
        channel_remote: Some(remote.display().to_string()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), declared_only);
    *nix.builds.borrow_mut() = Some(builds(Some(&fifth), vec![]));
    let report = gate(&nix, &options(&fifth)).unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(report.channel.is_none());
    let why = report.no_channel.unwrap();
    assert!(
        why.contains("provable.targets.main names channelAuthority, channelRemote and has no channel")
            && why.contains("channelSource"),
        "{why}"
    );
    assert_eq!(record(repo.path())["commit"], fourth.as_str());
    // A target that declares nothing of a channel says nothing of one.
    nix.targets.borrow_mut().insert("main".into(), Target::default());
    let report = gate(&nix, &options(&fifth)).unwrap();
    assert!(report.channel.is_none() && report.no_channel.is_none());

    // What Git calls a repository, as a flake names it.
    for (address, flake) in [
        (
            "https://host.example/owner/repository.git",
            "git+https://host.example/owner/repository.git",
        ),
        (
            "ssh://git@host.example/owner/repository",
            "git+ssh://git@host.example/owner/repository",
        ),
        (
            "git@host.example:owner/repository.git",
            "git+ssh://git@host.example/owner/repository.git",
        ),
        ("/srv/git/repository", "git+file:///srv/git/repository"),
        ("file:///srv/git/repository", "git+file:///srv/git/repository"),
        (
            "git+ssh://git@host.example/owner/repository",
            "git+ssh://git@host.example/owner/repository",
        ),
    ] {
        assert_eq!(flake_url(address).unwrap(), flake, "{address}");
    }
    assert!(flake_url("origin").is_err());
}

/// A step says it waited for an exclusive check only when one held it back. Two ordinary
/// steps starting at the same moment pass through the gate together: one that finds the
/// other in it does not wait, and records no wait.
#[test]
fn a_step_passing_the_gate_beside_another_does_not_wait() {
    use crate::roots::machine;
    use std::sync::mpsc;
    use std::time::Duration;
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path().to_path_buf();
    // Another ordinary step, stopped where it passes through the gate.
    fs::create_dir_all(root.join("machine")).unwrap();
    let gate = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("machine/gate"))
        .unwrap();
    gate.try_lock_shared().unwrap();

    let (has_it, had_it) = mpsc::channel();
    let step = std::thread::spawn(move || {
        let held = machine(&root, false, "a step", None).unwrap();
        has_it.send((held.waited, held.waited_for.clone())).unwrap();
    });
    let (waited, waited_for) = had_it
        .recv_timeout(Duration::from_secs(5))
        .expect("a step held back by another that only passes the gate");
    assert_eq!((waited, waited_for), (None, vec![]));
    step.join().unwrap();
}

/// A quiet step that waits for the machine is certain of its turn: while it waits, no step
/// that starts after it takes the machine, however long the step it waits for holds it.
/// When that one lets go, the quiet step has the machine alone, and the step that came
/// after it has it only once the quiet one is done.
#[test]
fn an_exclusive_step_that_waits_is_certain_of_its_turn() {
    use crate::roots::machine;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let cache = tempfile::tempdir().unwrap();
    let root = cache.path().to_path_buf();
    // A step holds the machine for as long as it likes.
    let long_step = machine(&root, false, "a long step", None).unwrap();

    // A quiet step waits for it, and stays with the machine until it is told to let go.
    let (quiet_has_it, quiet_had_it) = mpsc::channel();
    let (let_go, told_to_let_go) = mpsc::channel::<()>();
    let quiet = {
        let root = root.clone();
        std::thread::spawn(move || {
            let held = machine(&root, true, "a quiet step", None).unwrap();
            quiet_has_it.send(held.waited_for.clone()).unwrap();
            told_to_let_go.recv().unwrap();
            drop(held);
        })
    };
    // It is at the gate, and says so.
    let waiting = root.join("machine").join("waiting");
    let began = Instant::now();
    while crate::roots::notes_in(&waiting).is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "the quiet step never waited");
        std::thread::sleep(Duration::from_millis(10));
    }

    // Another step starts behind it, and does not get the machine: not while the quiet
    // step waits, though the machine is held shared and it would share it.
    let (started, had_started) = mpsc::channel();
    let behind = {
        let root = root.clone();
        std::thread::spawn(move || {
            let held = machine(&root, false, "a step behind it", None).unwrap();
            started.send(held.waited_for.clone()).unwrap();
            drop(held);
        })
    };
    assert!(had_started.recv_timeout(Duration::from_millis(400)).is_err());
    assert!(quiet_had_it.try_recv().is_err());

    // The long step lets go: the quiet step has the machine, alone, and names what it
    // waited for. The step behind it still waits, for as long as the quiet one runs.
    drop(long_step);
    let waited_for = quiet_had_it.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(
        waited_for.iter().any(|holder| holder == "a long step"),
        "{waited_for:?}"
    );
    assert!(had_started.recv_timeout(Duration::from_millis(400)).is_err());

    // The quiet step is done: the step behind it runs, and says it waited for a quiet one.
    let_go.send(()).unwrap();
    let waited_for = had_started.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(
        waited_for.iter().any(|holder| holder == "a quiet step"),
        "{waited_for:?}"
    );
    quiet.join().unwrap();
    behind.join().unwrap();
}

/// What Nix says it will build, before it builds anything, is read from under its heading
/// and no other: what it will fetch from a cache is not a build.
#[test]
fn what_nix_plans_to_build_is_read_from_its_dry_run() {
    use crate::nix::planned_builds;
    let said = "these 2 derivations will be built:\n  /nix/store/aaa-weights.drv\n  /nix/store/bbb-bundle.drv\n\
                these 3 paths will be fetched (1.2 MiB download, 4.0 MiB unpacked):\n  /nix/store/ccc-tool\n  \
                /nix/store/ddd-other.drv\n";
    assert_eq!(
        planned_builds(said),
        ["/nix/store/aaa-weights.drv", "/nix/store/bbb-bundle.drv"]
    );
    assert!(planned_builds("").is_empty());
    assert!(planned_builds("these 2 paths will be fetched (1 MiB download):\n  /nix/store/ccc-tool\n").is_empty());
    // One derivation, as Nix words it for one.
    assert_eq!(
        planned_builds("this derivation will be built:\n  /nix/store/eee-one.drv\n"),
        ["/nix/store/eee-one.drv"]
    );
}

/// Real Nix: what a build would download is fetched before the build, by itself. Of the
/// derivations Nix would build, the one whose output is named by its content is realised,
/// and the one that computes from it is left for the build; asked again, there is nothing
/// left to fetch.
#[test]
fn real_nix_a_builds_downloads_are_fetched_before_it() {
    use sha2::{Digest, Sha256};
    let stamp = format!("fetched {:?} {}", std::time::SystemTime::now(), std::process::id());
    let hash: String = Sha256::digest(format!("{stamp}\n").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    // A download, as Nix sees one: an output named by the hash of what it holds. And a
    // derivation that reads it.
    let expression = |attribute: &str| {
        format!(
            r#"let
  system = builtins.currentSystem;
  fetched = derivation {{
    name = "fetched"; inherit system; builder = "/bin/sh";
    args = [ "-c" "echo '{stamp}' > $out" ];
    outputHashMode = "flat"; outputHashAlgo = "sha256"; outputHash = "{hash}";
  }};
  built = derivation {{
    name = "built"; inherit system; builder = "/bin/sh";
    args = [ "-c" "read line < ${{fetched}}; echo \"$line, built\" > $out" ];
  }};
in {attribute}"#
        )
    };
    let evaluated = |attribute: &str| {
        run_in(
            Path::new("/"),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--raw",
                "--impure",
                "--expr",
                &expression(attribute),
            ],
        )
    };
    let (fetched_drv, fetched_out) = (evaluated("fetched.drvPath"), evaluated("fetched.outPath"));
    let (built_drv, built_out) = (evaluated("built.drvPath"), evaluated("built.outPath"));
    assert!(!Path::new(&fetched_out).exists() && !Path::new(&built_out).exists());

    let installables = [format!("{built_drv}^*")];
    assert_eq!(NixCli.fetch_first(&installables).unwrap(), [fetched_drv]);
    assert_eq!(fs::read_to_string(&fetched_out).unwrap().trim(), stamp);
    assert!(!Path::new(&built_out).exists(), "what computes is the build's to make");
    // Nothing is left to fetch: only what computes would be built.
    assert!(NixCli.fetch_first(&installables).unwrap().is_empty());

    assert!(NixCli.delete(&fetched_out).unwrap());
}

/// `provable show change` says where one commit stands, stage by stage, from the records:
/// admitted and published for a commit a gate admitted and the channel names, waiting for
/// one no gate has judged, with the commit the channel names instead. A deployment here, and
/// one another machine says it has, each stand with the commit they want: running it, or
/// still wanting an earlier one. A machine that gave no status is said, with why, and judged
/// nothing.
#[test]
fn a_change_says_where_it_stands_stage_by_stage() {
    use crate::change::{Asked, State, change, said};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let deploy = deploy.path().join("provable-deploy");
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one", "two"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    nix.targets.borrow_mut().insert(
        "main".into(),
        Target {
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            ..Default::default()
        },
    );
    let report = gate(
        &nix,
        &GateOptions {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            commit: Some(ids[0].clone()),
            cache: Default::default(),
            cache_root: cache.path().into(),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: true,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
    let channel = run_in(repo.path(), "git", &["rev-parse", "refs/provable/channel/main"])
        .trim()
        .to_owned();
    // A deployment here asked the channel, and runs what it named.
    deploys(&deploy, "tool", None, "main", &ids[0], "exit 0");
    let asked = |commit: &str, machines: &[(String, Result<serde_json::Value, String>)]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit,
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines,
            takers: &[],
            signed_by: &[],
            declared: &[],
        })
    };
    let stage = |found: &crate::change::Change, name: &str| {
        found.stages.iter().find(|stage| stage.stage == name).unwrap().clone()
    };

    let first = asked(&ids[0], &[]);
    assert_eq!(first.subject.as_deref(), Some("one"));
    assert_eq!(stage(&first, "admitted").state, State::Done);
    let published = stage(&first, "published");
    assert!(
        published.state == State::Done && published.said.contains(&channel[..12]),
        "{published:?}"
    );
    let deployed = stage(&first, "deployed");
    assert_eq!(
        (
            deployed.state,
            deployed.parts[0].who.as_str(),
            deployed.parts[0].said.as_str()
        ),
        (State::Done, "this machine: tool", "runs it")
    );
    assert_eq!(first.stands, State::Done);

    // The next commit: no gate has judged it, the channel names the one before, and the
    // deployment still wants that.
    let second = asked(&ids[1], &[]);
    assert_eq!(stage(&second, "proved").state, State::NotSeen);
    assert_eq!(stage(&second, "admitted").state, State::Waiting);
    let published = stage(&second, "published");
    assert!(
        published.state == State::Waiting && published.said.contains(&ids[0][..12]),
        "{published:?}"
    );
    let deployed = stage(&second, "deployed");
    assert!(
        deployed.state == State::Waiting && deployed.parts[0].said == format!("still wants {}", &ids[0][..12]),
        "{deployed:?}"
    );
    assert_eq!(second.stands, State::Waiting);
    assert!(
        said(&second).last().unwrap().starts_with("stands: waiting at admitted"),
        "{:#?}",
        said(&second)
    );

    // Another machine's word, as its status says it: a deployment there runs the same
    // commit, one of another target of this repository failed to put it in place, and one
    // wants a commit of some other repository. A machine that gave no status is said with
    // why, and counts for nothing either way.
    let machines = [
        (
            "other".to_owned(),
            Ok(serde_json::json!({ "machine": { "deploying": [
                { "name": "tool", "target": "main", "commit": ids[0], "in_place": true,
                  "wanted": "2026-01-01T00:00:00.000Z", "waiting": { "deployment": "tool", "attempts": 1 } },
                { "name": "phone", "target": "phones", "commit": ids[0], "in_place": false,
                  "waiting": { "deployment": "phone", "outcome": "failed", "attempts": 2, "why": "no space left" } },
                { "name": "another", "target": "main", "commit": "0000000000000000000000000000000000000000",
                  "in_place": true, "waiting": { "deployment": "another", "attempts": 1 } },
            ] } })),
        ),
        ("gone".to_owned(), Err("no route to it".to_owned())),
    ];
    let seen = asked(&ids[0], &machines);
    let parts = stage(&seen, "deployed").parts;
    let part = |who: &str| parts.iter().find(|part| part.who == who).unwrap().clone();
    assert_eq!(part("other: tool").state, State::Done);
    let phone = part("other: phone (target phones)");
    assert_eq!(
        (phone.state, phone.said.as_str()),
        (State::Held, "failed to put in place: no space left")
    );
    assert!(parts.iter().all(|part| part.who != "other: another"), "{parts:?}");
    let gone = part("gone");
    assert!(
        gone.state == State::NotSeen && gone.said.contains("no route to it"),
        "{gone:?}"
    );
    assert_eq!(seen.stands, State::Held);
    let document = serde_json::to_value(asked(&ids[0], &[])).unwrap();
    assert_eq!(document["schema"], "provable.change.v1");
    assert_eq!(document["stands"], "done");

    // The board shows the newest changes, one to a row and newest first, as one page that
    // needs nothing else: each change's standing, each stage's, and what was said, with
    // whatever a commit's subject holds written as text.
    assert_eq!(crate::change::recent(repo.path(), 5), [ids[1].clone(), ids[0].clone()]);
    let page = crate::change::board(
        &[asked(&ids[1], &[]), asked(&ids[0], &[])],
        "a repository <of ours>",
        "a time",
    );
    assert!(
        page.starts_with("<!doctype html>") && !page.contains("<script"),
        "{page}"
    );
    assert!(page.contains("a repository &lt;of ours&gt;, as its records"), "{page}");
    let (two, one) = (page.find(">two</p>").unwrap(), page.find(">one</p>").unwrap());
    assert!(two < one, "newest first");
    assert!(
        page.contains("<span class=\"chip waiting\">waiting</span><p class=\"subject\">two</p>")
            && page.contains("<span class=\"chip done\">done</span><p class=\"subject\">one</p>"),
        "{page}"
    );
    assert!(page.contains("<b>this machine: tool</b> runs it"), "{page}");

    // A repository that takes this one's commits says how each take ended where its own
    // channel is published: on its taken ref, one commit a take, in commits and the names
    // of its checks. Whoever can read that repository reads it from there, wherever the
    // take ran.
    use crate::channel::{Took, publish_taken, taken_reference, taken_said};
    let elsewhere = tempfile::tempdir().unwrap();
    let taker = elsewhere.path().join("consumer");
    fs::create_dir(&taker).unwrap();
    commits(&taker, &["its own"]);
    let took = |ended: &str, failed: &[&str], at: &str| Took {
        input: "tool".into(),
        commit: ids[0].clone(),
        channel_commit: channel.clone(),
        from: "0".repeat(40),
        branch: "main".into(),
        branch_at: "1".repeat(40),
        made: None,
        at: at.into(),
        ended: ended.into(),
        failed: failed.iter().map(|name| (*name).to_owned()).collect(),
        differed: vec![],
    };
    let held = took("checks_failed", &["unit", "lint"], "2026-01-01T00:00:00.000Z");
    let said_once = publish_taken(&taker, &held, &Default::default()).unwrap();
    assert_eq!(said_once.reference, "refs/provable/taken/tool");
    assert!(!said_once.signed && said_once.pushed.is_none());
    // The same take said again is said once.
    assert_eq!(
        publish_taken(&taker, &held, &Default::default()).unwrap().at,
        said_once.at
    );
    assert_eq!(
        taken_said(&taker, &taken_reference("tool")),
        std::slice::from_ref(&held)
    );
    // What is published is the record and nothing else of the repository's.
    assert_eq!(
        run_in(&taker, "git", &["ls-tree", "--name-only", "refs/provable/taken/tool"]).trim(),
        "took.json"
    );
    let with_takers = |takers: &[String]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit: &ids[0],
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines: &[],
            takers,
            signed_by: &[],
            declared: &[],
        })
    };
    let asked_of = [taker.display().to_string(), "/nonexistent/repository".to_owned()];
    let found = with_takers(&asked_of);
    let taken = stage(&found, "taken");
    assert_eq!(taken.state, State::Held, "{taken:?}");
    assert_eq!(
        (taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        ("consumer, as it says, unchecked", "checks failed: unit, lint")
    );
    assert!(
        taken.parts[1].state == State::NotSeen && taken.parts[1].said.contains("could not be fetched"),
        "{taken:?}"
    );
    assert_eq!(found.stands, State::Held);
    // It takes the commit again and admits it: its newest word for that commit is read.
    publish_taken(
        &taker,
        &took("admitted", &[], "2026-01-02T00:00:00.000Z"),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(
        run_in(&taker, "git", &["rev-list", "--count", "refs/provable/taken/tool"]).trim(),
        "2"
    );
    let found = with_takers(&asked_of[..1]);
    let taken = stage(&found, "taken");
    assert_eq!(
        (taken.state, taken.parts[0].said.as_str()),
        (State::Done, "admitted"),
        "{taken:?}"
    );

    // With a key given, only what that key signed is read. Whoever can push to the
    // repository can write its taken ref; only who holds the key can sign what is on it.
    // Both of its words so far are unsigned: neither is read, and that is said.
    let (key, public) = ssh_key(elsewhere.path(), "taker-key");
    let with_keys = |keys: &[String]| {
        change(&Asked {
            repository: repo.path(),
            state: state.path(),
            target: "main",
            commit: &ids[0],
            cache: Some(cache.path()),
            deploy: Some(&deploy),
            machines: &[],
            takers: &asked_of[..1],
            signed_by: keys,
            declared: &[],
        })
    };
    let taken = stage(&with_keys(std::slice::from_ref(&public)), "taken");
    assert_eq!(taken.state, State::NotSeen, "{taken:?}");
    assert!(
        taken.parts[0]
            .said
            .contains("2 unsigned or signed by another were not read"),
        "{taken:?}"
    );
    // It says a take signed with that key: that word is read, and the unsigned
    // "admitted" before it, which anyone could have written, is not.
    let signing = crate::channel::Publication {
        key: Some(&key),
        ..Default::default()
    };
    let said = publish_taken(
        &taker,
        &took("checks_failed", &["unit"], "2026-01-03T00:00:00.000Z"),
        &signing,
    )
    .unwrap();
    assert!(said.signed);
    let taken = stage(&with_keys(std::slice::from_ref(&public)), "taken");
    assert_eq!(
        (taken.state, taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        (State::Held, "consumer, as it says, signed", "checks failed: unit"),
        "{taken:?}"
    );
    // Signed by a key that was not given, it is not read either.
    let (another_key, another) = ssh_key(elsewhere.path(), "another-key");
    let taken = stage(&with_keys(std::slice::from_ref(&another)), "taken");
    assert!(
        taken.state == State::NotSeen && taken.parts[0].said.contains("3 unsigned or signed by another"),
        "{taken:?}"
    );

    // With no key given, the key that signed the repository's newest signed word is
    // remembered, the first time it is read, and said to be new; from then on only that
    // key's word is read, with nobody having to give it.
    let first = stage(&with_takers(&asked_of[..1]), "taken");
    assert_eq!(
        (first.state, first.parts[0].who.as_str(), first.parts[0].said.as_str()),
        (
            State::Held,
            "consumer, as it says, signed by a key first seen now",
            "checks failed: unit"
        ),
        "{first:?}"
    );
    let remembered: Vec<_> = fs::read_dir(state.path().join("takers")).unwrap().collect();
    assert_eq!(remembered.len(), 1);
    // Someone who can push to the repository, and has not its key, says the commit was
    // admitted, signed with a key of their own. It is not read: the word that stands is
    // still the one the remembered key signed.
    let forging = crate::channel::Publication {
        key: Some(&another_key),
        ..Default::default()
    };
    publish_taken(&taker, &took("admitted", &[], "2026-01-04T00:00:00.000Z"), &forging).unwrap();
    let again = stage(&with_takers(&asked_of[..1]), "taken");
    assert_eq!(
        (again.state, again.parts[0].who.as_str(), again.parts[0].said.as_str()),
        (
            State::Held,
            "consumer, as it says, signed by the key first seen",
            "checks failed: unit"
        ),
        "{again:?}"
    );

    // The machine's file says who follows this repository and by which key: the
    // repository is then asked with nobody naming it, and only that key's word is read,
    // over the key first seen. Here the file names the other key, whose word is "admitted".
    let machine: crate::machine::Machine = serde_json::from_value(serde_json::json!({
        "schema": "provable.machine.v1",
        "takers": [
            { "of": repo.path(), "repository": taker, "signed_by": [another] },
            { "of": "https://example.invalid/other.git", "repository": "/nonexistent/other" },
        ],
    }))
    .unwrap();
    // A repository is the one followed by a checkout of it, or by an address a remote has.
    let declared = machine.takers_of(repo.path(), &[]);
    assert_eq!(declared.len(), 1, "{declared:?}");
    assert_eq!(
        machine
            .takers_of(Path::new("/elsewhere"), &["https://example.invalid/other/".to_owned()])
            .len(),
        1
    );
    let by_the_file = change(&Asked {
        repository: repo.path(),
        state: state.path(),
        target: "main",
        commit: &ids[0],
        cache: Some(cache.path()),
        deploy: Some(&deploy),
        machines: &[],
        takers: &[],
        signed_by: &[],
        declared: &declared,
    });
    let taken = stage(&by_the_file, "taken");
    assert_eq!(
        (taken.state, taken.parts[0].who.as_str(), taken.parts[0].said.as_str()),
        (
            State::Done,
            "consumer, as it says, signed by a key this machine names for it",
            "admitted"
        ),
        "{taken:?}"
    );
    // A repository heard more than once is counted once.
    let names: std::collections::BTreeSet<&str> = taken
        .parts
        .iter()
        .map(|part| part.who.split(", as it says").next().unwrap())
        .collect();
    assert_eq!(taken.said, format!("repositories: {} done", names.len()), "{taken:?}");
}

/// Real Nix: a channel with a source is a flake that gives the admitted commit's own
/// outputs. An offer lies over the package of its name; a package the channel does not
/// offer has the derivation the record names and builds from the admitted source; nothing
/// is fetched for an offer; and the source can be read from another place that has the
/// commit.
#[test]
fn real_nix_a_channel_with_a_source_gives_the_commits_own_flake() {
    use crate::channel::{Channel, Offer, Published, Source, System, publish, source_reference, source_url};
    use crate::nix::at_commit;
    let publisher = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let repo = publisher.path().canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let stamp = format!("{:?} {}", std::time::SystemTime::now(), std::process::id());
    // The publisher's own flake: a library, a package the channel will offer prebuilt, and
    // one it will not.
    let package = |name: &str| {
        format!(
            r#"{name} = derivation {{
        name = "{name}"; system = {system:?}; builder = "/bin/sh";
        args = [ "-c" "echo '{name} from source, {stamp}' > $out" ];
      }};"#
        )
    };
    fs::write(
        repo.join("flake.nix"),
        format!(
            r#"{{
  outputs = {{ self }}: {{
    lib.said = "from the admitted commit";
    packages.{system:?} = {{
      {tool}
      {other}
      # The same package under another name.
      default = self.packages.{system:?}.tool;
    }};
    # A package another system has and this one does not.
    packages.elsewhere.only = throw "not evaluated here";
  }};
}}
"#,
            tool = package("tool"),
            other = package("other")
        ),
    )
    .unwrap();
    let git = |args: &[&str]| run_in(&repo, "git", args);
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    git(&[&identity[..], &["commit", "-qm", "a publisher"]].concat());
    let commit = git(&["rev-parse", "HEAD"]).trim().to_owned();

    // What the gate names: the outputs as real Nix evaluates them at the commit.
    let here = source_url(&repo, None).unwrap();
    assert_eq!(here, format!("git+file://{}", repo.display()));
    let given = NixCli.outputs_at(&at_commit(&here, &commit)).unwrap();
    assert_eq!(given.names, ["lib"]);
    assert!(given.nar_hash.starts_with("sha256-"), "{given:?}");
    let packages = &given.packages[&system];
    assert_eq!(packages.keys().collect::<Vec<_>>(), ["default", "other", "tool"]);
    assert_eq!(packages["default"], packages["tool"]);
    assert!(packages["other"].ends_with("-other.drv"), "{packages:?}");
    // The package that does not evaluate is left out, not fatal.
    assert!(given.packages["elsewhere"].is_empty(), "{given:?}");

    // The offer: a store path that stands for the prebuilt tool.
    fs::write(made.path().join("prebuilt"), &stamp).unwrap();
    let prebuilt = NixCli.add_to_store("tool", made.path()).unwrap();
    let channel = |url: &str| Channel {
        target: "main".into(),
        commit: commit.clone(),
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "tool".to_owned(),
                    Offer::Build {
                        build: "tool".into(),
                        path: prebuilt.clone(),
                        drv: packages["tool"].clone(),
                        binary_cache: "file:///cache".into(),
                        nar_hash: "sha256-of-tool".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
        source: Some(Source {
            url: url.to_owned(),
            reference: source_reference("main"),
            nar_hash: given.nar_hash.clone(),
            code: given.nar_hash.clone(),
            outputs: given.names.clone(),
            packages: given.packages.clone(),
        }),
    };
    let published = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&here),
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    assert_eq!(git(&["rev-parse", "refs/provable/source/main"]).trim(), commit);

    let reference = format!("git+file://{}?ref=refs/provable/channel/main", repo.display());
    let nix = |args: &[&str]| {
        std::process::Command::new("nix")
            .args(["--extra-experimental-features", "nix-command flakes"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap()
    };
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{attribute}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    // The commit's own output, the offer over the package of its name, and the package that
    // is not offered, as the record names it.
    assert_eq!(evaluated("lib.said"), "from the admitted commit");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);
    assert_eq!(
        evaluated(&format!("packages.{system}.other.drvPath")),
        packages["other"]
    );
    assert_eq!(evaluated("channel.source.nar_hash"), given.nar_hash);
    // The offer as the admitted source derives it: the derivation the record names, which
    // asks for no path of whoever evaluates it.
    assert_eq!(
        evaluated(&format!("packages.{system}.tool.fromSource.drvPath")),
        packages["tool"]
    );
    // The offer lies over the package under every name the flake gives its derivation:
    // which name is written does not decide whether what is used is what was admitted.
    assert_eq!(evaluated(&format!("packages.{system}.default.outPath")), prebuilt);
    assert_eq!(
        evaluated(&format!("packages.{system}.default.fromSource.drvPath")),
        packages["tool"]
    );
    // What is not offered builds from the admitted source.
    let built = nix(&[
        "build",
        "--no-link",
        "--print-out-paths",
        &format!("{reference}#packages.{system}.other"),
    ]);
    assert!(built.status.success(), "{built:?}");
    let other = String::from_utf8(built.stdout).unwrap().trim().to_owned();
    assert_eq!(
        fs::read_to_string(&other).unwrap().trim(),
        format!("other from source, {stamp}")
    );

    // A record that says the source is somewhere it is not: the offer needs no source, so
    // nothing is fetched for it; another output says where it looked; and the same commit
    // read from a place that has it gives the output.
    let nowhere = format!("git+file://{}/nowhere", repo.display());
    // Published again as it is, it changes nothing: a channel that names the commit stays,
    // however another machine would have written where its source is. So the channel is
    // begun anew to hold the record that names the wrong place.
    let again = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&nowhere),
        "main at one, elsewhere",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(again, Published::Unchanged { .. }), "{again:?}");
    run_in(&repo, "git", &["update-ref", "-d", "refs/provable/channel/main"]);
    let published = publish(
        &NixCli,
        &repo,
        cache.path(),
        &channel(&nowhere),
        "main at one, elsewhere",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);
    let lost = nix(&["eval", "--raw", &format!("{reference}#lib.said")]);
    let said = String::from_utf8_lossy(&lost.stderr).into_owned();
    assert!(!lost.status.success() && said.contains("nowhere"), "{said}");
    let from = nix(&[
        "eval",
        "--raw",
        &format!("{reference}#sourceFrom"),
        "--apply",
        &format!("from: (from {here:?}).lib.said"),
    ]);
    assert!(from.status.success(), "{from:?}");
    assert_eq!(String::from_utf8(from.stdout).unwrap(), "from the admitted commit");

    // A source that is not the one admitted is refused, whatever the commit says.
    let mut other_source = channel(&here);
    other_source.source.as_mut().unwrap().nar_hash = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    publish(
        &NixCli,
        &repo,
        cache.path(),
        &other_source,
        "main at one, another hash",
        &Default::default(),
    )
    .unwrap();
    let refused = nix(&["eval", "--raw", &format!("{reference}#lib.said")]);
    let said = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(!refused.status.success() && said.contains("was admitted"), "{said}");
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), prebuilt);

    // A channel of the source alone, with no offer for any system: its flake gives the
    // commit's outputs, and every package is the one the admitted source derives.
    let bare = Channel {
        target: "bare".into(),
        systems: Default::default(),
        source: Some(Source {
            reference: source_reference("bare"),
            ..channel(&here).source.unwrap()
        }),
        ..channel(&here)
    };
    let published = publish(&NixCli, &repo, cache.path(), &bare, "bare at one", &Default::default()).unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");
    let reference = format!("git+file://{}?ref=refs/provable/channel/bare", repo.display());
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{attribute}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(evaluated("lib.said"), "from the admitted commit");
    for name in ["tool", "other", "default"] {
        let derived = if name == "default" { "tool" } else { name };
        assert_eq!(
            evaluated(&format!("packages.{system}.{name}.drvPath")),
            packages[derived]
        );
    }

    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    let _ = NixCli.delete(&other);
    assert!(NixCli.delete(&prebuilt).unwrap());
}

/// One more empty commit on the current branch of `repo`, and its id.
fn commits_more(repo: &Path, subject: &str) -> String {
    run_in(
        repo,
        "git",
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            subject,
        ],
    );
    run_in(repo, "git", &["rev-parse", "HEAD"]).trim().to_owned()
}

/// Real Nix: a published channel is a flake whose package is the admitted store path
/// itself, found in the store and never built; a consumer names the ref as a flake input.
#[test]
fn real_nix_a_channels_offer_is_the_admitted_store_path() {
    use crate::channel::{Channel, Offer, Published, System, publish};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let system = NixCli.system().unwrap();
    // Outputs as a check's pass names them: a folder added to the store by its content.
    fs::create_dir(made.path().join("app")).unwrap();
    fs::write(
        made.path().join("app/made_at"),
        format!("{:?} {}", std::time::SystemTime::now(), std::process::id()),
    )
    .unwrap();
    let path = NixCli.add_to_store("release-outputs", made.path()).unwrap();
    let channel = Channel {
        target: "main".into(),
        commit: ids[0].clone(),
        source: None,
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "app".to_owned(),
                    Offer::Check {
                        check: "release".into(),
                        nar_hash: NixCli.nar_hash(&path).unwrap(),
                        path: path.clone(),
                        pass: "verdicts/0.json".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
    };
    let published = publish(
        &NixCli,
        repo.path(),
        cache.path(),
        &channel,
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");

    let reference = format!(
        "git+file://{}?ref=refs/provable/channel/main",
        repo.path().canonicalize().unwrap().display()
    );
    let evaluated = |attribute: &str| {
        run_in(
            repo.path(),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--raw",
                &format!("{reference}#{attribute}"),
            ],
        )
    };
    assert_eq!(evaluated(&format!("packages.{system}.app.outPath")), path);
    assert_eq!(evaluated("channel.commit"), ids[0]);
    // Building it builds nothing: the path is in the store, held by the channel's root.
    let built = run_in(
        repo.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--no-link",
            "--print-out-paths",
            &format!("{reference}#packages.{system}.app"),
        ],
    );
    assert_eq!(built.trim(), path);
    // Held while the channel names it, and deletable once its root is gone.
    assert!(!NixCli.delete(&path).unwrap());
    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    assert!(NixCli.delete(&path).unwrap());
}

/// Real Nix: a channel's offer of a build entry is the admitted store path by name. What a
/// consumer makes from it depends on it and builds nothing else; once the path is gone,
/// Nix says which path is missing.
#[test]
fn real_nix_a_channels_build_offer_is_the_store_path_by_name() {
    use crate::channel::{Channel, Offer, Published, System, publish};
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let made = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let system = NixCli.system().unwrap();
    // Any store path stands for a build's output: the channel's flake only names it.
    fs::create_dir(made.path().join("bin")).unwrap();
    fs::write(
        made.path().join("bin/made_at"),
        format!("{:?} {}", std::time::SystemTime::now(), std::process::id()),
    )
    .unwrap();
    let path = NixCli.add_to_store("tool-1.0", made.path()).unwrap();
    let channel = Channel {
        target: "main".into(),
        commit: ids[0].clone(),
        source: None,
        systems: [(
            system.clone(),
            System {
                offers: [(
                    "tool".to_owned(),
                    Offer::Build {
                        build: "tool".into(),
                        path: path.clone(),
                        drv: "/nix/store/00000000000000000000000000000000-tool-1.0.drv".into(),
                        binary_cache: "file:///cache".into(),
                        nar_hash: "sha256-of-tool".into(),
                    },
                )]
                .into(),
            },
        )]
        .into(),
    };
    let published = publish(
        &NixCli,
        repo.path(),
        cache.path(),
        &channel,
        "main at one",
        &Default::default(),
    )
    .unwrap();
    assert!(matches!(published, Published::Moved { .. }), "{published:?}");

    let reference = format!(
        "git+file://{}?ref=refs/provable/channel/main",
        repo.path().canonicalize().unwrap().display()
    );
    let nix = |args: &[&str]| {
        std::process::Command::new("nix")
            .args(["--extra-experimental-features", "nix-command flakes"])
            .args(args)
            .current_dir(repo.path())
            .output()
            .unwrap()
    };
    let evaluated = |attribute: &str| {
        let output = nix(&["eval", "--raw", &format!("{reference}#{attribute}")]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(evaluated(&format!("packages.{system}.tool.outPath")), path);
    assert_eq!(evaluated(&format!("packages.{system}.tool.name")), "tool-1.0");
    assert_eq!(
        evaluated(&format!("channel.systems.{system}.offers.tool.build")),
        "tool"
    );

    // A consumer's derivation that uses the package depends on the path.
    let consumer = format!(
        r#"let channel = builtins.getFlake "{reference}"; in derivation {{
          name = "uses-tool";
          system = "{system}";
          builder = "/bin/sh";
          args = [ "-c" "echo ${{channel.packages.{system}.tool}} > $out" ];
        }}"#
    );
    let build = || {
        nix(&[
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &consumer,
        ])
    };
    let built = build();
    assert!(built.status.success(), "{built:?}");
    let out = String::from_utf8(built.stdout).unwrap().trim().to_owned();
    assert_eq!(fs::read_to_string(&out).unwrap().trim(), path);
    let references = run_in(repo.path(), "nix-store", &["--query", "--references", &out]);
    assert_eq!(references.trim(), path);

    // Held while the channel names it; once it is gone, using the package fails naming it.
    // The consumer's derivation names the path too, so it goes first.
    let deriver = run_in(repo.path(), "nix-store", &["--query", "--deriver", &out]);
    assert!(NixCli.delete(&out).unwrap());
    assert!(NixCli.delete(deriver.trim()).unwrap());
    assert!(!NixCli.delete(&path).unwrap());
    fs::remove_dir_all(cache.path().join("roots")).unwrap();
    assert!(NixCli.delete(&path).unwrap());
    let gone = build();
    let said = String::from_utf8_lossy(&gone.stderr).into_owned();
    assert!(!gone.status.success() && said.contains(&path), "{said}");
}

/// Real Nix: a NixOS machine that deploys what its own target's
/// channel names (`provable.deploy`). The machine asks the channel each time
/// it looks and switches to nothing itself; the deployment has the units any deployment
/// has, and its program tells `provable deploy want` the channel, the offer and the keys.
#[test]
fn real_nix_a_nixos_machine_deploys_what_a_channel_names_with_no_lock_to_move() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let evaluate = |more: &str| {
        let expression = format!(
            r#"let
  evaluated = import ({nixpkgs} + "/nixos/lib/eval-config.nix") {{
    system = "x86_64-linux";
    modules = [
      {helpers}/nixos.nix
      ({{ pkgs, ... }}: {{
        networking.hostName = "box";
        provable.package = pkgs.hello;
        provable.user = "me";
        provable.routes = "/etc/routes.json";
        provable.deploy.system = {{
          url = "https://git.example/me/configuration";
          target = "box";
          signedBy = [ "ssh-ed25519 AAAA" "mldsa65 BBBB" ];
          binaryCache = "https://cache.example/nix"; cacheAuthority = "cache-read";
          command = "/bin/switch-to";
          verify = "/bin/runs";
          verifyInterval = 7200;
          interval = 45;
        }};
        {more}
      }})
    ];
  }};
  config = evaluated.config;
  lib = evaluated.pkgs.lib;
  package = name: builtins.head (builtins.filter (p: p.name == name) config.environment.systemPackages);
in {{
  failed = map (a: a.message) (builtins.filter (a: !a.assertion && lib.hasPrefix "provable" a.message) config.assertions);
  all = (package "provable-look").text;
  program = (package "provable-deploy-system").text;
  start = config.systemd.user.services.provable-deploy-system.serviceConfig.ExecStart;
  path = config.systemd.user.paths.provable-deploy-system.pathConfig;
  timer = config.systemd.user.timers.provable-deploy-system.timerConfig;
  looks = config.systemd.user.timers.provable-look.timerConfig.OnUnitActiveSec;
  sudo = builtins.filter (rule: rule.users == [ "me" ]) config.security.sudo.extraRules;
}}"#,
            helpers = helpers.display()
        );
        let json = run_in(
            here.path(),
            "nix",
            &[
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--impure",
                "--json",
                "--expr",
                &expression,
            ],
        );
        serde_json::from_str::<serde_json::Value>(&json).unwrap()
    };
    let declared = evaluate("");
    let bin = "/run/current-system/sw/bin";
    assert_eq!(declared["failed"], serde_json::json!([]));

    // Each look asks the channel, and switches to nothing itself.
    let all = declared["all"].as_str().unwrap();
    assert!(
        all.contains(&format!("{bin}/provable-deploy-system want || true")),
        "{all}"
    );
    assert!(!all.contains("--switch"), "{all}");
    assert_eq!(declared["looks"], 45);

    // What `want` is told: the channel and what of it, the keys, and where this machine
    // fetches from; nothing of a commit or a path, which the channel says.
    let program = declared["program"].as_str().unwrap();
    for told in [
        "deploy want system --channel https://git.example/me/configuration --target box --offer system \
         --system x86_64-linux --command /bin/switch-to",
        "--signed-by 'ssh-ed25519 AAAA' --signed-by 'mldsa65 BBBB'",
        "--from https://cache.example/nix",
        "--cache-authority cache-read --routes /etc/routes.json",
        "--verify /bin/runs",
    ] {
        assert!(program.contains(told), "{told}: {program}");
    }
    assert!(
        !program.contains("--commit") && !program.contains("--path"),
        "{program}"
    );

    // Its units are a deployment's: started while it is pending, and to verify.
    assert_eq!(declared["start"], format!("{bin}/provable-deploy-system run --agent"));
    assert_eq!(
        declared["path"]["PathExists"],
        "%h/.local/state/provable-deploy/system/pending"
    );
    assert_eq!(declared["timer"]["OnUnitActiveSec"], 7200);
    // The user may still run the one command as root, which the deployment's command calls.
    assert_eq!(
        declared["sudo"][0]["commands"][0]["command"],
        format!("{bin}/provable-switch")
    );

    // A deployment has one name on a machine, however it is told what it wants.
    let clash = evaluate(
        r#"provable.flake.path = "/home/me/configuration";
        provable.deployments.system = { path = "/nix/store/x"; commit = "abc"; command = "/bin/apply"; };"#,
    );
    assert!(
        clash["failed"][0]
            .as_str()
            .is_some_and(|why| why.contains("system is declared both as provable.deploy and as provable.deployments")),
        "{clash}"
    );
}

/// Real Nix: the NixOS module evaluates in a NixOS configuration, for a Linux machine. The
/// machine's one user gets a unit that looks and one for each deployment, started through
/// the current system, and may run exactly one command as root.
#[test]
fn real_nix_the_nixos_module_runs_as_one_user_with_one_root_command() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let expression = format!(
        r#"let
  evaluated = import ({nixpkgs} + "/nixos/lib/eval-config.nix") {{
    system = "x86_64-linux";
    modules = [
      {helpers}/nixos.nix
      ({{ pkgs, ... }}: {{
        networking.hostName = "box";
        provable.package = pkgs.hello;
        provable.user = "me";
        provable.flake.path = "/home/me/configuration";
        provable.deploy.app = {{
          url = "https://host/owner/app";
          signedBy = [ "ssh-ed25519 AAAA" ];
          command = "/bin/install-app";
          verify = "/bin/verify-app"; verifyInterval = 7200;
        }};
        provable.deployments.stack = {{
          path = "/nix/store/x-stack"; commit = "c0ffee"; command = "/bin/apply-stack";
          verify = "/bin/verify-stack";
        }};
        provable.gate.tool = {{
          path = "/home/me/tool";
          inputs.dep.signedBy = [ "ssh-ed25519 AAAA" ];
          inputs.other = {{ channel = "release"; }};
          wait = 120;
        }};
        provable.hint.listen = "100.64.0.7:7411";
      }})
    ];
  }};
  config = evaluated.config;
  unit = u: {{
    condition = u.unitConfig.ConditionUser or null;
    after = [ (u.unitConfig.OnSuccess or null) (u.unitConfig.OnFailure or null) ];
    start = u.serviceConfig.ExecStart or null;
    path = u.pathConfig or null;
    timer = u.timerConfig or null;
    wantedBy = u.wantedBy;
  }};
  ours = builtins.mapAttrs (_: unit);
  named = set: evaluated.pkgs.lib.filterAttrs (n: _: evaluated.pkgs.lib.hasPrefix "provable-" n) set;
  programs = builtins.filter (evaluated.pkgs.lib.hasPrefix "provable-") (map (p: p.name) config.environment.systemPackages);
  package = name: builtins.head (builtins.filter (p: p.name == name) config.environment.systemPackages);
in {{
  services = ours (named config.systemd.user.services);
  paths = ours (named config.systemd.user.paths);
  timers = ours (named config.systemd.user.timers);
  sockets = builtins.mapAttrs (_: socket: {{
    inherit (socket) listenStreams wantedBy;
    free = socket.socketConfig.FreeBind;
    condition = socket.unitConfig.ConditionUser;
  }}) (named config.systemd.user.sockets);
  all = (package "provable-look").text;
  gate = (package "provable-gate-tool").text;
  sudo = builtins.filter (rule: rule.users == [ "me" ]) config.security.sudo.extraRules;
  inherit programs;
  want = (package "provable-deploy-want").text;
  asking = (package "provable-deploy-app").text;
}}"#,
        helpers = helpers.display()
    );
    let json = run_in(
        here.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let declared: serde_json::Value = serde_json::from_str(&json).unwrap();
    let bin = "/run/current-system/sw/bin";

    // Told to look, the looking unit starts: the socket of its name is the user's service
    // manager's, bound whether or not the address is there yet, and no unit of provable's
    // runs to listen. The program takes what waits on the descriptor it is handed, before
    // it looks.
    assert_eq!(
        declared["sockets"],
        serde_json::json!({ "provable-look": {
            "listenStreams": ["100.64.0.7:7411"], "wantedBy": ["default.target"], "free": true, "condition": "me",
        } })
    );
    // The socket cannot be started while its unit runs: each run of the unit ends by
    // starting it.
    assert_eq!(
        declared["services"]["provable-look"]["after"],
        serde_json::json!([["provable-look.socket"], ["provable-look.socket"]])
    );
    let all = declared["all"].as_str().unwrap();
    let asks = all.find(&format!("{bin}/provable-deploy-app want || true"));
    assert!(
        all.contains("LISTEN_FDS") && all.contains("hint drain <&3") && asks.is_some() && all.find("hint drain") < asks,
        "{all}"
    );
    // One command as root, and no other: the program that switches to a built system.
    assert_eq!(
        declared["sudo"],
        serde_json::json!([{
            "users": ["me"],
            "commands": [{ "command": format!("{bin}/provable-switch"), "options": ["NOPASSWD"] }],
            "groups": [], "host": "ALL", "runAs": "ALL:ALL",
        }]),
        "{:#}",
        declared["sudo"]
    );
    assert_eq!(
        declared["programs"],
        serde_json::json!([
            "provable-switch",
            "provable-deploy-want",
            "provable-look",
            "provable-gate-tool",
            "provable-deploy-stack",
            "provable-deploy-app"
        ])
    );
    // The look asks the channels and runs no turn of a gate: a gate elsewhere that waits
    // for this machine does not wait behind a repository's checks. Only a deployment that
    // asks a channel is asked: one of the configuration's own content is told what it wants
    // by a switch.
    assert!(
        !all.contains("provable-gate-") && !all.contains("provable-deploy-stack"),
        "{all}"
    );
    // A repository gated here is one job, which asks for its turn among the machine's jobs
    // before its work and holds the repository's checkout: at most the machine's capacity
    // run at a time, and it asks again at its own interval. Its turn is one command, whole
    // on one line, told the checkout, the branch and each input with the keys its channel
    // must carry.
    let gate = declared["gate"].as_str().unwrap();
    assert!(
        gate.contains(
            "machine turn gate-tool --holds /home/me/tool --capacity 2 --interval 60 -- \"$0\" --in-turn || status=$?"
        ) && !gate.contains("--asked"),
        "{gate}"
    );
    assert!(
        gate.contains(
            "provable gate --flake /home/me/tool --remote origin --branch main --target main --wait 120 \
             --input dep --channel main --signed-by 'ssh-ed25519 AAAA' --input other --channel release || status=$?"
        ),
        "{gate}"
    );
    assert!(gate.find("machine turn") < gate.find("provable gate --flake"), "{gate}");

    // Each unit is the one user's, and starts its program through the current system.
    let services = &declared["services"];
    for (name, start) in [
        ("provable-look", format!("{bin}/provable-look")),
        ("provable-gate-tool", format!("{bin}/provable-gate-tool")),
        ("provable-deploy-app", format!("{bin}/provable-deploy-app run --agent")),
        (
            "provable-deploy-stack",
            format!("{bin}/provable-deploy-stack run --agent"),
        ),
        ("provable-deploy-want", format!("{bin}/provable-deploy-want")),
    ] {
        assert_eq!(services[name]["start"], start, "{name}");
        assert_eq!(services[name]["condition"], "me", "{name}");
    }
    assert_eq!(services.as_object().unwrap().len(), 5, "{services:#}");
    // Each job runs once the user's manager has started and on its own interval, by a
    // timer, and watches no folder: none of them, and no deployment, is part of the user's
    // default target, which a switch waits for.
    assert!(
        declared["paths"].get("provable-look").is_none(),
        "{:#}",
        declared["paths"]
    );
    assert_eq!(
        declared["timers"]["provable-look"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 30 })
    );
    assert_eq!(
        declared["timers"]["provable-gate-tool"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 60 })
    );
    for name in [
        "provable-look",
        "provable-gate-tool",
        "provable-deploy-app",
        "provable-deploy-stack",
    ] {
        assert_eq!(services[name]["wantedBy"], serde_json::json!([]), "{name}");
        assert_eq!(
            declared["timers"][name]["wantedBy"],
            serde_json::json!(["default.target"]),
            "{name}"
        );
    }
    // A deployment runs while it is pending, and its verify on its interval.
    assert_eq!(
        declared["paths"]["provable-deploy-app"]["path"],
        serde_json::json!({ "PathExists": "%h/.local/state/provable-deploy/app/pending" })
    );
    assert_eq!(
        declared["timers"]["provable-deploy-app"]["timer"],
        serde_json::json!({ "OnStartupSec": 5, "OnUnitActiveSec": 7200 })
    );
    // A switch tells a deployment of the configuration's own content what it wants, as of
    // the configuration's checkout.
    let want = declared["want"].as_str().unwrap();
    assert!(
        want.contains("deploy want stack --target main --path /nix/store/x-stack --command /bin/apply-stack")
            && want.contains("--commit c0ffee")
            && want.contains("--repository /home/me/configuration")
            && want.contains("--verify /bin/verify-stack")
            && !want.contains("deploy want app"),
        "{want}"
    );
    // And one that asks a channel asks it where it is published, for this machine's system.
    let asking = declared["asking"].as_str().unwrap();
    assert!(
        asking.contains(
            "deploy want app --channel https://host/owner/app --target main --offer app --system x86_64-linux"
        ) && asking.contains("--signed-by 'ssh-ed25519 AAAA'"),
        "{asking}"
    );
}

/// Real Nix: the root command switches to a built NixOS system and to nothing else. It
/// refuses, before it changes anything, what is not a store path, what is reached through a
/// link, and a store path that is no system.
#[test]
fn real_nix_the_switch_command_takes_only_a_built_system() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let here = tempfile::tempdir().unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        "import {}/switch.nix {{ pkgs = import {nixpkgs} {{ system = {system:?}; }}; }}",
        helpers.display()
    );
    let built = run_in(
        here.path(),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    let program = Path::new(built.trim()).join("bin/provable-switch");
    let refused = |arguments: &[&str]| {
        let output = std::process::Command::new(&program).args(arguments).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {output:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    assert!(refused(&[]).contains("usage"));
    assert!(refused(&["/nix/store/does-not-exist"]).contains("is not there"));
    // A folder outside the store that looks like a system.
    let fake = here.path().join("system/bin");
    fs::create_dir_all(&fake).unwrap();
    fs::write(fake.join("switch-to-configuration"), "#!/bin/sh\ntouch \"$0.ran\"\n").unwrap();
    fs::set_permissions(
        fake.join("switch-to-configuration"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let outside = here.path().canonicalize().unwrap().join("system");
    assert!(refused(&[outside.to_str().unwrap()]).contains("is not a store path"));
    // A store path with something after it, and one that is no system: the program itself.
    let inside = format!("{}/bin/..", built.trim());
    assert!(refused(&[&inside]).contains("is not a store path"));
    assert!(refused(&[built.trim()]).contains("is not a NixOS system"));
    assert!(!fake.join("switch-to-configuration.ran").exists());
}

/// Real Nix: a machine's routes are generated from the flake's declared authorities
/// (`lib.routes`): a hardware route for each key the machine holds, where `sync` makes it,
/// and none for another machine's; the machine's other routes beside them. provable reads
/// what it gives as a routes file. And `lib.pin` reads a pin from the lock, refusing a name
/// the lock does not have.
#[test]
fn real_nix_routes_and_pins_are_read_from_the_declared_authorities() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let work = tempfile::tempdir().unwrap();
    let lock = work.path().join("authorities.lock");
    fs::write(
        &lock,
        r#"{"version":1,"authorities":{"root":{"holder":"mac","algorithm":"mldsa65","presence":true,"public":"mldsa65 QUJD"}}}"#,
    )
    .unwrap();
    let eval = |expression: &str| {
        let whole = format!(
            "let plib = import {}/lib.nix {{ lib = import {nixpkgs}/lib; }}; in {expression}",
            helpers.display()
        );
        let output = std::process::Command::new("nix")
            .args([
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--impure",
                "--json",
                "--expr",
                &whole,
            ])
            .output()
            .unwrap();
        match output.status.success() {
            true => Ok(String::from_utf8(output.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let routes = eval(
        r#"plib.routes {
          authorities = {
            root = { holder = "mac"; algorithm = "mldsa65"; presence = true; };
            channel = { holder = "mac"; };
            theirs = { holder = "box"; algorithm = "mldsa65"; };
          };
          machine = "mac"; helper = "/bin/provable-key"; keys = "/home/me/keys";
          extra.cache-read = { form = "sealed"; source = "/home/me/keys/cache.sealed"; };
        }"#,
    )
    .unwrap();
    let file = work.path().join("routes.json");
    fs::write(&file, &routes).unwrap();
    let read = provable_trust::Routes::read(&file).unwrap();
    assert_eq!(read.helper.as_deref(), Some(Path::new("/bin/provable-key")));
    let route = |name: &str| read.route(name).map(|route| (route.form, route.source.clone()));
    assert_eq!(
        route("root"),
        Some((
            provable_trust::Form::Hardware,
            PathBuf::from("/home/me/keys/root.handle")
        ))
    );
    assert_eq!(
        route("channel"),
        Some((
            provable_trust::Form::Hardware,
            PathBuf::from("/home/me/keys/channel.handle")
        ))
    );
    assert_eq!(
        route("cache-read").map(|(form, _)| form),
        Some(provable_trust::Form::Sealed)
    );
    assert_eq!(route("theirs"), None);

    let pin = |name: &str| eval(&format!("plib.pin {} {name:?}", lock.display()));
    assert_eq!(pin("root").unwrap().trim(), "\"mldsa65 QUJD\"");
    assert!(pin("absent").unwrap_err().contains("has no authority absent"));
}

/// Real Nix: the NixOS module for root declares what the root service reads
/// (`/etc/provable/root.json`: the machine, its pinned keys, its scopes and its grants'
/// limit), the service that serves it as root on a socket only the group of those who may
/// ask can reach, and that group. A key that is no ML-DSA-65 key, or a grant limit past a
/// day, is refused; a machine that does not enable it declares nothing. NixOS's own options
/// are stood in for.
#[test]
fn real_nix_the_root_module_declares_the_service_and_what_it_reads() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let evaluated = |root: &str| -> Result<serde_json::Value, String> {
        let expression = format!(
            r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  lib = pkgs.lib;
  any = lib.mkOption {{ type = lib.types.attrsOf lib.types.anything; default = {{ }}; }};
  nixos = {{
    options.networking.hostName = lib.mkOption {{ type = lib.types.str; default = "box"; }};
    options.environment.etc = any;
    options.users.groups = any;
    options.systemd.services = any;
  }};
  config = (lib.evalModules {{
    specialArgs = {{ inherit pkgs; }};
    modules = [ nixos {helpers}/root.nix {{
      provable.root = {root};
      provable.root.package = pkgs.writeShellScriptBin "provable" "";
    }} ];
  }}).config;
in {{
  declared = config.environment.etc."provable/root.json".text or null;
  groups = config.users.groups;
  service = config.systemd.services.provable-root or null;
}}"#,
            helpers = helpers.display()
        );
        let output = std::process::Command::new("nix")
            .args([
                "--extra-experimental-features",
                "nix-command flakes",
                "eval",
                "--impure",
                "--json",
                "--expr",
                &expression,
            ])
            .output()
            .unwrap();
        match output.status.success() {
            true => Ok(serde_json::from_slice(&output.stdout).unwrap()),
            false => Err(String::from_utf8_lossy(&output.stderr).into_owned()),
        }
    };
    let declared = evaluated(
        r#"{ enable = true; approvedBy = [ "mldsa65 QUJD" ]; users = [ "me" ];
             scopes.services = [ "/run/current-system/sw/bin/systemctl restart *" ]; grantLimit = 3600; }"#,
    )
    .unwrap();
    let read: crate::root::Config = serde_json::from_str(declared["declared"].as_str().unwrap()).unwrap();
    assert_eq!(
        read,
        crate::root::Config {
            machine: "box".into(),
            approved_by: vec!["mldsa65 QUJD".into()],
            scopes: [(
                "services".to_owned(),
                vec!["/run/current-system/sw/bin/systemctl restart *".to_owned()]
            )]
            .into(),
            grant_limit: 3600,
        }
    );
    assert_eq!(
        declared["groups"]["provable-root"]["members"],
        serde_json::json!(["me"])
    );
    let service = &declared["service"]["serviceConfig"];
    assert!(
        service["ExecStart"]
            .as_str()
            .unwrap()
            .ends_with("/bin/provable root serve --config /etc/provable/root.json --state /var/lib/provable-root --socket /run/provable/root.sock"),
        "{service}"
    );
    assert_eq!(
        (&service["StateDirectoryMode"], &service["RuntimeDirectory"]),
        (&serde_json::json!("0700"), &serde_json::json!("provable"))
    );
    assert!(
        service["ExecStartPost"]
            .as_str()
            .unwrap()
            .contains("chgrp provable-root /run/provable/root.sock")
    );
    // Refused: a key of another kind, a grant longer than a day.
    let refused = evaluated(r#"{ enable = true; approvedBy = [ "ssh-ed25519 AAAA" ]; }"#).unwrap_err();
    assert!(refused.contains("approvedBy"), "{refused}");
    let refused = evaluated(r#"{ enable = true; approvedBy = [ "mldsa65 QUJD" ]; grantLimit = 86401; }"#).unwrap_err();
    assert!(refused.contains("grantLimit"), "{refused}");
    // Not enabled: nothing.
    let none = evaluated("{ }").unwrap();
    assert_eq!((none["declared"].is_null(), none["service"].is_null()), (true, true));
}

/// Real Nix: the home-manager module gives the machine a launchd agent that looks, one for
/// each take, and each deployment a program in the profile and an agent that runs it
/// through the profile.
/// Home-manager's own options are stood in for.
#[test]
fn real_nix_the_home_manager_module_declares_an_agent_for_each_deployment() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  lib = pkgs.lib // {{ hm.dag = {{
    entryBefore = before: data: {{ inherit before data; }};
    entryBetween = before: after: data: {{ inherit before after data; }};
    entryAfter = after: data: {{ inherit after data; }};
  }}; }};
  any = lib.mkOption {{ type = lib.types.attrsOf lib.types.anything; default = {{ }}; }};
  home = {{
    options.home.packages = lib.mkOption {{ type = lib.types.listOf lib.types.package; default = [ ]; }};
    options.home.homeDirectory = lib.mkOption {{ type = lib.types.str; }};
    options.home.activation = any;
    options.launchd.agents = any;
    options.assertions = lib.mkOption {{ type = lib.types.listOf lib.types.anything; default = [ ]; }};
  }};
  config = (lib.evalModules {{
    specialArgs = {{ inherit pkgs lib; }};
    modules = [ home {helpers}/home_manager.nix {{
      home.homeDirectory = "/home/me";
      provable.flake.path = "/consumer";
      provable.package = pkgs.writeShellScriptBin "provable" "";
      provable.deployments.app = {{
        path = "/nix/store/x-app"; commit = "c0ffee"; command = "/bin/install-app"; retryInterval = 900;
        verify = "/bin/verify-app"; verifyInterval = 7200;
      }};
      provable.deploy.tool = {{ url = "/other"; target = "release"; command = "/bin/install-tool"; interval = 600; }};
      provable.gate.far = {{ path = "/far"; inputs.provable = {{ }}; }};
    }} ];
  }}).config;
in {{
  agents = builtins.mapAttrs (_: agent: agent.config) config.launchd.agents;
  programs = map (package: package.name) config.home.packages;
  deployActivation = config.home.activation.provableDeploy;
  none = (lib.evalModules {{
    specialArgs = {{ inherit pkgs lib; }};
    modules = [ home {helpers}/home_manager.nix {{ home.homeDirectory = "/home/me"; }} ];
  }}).config.launchd.agents;
  # The same agents, installed by provable under their own names.
  named = let
    own = (lib.evalModules {{
      specialArgs = {{ inherit pkgs lib; }};
      modules = [ home {helpers}/home_manager.nix {{
        home.homeDirectory = "/home/me";
        provable.deploy.tool = {{ url = "/other"; command = "/bin/install-tool"; }};
        provable.package = pkgs.writeShellScriptBin "provable" "";
        provable.hint.listen = "127.0.0.1:7411";
        provable.namedAgents = true;
      }} ];
    }}).config;
  in {{
    agents = builtins.attrNames own.launchd.agents;
    inherit (own.home.activation.provableAgents) after data;
  }};
}}"#,
        helpers = helpers.display()
    );
    let json = run_in(
        &helpers,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let declared: serde_json::Value = serde_json::from_str(&json).unwrap();
    // One agent that looks, for the machine, and one for the repository it gates: each at login and on
    // its own interval (the deployment's for the look), with a log of its own. Neither
    // watches a folder.
    for (name, interval) in [("provable-look", 600), ("provable-gate-far", 60)] {
        let agent = &declared["agents"][name];
        assert_eq!(
            agent["ProgramArguments"],
            serde_json::json!([format!("/home/me/.nix-profile/bin/{name}")])
        );
        assert!(agent.get("WatchPaths").is_none(), "{agent}");
        assert_eq!(agent["RunAtLoad"], true);
        assert_eq!(agent["StartInterval"], interval, "{name}");
        assert_eq!(
            agent["StandardOutPath"],
            format!("/home/me/Library/Logs/{name}.log"),
            "{name}"
        );
    }
    assert_eq!(
        declared["programs"],
        serde_json::json!([
            "provable-look",
            "provable-gate-far",
            "provable-taken",
            "provable-deploy-app",
            "provable-deploy-tool"
        ])
    );
    // Each deployment gets an agent of its own: at login, and while pending, every
    // `retryInterval` seconds.
    assert!(declared["agents"].get("provable-deploy-tool").is_some());

    let deploy = &declared["agents"]["provable-deploy-app"];
    assert_eq!(
        deploy["ProgramArguments"],
        serde_json::json!(["/home/me/.nix-profile/bin/provable-deploy-app", "run", "--agent"])
    );
    assert_eq!(
        deploy["KeepAlive"]["PathState"],
        serde_json::json!({ "/home/me/.local/state/provable-deploy/app/pending": true })
    );
    // The pause between attempts is the program's own (`--retry-interval`), never launchd's
    // `ThrottleInterval`, which would hold back every start: a new want, and each verify.
    assert!(deploy.get("ThrottleInterval").is_none(), "{deploy}");
    // With a verify command, also every `verifyInterval` seconds, to prove it again.
    assert_eq!(deploy["StartInterval"], 7200);
    assert_eq!(deploy["RunAtLoad"], true);
    // A switch records what a deployment of the configuration's own content wants and marks
    // it pending, when that changed; one that asks a channel is told nothing by a switch.
    let switched = &declared["deployActivation"];
    assert_eq!(switched["before"], serde_json::json!(["setupLaunchAgents"]));
    let data = switched["data"].as_str().unwrap();
    assert!(
        data.contains("/bin/provable deploy want app")
            && data.contains("--commit c0ffee")
            && data.contains("--path /nix/store/x-app")
            && data.contains("--log /home/me/Library/Logs/provable-deploy-app.log")
            && data.contains("--timeout 3600")
            && data.contains("--retry-interval 900")
            && data.contains("--repository /consumer")
            && data.contains("--verify /bin/verify-app")
            && !data.contains("deploy want tool"),
        "{data}"
    );
    // With nothing declared the module declares nothing.
    assert_eq!(declared["none"], serde_json::json!({}));

    // Asked to (`provable.namedAgents`), where this home-manager would start them through
    // `/bin/sh`, provable installs the agents itself: none is home-manager's, and each
    // starts a file named after itself, which is what macOS shows.
    let named = &declared["named"];
    assert_eq!(named["agents"], serde_json::json!([]));
    assert_eq!(named["after"], serde_json::json!(["setupLaunchAgents"]));
    let script = named["data"].as_str().unwrap();
    assert!(
        // Loaded and unloaded by provable's own restart, which confirms each stage: the
        // activation itself tells launchd nothing.
        script.contains("service restart launchd \"provable.$name\"")
            && script.contains("service remove launchd \"provable.$name\"")
            && !script.contains("launchctl bootstrap")
            && !script.contains("launchctl bootout"),
        "{script}"
    );
    // What it installs, built: a program and a property list for each agent.
    let built = run_in(
        Path::new("/"),
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &format!(
                r#"let pkgs = import {nixpkgs} {{ system = {system:?}; }}; in
                   (import {}/named_agents.nix {{ inherit pkgs; lib = pkgs.lib; }} {{
                     home = "/home/me";
                     provable = "/nix/store/x-provable";
                     agents = {{
                       provable-look = {{
                         ProgramArguments = [ "/home/me/.nix-profile/bin/provable-look" ];
                         StartInterval = 30;
                         RunAtLoad = true;
                       }};
                       provable-deploy-app = {{
                         ProgramArguments = [ "/home/me/.nix-profile/bin/provable-deploy-app" "run" ];
                         KeepAlive = true;
                       }};
                     }};
                   }}).declared"#,
                helpers.display()
            ),
        ],
    );
    let installed = built.trim();
    let names = |folder: &str| {
        let mut names: Vec<String> = fs::read_dir(Path::new(installed).join(folder))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names("entries"), ["provable-deploy-app", "provable-look"]);
    assert_eq!(
        names("plists"),
        ["provable.provable-deploy-app.plist", "provable.provable-look.plist"]
    );
    let plist = fs::read_to_string(Path::new(installed).join("plists/provable.provable-look.plist")).unwrap();
    assert!(
        plist.contains("<string>provable.provable-look</string>")
            && plist.contains("<string>/home/me/Library/Application Support/provable/agents/provable-look</string>")
            && plist.contains("StartInterval"),
        "{plist}"
    );
    let entry = fs::read_to_string(Path::new(installed).join("entries/provable-look")).unwrap();
    assert!(
        entry.contains("/bin/wait4path /nix/store && exec /home/me/.nix-profile/bin/provable-look"),
        "{entry}"
    );
}

/// A deployment's program is started by launchd with its bare `PATH` (`/usr/bin:/bin:…`),
/// where Nix is not: a deployment that fetches its path calls `nix-store`, so the program
/// finds Nix where the installer puts it, as the builder, taker and due programs
/// do. Real Nix builds the real program, with a provable that says what it was given.
#[test]
fn real_nix_a_deployments_program_finds_nix_under_launchds_path() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  provable = pkgs.writeShellScriptBin "provable" ''echo "$PATH"'';
in import {helpers}/deploy_program.nix {{ inherit pkgs; inherit (pkgs) lib; }} {{
  name = "app"; package = provable;
}}"#,
        helpers = helpers.display()
    );
    let built = run_in(
        &helpers,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    let output = std::process::Command::new(Path::new(built.trim()).join("bin/provable-deploy-app"))
        .arg("status")
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let path = String::from_utf8(output.stdout).unwrap();
    assert!(
        path.trim()
            .split(':')
            .any(|dir| dir == "/nix/var/nix/profiles/default/bin"),
        "{path}"
    );
}

/// Real Nix and real home-manager, the one provable's flake locks: a home configuration that imports
/// the module evaluates whole, down to its activation package, with the program that looks in its
/// packages and an agent that macOS shows under its own name, not as "sh".
#[test]
fn real_nix_the_home_manager_module_evaluates_in_home_manager() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let system = NixCli.system().unwrap();
    let home_manager = std::env::var("PROVABLE_TEST_HOME_MANAGER")
        .expect("PROVABLE_TEST_HOME_MANAGER names a home-manager source; the development shell sets it");
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  home = (import {home_manager}/lib {{ inherit (pkgs) lib; }}).homeManagerConfiguration {{
    inherit pkgs;
    modules = [ {helpers}/home_manager.nix {{
      home.username = "me";
      home.homeDirectory = "/Users/me";
      home.stateVersion = "25.05";
      provable.flake.path = "/consumer";
      provable.package = pkgs.writeShellScriptBin "provable" "";
      # It deploys something of its own, which holds until a pinned key approves.
      provable.deployments.stack = {{
        path = "/nix/store/x-stack"; command = "/bin/apply-stack";
        approvedBy = [ "mldsa65 AAAA" ]; approveAuthority = "approver";
        # It replaces a program that stays running, which provable then stops and starts.
        service = {{
          label = "org.example.stack";
          program = "/Applications/Stack.app/Contents/MacOS/Stack";
          agent = {{ ProgramArguments = [ "/Applications/Stack.app/Contents/MacOS/Stack" ]; KeepAlive = true; }};
          health = [ "/Applications/Stack.app/Contents/MacOS/Stack" "health" ];
          healthDelay = 3; healthWithin = 20;
        }};
      }};
      # And proves for one whose gate asks, when it does.
      provable.prove.tool = {{
        url = "/srv/git/tool"; signedBy = [ "ssh-ed25519 AAAA someone" ];
      }};
      # And gates three repositories: two take one input, a third takes another and that
      # one too, and the first is looked at more often.
      provable.gate.one = {{ path = "/Users/me/one"; inputs.dep = {{ }}; interval = 20; }};
      provable.gate.two = {{ path = "/Users/me/two"; inputs.dep = {{ }}; }};
      provable.gate.three = {{ path = "/Users/me/three"; inputs.other = {{ }}; }};
      # And is told to look, on an address of its own.
      provable.hint.listen = "127.0.0.1:7411";
      # And collects a binary cache, as an authority that may delete from it.
      provable.gc = {{ binaryCache = "s3://cache?endpoint=http://cache.example"; cacheAuthority = "cache-collect"; }};
      # And deploys what a channel names, with no input that names the channel.
      provable.deploy.home = {{
        url = "https://git.example/me/configuration"; target = "mac"; command = "/bin/activate";
        # Its verify observes the machine, so launchd starts it, where there is one (the
        # module refuses it elsewhere).
        verify = "/bin/look-around"; verifyDetached = pkgs.stdenv.hostPlatform.isDarwin;
        # It replaces a program that stays running, as any deployment may.
        service = {{ label = "org.example.home"; agent = {{ ProgramArguments = [ "/bin/home" ]; }}; }};
      }};
    }} ];
  }};
  agent = home.config.launchd.agents.provable-look;
  deployAgent = home.config.launchd.agents.provable-deploy-stack;
in {{
  generation = home.activationPackage.drvPath;
  enabled = home.config.launchd.enable;
  inherit (agent) waitForNixStore;
  inherit (agent.config) Label ProgramArguments;
  watches = agent.config.WatchPaths or null;
  programs = builtins.filter (name: pkgs.lib.hasPrefix "provable" name)
    (map (package: package.name) home.config.home.packages);
  hint = {{ inherit (agent.config) Sockets inetdCompatibility; }};
  agents = builtins.filter (name: pkgs.lib.hasPrefix "provable-" name && !pkgs.lib.hasPrefix "provable-deploy-" name)
    (builtins.attrNames home.config.launchd.agents);
  look = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-look") null
    home.config.home.packages}}/bin/provable-look";
  gate = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-gate-one") null
    home.config.home.packages}}/bin/provable-gate-one";
  prove = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-prove-tool") null
    home.config.home.packages}}/bin/provable-prove-tool";
  gateAgent = home.config.launchd.agents.provable-gate-one.config;
  gc = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-gc") null
    home.config.home.packages}}/bin/provable-gc";
  taken = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-taken") null
    home.config.home.packages}}/bin/provable-taken";
  interval = agent.config.StartInterval;
  deployWait = deployAgent.waitForNixStore;
  deployArguments = deployAgent.config.ProgramArguments;
  stackArguments = home.config.launchd.agents.provable-deploy-stack.config.ProgramArguments;
  homeAgent = home.config.launchd.agents.provable-deploy-home.config;
  homeProgram = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-deploy-home") null
    home.config.home.packages}}/bin/provable-deploy-home";
  wants = home.config.home.activation.provableDeploy.data;
  services = home.config.home.activation.provableServices.data;
  stackProgram = builtins.readFile "${{pkgs.lib.findFirst (package: package.name == "provable-deploy-stack") null
    home.config.home.packages}}/bin/provable-deploy-stack";
}}"#,
        helpers = helpers.display()
    );
    let json = run_in(
        &helpers,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command flakes",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let home: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(
        home["generation"]
            .as_str()
            .unwrap()
            .ends_with("-home-manager-generation.drv"),
        "{home}"
    );
    assert_eq!(
        home["programs"],
        serde_json::json!([
            "provable-look",
            "provable-prove-tool",
            "provable-gate-one",
            "provable-gate-three",
            "provable-gate-two",
            "provable-gc",
            "provable-taken",
            "provable-deploy-stack",
            "provable-deploy-home"
        ])
    );
    // A deployment that asks a channel what it wants: each look asks for it, its
    // agent runs while it is pending as any deployment's does, and its program says the
    // channel, the offer (its name) and this machine's system, with a log of its own.
    assert!(
        home["look"]
            .as_str()
            .unwrap()
            .contains("/Users/me/.nix-profile/bin/provable-deploy-home want || true"),
        "{home}"
    );
    assert_eq!(
        home["homeAgent"]["KeepAlive"]["PathState"],
        serde_json::json!({ "/Users/me/.local/state/provable-deploy/home/pending": true })
    );
    let asks = home["homeProgram"].as_str().unwrap();
    assert!(
        asks.contains(&format!(
            "deploy want home --channel https://git.example/me/configuration --target mac --offer home --system \
             {system} --command /bin/activate"
        )) && asks.contains("--log /Users/me/Library/Logs/provable-deploy-home.log")
            && asks.contains("--service home")
            && asks.contains("--verify /bin/look-around")
            && asks.contains("--verify-detached") == system.ends_with("-darwin"),
        "{asks}"
    );
    // A repository gated here is one job at its own interval, whose turn is one command,
    // whole on one line: the checkout, the branch, and each input it takes.
    let gate = home["gate"].as_str().unwrap();
    assert!(
        gate.contains(
            "provable gate --flake /Users/me/one --remote origin --branch main --target main --wait 900 \
             --input dep --channel main || status=$?"
        ),
        "{gate}"
    );
    assert_eq!(home["gateAgent"]["StartInterval"], 20);
    assert_eq!(
        home["gateAgent"]["ProgramArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-gate-one"])
    );
    // It asks for its turn among the machine's jobs before its work, holding its checkout.
    // Proving for a gate elsewhere does too, once it has seen that something is asked for,
    // and says that another machine waits for it, so it goes first.
    let prove = home["prove"].as_str().unwrap();
    assert!(
        gate.contains(
            "machine turn gate-one --holds /Users/me/one --capacity 2 --interval 20 -- \"$0\" --in-turn || status=$?"
        ) && !gate.contains("--asked"),
        "{gate}"
    );
    assert!(
        prove.contains("machine turn prove-tool --asked")
            && prove.find("ls-remote") < prove.find("machine turn prove-tool --asked")
            && prove.find("machine turn prove-tool --asked") < prove.find("prove --builds"),
        "{prove}"
    );
    // It does nothing the gate did not ask of it: nothing of the repository runs of itself
    // here, and nothing is admitted.
    assert!(
        !prove.contains("prove --due") && !prove.contains("admit --due"),
        "{prove}"
    );
    // The look proves what is asked and asks the channels, at their interval, and runs no
    // turn of a gate: what a gate elsewhere waits for does not wait behind a repository's
    // checks.
    let look = home["look"].as_str().unwrap();
    assert!(
        look.contains("provable-prove-tool || true") && !look.contains("provable-gate-"),
        "{look}"
    );
    assert_eq!(home["interval"], 30);
    assert!(home["gateAgent"]["Sockets"].is_null(), "{home}");
    // Where the repositories it gates are with an input is asked of the checkouts of those
    // that take it, by input; with two inputs taken, one has to be named.
    let taken = home["taken"].as_str().unwrap();
    assert!(
        taken.contains("taken dep /Users/me/one /Users/me/two ;;")
            && taken.contains("taken other /Users/me/three ;;")
            && taken.contains("input=\"${1:-}\"")
            && taken.contains("name an input: dep, other"),
        "{taken}"
    );
    // Told to look, the agent that looks starts: the socket is launchd's, handed
    // to the agent as its standard input, and no agent only waits on it. The program
    // takes the hints that are waiting before it looks.
    let socket = &home["hint"]["Sockets"]["hint"];
    assert_eq!(
        (&socket["SockNodeName"], &socket["SockServiceName"], &socket["SockType"]),
        (&"127.0.0.1".into(), &"7411".into(), &"stream".into())
    );
    assert_eq!(home["hint"]["inetdCompatibility"]["Wait"], true);
    assert_eq!(
        home["agents"],
        serde_json::json!([
            "provable-gate-one",
            "provable-gate-three",
            "provable-gate-two",
            "provable-gc",
            "provable-look"
        ])
    );
    // The collection asks for its turn, then collects the store and the cache as that authority.
    let gc = home["gc"].as_str().unwrap();
    assert!(
        gc.contains("machine turn gc --capacity 2 --interval 3600")
            // The cache is asked with curl, which a background job has no login shell to find.
            && gc.contains("-curl-")
            && gc.contains(
                "machine gc --binary-cache 's3://cache?endpoint=http://cache.example' --cache-authority cache-collect"
            ),
        "{gc}"
    );

    let (drains, asks) = (
        look.find("hint drain").unwrap(),
        look.find("provable-deploy-home want").unwrap(),
    );
    assert!(drains < asks && look.contains("exec < /dev/null"), "{look}");

    assert_eq!(
        home["deployArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-deploy-stack", "run", "--agent"])
    );
    assert_eq!(
        home["ProgramArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-look"])
    );
    // A deployment of the configuration's own content: wanted by its own commit, from its
    // own checkout, with who may approve what its command holds; and nothing to go back on.
    assert_eq!(
        home["stackArguments"],
        serde_json::json!(["/Users/me/.nix-profile/bin/provable-deploy-stack", "run", "--agent"])
    );
    let wants = home["wants"].as_str().unwrap();
    assert!(
        wants.contains(
            "deploy want stack --target main --path /nix/store/x-stack --command /bin/apply-stack"
        ) && wants.contains("--repository /consumer")
            // It names no commit of its own, which would make every commit a different
            // build: the switch says the commit it was told it switches to.
            && wants.contains("--commit \"${PROVABLE_DEPLOY_COMMIT:-unknown}\"")
            && wants.contains("--approved-by 'mldsa65 AAAA' --approve-authority approver")
            && wants.contains("--service stack")
            && !wants.contains("deploy want home"),
        "{wants}"
    );
    // The service it replaces is declared to the machine, by the deployment's name; and its
    // property list, when it changed and the service was deployed before, is loaded again
    // by provable's restart, confirmed running.
    let services = home["services"].as_str().unwrap();
    assert!(
        services.contains("provable-service-stack.json")
            && services.contains("provable-service-home.json")
            && services.contains("service restart launchd org.example.home --plist")
            && services.contains("/provable-service\"")
            && services.contains("service restart launchd org.example.stack --plist")
            && services.contains("--running --settle 2")
            && services.contains("--program /Applications/Stack.app/Contents/MacOS/Stack"),
        "{services}"
    );
    let stack = home["stackProgram"].as_str().unwrap();
    assert!(
        // provable checks an approval's signature itself: the program brings no tool for it.
        stack.contains("no channel to go back on")
            && !stack.contains("openssl")
            && stack.contains("approve | bless | confirm | revoke"),
        "{stack}"
    );
    assert!(home["watches"].is_null(), "{home}");
    if cfg!(target_os = "macos") {
        assert_eq!(home["enabled"], true, "{home}");
        // Started through a launcher named after the agent, the deploy agent too.
        assert_eq!(home["waitForNixStore"], false, "{home}");
        assert_eq!(home["deployWait"], false, "{home}");
    }
}

/// Real commands: the agent's pause between attempts is its own. It waits `retry_interval` from
/// the end of a failed attempt at what is still wanted, and not at all for a first attempt,
/// for a deployment that is not pending, or once a switch wants another path or command,
/// which ends a wait already begun.
#[test]
fn the_agent_waits_between_attempts_but_not_for_a_new_want() {
    use crate::deploy::{Deployment, RunOptions, STATE, await_retry, run, want};
    use std::time::Duration;
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let command = home.path().join("install");
    fs::write(&command, "#!/bin/sh\nexit 75\n").unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let wanting = |path: &str, command: &Path, retry: u64| Deployment {
        name: "app".into(),
        repository: Some(home.path().display().to_string()),
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        retry_interval: Some(retry),
        verify: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let agent = RunOptions {
        agent: true,
        force: false,
    };
    let poll = Duration::from_millis(20);
    let at_once = Duration::from_millis(500);

    // Nothing wanted, then a first attempt: due at once.
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);
    want(&root, &wanting("/nix/store/one", &command, 1)).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);

    // Not yet: the next attempt at the same path is due a second after this one ended.
    run(&root, "app", &agent).unwrap();
    let ended = std::time::Instant::now();
    await_retry(&root, "app", poll).unwrap();
    assert!(ended.elapsed() >= Duration::from_millis(900), "{:?}", ended.elapsed());

    // An attempt an older provable recorded, without its command, is not waited after: it is
    // not known to have been for what is wanted now.
    want(&root, &wanting("/nix/store/one", &command, 600)).unwrap();
    run(&root, "app", &agent).unwrap();
    let recorded = root.join("app/attempts.json");
    let mut older: serde_json::Value = serde_json::from_slice(&fs::read(&recorded).unwrap()).unwrap();
    older.as_object_mut().unwrap().remove("command");
    fs::write(&recorded, serde_json::to_vec(&older).unwrap()).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);

    // A long pause is ended by a switch that wants another path, and by one that wants
    // another command for the same path.
    for (path, other) in [("/nix/store/two", false), ("/nix/store/two", true)] {
        want(&root, &wanting(path, &command, 600)).unwrap();
        run(&root, "app", &agent).unwrap();
        let again = home.path().join("install-again");
        fs::copy(&command, &again).unwrap();
        let next = if other {
            wanting(path, &again, 600)
        } else {
            wanting("/nix/store/three", &command, 600)
        };
        let waiter = std::thread::spawn({
            let root = root.clone();
            move || await_retry(&root, "app", poll).unwrap()
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(!waiter.is_finished(), "it did not wait for the retry");
        want(&root, &next).unwrap();
        let waited = waiter.join().unwrap();
        assert!(waited < Duration::from_secs(5), "a new want waited {waited:?}");
        want(&root, &wanting("/nix/store/one", &command, 600)).unwrap();
    }

    // Deployed and not pending (the agent only verifies): no pause.
    fs::write(&command, "#!/bin/sh\nexit 0\n").unwrap();
    want(&root, &wanting("/nix/store/four", &command, 600)).unwrap();
    run(&root, "app", &agent).unwrap();
    assert!(await_retry(&root, "app", poll).unwrap() < at_once);
}

/// Real commands: a deployed path is proven by the deployment's verify command. Its exit says
/// qualified (0), cannot tell now (75) or failed; it runs each time it is asked and writes a
/// record only when its answer changes; nothing is verified before the path is deployed;
/// `wait --qualified` returns only once it qualifies and ends early when it does not; a state
/// folder a newer provable wrote is refused.
#[test]
fn a_deployed_path_is_qualified_by_its_verify_command() {
    use crate::deploy::{
        Deployment, NotDeployed, Proof, Qualified, QualifyRecord, RunOptions, STATE, WaitOptions, qualify, run, status,
        wait, want,
    };
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, text: &str| {
        let path = bin.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path.display().to_string()
    };
    let install = script("install", "#!/bin/sh\nexit 0\n");
    // The verify command: counts its calls, exits with what `answer` says, reports its places.
    let verify = script(
        "verify",
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$1\" >> \"$d/verified\"\necho \"looking for $1\"\n\
         echo '{\"phone\": \"runs it\"}' > \"$PROVABLE_QUALIFY_REPORT\"\nexit \"$(cat \"$d/answer\")\"\n",
    );
    let answer = |code: &str| fs::write(bin.join("answer"), code).unwrap();
    let verified = || {
        fs::read_to_string(bin.join("verified"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let records = || fs::read_dir(root.join("app/qualifications")).map_or(0, |d| d.count());
    let wanting = |path: &str, verify: Option<&str>| Deployment {
        name: "app".into(),
        repository: Some(home.path().display().to_string()),
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: install.clone(),
        log: None,
        timeout: None,
        verify: verify.map(str::to_owned),
        retry_interval: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let waiting = WaitOptions {
        commit: None,
        qualified: true,
        timeout: std::time::Duration::from_millis(300),
        poll: std::time::Duration::from_millis(20),
    };
    let nothing = |why: &str| {
        let Qualified::Nothing(said) = qualify(&root, "app", false).unwrap() else {
            panic!("the verify command ran")
        };
        assert!(said.contains(why), "{said}");
    };

    // Nothing wanted, then no verify command, then not deployed yet: the command is not called.
    nothing("nothing is wanted");
    want(&root, &wanting("/nix/store/one", None)).unwrap();
    nothing("declares no verify command");
    run(&root, "app", &by_hand).unwrap();
    // Deployed, but nothing can qualify it: `wait --qualified` says so at once.
    let Err(NotDeployed::NotQualified(why)) = wait(&root, "app", &waiting).unwrap() else {
        panic!()
    };
    assert!(why.contains("declares no verify command"), "{why}");
    // Declaring the verify command changes neither path nor command, so nothing is deployed again.
    assert!(!want(&root, &wanting("/nix/store/one", Some(&verify))).unwrap());
    want(&root, &wanting("/nix/store/two", Some(&verify))).unwrap();
    nothing("not deployed yet");
    assert_eq!(verified(), 0);

    // Deployed; the verify command cannot tell yet: recorded once, however often it is asked.
    run(&root, "app", &by_hand).unwrap();
    answer("75");
    let Qualified::Attempted {
        outcome,
        record: Some(_),
        ..
    } = qualify(&root, "app", false).unwrap()
    else {
        panic!()
    };
    assert_eq!(outcome, Proof::NotYet);
    let Qualified::Attempted { record: None, .. } = qualify(&root, "app", true).unwrap() else {
        panic!()
    };
    assert_eq!((verified(), records()), (2, 1));
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.qualified);
    assert_eq!(now.qualification.unwrap().attempts, 2);
    // Not yet is no answer: `wait --qualified` goes on waiting.
    assert!(matches!(
        wait(&root, "app", &waiting).unwrap(),
        Err(NotDeployed::TimedOut(_))
    ));

    // It qualifies: a second record, naming the deploy record, with what each place runs.
    answer("0");
    let Qualified::Attempted {
        outcome,
        record: Some(file),
        output,
        ..
    } = qualify(&root, "app", false).unwrap()
    else {
        panic!()
    };
    assert_eq!(outcome, Proof::Qualified);
    assert!(output.contains("looking for /nix/store/two"), "{output}");
    let record: QualifyRecord =
        provable_records::decode(&fs::read(root.join("app/qualifications").join(&file)).unwrap()).unwrap();
    assert_eq!(
        (record.path.as_str(), record.attempts, record.by.as_str()),
        ("/nix/store/two", 3, "hand")
    );
    assert_eq!(record.places, Some(serde_json::json!({"phone": "runs it"})));
    assert!(root.join("app/records").join(&record.deployed_by).exists());
    let now = wait(&root, "app", &waiting).unwrap().unwrap();
    assert!(now.qualified);
    // Asked again with the same answer: the command runs, since a place can change, and no
    // record is added.
    qualify(&root, "app", true).unwrap();
    assert_eq!((verified(), records()), (4, 2));

    // A place stops running it: a third record, and `wait --qualified` ends early saying so.
    answer("1");
    qualify(&root, "app", true).unwrap();
    assert_eq!(records(), 3);
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.qualified);
    let Err(NotDeployed::NotQualified(why)) = wait(&root, "app", &waiting).unwrap() else {
        panic!()
    };
    assert!(why.contains("the verify command failed (exit 1)"), "{why}");

    // Another path wanted: what was proven of the earlier one says nothing of it.
    answer("0");
    want(&root, &wanting("/nix/store/three", Some(&verify))).unwrap();
    assert!(!status(&root, "app").unwrap().qualified);
    run(&root, "app", &by_hand).unwrap();
    assert!(!status(&root, "app").unwrap().qualified);
    qualify(&root, "app", false).unwrap();
    assert!(status(&root, "app").unwrap().qualified);

    // A folder a newer provable wrote is refused, by every command.
    let mut newer = wanting("/nix/store/three", Some(&verify));
    newer.state = STATE + 1;
    fs::write(root.join("app/deployment.json"), serde_json::to_vec(&newer).unwrap()).unwrap();
    for refused in [
        status(&root, "app").map(drop),
        run(&root, "app", &by_hand).map(drop),
        qualify(&root, "app", false).map(drop),
        want(&root, &wanting("/nix/store/four", None)).map(drop),
    ] {
        assert!(refused.is_err_and(|e| e.contains("written by a newer provable")));
    }
}

/// Real commands and Git: a deployment converges by calling its command with the wanted path.
/// The command's exit says deployed (0), not yet (75) or failed; a record is written only when
/// the outcome changes; a newer commit offering the same path deploys nothing; `status` and
/// `wait` judge what is deployed, `wait --commit` only from that commit on, ending early when
/// the command failed.
#[test]
fn a_deployment_converges_records_changes_and_waits_for_a_commit() {
    use crate::deploy::{
        Deployment, NotDeployed, Outcome, Ran, RunOptions, WaitOptions, bound_log, run, status, wait, want,
    };
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["a", "b", "c"]);
    // The command: counts its calls, exits with what `outcome` says, reports its places.
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let command = bin.join("install");
    fs::write(
        &command,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"$1\" >> \"$d/calls\"\necho \"installing $1\"\n\
         o=$(cat \"$d/outcome\")\n\
         if [ \"$o\" = hang ]; then sleep 60; fi\n\
         if [ \"$o\" = big ]; then printf '\"%040000d\"' 0 > \"$PROVABLE_DEPLOY_REPORT\"; exit 0; fi\n\
         echo '{\"phone\": \"has it\"}' > \"$PROVABLE_DEPLOY_REPORT\"\nexit \"$o\"\n",
    )
    .unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let outcome = |code: &str| fs::write(bin.join("outcome"), code).unwrap();
    let calls = || {
        fs::read_to_string(bin.join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let records = || fs::read_dir(root.join("app/records")).map_or(0, |d| d.count());
    let wanting = |path: &str, commit: &str| Deployment {
        name: "app".into(),
        repository: Some(repo.path().display().to_string()),
        target: "main".into(),
        commit: commit.into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        verify: None,
        retry_interval: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: crate::deploy::STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let waiting = |commit: Option<&str>| WaitOptions {
        commit: commit.map(str::to_owned),
        qualified: false,
        timeout: std::time::Duration::from_millis(300),
        poll: std::time::Duration::from_millis(20),
    };

    // Nothing wanted: not done, nothing to run, and `wait` says so when it gives up.
    assert!(!status(&root, "app").unwrap().done);
    assert_eq!(run(&root, "app", &by_hand).unwrap(), Ran::NothingWanted);
    let Err(NotDeployed::TimedOut(why)) = wait(&root, "app", &waiting(None)).unwrap() else {
        panic!()
    };
    assert!(why.contains("nothing is wanted"), "{why}");
    // The name is the folder: one that could leave the root is refused.
    let mut bad = wanting("/nix/store/x", &ids[0]);
    bad.name = "../x".into();
    assert!(want(&root, &bad).is_err_and(|e| e.contains("not a deployment name")));

    // A switch wants a path from commit a; a later commit (b) offering the same path deploys nothing new.
    assert!(want(&root, &wanting("/nix/store/one", &ids[0])).unwrap());
    assert!(!want(&root, &wanting("/nix/store/one", &ids[1])).unwrap());
    assert!(status(&root, "app").unwrap().pending);

    // Not yet: pending, one record for two attempts.
    outcome("75");
    let Ran::Attempted {
        outcome: o,
        record: Some(_),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert_eq!(o, Outcome::NotYet);
    let Ran::Attempted { record: None, .. } = run(
        &root,
        "app",
        &RunOptions {
            agent: true,
            force: false,
        },
    )
    .unwrap() else {
        panic!("a repeated outcome writes no record")
    };
    assert_eq!((calls(), records()), (2, 1));
    assert_eq!(status(&root, "app").unwrap().attempts.unwrap().attempts, 2);

    // Waiting for commit c, which the configuration doesn't want yet: it times out saying
    // what it waited for.
    let Err(NotDeployed::TimedOut(why)) = wait(&root, "app", &waiting(Some(&ids[2]))).unwrap() else {
        panic!()
    };
    assert!(why.contains(&ids[2]), "{why}");

    // Failed: a new record, and `wait` ends at once.
    outcome("3");
    let Ran::Attempted {
        outcome: Outcome::Failed,
        record: Some(_),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    let Err(NotDeployed::Failed(why)) = wait(&root, "app", &waiting(None)).unwrap() else {
        panic!()
    };
    assert!(why.contains("exit 3") && why.contains("3 attempt"), "{why}");

    // Deployed: recorded with what the command reported; done; `wait --commit a` is met by b.
    outcome("0");
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(record),
        output,
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("installing /nix/store/one"), "{output}");
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert_eq!(kept.commit, ids[1]);
    assert_eq!(kept.attempts, 4);
    assert_eq!(kept.places, Some(serde_json::json!({"phone": "has it"})));
    assert_eq!(kept.by, "hand");
    let now = status(&root, "app").unwrap();
    assert!(now.done && !now.pending, "{now:?}");
    assert!(wait(&root, "app", &waiting(Some(&ids[0]))).unwrap().is_ok());
    assert_eq!(records(), 3);

    // Deployed: nothing to call again, unless forced (which records).
    assert_eq!(run(&root, "app", &by_hand).unwrap(), Ran::AlreadyDeployed);
    assert_eq!(calls(), 4);
    let Ran::Attempted { record: Some(_), .. } = run(
        &root,
        "app",
        &RunOptions {
            agent: false,
            force: true,
        },
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!((calls(), records()), (5, 4));

    // Commit c offers the same path: wanted, deployed, and `wait --commit c` met at once.
    assert!(!want(&root, &wanting("/nix/store/one", &ids[2])).unwrap());
    assert!(wait(&root, "app", &waiting(Some(&ids[2]))).unwrap().is_ok());
    // A new path is pending again.
    assert!(want(&root, &wanting("/nix/store/two", &ids[2])).unwrap());
    assert!(!status(&root, "app").unwrap().done);

    // A command that hangs is stopped at its timeout, with its processes, and the attempt failed.
    let mut hurried = wanting("/nix/store/three", &ids[2]);
    hurried.timeout = Some(1);
    assert!(want(&root, &hurried).unwrap());
    outcome("hang");
    let began = std::time::Instant::now();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        record: Some(record),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(began.elapsed() < std::time::Duration::from_secs(30));
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert_eq!(kept.stopped.as_deref(), Some("timed_out"));
    // A report over its limit is not kept, and the record says so.
    outcome("big");
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(record),
        ..
    } = run(&root, "app", &by_hand).unwrap()
    else {
        panic!()
    };
    let kept: crate::deploy::DeployRecord =
        provable_records::decode(&fs::read(root.join("app/records").join(&record)).unwrap()).unwrap();
    assert!(kept.places.is_none() && kept.places_cut, "{kept:?}");
    // Output drawn with carriage returns is lines too, each and all bounded.
    let progress: String = (0..5000)
        .map(|i| format!("\r{i:>6}% {}", "#".repeat(i % 300)))
        .collect();
    let (lines, cut) = crate::deploy::tail(&format!("start\n{progress}\n{}\ndone\n", "y".repeat(5000)));
    assert!(
        cut && lines.len() <= 40 && lines.last().unwrap() == "done",
        "{:?}",
        lines.last()
    );
    assert!(lines.iter().all(|l| l.len() <= 404) && lines.iter().map(String::len).sum::<usize>() <= 8 * 1024);

    // A log over its limit keeps its newest half, from a line start.
    let log = home.path().join("deploy.log");
    let lines: String = (0..200).map(|i| format!("line {i:04}\n")).collect();
    fs::write(&log, &lines).unwrap();
    bound_log(&log, 1000).unwrap();
    let kept = fs::read_to_string(&log).unwrap();
    assert!(
        kept.len() <= 500 && kept.starts_with("line ") && kept.ends_with("line 0199\n"),
        "{kept}"
    );
}

/// A Git repository at `dir` with one commit of what is there.
fn committed(dir: &Path) {
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    run_in(dir, "git", &["init", "-q", "-b", "main"]);
    run_in(dir, "git", &["add", "-A"]);
    run_in(dir, "git", &[&identity[..], &["commit", "-q", "-m", "first"]].concat());
}

/// A flake's key is the same while its tracked files are, and another when one changes, is
/// committed or is staged; a file Git does not track, which Nix does not read, changes
/// nothing. A flake in no repository has no key.
#[test]
fn a_tree_key_follows_the_tracked_files() {
    use crate::tree::key;
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(key(plain.path()), None);

    let repo = tempfile::tempdir().unwrap();
    fs::create_dir(repo.path().join("sub dir")).unwrap();
    fs::write(repo.path().join("flake.nix"), "{ }").unwrap();
    fs::write(repo.path().join("sub dir/a file"), "one").unwrap();
    committed(repo.path());
    let first = key(repo.path()).unwrap();
    assert_eq!(key(repo.path()).unwrap(), first);
    // From a folder inside the repository it is the same repository's.
    assert_eq!(key(&repo.path().join("sub dir")).unwrap(), first);
    fs::write(repo.path().join("untracked"), "x").unwrap();
    assert_eq!(key(repo.path()).unwrap(), first);

    fs::write(repo.path().join("sub dir/a file"), "two").unwrap();
    let changed = key(repo.path()).unwrap();
    assert_ne!(changed, first);
    // Changed again, to another size: Git's line for the file is the same, the file is not.
    fs::write(repo.path().join("sub dir/a file"), "three").unwrap();
    let again = key(repo.path()).unwrap();
    assert_ne!(again, changed);
    run_in(repo.path(), "git", &["add", "untracked"]);
    let staged = key(repo.path()).unwrap();
    assert_ne!(staged, again);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    run_in(
        repo.path(),
        "git",
        &[&identity[..], &["commit", "-q", "-a", "-m", "second"]].concat(),
    );
    let second = key(repo.path()).unwrap();
    assert!(![&first, &changed, &again, &staged].contains(&&second));
}

/// A flake in a Git repository with a fake shell `shell.drv` of these variables, and the
/// fake Nix that has it.
fn project_with_shell(store: &Path, flake: &Path, variables: &[(&str, &str)]) -> (FakeNix, ShellRef) {
    fs::write(flake.join("flake.nix"), "{ }").unwrap();
    committed(flake);
    let shell = ShellRef {
        path: store.join("shell").to_str().unwrap().into(),
        drv: "shell.drv".into(),
    };
    let nix = FakeNix::new(store, vec![]);
    nix.dev_envs
        .borrow_mut()
        .insert("shell.drv".into(), dev_env(variables, ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());
    (nix, shell)
}

/// A session is evaluated once for each state of its project's tracked files: while they are
/// the same it is read from the shell's root and Nix is not asked for the shell, and a
/// changed file evaluates again. Without the root's hold on the shell nothing is remembered.
#[test]
fn a_session_is_remembered_until_a_tracked_file_changes() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, shell) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "1")]);
    *nix.homes.borrow_mut() = vec!["TOOL_HOME".into()];
    let first = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        first.contains("export A='1'\n") && first.contains("/homes/TOOL_HOME'\n"),
        "{first}"
    );

    // Nix now has another shell there, and is not asked: the files are the same.
    let other = ShellRef {
        path: store.path().join("other").to_str().unwrap().into(),
        drv: "other.drv".into(),
    };
    nix.dev_envs
        .borrow_mut()
        .insert("other.drv".into(), dev_env(&[("PATH", "/other/bin"), ("A", "2")], ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), other.clone());
    assert_eq!(shell_env(&nix, flake.path(), None, cache.path()).unwrap(), first);

    fs::write(flake.path().join("flake.nix"), "{ a = 1; }").unwrap();
    let second = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(second.contains("export A='2'\n"), "{second}");
    assert!(
        second.contains(&format!("export PROVABLE_SHELL='{} ", other.path)),
        "{second}"
    );

    // The root no longer holds the shell: what it remembers is not used.
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());
    let flake_path = flake.path().canonicalize().unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    // The generation of the profile is the root Nix knows; the session names it.
    let generation = fs::read_link(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    fs::remove_file(root.join(generation)).unwrap();
    assert!(
        shell_env(&nix, flake.path(), None, cache.path())
            .unwrap()
            .contains("export A='1'\n")
    );
}

/// A project gone back to a state it was in, as to another branch and back, has that state's
/// shell without Nix being asked for it, and each remembered state's shell is held from
/// collection. A root remembers the few states used last: the one used longest ago is
/// forgotten, its shell let go, and evaluated again when the project is next in it.
#[test]
fn a_project_back_in_a_state_it_was_in_has_that_states_shell_unevaluated() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, _) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "0")]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    // The shell Nix has now: one of its own for each state, so which was evaluated shows.
    let has = |answer: usize| {
        let drv = format!("shell{answer}.drv");
        let answer = answer.to_string();
        nix.dev_envs
            .borrow_mut()
            .insert(drv.clone(), dev_env(&[("PATH", "/shell/bin"), ("A", &answer)], ""));
        nix.shells.borrow_mut().insert(
            "devShells.test-system.default".into(),
            ShellRef {
                path: store.path().join(format!("shell{answer}")).to_str().unwrap().into(),
                drv,
            },
        );
    };
    let commit = |state: usize| {
        fs::write(flake.path().join("flake.nix"), format!("{{ state = {state}; }}")).unwrap();
        let message = format!("state {state}");
        run_in(
            flake.path(),
            "git",
            &[&identity[..], &["commit", "-q", "-a", "-m", &message]].concat(),
        );
        run_in(flake.path(), "git", &["tag", &message.replace(' ', "-")]);
    };
    let at = |state: usize| {
        run_in(
            flake.path(),
            "git",
            &["checkout", "-q", "--detach", &format!("state-{state}")],
        );
    };
    let answer = || {
        let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
        let line = lines.lines().find(|line| line.starts_with("export A=")).unwrap();
        line.trim_start_matches("export A=").trim_matches('\'').to_owned()
    };
    let held = |state: usize| !collect(store.path(), cache.path()).contains(&format!("env-shell{state}.drv"));

    // Two states, each evaluated once.
    for state in [1, 2] {
        commit(state);
        has(state);
        assert_eq!(answer(), state.to_string());
    }
    // Back and forth: Nix has another shell there now, and is not asked.
    has(9);
    for state in [1, 2, 1] {
        at(state);
        assert_eq!(answer(), state.to_string());
    }
    assert!(held(1) && held(2));

    // Three more states: with the two there are five, one more than a root remembers. State
    // 2 was used longest ago, so its shell is let go; state 1's, used since, is kept.
    at(2);
    for state in [3, 4, 5] {
        commit(state);
        has(state);
        assert_eq!(answer(), state.to_string());
    }
    assert_eq!(crate::run::SESSIONS_KEPT, 4);
    let flake_path = flake.path().canonicalize().unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    let generations = || {
        fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with("-link"))
            .count()
    };
    assert_eq!(generations(), 4);
    assert!(store.path().join("env-shell2.drv").exists());
    assert!(!held(2), "the forgotten state's shell may be collected");
    has(9);
    at(1);
    assert_eq!(answer(), "1");
    at(2);
    assert_eq!(answer(), "9", "a forgotten state is evaluated again");
    assert_eq!(generations(), 4);
}

/// Before each prompt a session gets the shell of the project it is in: loaded on entering,
/// nothing while it is current, loaded again over what was there before when the project's
/// shell changes, and taken away on leaving. A project in no named folder, and a shell
/// loaded another way, are left alone. A shell that cannot be loaded is said once.
#[test]
fn a_prompt_loads_reloads_and_unloads_a_projects_shell() {
    use crate::hook::{BEFORE_VARIABLE, Format, Prompt, prompt};
    use std::collections::BTreeMap;
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, shell) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "it's")]);
    let flake_path = flake.path().canonicalize().unwrap();
    fs::create_dir(flake_path.join("deep")).unwrap();
    let within = [flake_path.clone()];
    // A session's variables, changed by evaluating what a prompt prints (POSIX lines).
    let session: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::from([
        ("PATH".into(), "/usr/bin".into()),
        ("A".into(), "mine".into()),
        ("TMPDIR".into(), "/tmp/t".into()),
    ]));
    let at = |directory: &Path, within: &[PathBuf], format: Format| {
        prompt(&nix, directory, within, None, cache.path(), format, &|name| {
            session.borrow().get(name).cloned()
        })
    };
    let evaluate = |lines: &str| {
        for line in lines.lines() {
            let mut session = session.borrow_mut();
            if let Some(name) = line.strip_prefix("unset ") {
                session.remove(name);
            } else {
                let (name, value) = line.strip_prefix("export ").unwrap().split_once('=').unwrap();
                let value = value.strip_prefix('\'').unwrap().strip_suffix('\'').unwrap();
                session.insert(name.into(), value.replace(r"'\''", "'"));
            }
        }
    };
    let loaded = format!("{} {}#devShells.test-system.default", shell.path, flake_path.display());

    // Not in a named folder: nothing, whatever is there.
    assert_eq!(
        at(&flake_path, &[outside.path().into()], Format::Posix),
        Prompt::default()
    );
    assert_eq!(at(outside.path(), &within, Format::Posix), Prompt::default());

    // Entering, from a folder inside the project.
    let entered = at(&flake_path.join("deep"), &within, Format::Posix);
    assert!(
        entered.said.as_ref().unwrap().contains("loaded the shell of"),
        "{entered:?}"
    );
    evaluate(&entered.evaluate);
    assert_eq!(session.borrow()["PATH"], "/shell/bin:/usr/bin");
    assert_eq!(session.borrow()["A"], "it's");
    assert_eq!(session.borrow()["NIX_BUILD_TOP"], "/tmp/t");
    assert_eq!(session.borrow()["PROVABLE_SHELL"], loaded);
    let before: BTreeMap<String, Option<String>> = serde_json::from_str(&session.borrow()[BEFORE_VARIABLE]).unwrap();
    assert_eq!(before["A"], Some("mine".into()));
    assert_eq!(before["PROVABLE_SHELL"], None);
    // Current: nothing, and the same for fish.
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    assert_eq!(at(&flake_path, &within, Format::Fish), Prompt::default());

    // The project's shell changes: the new one is loaded over what was there before the old,
    // so PATH holds one shell, and a variable only the old shell set is gone.
    let other = ShellRef {
        path: store.path().join("other").to_str().unwrap().into(),
        drv: "other.drv".into(),
    };
    nix.dev_envs
        .borrow_mut()
        .insert("other.drv".into(), dev_env(&[("PATH", "/other/bin"), ("B", "2")], ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), other.clone());
    assert_eq!(
        at(&flake_path, &within, Format::Posix),
        Prompt::default(),
        "the files are the same"
    );
    fs::write(flake_path.join("flake.nix"), "{ a = 1; }").unwrap();
    let changed = at(&flake_path, &within, Format::Posix);
    assert!(
        changed.said.as_ref().unwrap().contains("changed, loaded again"),
        "{changed:?}"
    );
    evaluate(&changed.evaluate);
    assert_eq!(session.borrow()["PATH"], "/other/bin:/usr/bin");
    assert_eq!(session.borrow()["A"], "mine");
    assert_eq!(session.borrow()["B"], "2");
    assert!(session.borrow()["PROVABLE_SHELL"].starts_with(&other.path));

    // In fish's words the same change would read so.
    let fish = {
        let was = session.borrow().clone();
        *session.borrow_mut() = BTreeMap::from([("PATH".into(), "/usr/bin".into())]);
        let fish = at(&flake_path, &within, Format::Fish).evaluate;
        *session.borrow_mut() = was;
        fish
    };
    assert!(fish.contains("set -gx --path PATH '/other/bin:/usr/bin'\n"), "{fish}");
    assert!(fish.contains("set -gx B '2'\n"), "{fish}");

    // A shell that cannot be loaded leaves the session as it is, and is said once for each
    // state of the files.
    nix.shells.borrow_mut().clear();
    fs::write(flake_path.join("flake.nix"), "{ a = 2; }").unwrap();
    let failed = at(&flake_path, &within, Format::Posix);
    assert_eq!(failed.evaluate, "");
    assert!(
        failed.said.as_ref().unwrap().contains("could not be loaded: no shell"),
        "{failed:?}"
    );
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    fs::write(flake_path.join("flake.nix"), "{ a = 33; }").unwrap();
    assert!(at(&flake_path, &within, Format::Posix).said.is_some());
    assert!(session.borrow()["PROVABLE_SHELL"].starts_with(&other.path));

    // Leaving: everything is as it was before any shell.
    let left = at(outside.path(), &within, Format::Posix);
    assert!(left.said.as_ref().unwrap().contains("unloaded"), "{left:?}");
    evaluate(&left.evaluate);
    assert_eq!(
        *session.borrow(),
        BTreeMap::from([
            ("PATH".into(), "/usr/bin".into()),
            ("A".into(), "mine".into()),
            ("TMPDIR".into(), "/tmp/t".into()),
        ])
    );

    // A shell loaded another way has no record of what was before it: it is left alone,
    // inside the project and outside.
    session
        .borrow_mut()
        .insert("PROVABLE_SHELL".into(), "/nix/store/x /elsewhere#shell".into());
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    assert_eq!(at(outside.path(), &within, Format::Posix), Prompt::default());
}

/// The lines `provable shell-hook` and `provable shell-env --deferred` print name the command
/// and every folder as one quoted word each.
#[test]
fn a_hook_and_a_deferred_line_name_the_command_and_folders() {
    use crate::hook::{Shell, deferred, script};
    let provable = Path::new("/opt/pro vable");
    let within = [PathBuf::from("/work/it's")];
    let fish = script(Shell::Fish, provable, &within, "devShells.s.default", Path::new("/c"));
    assert_eq!(
        fish,
        "function __provable_shell --on-event fish_prompt\n    '/opt/pro vable' shell-env --format fish \
         --cache '/c' --within '/work/it\\'s' 'devShells.s.default' | source\nend\n"
    );
    let call = "'/opt/pro vable' shell-env --format posix --cache '/c' --within '/work/it'\\''s' 'devShells.s.default'";
    let zsh = script(Shell::Zsh, provable, &within, "devShells.s.default", Path::new("/c"));
    assert!(zsh.contains(&format!("eval \"$({call})\"")) && zsh.contains("add-zsh-hook precmd __provable_shell\n"));
    let bash = script(Shell::Bash, provable, &within, "devShells.s.default", Path::new("/c"));
    assert!(bash.contains(&format!("eval \"$({call})\"")) && bash.contains("PROMPT_COMMAND=\"__provable_shell"));

    // The deferred line; a provable in the store is held in the shell's root.
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let package = store.path().join("abc-provable");
    fs::create_dir_all(package.join("bin")).unwrap();
    let line = deferred(&nix, &package.join("bin/provable"), flake.path(), None, cache.path()).unwrap();
    let flake_path = flake.path().canonicalize().unwrap();
    assert_eq!(
        line,
        format!(
            "eval \"$('{}' shell-env --flake '{}' --cache '{}' 'devShells.test-system.default')\"\n",
            package.join("bin/provable").display(),
            flake_path.display(),
            cache.path().display()
        )
    );
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    assert_eq!(fs::read_link(root.join(crate::hook::COMMAND_LINK)).unwrap(), package);
}

/// The audit sets a machine's routes beside what a flake asks for and what records say was
/// used, and names what to act on: a key in a file, a route nothing names, an authority the
/// flake names that the machine lacks, a channel signer whose key is not pinned, and a
/// credential in the environment that no route names. It reads; it changes nothing.
#[test]
fn the_audit_names_what_a_machine_can_act_as_and_what_to_act_on() {
    use crate::audit::{Declared, Use, algorithm_of, audit, last_uses};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let kept = |name: &str| {
        let file = dir.path().join(name);
        fs::write(&file, "kept").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        file
    };
    let (plain, sealed, handle, stray) = (kept("plain"), kept("sealed"), kept("handle"), kept("stray"));
    let routes = dir.path().join("routes.json");
    fs::write(
        &routes,
        serde_json::json!({
            "schema": "provable.routes.v1",
            "authorities": {
                "cache-writer": { "domain": "home", "form": "file", "source": plain },
                "build-key": { "domain": "home", "form": "sealed", "source": sealed },
                "channel-key": { "domain": "home", "form": "hardware", "source": handle },
                "left-over": { "domain": "home", "form": "sealed", "source": stray },
                "gone": { "domain": "home", "form": "sealed", "source": dir.path().join("missing") },
            }
        })
        .to_string(),
    )
    .unwrap();
    let routes = provable_trust::Routes::read(&routes).unwrap();
    let named = |authority: &str, by: &str, algorithm: Option<&str>| Use {
        authority: authority.into(),
        by: by.into(),
        algorithm: algorithm.map(str::to_owned),
    };
    let pinned = "ecdsa-sha2-nistp256 AAAApinned";
    let declared = Declared {
        authorities: vec![
            named("cache-writer", "provable.binaryCache.writeAuthority", None),
            named(
                "build-key",
                "provable.binaryCache.signAuthority",
                Some("ed25519 (a Nix signing key)"),
            ),
            named("channel-key", "provable.targets.main.channelAuthority", None),
            named("gone", "provable.binaryCache.readAuthority", None),
            named("cache-reader", "provable.binaryCache.readAuthority", None),
        ],
        keys: vec![
            (
                "provable.targets.main.channelKeys".into(),
                format!("{pinned} a comment"),
            ),
            ("provable.binaryCache.publicKeys".into(), "builder-1:AAAA".into()),
        ],
        // And a second target whose channel pins no key at all.
        unpinned: vec!["provable.targets.nightly.channelKeys".into()],
    };
    // A step that used the build key, as `provable prove --builds` records one.
    let state = dir.path().join("state");
    fs::create_dir_all(state.join("runs/r1/steps")).unwrap();
    fs::write(
        state.join("runs/r1/steps/01_tool.json"),
        serde_json::json!({
            "ended": "2026-01-02T03:04:05.000Z",
            "trust": ["home: build-key (sealed in /somewhere), signing with ed25519"],
        })
        .to_string(),
    )
    .unwrap();
    let uses = last_uses(&state);
    assert_eq!(uses.keys().collect::<Vec<_>>(), ["build-key"]);

    let report = |public: &str| {
        let public = public.to_owned();
        audit(
            &routes,
            &declared,
            &uses,
            &["PATH".to_owned(), "AWS_PROFILE".to_owned()],
            &move |_| Ok(public.clone()),
        )
    };
    let audited = report(pinned);
    let of = |name: &str| audited.authorities.iter().find(|a| a.name == name).unwrap().clone();
    // Each authority: its form, its algorithm where one can be told, what names it, its use.
    assert_eq!(of("channel-key").algorithm.as_deref(), Some("ecdsa-sha2-nistp256"));
    assert_eq!(
        of("build-key").algorithm.as_deref(),
        Some("ed25519 (a Nix signing key)")
    );
    assert_eq!(of("cache-writer").algorithm, None);
    assert_eq!(of("build-key").named_by, ["provable.binaryCache.signAuthority"]);
    assert_eq!(
        of("build-key").last_used,
        Some(("2026-01-02T03:04:05.000Z".into(), "runs/r1/steps/01_tool.json".into()))
    );
    assert_eq!(of("cache-writer").last_used, None);
    assert!(of("gone").refusal.is_some());
    // The pinned keys: their algorithms, and the hardware key of this machine that is one.
    assert_eq!(audited.keys[0].held_by.as_deref(), Some("channel-key"));
    assert_eq!(audited.keys[0].algorithm, "ecdsa-sha2-nistp256");
    assert_eq!(audited.keys[1].algorithm, "ed25519 (a Nix signing key)");
    assert_eq!(algorithm_of("ssh-ed25519 AAAA someone"), "ssh-ed25519");
    // What to act on, and nothing about what is in order.
    let found = |words: &[&str]| {
        audited
            .findings
            .iter()
            .any(|finding| words.iter().all(|word| finding.contains(word)))
    };
    assert!(found(&["cache-writer", "a key in a file"]), "{:#?}", audited.findings);
    assert!(found(&["left-over", "nothing this flake declares names it"]));
    assert!(found(&["gone:", "missing"]));
    assert!(found(&["cache-reader", "no route"]));
    assert!(found(&["AWS_PROFILE", "aws"]));
    // And the way to post-quantum keys, a step at a time: a channel's keys have a key to
    // add beside them, a build's have nothing to move to yet.
    assert_eq!(audited.keys[0].standing, "quantum-vulnerable");
    assert!(found(&[
        "provable.targets.main.channelKeys",
        "Step 1 of 3",
        "mldsa44-ed25519"
    ]));
    assert!(found(&["provable.binaryCache.publicKeys", "Nothing to do now"]));
    // A channel that pins no key is published unsigned: said, and to be cleared too.
    assert!(found(&["provable.targets.nightly.channelKeys", "published unsigned"]));
    assert_eq!(audited.findings.len(), 8, "{:#?}", audited.findings);
    // Of those, the ones with a replacement that is built: the key in a file, and the
    // channel's keys, which have a key to add. The build's keys wait on a replacement nobody
    // has built, and are not among them: these are what must be none before refusal is
    // turned on, and what `--check` fails for.
    assert_eq!(audited.replaceable.len(), 3, "{:#?}", audited.replaceable);
    assert!(
        audited
            .replaceable
            .iter()
            .any(|found| found.contains("published unsigned"))
    );
    assert!(
        audited
            .replaceable
            .iter()
            .any(|found| found.contains("a key in a file"))
    );
    assert!(audited.replaceable.iter().any(|found| found.contains("Step 1 of 3")));
    assert!(audited.to_string().contains("replaceable and still in use: 3"));
    assert_eq!(audited.ambient.len(), 1);
    // A channel signer whose key the flake does not pin is one more.
    let other = report("ecdsa-sha2-nistp256 AAAAother");
    assert!(
        other
            .findings
            .iter()
            .any(|finding| finding.contains("channel-key") && finding.contains("is in no channelKeys")),
        "{:#?}",
        other.findings
    );
    assert_eq!(other.keys[0].held_by, None);
    // It prints as it found it.
    let printed = audited.to_string();
    assert!(
        printed.contains("authorities of this machine: 5") && printed.contains("findings: 8"),
        "{printed}"
    );
}

/// A hint is a connection and nothing more: a machine that listens is reached by one. One
/// that cannot be delivered is said, and is nobody's failure. A gate that moves a channel
/// tells the machines it was given. (How many looks a burst of hints is, is the listening
/// machine's: `the_hints_waiting_on_a_handed_over_socket_are_taken_at_once`.)
#[test]
fn a_hint_reaches_a_machine_that_listens_and_a_gate_sends_them() {
    use crate::hint::send;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let hints = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = hints.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let settled = |at_least: usize| {
        let began = std::time::Instant::now();
        while hints.load(Ordering::SeqCst) < at_least {
            assert!(began.elapsed() < std::time::Duration::from_secs(10), "no hint");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    settled(1);
    // A machine that is not there: said, with why.
    let gone = send(&["127.0.0.1:9".to_owned()]);
    assert!(gone[0].1.is_err(), "{gone:?}");

    // A gate that moves a channel tells the machines it was given, and says what became
    // of each hint.
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let ids = commits(repo.path(), &["one"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    *nix.builds.borrow_mut() = Some(builds(Some(&ids[0]), vec![tool]));
    let target = crate::nix::Target {
        builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
        channel: [(
            "test-system".to_owned(),
            [("tool".to_owned(), crate::nix::Offered::Build { build: "tool".into() })].into(),
        )]
        .into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        crate::gate::gate(
            &nix,
            &crate::gate::GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(ids[0].clone()),
                cache: Default::default(),
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![address.clone(), "127.0.0.1:9".to_owned()],
            },
        )
        .unwrap()
    };
    let report = gated();
    assert!(report.admission.admitted);
    assert_eq!(report.hinted.len(), 2);
    assert!(
        report.hinted[0].1.is_ok() && report.hinted[1].1.is_err(),
        "{:?}",
        report.hinted
    );
    settled(2);
    // A channel that did not move tells no one.
    assert!(gated().hinted.is_empty());
}

/// A gate shares the passes it read from its own folder, signed by a post-quantum key its
/// hardware holds, beside the builds; and a gate on another machine, which never ran the
/// checks, takes them when the target pins that key: a producer's pass, the manifest of its
/// outputs (which names a family's members) and each member's pass. A shared pass that was
/// changed, or that a key the target does not pin signed, is refused and said to be, never
/// read as no pass.
#[test]
fn a_gate_takes_the_passes_another_machine_shared_signed() {
    use crate::gate::{GateOptions, gate};
    use crate::nix::{CacheOverride, Target};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // Each machine's routes: its own key under the one name the target gives.
    let machine = |name: &str| {
        let (handle, public) = made.make_key_of("mldsa65").unwrap();
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "passes": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (provable_trust::Routes::read(&routes).unwrap(), public)
    };
    let (first_routes, first_key) = machine("first");
    let (second_routes, second_key) = machine("second");

    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    fs::write(src.join("b.txt"), "two\n").unwrap();
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let test = acts(store.path(), "test", &["take line $BINARY"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                each: [("BINARY".to_owned(), "compile".to_owned())].into(),
                ..spec("tests", &test, &data)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("compile", &compile, &src)
            },
        ],
    );
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = |pinned: &[&String], authority: Option<&str>| Target {
        checks: [("test-system".to_owned(), vec!["compile".to_owned(), "tests".to_owned()])].into(),
        pass_keys: pinned.iter().map(|key| key.to_string()).collect(),
        pass_authority: authority.map(str::to_owned),
        ..Default::default()
    };
    let gated = |state: &Path, routes: &provable_trust::Routes, target: Target| {
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                flake: PathBuf::from("."),
                state: state.into(),
                target: "main".into(),
                commit: None,
                cache: CacheOverride {
                    url: Some(format!("file://{}", shared.path().display())),
                    public_keys: vec!["test-1:key".into()],
                    routes: routes.clone(),
                },
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let passes = || {
        let mut names: Vec<_> = fs::read_dir(shared.path().join("provable/passes"))
            .map(|entries| entries.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        names.sort();
        names
    };

    // The first machine runs the checks and gates: admitted on its own passes, which it
    // shares, each signed by its key, with the manifest of the producer's outputs.
    let first = tempfile::tempdir().unwrap();
    let ran = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: first.path().into(),
            only: vec![],
            cache: CacheConfig {
                root: cache.path().into(),
                budget: Some(1 << 30),
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let both = [&first_key, &second_key];
    let report = gated(first.path(), &first_routes, target(&both, Some("passes")));
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 0);
    let sharing = report.shared.unwrap().unwrap();
    assert_eq!((sharing.written, sharing.there), (3, 0), "{sharing:?}");
    assert_eq!(passes().len(), 3);
    assert_eq!(
        fs::read_dir(shared.path().join("provable/manifests")).unwrap().count(),
        1
    );
    let one: crate::shared::SharedPass = provable_records::decode(&fs::read(&passes()[0]).unwrap()).unwrap();
    assert_eq!(format!("mldsa65 {}", one.public), first_key);
    assert!(ml_dsa_verifies(
        keys.path(),
        &one.public,
        &crate::shared::signed(&one.key, one.record.as_bytes()),
        &one.signature
    ));
    // Gated again: nothing is signed or written a second time.
    let again = gated(first.path(), &first_routes, target(&both, Some("passes")));
    let sharing = again.shared.unwrap().unwrap();
    assert_eq!((sharing.written, sharing.there), (0, 3), "{sharing:?}");

    // The second machine has run nothing. Without the keys it reads its own folder only.
    let second = tempfile::tempdir().unwrap();
    let alone = gated(second.path(), &second_routes, target(&[], None));
    assert!(!alone.admission.admitted && alone.shared.is_none());
    // With them it is admitted on the first machine's passes, and says whose they are.
    let report = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 3);
    let names: Vec<_> = report.admission.requirements.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["compile", "tests.a", "tests.b"]);
    for requirement in &report.admission.requirements {
        let evidence = requirement.evidence.clone().unwrap();
        assert!(
            evidence.contains("made on another machine") && evidence.contains("signed by mldsa65"),
            "{evidence}"
        );
    }
    // It made no pass, so it shares none; and its own folder holds none still.
    assert_eq!(
        report.shared,
        Some(Ok(crate::shared::Sharing {
            url: format!("file://{}", shared.path().display()),
            written: 0,
            there: 0,
            rechecks: 0,
        }))
    );
    assert!(!second.path().join("verdicts").exists());

    // The evidence behind that admission, read on the second machine. As it stands, each
    // pass is taken on the admission's word that a pinned key signed it. Asked to, it
    // reads each from where the admission says they are shared and checks the signature
    // itself, against the keys the admission pinned: then it knows the pass's own key and
    // how its run was confined, as for a pass of its own.
    let evidence = |shared: bool| {
        crate::evidence::gather_at(
            &crate::evidence::Options {
                flake: PathBuf::from("."),
                state: second.path().into(),
                target: "main".into(),
                commit: None,
                shared,
            },
            "c0ffee".into(),
        )
        .unwrap()
    };
    let on_its_word = evidence(false);
    assert!(crate::evidence::complete(&on_its_word), "{on_its_word:#?}");
    for requirement in &on_its_word.requirements {
        let pass = requirement.pass.as_ref().unwrap();
        assert!(
            pass.held.is_none() && pass.signed_by.is_some() && pass.read_from.is_none(),
            "{pass:#?}"
        );
    }
    let read = evidence(true);
    assert!(crate::evidence::complete(&read), "{read:#?}");
    for requirement in &read.requirements {
        let pass = requirement.pass.as_ref().unwrap();
        assert_eq!(pass.held.as_ref(), Some(&pass.named), "{pass:#?}");
        assert_eq!(
            pass.read_from,
            Some(format!("file://{}", shared.path().display())),
            "{pass:#?}"
        );
        assert_eq!(
            pass.signed_by.as_ref().map(|key| format!("mldsa65 {key}")),
            Some(first_key.clone())
        );
        assert!(pass.confined.is_some() && pass.run.is_some(), "{pass:#?}");
    }
    // A shared pass that was changed since is not taken on the admission's word: the
    // chain does not hold, and says what was found.
    let kept = fs::read(&passes()[0]).unwrap();
    let mut changed: crate::shared::SharedPass = provable_records::decode(&kept).unwrap();
    changed.record = changed.record.replace("\"run\"", "\"run\" ");
    fs::write(&passes()[0], provable_records::encode(&changed).unwrap()).unwrap();
    let forged = evidence(true);
    assert!(!crate::evidence::complete(&forged), "{forged:#?}");
    let gaps = crate::evidence::gaps(&forged).join("\n");
    assert!(gaps.contains("does not verify"), "{gaps}");
    assert!(crate::evidence::complete(&evidence(false)));
    fs::write(&passes()[0], kept).unwrap();

    // What the first machine sees of its passes when it runs them again is evidence too,
    // and reaches the second the same way: the first's next gate shares each run signed,
    // once, and the second's evidence counts the runs it finds signed by a pinned key.
    let observes = |run: &str, key: &str, agreed: bool| {
        let name = provable_records::Name::new(format!("rechecks/{key}/{run}.json")).unwrap();
        let observed = crate::check::Recheck {
            key: key.into(),
            check: "compile".into(),
            pass_run: ran.run.clone(),
            run: run.into(),
            state: if agreed { "Succeeded" } else { "Failed" }.into(),
            agreed,
            outputs_agreed: None,
            observed: None,
        };
        provable_records::create(&DirectoryStore::new(first.path()), &name, &observed).unwrap();
        name
    };
    let compiled = read.requirements[0].pass.as_ref().unwrap().named.clone();
    observes("20300101T000000000Z-1", &compiled, true);
    let sharing = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!(sharing.rechecks, 1, "{sharing:?}");
    let again = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!(again.rechecks, 0, "{again:?}");
    let seen = evidence(true);
    let pass = seen.requirements[0].pass.as_ref().unwrap();
    assert_eq!((pass.runs, pass.failed, pass.elsewhere), (1, 0, 1), "{pass:#?}");
    assert!(crate::evidence::complete(&seen));
    // The first machine then sees it fail. Its own gate refuses the pass; what it shared
    // of it before stands, and once the failure is shared the second machine's chain does
    // not hold either, though no record on the second machine changed. Read on the
    // admission's word alone, it still would.
    let failed = observes("20300101T000001000Z-1", &compiled, false);
    let signer = crate::shared::Signer {
        helper: provable_trust::hardware::Helper {
            program: helper.clone(),
        },
        handle: keys.path().join("first.handle"),
    };
    let place = crate::shared::Place {
        objects: crate::objects::Objects::of(&format!("file://{}", shared.path().display())).unwrap(),
        url: format!("file://{}", shared.path().display()),
        reads: None,
        keys: vec![first_key.clone(), second_key.clone()],
    };
    let pass_name = provable_records::Name::new(format!("verdicts/{compiled}.json")).unwrap();
    let written = crate::shared::share_rechecks(
        &DirectoryStore::new(first.path()),
        &place,
        None,
        &signer,
        std::slice::from_ref(&pass_name),
    )
    .unwrap();
    assert_eq!(written, 1);
    let seen = evidence(true);
    let pass = seen.requirements[0].pass.as_ref().unwrap();
    assert_eq!((pass.runs, pass.failed, pass.elsewhere), (2, 1, 2), "{pass:#?}");
    assert!(pass.newest_failed && !crate::evidence::complete(&seen), "{seen:#?}");
    assert!(crate::evidence::complete(&evidence(false)));
    // The second machine's gate reads the same: the pass it takes from the first last
    // failed there, so it is not taken, though this machine never ran the check.
    let refused = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!refused.admission.admitted, "{:#?}", refused.admission.requirements);
    let why = refused.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("its newest run under this key failed (run 20300101T000001000Z-1, on another machine"),
        "{why}"
    );
    // A shared run that a pinned key did not sign is said, not passed over or counted.
    let shared_run = shared
        .path()
        .join(format!("provable/rechecks/{compiled}/20300101T000001000Z-1.json"));
    let kept = fs::read(&shared_run).unwrap();
    let mut changed: crate::shared::SharedRecheck = provable_records::decode(&kept).unwrap();
    changed.record = changed.record.replace("\"agreed\":false", "\"agreed\":true");
    fs::write(&shared_run, provable_records::encode(&changed).unwrap()).unwrap();
    let forged = evidence(true);
    let pass = forged.requirements[0].pass.as_ref().unwrap();
    assert!(
        pass.unseen
            .as_deref()
            .is_some_and(|why| why.contains("does not verify")),
        "{pass:#?}"
    );
    // Nor does the gate pass it over: it may say the pass failed.
    let unread = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!unread.admission.admitted);
    let why = unread.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("what was seen of it since cannot be read") && why.contains("does not verify"),
        "{why}"
    );
    // The failure is taken back out, so that what follows is as it was: the one run of it
    // again that passed is counted, and the gate admits.
    fs::remove_file(&shared_run).unwrap();
    fs::remove_file(first.path().join(failed.as_str())).unwrap();
    let held = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(held.admission.admitted, "{:#?}", held.admission.requirements);

    // A target that pins only another key takes none of them, and says which key signed.
    let unpinned = gated(second.path(), &second_routes, target(&[&second_key], Some("passes")));
    assert!(!unpinned.admission.admitted);
    let why = unpinned.admission.requirements[0].why.clone().unwrap();
    assert!(why.contains("not among the target's passKeys"), "{why}");

    // A machine whose key the target does not pin signs nothing, and says so: no gate would
    // take what it signed. Once the target pins it, the pass that was missing is shared.
    fs::remove_file(&passes()[0]).unwrap();
    let stranger = gated(first.path(), &first_routes, target(&[&second_key], Some("passes")));
    assert!(stranger.admission.admitted);
    let Some(Err(why)) = stranger.shared else {
        panic!("{:?}", stranger.shared)
    };
    assert!(why.contains("is not among the target's passKeys"), "{why}");
    assert_eq!(passes().len(), 2);
    let sharing = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!((sharing.written, sharing.there), (1, 2), "{sharing:?}");

    // A shared pass that was changed after it was signed does not verify: refused, and said.
    for path in passes() {
        let text = fs::read_to_string(&path).unwrap();
        let mut pass: crate::shared::SharedPass = provable_records::decode(text.as_bytes()).unwrap();
        pass.record = pass.record.replace("\"run\":\"", "\"run\":\"x");
        fs::write(&path, provable_records::encode(&pass).unwrap()).unwrap();
    }
    let changed = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!changed.admission.admitted);
    let why = changed.admission.requirements[0].why.clone().unwrap();
    assert!(why.contains("does not verify"), "{why}");
}

/// What is kept beside a binary cache in an object store is read and written by a GET and a
/// PUT that `curl` signs with the key and secret of the authority's profile, as the store's
/// URL names it: an object that is not there is none, one that is there is not written
/// again, and a store that refuses says what it answered and to which authority.
#[test]
fn objects_beside_a_cache_are_read_and_written_with_signed_requests() {
    use crate::objects::Objects;
    use std::io::{BufRead as _, Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let requests = seen.clone();
    // The store: it answers a request signed with the key it knows, and no other.
    std::thread::spawn(move || {
        let mut kept = std::collections::BTreeMap::<String, Vec<u8>>::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let header = |name: &str| {
                head.lines().find_map(|l| {
                    l.to_ascii_lowercase()
                        .starts_with(name)
                        .then(|| l[name.len()..].trim().to_owned())
                })
            };
            let mut body = vec![0; header("content-length:").and_then(|n| n.parse().ok()).unwrap_or(0)];
            reader.read_exact(&mut body).unwrap();
            requests.lock().unwrap().push(head.clone());
            let mut words = head.split_whitespace();
            let (method, path) = (words.next().unwrap().to_owned(), words.next().unwrap().to_owned());
            let signed = header("authorization:")
                .is_some_and(|a| a.starts_with("AWS4-HMAC-SHA256 Credential=AKEY/") && a.contains("/eu-test-1/s3/"));
            let (status, answer) = match (signed, method.as_str()) {
                (false, _) => ("403 Forbidden", b"<Code>AccessDenied</Code>".to_vec()),
                (true, "DELETE") => {
                    kept.remove(&path);
                    ("204 No Content", vec![])
                }
                (true, "PUT") => {
                    kept.insert(path, body);
                    ("200 OK", vec![])
                }
                // A listing, as an object store gives one: two names to a page, the next
                // page asked for by the token the last one gave.
                (true, _) if path.contains("?") => {
                    let query = path.split_once('?').unwrap().1;
                    let asked = |name: &str| {
                        query
                            .split('&')
                            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                            .map(|value| value.replace("%2F", "/"))
                    };
                    let prefix = format!("/bucket/{}", asked("prefix").unwrap_or_default());
                    let from: usize = asked("continuation-token").and_then(|at| at.parse().ok()).unwrap_or(0);
                    // With a delimiter, only what is directly in the folder.
                    let direct = asked("delimiter").is_some();
                    let names: Vec<&String> = kept
                        .keys()
                        .filter(|name| name.starts_with(&prefix) && !(direct && name[prefix.len()..].contains('/')))
                        .collect();
                    let mut page = String::from("<ListBucketResult>");
                    for name in names.iter().skip(from).take(2) {
                        page.push_str(&format!(
                            "<Contents><Key>{}</Key><LastModified>2026-12-20T17:00:56.224Z</LastModified></Contents>",
                            name.trim_start_matches("/bucket/")
                        ));
                    }
                    match names.len() > from + 2 {
                        true => page.push_str(&format!(
                            "<IsTruncated>true</IsTruncated><NextContinuationToken>{}</NextContinuationToken>",
                            from + 2
                        )),
                        false => page.push_str("<IsTruncated>false</IsTruncated>"),
                    }
                    page.push_str("</ListBucketResult>");
                    ("200 OK", page.into_bytes())
                }
                (true, _) => match kept.get(&path) {
                    Some(bytes) => ("200 OK", bytes.clone()),
                    None => ("404 Not Found", b"<Code>NoSuchKey</Code>".to_vec()),
                },
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                answer.len()
            )
            .unwrap();
            stream.write_all(&answer).unwrap();
        }
    });

    let keys = tempfile::tempdir().unwrap();
    let credentials = |name: &str, key: &str| {
        let file = keys.path().join(name);
        fs::write(
            &file,
            format!("[default]\naws_access_key_id = OTHER\naws_secret_access_key = other\n\n[cache]\naws_access_key_id = {key}\naws_secret_access_key = a-secret-word\n"),
        )
        .unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        provable_trust::Routes::parse(&format!("{name}={}", file.display()))
            .unwrap()
            .acquire(name)
            .unwrap()
    };
    let writer = credentials("writer", "AKEY");
    let stranger = credentials("stranger", "ZKEY");
    let objects = Objects::of(&format!(
        "s3://bucket?endpoint=http://{address}&region=eu-test-1&profile=cache"
    ))
    .unwrap();
    let name = "provable/passes/abc.json";
    assert_eq!(objects.named(name), format!("http://{address}/bucket/{name}"));

    assert_eq!(objects.get(name, Some(&writer)), Ok(None));
    assert_eq!(objects.put(name, b"{\"a\":1}\n", Some(&writer)), Ok(true));
    assert_eq!(objects.get(name, Some(&writer)), Ok(Some(b"{\"a\":1}\n".to_vec())));
    // It is there: left as it is.
    assert_eq!(objects.put(name, b"other", Some(&writer)), Ok(false));
    assert_eq!(objects.get(name, Some(&writer)), Ok(Some(b"{\"a\":1}\n".to_vec())));
    // The body's hash is what the request was signed over, and the secret is in none.
    let seen = seen.lock().unwrap().clone();
    let put = seen.iter().find(|head| head.starts_with("PUT ")).unwrap();
    use sha2::Digest as _;
    let digest: String = sha2::Sha256::digest(b"{\"a\":1}\n")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(
        put.to_ascii_lowercase()
            .contains(&format!("x-amz-content-sha256: {digest}")),
        "{put}"
    );
    assert!(seen.iter().all(|head| !head.contains("a-secret-word")), "{seen:?}");

    // What is under a folder is listed, over as many pages as the store gives, and
    // nothing of another folder is; a folder with nothing is empty.
    for run in ["a", "b", "c"] {
        let name = format!("provable/rechecks/key/{run}.json");
        assert_eq!(objects.put(&name, b"{}", Some(&writer)), Ok(true));
    }
    assert_eq!(
        objects.list("provable/rechecks/key", Some(&writer)).unwrap(),
        [
            "provable/rechecks/key/a.json",
            "provable/rechecks/key/b.json",
            "provable/rechecks/key/c.json"
        ]
    );
    assert_eq!(objects.list("provable/passes", Some(&writer)).unwrap(), [name]);
    // Listed with when each was written, only what is directly in a folder: the top, or
    // one below it.
    let written = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_797_786_056_224);
    let top = objects.listed("", Some(&writer)).unwrap();
    assert!(top.is_empty(), "{top:?}");
    assert_eq!(objects.put("abc.narinfo", b"StorePath: x", Some(&writer)), Ok(true));
    let top = objects.listed("", Some(&writer)).unwrap();
    assert_eq!(
        top,
        [crate::objects::Listed {
            name: "abc.narinfo".into(),
            written
        }]
    );
    assert_eq!(objects.listed("provable/rechecks/key", Some(&writer)).unwrap().len(), 3);
    assert_eq!(objects.listed("provable/rechecks", Some(&writer)).unwrap(), vec![]);
    // Replaced, over what is there; and deleted, which is done whether or not it was there.
    objects
        .replace("provable/holds/x/main.json", b"one", Some(&writer))
        .unwrap();
    objects
        .replace("provable/holds/x/main.json", b"two", Some(&writer))
        .unwrap();
    assert_eq!(
        objects.get("provable/holds/x/main.json", Some(&writer)),
        Ok(Some(b"two".to_vec()))
    );
    objects.delete("abc.narinfo", Some(&writer)).unwrap();
    objects.delete("abc.narinfo", Some(&writer)).unwrap();
    assert_eq!(objects.get("abc.narinfo", Some(&writer)), Ok(None));
    let refused = objects
        .delete("provable/holds/x/main.json", Some(&stranger))
        .unwrap_err();
    assert!(refused.contains("answered 403 to the authority stranger"), "{refused}");
    assert_eq!(
        objects.list("provable/rechecks/other", Some(&writer)).unwrap(),
        Vec::<String>::new()
    );
    let refused = objects.list("provable/passes", Some(&stranger)).unwrap_err();
    assert!(refused.contains("answered 403 to the authority stranger"), "{refused}");

    // Refused: what the store answered, and to whom; with no credentials, said so.
    let refused = objects.get(name, Some(&stranger)).unwrap_err();
    assert!(
        refused.contains("answered 403 to the authority stranger") && refused.contains("AccessDenied"),
        "{refused}"
    );
    let refused = objects.put("provable/passes/new.json", b"x", None).unwrap_err();
    assert!(
        refused.contains("answered 403 to a request with no credentials"),
        "{refused}"
    );
    // An authority whose file has no such profile: said, and nothing is asked.
    let other = Objects::of(&format!("s3://bucket?endpoint=http://{address}&profile=absent")).unwrap();
    let refused = other.get(name, Some(&writer)).unwrap_err();
    assert!(
        refused.contains("no key and secret for the profile \"absent\""),
        "{refused}"
    );

    // Other shapes of URL: a folder, a store with no endpoint, and a kind that keeps none.
    assert_eq!(
        Objects::of("file:///srv/cache?x=1"),
        Ok(Objects::Folder("/srv/cache".into()))
    );
    assert_eq!(
        Objects::of("s3://b?region=eu-west-1").unwrap().named("n"),
        "https://b.s3.eu-west-1.amazonaws.com/n"
    );
    assert!(
        Objects::of("https://cache.example")
            .unwrap_err()
            .contains("neither a folder")
    );
}

/// Where a service manager owns the socket, the follower takes the hints that are waiting
/// when it starts, however many, and a socket with none waiting gives none: nothing of
/// provable's stays running to listen.
#[test]
fn the_hints_waiting_on_a_handed_over_socket_are_taken_at_once() {
    use crate::hint::{drain, send};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    assert_eq!(drain(&listener), 0);
    for _ in 0..3 {
        assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    }
    assert_eq!(drain(&listener), 3);
    assert_eq!(drain(&listener), 0);
    // It still listens: the next hint waits for the next start.
    assert!(send(std::slice::from_ref(&address))[0].1.is_ok());
    assert_eq!(drain(&listener), 1);
}

/// Declared authorities: the keys a configuration declares are made on the machine that
/// holds them, where its routes say, and their public keys put in `authorities.lock`; one
/// already there is adopted, one that differs from the lock is said and never re-pinned. The
/// first lock stands as committed; after it, a key new or replaced stands only when a key the
/// parent's lock trusts to endorse (one that asks for its holder) signed for it, the prompt
/// naming what is trusted. A removed key needs nothing. A key held here that is missing or
/// is not the lock's is drift, said by name.
#[test]
fn declared_authorities_are_made_locked_and_endorsed_by_a_key_already_trusted() {
    use crate::authorities::{Declared, Lock, drift, endorse, judge, sync};
    let flake = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let routes_file = keys.path().join("routes.json");
    let routes_of = |names: &[&str]| {
        let authorities: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| {
                (
                    name.to_string(),
                    serde_json::json!({ "domain": "home", "form": "hardware", "source": keys.path().join(format!("{name}.handle")) }),
                )
            })
            .collect();
        fs::write(
            &routes_file,
            serde_json::json!({ "schema": "provable.routes.v1", "helper": helper, "authorities": authorities })
                .to_string(),
        )
        .unwrap();
        provable_trust::Routes::read(&routes_file).unwrap()
    };
    let declare = |holder: &str, presence: bool| Declared {
        holder: holder.into(),
        algorithm: Some("mldsa65".into()),
        presence,
    };
    let mut declared: std::collections::BTreeMap<String, Declared> = [
        ("owner".to_owned(), declare("mac", true)),
        ("approver".to_owned(), declare("mac", true)),
        ("elsewhere".to_owned(), declare("box", true)),
    ]
    .into();
    let routes = routes_of(&["owner", "approver", "deploy"]);
    let whats = |synced: Vec<crate::authorities::Synced>| -> Vec<(String, String)> {
        synced.into_iter().map(|s| (s.authority, s.what)).collect()
    };

    // Keys only, as an activation runs it: the keys are made, and the lock is not written;
    // again, they are here and not in the lock.
    let made = whats(crate::authorities::make_keys(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(
        made,
        [("approver".into(), "made".into()), ("owner".into(), "made".into())]
    );
    assert!(keys.path().join("owner.handle").exists() && !flake.path().join("authorities.lock").exists());
    let again = whats(crate::authorities::make_keys(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(again[0].1, "unlocked");
    fs::remove_file(keys.path().join("owner.handle")).unwrap();
    fs::remove_file(keys.path().join("approver.handle")).unwrap();
    // Made here, where the routes say, and locked; another machine's is not this one's.
    let synced = whats(sync(flake.path(), &declared, "mac", &routes).unwrap());
    assert_eq!(
        synced,
        [("approver".into(), "made".into()), ("owner".into(), "made".into())]
    );
    assert!(provable_trust::hardware::asks_presence(
        &keys.path().join("owner.handle")
    ));
    let first = Lock::read(flake.path()).unwrap();
    assert_eq!(first.authorities.keys().collect::<Vec<_>>(), ["approver", "owner"]);
    assert!(first.authorities["owner"].public.starts_with("mldsa65 "));
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[0].1,
        "unchanged"
    );
    // The first lock stands as committed.
    assert_eq!(judge(&Lock::default(), &first).unwrap(), None);

    // A new key: made and locked, and not trusted until a trusted key endorses it.
    declared.insert("deploy".into(), declare("mac", false));
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[1],
        ("deploy".into(), "made".into())
    );
    let unendorsed = Lock::read(flake.path()).unwrap();
    assert_eq!(
        judge(&first, &unendorsed).unwrap().as_deref(),
        Some("deploy is new or replaced, and nothing endorsed it")
    );
    // A key that does not ask for its holder endorses nothing.
    let refused = endorse(flake.path(), "deploy", "deploy", Some(routes_file.to_str().unwrap())).unwrap_err();
    assert!(refused.contains("may not endorse"), "{refused}");
    endorse(flake.path(), "deploy", "owner", Some(routes_file.to_str().unwrap())).unwrap();
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|l| l.starts_with("trust ") && l.ends_with(" as deploy, held by mac")),
        "{said}"
    );
    let endorsed = Lock::read(flake.path()).unwrap();
    assert_eq!(judge(&first, &endorsed).unwrap(), None);
    // The endorsement covers that key: another put in its place does not verify; an
    // endorser the parent does not trust is refused.
    let mut swapped = endorsed.clone();
    swapped.authorities.get_mut("deploy").unwrap().public = first.authorities["owner"].public.clone();
    assert!(judge(&first, &swapped).unwrap().unwrap().contains("does not verify"));
    let mut stranger = endorsed.clone();
    stranger
        .authorities
        .get_mut("deploy")
        .unwrap()
        .endorsement
        .as_mut()
        .unwrap()
        .by = "deploy".into();
    assert!(
        judge(&first, &stranger)
            .unwrap()
            .unwrap()
            .contains("does not trust to endorse")
    );
    // Removing one needs nothing.
    let mut fewer = first.clone();
    fewer.authorities.remove("approver");
    assert_eq!(judge(&first, &fewer).unwrap(), None);

    // Drift: a key here that is missing, or another than the lock's; sync says so and leaves
    // the lock as it is.
    assert_eq!(drift(&endorsed, &routes), Vec::<String>::new());
    fs::remove_file(keys.path().join("approver.handle")).unwrap();
    fs::copy(keys.path().join("deploy.handle"), keys.path().join("owner.handle")).unwrap();
    let drifted = drift(&endorsed, &routes);
    assert_eq!(drifted.len(), 2, "{drifted:?}");
    assert!(drifted[0].starts_with("approver's key, which authorities.lock has, is not here"));
    assert!(drifted[1].starts_with("owner's key here") && drifted[1].contains("is not the one authorities.lock has"));
    declared.remove("approver");
    let refused = sync(flake.path(), &declared, "mac", &routes).unwrap_err();
    assert!(
        refused.contains("owner: the key at") && refused.contains("does not ask"),
        "{refused}"
    );
    fs::copy(keys.path().join("deploy.handle"), keys.path().join("other.handle")).unwrap();
    let (handle, _) = provable_trust::hardware::Helper {
        program: helper.clone(),
    }
    .make_key_asking("mldsa65")
    .unwrap();
    fs::write(keys.path().join("owner.handle"), handle).unwrap();
    assert_eq!(
        whats(sync(flake.path(), &declared, "mac", &routes).unwrap())[1],
        ("owner".into(), "differs".into())
    );
    assert_eq!(Lock::read(flake.path()).unwrap(), endorsed);
    // Held here, with no route that says where: an error, nothing made.
    declared.insert("unrouted".into(), declare("mac", true));
    let refused = sync(flake.path(), &declared, "mac", &routes).unwrap_err();
    assert!(refused.contains("routes name no route for it"), "{refused}");
}

/// A target that requires its authorities (`authorities = true`): the gate judges the
/// commit's `authorities.lock` against its parent's, a requirement like a check's. The
/// first lock is admitted as committed; a key added without an endorsement is refused,
/// saying which; endorsed by a key the parent trusted, admitted.
#[test]
fn the_gate_refuses_a_key_no_trusted_key_endorsed() {
    use crate::authorities::{Declared, endorse, sync};
    use crate::gate::{GateOptions, gate};
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let helper = post_quantum_helper(keys.path());
    let routes_file = keys.path().join("routes.json");
    let source = |name: &str| keys.path().join(format!("{name}.handle"));
    fs::write(
        &routes_file,
        serde_json::json!({ "schema": "provable.routes.v1", "helper": helper, "authorities": {
            "owner": { "form": "hardware", "source": source("owner") },
            "deploy": { "form": "hardware", "source": source("deploy") },
        } })
        .to_string(),
    )
    .unwrap();
    let routes = provable_trust::Routes::read(&routes_file).unwrap();
    let declare = |presence: bool| Declared {
        holder: "mac".into(),
        algorithm: Some("mldsa65".into()),
        presence,
    };
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    nix.targets.borrow_mut().insert(
        "main".into(),
        crate::nix::Target {
            checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
            authorities: true,
            ..Default::default()
        },
    );
    let gated = |message: &str| {
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        *nix.head.borrow_mut() = Some(git(&["rev-parse", "HEAD"]));
        check(
            &nix,
            &Options {
                flake: repo.path().into(),
                state: state.clone(),
                only: vec![],
                cache: no_cache(),
                interrupted: Default::default(),
                recheck: false,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap();
        let report = gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.clone(),
                target: "main".into(),
                commit: None,
                cache: Default::default(),
                cache_root: PathBuf::from("/nonexistent/provable-cache"),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap();
        let requirement = report
            .admission
            .requirements
            .iter()
            .find(|r| r.kind == "authorities")
            .cloned()
            .unwrap();
        (report.admission.admitted, requirement.why.unwrap_or_default())
    };
    // The first lock: admitted as committed.
    sync(
        repo.path(),
        &[("owner".to_owned(), declare(true))].into(),
        "mac",
        &routes,
    )
    .unwrap();
    assert_eq!(gated("Trust the owner"), (true, String::new()));
    // A key added that nothing endorsed: refused, saying which.
    let both = [
        ("owner".to_owned(), declare(true)),
        ("deploy".to_owned(), declare(false)),
    ]
    .into();
    sync(repo.path(), &both, "mac", &routes).unwrap();
    assert_eq!(
        gated("Add a deploy key"),
        (false, "deploy is new or replaced, and nothing endorsed it".into())
    );
    // Endorsed by the owner, whom the parent trusted: admitted.
    endorse(repo.path(), "deploy", "owner", Some(routes_file.to_str().unwrap())).unwrap();
    assert_eq!(gated("Endorse the deploy key"), (true, String::new()));
}

/// Root on a machine: a request runs only once a key the machine pins, one that asks for
/// its holder, signed for it: an approval of that request, whose prompt names the command,
/// or a live grant of a declared scope that covers the command and its asker, for at most
/// the machine's limit. A revocation voids what was signed before it. A request for another
/// machine, one that ended or lasts too long, or one that already ran is refused; anything
/// else waits. Real signatures, real commands, run once each and recorded; and the service
/// answers over its socket.
#[test]
fn root_runs_only_what_a_pinned_key_approved_or_granted_by_name() {
    use crate::root::{Answer, Asked, Config, Decision, Request, Service, decide, matches};
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // A person's key, its handle and routes: the owner's asks for them; another does not.
    let person = |name: &str, presence: bool| {
        let (handle, public) = match presence {
            true => made.make_key_asking("mldsa65").unwrap(),
            false => made.make_key_of("mldsa65").unwrap(),
        };
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "root": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (routes.display().to_string(), public)
    };
    let (owner, owner_public) = person("owner", true);
    let (stranger, stranger_public) = person("stranger", true);
    let (careless, careless_public) = person("careless", false);
    // The command run as root: a script of the test's own, which says its words (a NixOS
    // machine has no `/bin/echo`), written `/bin/echo` below for reading.
    let say = keys.path().join("say");
    fs::write(&say, "#!/bin/sh\necho \"$@\"\n").unwrap();
    fs::set_permissions(&say, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let say = say.display().to_string();
    let config = Config {
        machine: "m1".into(),
        approved_by: vec![owner_public, careless_public],
        scopes: [("services".to_owned(), vec![format!("{say} restart *")])].into(),
        grant_limit: 86_400,
    };
    let state = tempfile::tempdir().unwrap();
    let service = Service::new(config.clone(), state.path().into());
    let words = |command: &str| {
        command
            .replace("/bin/echo", &say)
            .split(' ')
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let asked = |command: &str, by: &str| Request::new("m1", &words(command), by).unwrap();
    let ran = |answer: Answer| match answer {
        Answer::Ran(ran) => *ran,
        other => panic!("not run: {other:?}"),
    };

    // Asked: it waits, and is pending.
    let restart = asked("/bin/echo restart web", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(restart.clone())),
        Answer::Waiting(restart.id.clone())
    );
    assert_eq!(service.answer(Asked::Pending), Answer::Pending(vec![restart.clone()]));
    // Approved by a key the machine does not pin: refused, and still waiting.
    let theirs = crate::root::approval(&restart, "root", Some(&stranger)).unwrap();
    assert!(matches!(service.answer(Asked::Approve(theirs)), Answer::Refused(why) if why.contains("pins")));
    assert!(!stranger_public.is_empty());
    // A pinned key that does not ask for its holder signs nothing for root.
    let refused = crate::root::approval(&restart, "root", Some(&careless)).unwrap_err();
    assert!(refused.contains("does not ask for its holder's presence"), "{refused}");
    // Approved by the owner, whose prompt named the command: it runs, once, recorded.
    let approved = crate::root::approval(&restart, "root", Some(&owner)).unwrap();
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line == format!("run `{say} restart web` as root on m1 (asked by agent-1)")),
        "{said}"
    );
    let first = ran(service.answer(Asked::Approve(approved.clone())));
    assert_eq!(
        (first.exit_code, first.tail.clone(), first.authorized_by.as_str()),
        (Some(0), vec!["restart web".to_owned()], "approval")
    );
    // Asked again, or its approval sent again: what it came to, not a second run.
    assert_eq!(ran(service.answer(Asked::Status(restart.id.clone()))), first);
    assert_eq!(ran(service.answer(Asked::Ask(restart.clone()))), first);
    assert_eq!(ran(service.answer(Asked::Approve(approved))), first);
    assert_eq!(service.answer(Asked::Pending), Answer::Pending(vec![]));

    // A grant of the services scope to agent-1 for an hour: its requests in scope run
    // without a prompt each; another asker's, or a command outside the scope, wait.
    let declared = match service.answer(Asked::Declared) {
        Answer::Declared(declared) => declared,
        other => panic!("{other:?}"),
    };
    let granted = crate::root::grant(&declared, "services", Some("agent-1"), 3600, "root", Some(&owner)).unwrap();
    assert!(matches!(service.answer(Asked::Grant(granted)), Answer::Granted(_)));
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line == format!("let agent-1 run as root on m1 for 1 hours: {say} restart *")),
        "{said}"
    );
    let db = ran(service.answer(Asked::Ask(asked("/bin/echo restart db", "agent-1"))));
    assert!(db.authorized_by.starts_with("grant grants/"), "{db:?}");
    let other = asked("/bin/echo restart db", "agent-2");
    assert_eq!(
        service.answer(Asked::Ask(other.clone())),
        Answer::Waiting(other.id.clone())
    );
    let outside = asked("/bin/echo remove db", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(outside.clone())),
        Answer::Waiting(outside.id.clone())
    );
    // A grant longer than the machine's limit, or of a scope it does not declare, is not made.
    assert!(crate::root::grant(&declared, "services", None, 86_401, "root", Some(&owner)).is_err());
    assert!(crate::root::grant(&declared, "anything", None, 60, "root", Some(&owner)).is_err());

    // Revoked: what was signed before authorizes nothing.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let revoked = crate::root::revocation("m1", "root", Some(&owner)).unwrap();
    assert!(matches!(service.answer(Asked::Revoke(revoked)), Answer::Revoked(_)));
    let after = asked("/bin/echo restart cache", "agent-1");
    assert_eq!(
        service.answer(Asked::Ask(after.clone())),
        Answer::Waiting(after.id.clone())
    );

    // Refused outright: another machine's, one that ended, one that lasts too long.
    let elsewhere = Request::new("m2", &words("/bin/echo hi"), "agent-1").unwrap();
    assert!(matches!(service.answer(Asked::Ask(elsewhere)), Answer::Refused(why) if why.contains("not m1")));
    let mut ended = asked("/bin/echo hi", "agent-1");
    ended.issued -= 1000;
    ended.expires -= 1000;
    assert!(
        matches!(decide(&config, state.path(), &ended, ended.expires + 1), Decision::Refused(why) if why.contains("ended"))
    );
    let mut long = asked("/bin/echo hi", "agent-1");
    long.expires += 1;
    assert!(
        matches!(decide(&config, state.path(), &long, long.issued), Decision::Refused(why) if why.contains("at most"))
    );

    // The patterns: `*` one word, a last `**` any number, every other word itself.
    let command = words("systemctl restart web");
    assert!(matches("systemctl restart *", &command) && matches("systemctl **", &command));
    assert!(!matches("systemctl *", &command) && !matches("systemctl stop *", &command));
    assert!(matches("systemctl restart web **", &command));

    // Over its socket: one message, one answer. A socket's path is short (about a hundred
    // bytes), and a check's folders are deep, so it is named from the state folder: this test
    // runs in a process of its own.
    std::env::set_current_dir(state.path()).unwrap();
    let socket = PathBuf::from("root.sock");
    let serving = std::sync::Arc::new(Service::new(config.clone(), state.path().into()));
    {
        let socket = socket.clone();
        std::thread::spawn(move || crate::root::serve(serving, &socket));
    }
    let mut answered = None;
    for _ in 0..100 {
        if let Ok(answer) = crate::root::ask(&socket, &Asked::Declared) {
            answered = Some(answer);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(answered, Some(Answer::Declared(config)));
}

/// The requests for root that wait on another machine are left where this machine's status
/// reads them (status asks no machine): each not yet ended is said, with what approves it,
/// and wants a person; one that ended, or was approved from here, is not said.
#[test]
fn status_says_the_requests_for_root_that_wait_for_this_machines_approval() {
    use crate::root::{Request, forget_pending, pending_seen, publish_pending};
    let cache = tempfile::tempdir().unwrap();
    let words = |command: &str| command.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let waits = Request::new("box", &words("systemctl restart web"), "agent-1").unwrap();
    let mut ended = Request::new("box", &words("systemctl restart db"), "agent-2").unwrap();
    ended.issued -= 1000;
    ended.expires -= 1000;
    let now = (waits.issued * 1000) as i64;
    let status = || crate::status::status_of(&[], Some(cache.path()), None, None, now);
    assert_eq!(status().level, crate::status::Level::Ok);

    // Nothing waits and nothing was left: nothing changed. Then something does; asked
    // again with the same answer, nothing is written and nothing changed.
    assert!(!publish_pending(cache.path(), "box", &[]).unwrap());
    let both = [ended.clone(), waits.clone()];
    assert!(publish_pending(cache.path(), "box", &both).unwrap());
    assert!(!publish_pending(cache.path(), "box", &both).unwrap());
    assert_eq!(
        pending_seen(cache.path(), waits.issued),
        [("box".to_owned(), waits.clone())]
    );
    let seen = status();
    assert_eq!(seen.level, crate::status::Level::Attention);
    assert_eq!(seen.machine.root_pending.len(), 1);
    let pending = &seen.machine.root_pending[0];
    assert_eq!(
        (
            pending.host.as_str(),
            pending.command.as_str(),
            pending.asked_by.as_str()
        ),
        ("box", "systemctl restart web", "agent-1")
    );
    assert_eq!(pending.approve, format!("provable root approve box {}", waits.id));
    assert!(seen.reasons[0].starts_with("machine: root on box: `systemctl restart web`, asked by agent-1"));
    assert!(
        crate::status::said(&seen)
            .iter()
            .any(|line| line.starts_with("attention: root on box: `systemctl restart web`")),
    );
    // Past its end, it is no longer said; approved from here, it is taken out at once.
    let later = crate::status::status_of(&[], Some(cache.path()), None, None, (waits.expires as i64 + 1) * 1000);
    assert_eq!(later.level, crate::status::Level::Ok);
    assert!(forget_pending(cache.path(), "box", &waits.id));
    assert!(!forget_pending(cache.path(), "box", &waits.id));
    assert_eq!(status().level, crate::status::Level::Ok);
    // A host's name that could not name a file is refused.
    assert!(publish_pending(cache.path(), "../box", &[]).is_err());
}

/// Real commands and real signatures: a deploy command that will not act on its own exits 77
/// and names what it would do, and the deployment is held. The agent does not call it again
/// until something authorizes that id: an approval a pinned key signed, or a blessing of the
/// scope the command judged it within together with a confirmation. The command is then
/// given the id, and what it does is recorded with what authorized it. An approval of another
/// id, by another key, changed after it was signed, expired or revoked authorizes nothing,
/// and `status` says why.
#[test]
fn a_held_deployment_waits_for_an_approval_a_pinned_key_signed() {
    use crate::deploy::{
        Deployment, NotDeployed, Outcome, Ran, RunOptions, WaitOptions, approve, bless, confirm, revoke, run, status,
        wait, want,
    };
    use crate::hold::{Kind, Signing};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // A person's key, as their machine's routes have it; and one the deployment does not pin.
    // The owner's asks for them at each signature.
    let person = |name: &str, presence: bool| {
        let (handle, public) = match presence {
            true => made.make_key_asking("mldsa65").unwrap(),
            false => made.make_key_of("mldsa65").unwrap(),
        };
        assert_eq!(handle.starts_with("mldsa65-presence:"), presence);
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "approver": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (routes.display().to_string(), public)
    };
    let (routes, pinned) = person("owner", true);
    let (other_routes, other) = person("other", false);
    assert!(provable_trust::hardware::asks_presence(
        &keys.path().join("owner.handle")
    ));
    assert!(!provable_trust::hardware::asks_presence(
        &keys.path().join("other.handle")
    ));

    // The command: holds for the id in `plan` until it is given that id as approved, then
    // has nothing left to do. It notes what it was given each time it is called.
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let command = bin.join("apply");
    fs::write(
        &command,
        "#!/bin/sh\nd=$(dirname \"$0\")\necho \"${PROVABLE_DEPLOY_APPROVED:-none}\" >> \"$d/calls\"\n\
         id=$(cat \"$d/plan\")\n\
         if [ \"$id\" = none ]; then exit 0; fi\n\
         if [ \"${PROVABLE_DEPLOY_APPROVED:-}\" = \"$id\" ] && [ ! -e \"$d/stubborn\" ]; then\n\
           echo \"applied $id\"; echo none > \"$d/plan\"; exit 0\n\
         fi\n\
         cat \"$d/report\" > \"$PROVABLE_DEPLOY_REPORT\"\nexit 77\n",
    )
    .unwrap();
    fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let plans = |id: &str, within: bool| {
        fs::write(bin.join("plan"), id).unwrap();
        fs::write(
            bin.join("report"),
            serde_json::json!({ "held": {
                "id": id, "summary": format!("{id}: 2 to add"), "scope": "bounds-1", "within_scope": within,
            }})
            .to_string(),
        )
        .unwrap();
    };
    let calls = || -> Vec<String> {
        fs::read_to_string(bin.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    let wanting = |path: &str, key: &str, routes: &str| Deployment {
        name: "stack".into(),
        repository: None,
        target: "main".into(),
        commit: "c1".into(),
        path: path.into(),
        command: command.display().to_string(),
        log: None,
        timeout: None,
        verify: None,
        retry_interval: None,
        qualified_authority: None,
        routes: Some(routes.into()),
        qualified_remote: None,
        approved_by: vec![key.into()],
        approve_authority: Some("approver".into()),
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: crate::deploy::STATE,
    };
    let wanted = wanting("/nix/store/one", &pinned, &routes);
    let (by_hand, forced, agent) = (
        RunOptions {
            agent: false,
            force: false,
        },
        RunOptions {
            agent: false,
            force: true,
        },
        RunOptions {
            agent: true,
            force: false,
        },
    );
    let signing = Signing {
        authority: None,
        routes: None,
    };
    let dir = root.join("stack");
    let now = std::time::SystemTime::now;

    // Held: recorded with what is held, not pending, not done.
    plans("plan-1", true);
    assert!(want(&root, &wanted).unwrap());
    let Ran::Attempted {
        outcome: Outcome::Held,
        record: Some(first),
        held: Some(hold),
        authorized: None,
        ..
    } = run(&root, "stack", &by_hand).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (hold.id.as_str(), hold.scope.as_deref(), hold.within_scope),
        ("plan-1", Some("bounds-1"), true)
    );
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("records").join(&first)).unwrap()).unwrap();
    assert_eq!(
        (&record["schema"], &record["outcome"], &record["held"]["id"]),
        (
            &serde_json::json!("provable.deploy.v2"),
            &serde_json::json!("held"),
            &serde_json::json!("plan-1")
        )
    );
    let said = status(&root, "stack").unwrap();
    let held = said.held.clone().unwrap();
    assert!(!said.done && !said.pending, "{said:?}");
    assert_eq!(
        (held.held.record.as_str(), &held.authorization.by),
        (first.as_str(), &None)
    );

    // The agent leaves it be, and a wait ends at once saying what to approve.
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(not.is_empty(), "{not:?}");
    assert_eq!(calls(), ["none"]);
    let waiting = WaitOptions {
        commit: None,
        qualified: false,
        timeout: std::time::Duration::from_secs(30),
        poll: std::time::Duration::from_millis(20),
    };
    let Err(NotDeployed::Held(why)) = wait(&root, "stack", &waiting).unwrap() else {
        panic!()
    };
    assert!(
        why.contains("plan-1: 2 to add") && why.contains("provable deploy approve stack --id plan-1"),
        "{why}"
    );

    // Only the id held now is approved, and only by a key the deployment pins.
    let refused = approve(&root, "stack", "plan-0", None, &signing).unwrap_err();
    assert!(refused.contains("is held for plan-1"), "{refused}");
    let refused = approve(
        &root,
        "stack",
        "plan-1",
        None,
        &Signing {
            authority: None,
            routes: Some(&other_routes),
        },
    )
    .unwrap_err();
    assert!(refused.contains("not among the deployment's approvedBy"), "{refused}");
    let refused = approve(&root, "stack", "plan-1", Some(2 * 86_400), &signing).unwrap_err();
    assert!(refused.contains("at most 86400 seconds"), "{refused}");
    // An approval the other key did sign (for a deployment that pinned it) authorizes nothing here.
    crate::hold::approve(
        &dir,
        &wanting("/nix/store/one", &other, &other_routes),
        "plan-1",
        None,
        &signing,
    )
    .unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.len() == 1 && not[0].contains("which the deployment's approvedBy does not pin"),
        "{not:?}"
    );

    // Approved: pending again, so the agent runs. The owner's key asked them, saying what
    // they approve; the other's, which does not ask, said nothing.
    let (approval, _, _) = approve(&root, "stack", "plan-1", Some(3600), &signing).unwrap();
    assert!(status(&root, "stack").unwrap().pending);
    let said = fs::read_to_string(keys.path().join("said")).unwrap();
    assert!(
        said.lines()
            .any(|line| line.starts_with("approve plan-1 for deployment stack (")),
        "{said}"
    );
    // The same approval with a later end, which nobody signed, and one read after it ended.
    let mut changed: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("approvals").join(&approval)).unwrap()).unwrap();
    changed["expires"] = serde_json::json!(changed["expires"].as_u64().unwrap() + 60);
    fs::write(dir.join("approvals/zz-changed.json"), changed.to_string()).unwrap();
    let held = crate::hold::current(&dir, &wanted).unwrap().unwrap();
    let found = crate::hold::authorization(&dir, &wanted, &held, now(), &crate::shared::verifies);
    assert_eq!(
        found.by.as_ref().map(|by| (by.kind, by.token.as_str())),
        Some((Kind::Approval, approval.as_str()))
    );
    assert!(
        found
            .not
            .iter()
            .any(|why| why.contains("zz-changed.json") && why.contains("does not verify")),
        "{:?}",
        found.not
    );
    let later = now() + std::time::Duration::from_secs(2 * 86_400);
    assert_eq!(
        crate::hold::authorization(&dir, &wanted, &held, later, &crate::shared::verifies).by,
        None
    );
    fs::remove_file(dir.join("approvals/zz-changed.json")).unwrap();

    // The command is given the id, acts, and the record names the approval.
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        record: Some(applied),
        authorized: Some(by),
        output,
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("applied plan-1"), "{output}");
    assert_eq!((by.kind, by.token.as_str()), (Kind::Approval, approval.as_str()));
    assert_eq!(calls(), ["none", "plan-1"]);
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("records").join(&applied)).unwrap()).unwrap();
    assert_eq!(record["authorized"]["token"], serde_json::json!(approval));
    let said = status(&root, "stack").unwrap();
    assert!(said.done && said.held.is_none(), "{said:?}");

    // What was approved is not what the command would do by the time it runs: it is given
    // the approved id, does nothing, and holds for the new one, which that approval is not of.
    plans("plan-2", true);
    assert!(matches!(
        run(&root, "stack", &forced).unwrap(),
        Ran::Attempted {
            outcome: Outcome::Held,
            ..
        }
    ));
    assert!(!status(&root, "stack").unwrap().done);
    approve(&root, "stack", "plan-2", None, &signing).unwrap();
    plans("plan-3", true);
    let Ran::Attempted {
        outcome: Outcome::Held,
        held: Some(hold),
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert_eq!(hold.id, "plan-3");
    assert_eq!(calls().last().unwrap(), "plan-2");
    assert_eq!(fs::read_to_string(bin.join("plan")).unwrap(), "plan-3");

    // A blessing of the scope covers it once someone confirms it.
    bless(&root, "stack", "bounds-1", None, &signing).unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.iter()
            .any(|why| why.contains("provable deploy confirm stack --id plan-3"))
            && not
                .iter()
                .any(|why| why.contains("is of plan-2, and what is held now is plan-3")),
        "{not:?}"
    );
    assert!(confirm(&root, "stack", "plan-2", "a reviewer").is_err());
    confirm(&root, "stack", "plan-3", "a reviewer").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Deployed,
        authorized: Some(by),
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        (by.kind, by.confirmed_by.as_deref()),
        (Kind::Blessing, Some("a reviewer"))
    );
    assert_eq!(calls().last().unwrap(), "plan-3");

    // What the command says is outside the scope is not covered, confirmed or not.
    plans("plan-4", false);
    run(&root, "stack", &forced).unwrap();
    confirm(&root, "stack", "plan-4", "a reviewer").unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(
        not.iter().any(|why| why.contains("the command says this is not")),
        "{not:?}"
    );

    // Revoked: the blessing covers nothing, though the command now says it is within it.
    // (Four were unexpired: three approvals and the blessing.)
    assert_eq!(revoke(&root, "stack", "the owner").unwrap(), 4);
    plans("plan-4", true);
    run(&root, "stack", &by_hand).unwrap();
    let Ran::Held(_, not) = run(&root, "stack", &agent).unwrap() else {
        panic!()
    };
    assert!(not.is_empty(), "{not:?}");
    let before = calls().len();

    // A command that holds for the very id it was given as approved has failed.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    approve(&root, "stack", "plan-4", None, &signing).unwrap();
    fs::write(bin.join("stubborn"), "").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        output,
        ..
    } = run(&root, "stack", &agent).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("the id it was given as approved"), "{output}");
    assert_eq!(calls().len(), before + 1);
    // As has one that says it is held and names nothing.
    fs::write(bin.join("plan"), "plan-5").unwrap();
    fs::write(bin.join("report"), "{}").unwrap();
    let Ran::Attempted {
        outcome: Outcome::Failed,
        output,
        ..
    } = run(&root, "stack", &by_hand).unwrap()
    else {
        panic!()
    };
    assert!(output.contains("its report names nothing held"), "{output}");

    // Another wanted path ends the hold: it was for the path wanted then.
    assert!(status(&root, "stack").unwrap().held.is_some());
    assert!(want(&root, &wanting("/nix/store/two", &pinned, &routes)).unwrap());
    assert!(status(&root, "stack").unwrap().held.is_none());
}

/// What `proofs/hold.lean` proves of the decision, asked of the code's: it is a function of
/// the records it is given, and no signature, file or clock is read to make it. A token
/// that would release a hold does not when its key is not pinned, when it is of another
/// id or path, when it was issued by the second of a revocation, when it is signed for
/// longer than its kind may be, or, a blessing, until the command says the plan is within
/// its scope and someone confirmed it.
#[test]
fn the_holds_decision_is_a_function_of_the_records() {
    use crate::deploy::Deployment;
    use crate::hold::{APPROVAL_LIMIT, BLESSING_LIMIT, Held, Hold, Judged, Kind, Standing, Token, judged};
    let wanted = Deployment {
        name: "stack".into(),
        repository: None,
        target: "main".into(),
        commit: "c0ffee".into(),
        path: "/nix/store/one".into(),
        command: "/nix/store/apply".into(),
        log: None,
        timeout: None,
        verify: None,
        retry_interval: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: crate::deploy::STATE,
    };
    let held = Held {
        path: wanted.path.clone(),
        command: wanted.command.clone(),
        commit: wanted.commit.clone(),
        hold: Hold {
            id: "plan-1".into(),
            summary: "one change".into(),
            scope: Some("routine".into()),
            within_scope: true,
        },
        since: String::new(),
        record: String::new(),
    };
    let now = 1_000_000;
    let approval = Token {
        kind: Kind::Approval,
        deployment: "stack".into(),
        target: "main".into(),
        path: Some(wanted.path.clone()),
        covers: "plan-1".into(),
        issued: now - 10,
        expires: now + 600,
        algorithm: "mldsa65".into(),
        public: "KEY".into(),
        signature: String::new(),
    };
    let blessing = Token {
        kind: Kind::Blessing,
        path: None,
        covers: "routine".into(),
        ..approval.clone()
    };
    let standing = Standing {
        revoked: None,
        confirmed: false,
    };
    let confirmed = Standing {
        confirmed: true,
        ..standing
    };
    let ask = |keys: &[&str], held: &Held, standing: &Standing, token: &Token| {
        judged(keys, &wanted, held, standing, now, token)
    };
    let refused = |judged: Judged| matches!(judged, Judged::Not(_));
    assert_eq!(ask(&["KEY"], &held, &standing, &approval), Judged::IfSigned);
    // No pinned key, or another: no release.
    assert!(refused(ask(&[], &held, &standing, &approval)));
    assert!(refused(ask(&["OTHER"], &held, &standing, &approval)));
    // An approval is of one plan, for one path.
    let mut replanned = held.clone();
    replanned.hold.id = "plan-2".into();
    assert!(refused(ask(&["KEY"], &replanned, &standing, &approval)));
    let mut moved = held.clone();
    moved.path = "/nix/store/two".into();
    assert!(refused(ask(&["KEY"], &moved, &standing, &approval)));
    // A revocation voids what was issued up to its second, and nothing after it.
    let revoked = |at| Standing {
        revoked: Some(at),
        ..standing
    };
    assert_eq!(ask(&["KEY"], &held, &revoked(approval.issued), &approval), Judged::Void);
    assert_eq!(
        ask(&["KEY"], &held, &revoked(approval.issued - 1), &approval),
        Judged::IfSigned
    );
    // Expired, or signed for longer than its kind may be.
    let ended = Token {
        expires: now,
        ..approval.clone()
    };
    assert_eq!(ask(&["KEY"], &held, &standing, &ended), Judged::Void);
    let long = Token {
        expires: approval.issued + APPROVAL_LIMIT + 1,
        ..approval.clone()
    };
    assert!(refused(ask(&["KEY"], &held, &standing, &long)));
    let long_blessing = Token {
        expires: blessing.issued + BLESSING_LIMIT,
        ..blessing.clone()
    };
    assert_eq!(ask(&["KEY"], &held, &confirmed, &long_blessing), Judged::IfSigned);
    // A blessing: the command's word that the plan is within its scope, and a confirmation.
    assert!(refused(ask(&["KEY"], &held, &standing, &blessing)));
    assert_eq!(ask(&["KEY"], &held, &confirmed, &blessing), Judged::IfSigned);
    let mut outside = held.clone();
    outside.hold.within_scope = false;
    assert!(refused(ask(&["KEY"], &outside, &confirmed, &blessing)));
    let mut elsewhere = held.clone();
    elsewhere.hold.scope = Some("other".into());
    assert!(refused(ask(&["KEY"], &elsewhere, &confirmed, &blessing)));
}

/// Reuse claims that a check with a pass under its key would pass if it ran. `--recheck`
/// tries the claim: the check runs though it has a pass, and what it observed is recorded.
/// A command that reads what its key does not hold passes, is reused while that changes,
/// and is caught by the recheck: the failure says it contradicts a pass under the same key,
/// and that pass is not reused here again.
#[test]
fn a_recheck_runs_a_pass_again_and_records_whether_it_held() {
    use crate::check::{Tally, observed, tally};
    use crate::gate::{GateOptions, gate};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // What the command reads is no input of the check: its key does not hold it. It is in
    // the store's folder because a check reads nothing of the home folder, and where a check
    // runs these tests every temporary folder is inside its home.
    let flag = store.path().join("flag");
    let tool = acts(store.path(), "tool", &["file $1 absent"]);
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            command: vec![tool.clone(), flag.display().to_string()],
            realise: vec![],
            ..spec("unit", &tool, &src)
        }],
    );
    let run = |recheck: bool| {
        check(
            &nix,
            &Options {
                flake: PathBuf::from("."),
                state: state.path().into(),
                only: vec![],
                cache: no_cache(),
                interrupted: Default::default(),
                recheck,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap()
    };
    let none = Tally::default();
    let tallied = |rechecked, contradicted| Tally {
        rechecked,
        contradicted,
        outputs_differed: 0,
    };
    // A first run has no pass to recheck, asked or not.
    let first = run(true);
    assert_eq!(states(&first), [("unit".into(), State::Succeeded)], "{first:#?}");
    assert_eq!(first.rechecked, Some((none, none)));
    let reused = run(false);
    assert_eq!(states(&reused), [("unit".into(), State::Reused)]);
    assert_eq!(reused.rechecked, None);

    // Run again though it has a pass: it holds, and that is recorded.
    let held = run(true);
    let record = &held.outcomes[0].record;
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["reuse"]["outcome"], "recheck");
    assert_eq!(record.output["reuse"]["run"], first.run.as_str());
    assert_eq!(record.output["recheck"]["agreed"], true);
    assert_eq!(held.rechecked, Some((tallied(1, 0), tallied(1, 0))));
    let key = record.key.clone().unwrap();
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(format!("rechecks/{key}/{}.json", held.run))).unwrap())
            .unwrap();
    assert_eq!(recorded["schema"], "provable.recheck.v2");
    // No observer watched it, and it says nothing of one.
    assert!(recorded.get("observed").is_none(), "{recorded}");
    assert_eq!(recorded["pass_run"], first.run.as_str());
    assert_eq!(recorded["agreed"], true);

    // What the command reads changes, and its key does not: the pass is reused, wrongly.
    fs::write(&flag, "").unwrap();
    assert_eq!(states(&run(false)), [("unit".into(), State::Reused)]);

    // The recheck catches it, and says what it means.
    let caught = run(true);
    let record = &caught.outcomes[0].record;
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "check_failed");
    assert!(
        cause.summary.starts_with(&format!(
            "unit passed in run {} and failed now under the same key",
            first.run
        )),
        "{}",
        cause.summary
    );
    assert_eq!(cause.details["contradicts"]["pass_run"], first.run.as_str());
    assert_eq!(caught.rechecked, Some((tallied(1, 1), tallied(2, 1))));
    assert_eq!(tally(state.path()), tallied(2, 1));
    let store_of = provable_records::DirectoryStore::new(state.path());
    let seen = observed(&store_of, &key);
    assert_eq!((seen.runs, seen.failed), (2, 1));
    assert_eq!(seen.newest_failed.as_deref(), Some(caught.run.as_str()));

    // The newest run under the key decides, for the gate as for a check. Its newest run
    // failed: the gate refuses the commit by that check, and says what would mend it.
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = crate::nix::Target {
        checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = || {
        gate(
            &nix,
            &GateOptions {
                flake: PathBuf::from("."),
                state: state.path().into(),
                target: "main".into(),
                commit: None,
                cache: Default::default(),
                cache_root: PathBuf::from("/nonexistent/provable-cache"),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
        .admission
    };
    let refused = gated();
    assert!(!refused.admitted);
    let why = refused.requirements[0].why.clone().unwrap();
    assert!(
        why.contains(&format!("its newest run under this key failed (run {})", caught.run))
            && why.contains("1 of 2 runs since its pass failed")
            && why.contains("run provable prove unit again"),
        "{why}"
    );

    // The check runs, asked or not, since its pass is not taken, and says why.
    fs::remove_file(&flag).unwrap();
    let after = run(false);
    let record = &after.outcomes[0].record;
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["reuse"]["outcome"], "contradicted");
    assert_eq!(record.output["reuse"]["by"], caught.run.as_str());
    assert!(
        record.output["reuse_summary"]
            .as_str()
            .unwrap()
            .contains("was contradicted by run")
    );
    // That run is one more observation, and the newest: the pass is taken again, by a
    // check and by the gate, which says what the pass has been seen to do.
    assert_eq!(tally(state.path()), tallied(3, 1));
    assert_eq!(observed(&store_of, &key).newest_failed, None);
    assert_eq!(states(&run(false)), [("unit".into(), State::Reused)]);
    let admitted = gated();
    assert!(admitted.admitted, "{admitted:#?}");
    let evidence = admitted.requirements[0].evidence.clone().unwrap();
    assert!(
        evidence.ends_with("; of 3 runs under this key since, 1 failed and the newest passed"),
        "{evidence}"
    );
}

/// A target may require a check of a system the gating machine is not. Such a check passes
/// on a machine of that system, which shares its pass signed; the gate asks, as for a
/// build, and waits for the pass under the key its own evaluation names. Without a wait it
/// refuses at once and says where a pass would come from.
#[test]
fn the_gate_waits_for_another_systems_passes() {
    use crate::gate::{GateOptions, gate};
    use crate::nix::{CacheOverride, Target};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let here = tempfile::tempdir().unwrap();
    let there = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    let machine = |name: &str| {
        let (handle, public) = made.make_key_of("mldsa65").unwrap();
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "passes": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (provable_trust::Routes::read(&routes).unwrap(), public)
    };
    let (gating_routes, gating_key) = machine("gating");
    let (other_routes, other_key) = machine("other");
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    *nix.head.borrow_mut() = Some("c0ffee".into());
    // The one check is required of the other system only.
    let target = Target {
        checks: [("other-system".to_owned(), vec!["unit".to_owned()])].into(),
        pass_keys: vec![gating_key.clone(), other_key.clone()],
        pass_authority: Some("passes".into()),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let gated = |state: &Path, shared: &Path, routes: &provable_trust::Routes, wait: u64| {
        gate(
            &nix,
            &GateOptions {
                flake: PathBuf::from("."),
                state: state.into(),
                target: "main".into(),
                commit: None,
                cache: CacheOverride {
                    url: Some(format!("file://{}", shared.display())),
                    public_keys: vec!["test-1:key".into()],
                    routes: routes.clone(),
                },
                cache_root: cache.path().into(),
                wait: std::time::Duration::from_millis(wait),
                wait_poll: std::time::Duration::from_millis(10),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };

    // The machine of the other system checks and gates, into a cache of its own for now:
    // admitted there on its own pass, which it shares.
    let its_state = tempfile::tempdir().unwrap();
    *nix.system.borrow_mut() = "other-system".into();
    let ran = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: its_state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let its = gated(its_state.path(), there.path(), &other_routes, 0);
    assert!(its.admission.admitted && its.waited.is_empty(), "{:#?}", its.admission);
    assert_eq!(its.shared.unwrap().unwrap().written, 1);

    // The gating machine, with no wait: refused at once, saying where a pass comes from.
    *nix.system.borrow_mut() = "test-system".into();
    let state = tempfile::tempdir().unwrap();
    let report = gated(state.path(), here.path(), &gating_routes, 0);
    assert!(!report.admission.admitted && report.waited.is_empty());
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("none shared") && why.contains("a machine of that system"),
        "{why}"
    );

    // With a wait, and the pass arriving during it: admitted on the pass the other machine
    // signed, and the record says what was waited for. No request could be signed here (the
    // target names no channel), which the wait says and survives.
    nix.shares.set(Some((3, there.path().into(), here.path().into())));
    let report = gated(state.path(), here.path(), &gating_routes, 30_000);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 1);
    let evidence = report.admission.requirements[0].evidence.clone().unwrap();
    assert!(evidence.contains("made on another machine"), "{evidence}");
    assert_eq!(report.waited.len(), 1);
    let waited = &report.waited[0];
    assert!(
        waited.passes && waited.held && waited.system == "other-system",
        "{waited:?}"
    );
    // The admission's record keeps the wait: for which system, for what, how long, and
    // that it was met. How long an answer took is read from the record afterwards.
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(state.path().join(report.record.as_str())).unwrap()).unwrap();
    assert_eq!(recorded["schema"], "provable.admission.v7");
    let kept = &recorded["waited"][0];
    assert_eq!(
        (&kept["system"], &kept["what"], &kept["met"]),
        (
            &serde_json::json!("other-system"),
            &serde_json::json!("passes"),
            &serde_json::json!(true)
        ),
        "{recorded:#}"
    );
    assert_eq!(kept["seconds"], waited.seconds);

    // A pass that is shared and cannot be read is not one still coming: a gate told to wait
    // a minute looks a few times, finds the same thing, and stops, saying what it could not
    // read, where it used to wait its whole time (time to explain, case 28).
    let spoiled = tempfile::tempdir().unwrap();
    copy_tree(there.path(), spoiled.path());
    let passes = spoiled.path().join("provable/passes");
    let shared = fs::read_dir(&passes).unwrap().next().unwrap().unwrap().path();
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&shared).unwrap()).unwrap();
    // The signature of another message: whole, and not of this pass.
    let signature: String = record["signature"].as_str().unwrap().chars().rev().collect();
    record["signature"] = signature.into();
    fs::write(&shared, record.to_string()).unwrap();
    let unread = tempfile::tempdir().unwrap();
    let began = std::time::Instant::now();
    let report = gated(unread.path(), spoiled.path(), &gating_routes, 60_000);
    assert!(
        began.elapsed() < std::time::Duration::from_secs(20),
        "it waited {:?} on a pass it could not read",
        began.elapsed()
    );
    assert!(!report.admission.admitted, "{:#?}", report.admission);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(why.starts_with("its pass cannot be read: "), "{why}");
    let waited = &report.waited[0];
    assert!(waited.passes && !waited.held, "{waited:?}");
    assert!(
        waited
            .said
            .as_deref()
            .unwrap()
            .starts_with("a pass it shared cannot be read here"),
        "{waited:?}"
    );

    // A target may say how long its gates wait, for a gate told nothing: a fresh machine,
    // told no wait, still waits and is admitted on the pass that is shared.
    nix.targets.borrow_mut().get_mut("main").unwrap().wait = Some(30);
    let fresh = tempfile::tempdir().unwrap();
    let nowhere = tempfile::tempdir().unwrap();
    nix.shares.set(Some((2, there.path().into(), nowhere.path().into())));
    let report = gated(fresh.path(), nowhere.path(), &gating_routes, 0);
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert!(report.waited[0].passes && report.waited[0].held, "{:?}", report.waited);
    // A gate that publishes nothing never waits, whatever the target says. It makes its own
    // system's part for a gate elsewhere, which is the one that waits: two that each waited
    // for the other's passes before sharing its own would both give up first.
    let lone = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();
    let began = std::time::Instant::now();
    let report = gate(
        &nix,
        &GateOptions {
            flake: PathBuf::from("."),
            state: lone.path().into(),
            target: "main".into(),
            commit: None,
            cache: CacheOverride {
                url: Some(format!("file://{}", empty.path().display())),
                public_keys: vec!["test-1:key".into()],
                routes: gating_routes.clone(),
            },
            cache_root: cache.path().into(),
            wait: Default::default(),
            wait_poll: std::time::Duration::from_millis(10),
            publish: false,
            hints: vec![],
        },
    )
    .unwrap();
    assert!(
        !report.admission.admitted && report.waited.is_empty(),
        "{:?}",
        report.waited
    );
    assert!(began.elapsed() < std::time::Duration::from_secs(10));
    nix.targets.borrow_mut().get_mut("main").unwrap().wait = None;
    // A pass that never arrives: the wait ends, and the commit is refused as without one.
    let other = store.path().join("src2");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("a.txt"), "two\n").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &pass, &other)];
    let report = gated(state.path(), here.path(), &gating_routes, 50);
    assert!(!report.admission.admitted);
    assert!(report.waited[0].passes && !report.waited[0].held, "{:?}", report.waited);
    // No machine said it took the request, and the refusal says that: it is no machine's
    // work, which is not the same as a machine that is slow.
    assert_eq!(report.waited[0].taken, None);
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("no machine of other-system said it took the request"),
        "{why}"
    );
    // The machine that builds for it says so when it takes the request, signed where its
    // passes are shared, once. The gate that waits then says a machine is working on it,
    // and since when: silence from a machine at work, and no longer anyone's guess.
    let taking = GateOptions {
        flake: PathBuf::from("."),
        state: its_state.path().into(),
        target: "main".into(),
        commit: None,
        cache: CacheOverride {
            url: Some(format!("file://{}", here.path().display())),
            public_keys: vec!["test-1:key".into()],
            routes: other_routes.clone(),
        },
        cache_root: cache.path().into(),
        wait: Default::default(),
        wait_poll: Default::default(),
        publish: false,
        hints: vec![],
    };
    *nix.system.borrow_mut() = "other-system".into();
    assert_eq!(crate::gate::taking(&nix, &taking), Ok(true));
    assert_eq!(crate::gate::taking(&nix, &taking), Ok(false), "said once");
    *nix.system.borrow_mut() = "test-system".into();
    let report = gated(state.path(), here.path(), &gating_routes, 50);
    assert!(!report.admission.admitted && !report.waited[0].held);
    let taken = report.waited[0].taken.clone().expect("a machine took it");
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains(&format!(
            "a machine of other-system took the request at {taken} and had not answered when the wait ended"
        )),
        "{why}"
    );

    // The machine that was asked says what became of its part when it judges, signed, where
    // its passes are shared. A check that failed there ends the wait of the gate that asked:
    // it stops at once and says what that machine said, where it would have waited its whole
    // time and known only that no pass came.
    // Its command says each test's result as it ends, as a test runner's relay does.
    let failing = acts(
        store.path(),
        "failing",
        &[
            "event test name=app::adds outcome=passed",
            "event test name=app::divides outcome=failed seconds:=1.5",
            // One that is no test event, though it says it is; and one of another kind.
            "event test name=app::odd outcome=exploded",
            "event progress done:=1",
            "warn FAIL a line that only looks like a failed test",
            "exit 3",
        ],
    );
    let third = store.path().join("src3");
    fs::create_dir(&third).unwrap();
    fs::write(third.join("a.txt"), "three\n").unwrap();
    *nix.specs.borrow_mut() = vec![spec("unit", &failing, &third)];
    *nix.system.borrow_mut() = "other-system".into();
    let ran = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: its_state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(!ran.all_passed());
    // A recheck started behind that run has a step of the check too, which ran nothing:
    // it is not the run that says how the check ended at this commit. (It was once read as
    // that, and the gate that asked was told only that there was no pass.)
    let behind = its_state.path().join("runs/20990101T000000000Z-1");
    fs::create_dir_all(behind.join("steps")).unwrap();
    fs::write(
        behind.join("run.json"),
        r#"{"schema":"provable.run.v1","run":"20990101T000000000Z-1","pid":1,"started":"2099-01-01T00:00:00.000Z","command":"recheck","checks":["unit"]}"#,
    )
    .unwrap();
    fs::write(behind.join("steps/01_unit.json"), r#"{"state":"NotStarted"}"#).unwrap();
    let judged = gate(
        &nix,
        &GateOptions {
            flake: PathBuf::from("."),
            state: its_state.path().into(),
            target: "main".into(),
            commit: None,
            cache: CacheOverride {
                url: Some(format!("file://{}", here.path().display())),
                public_keys: vec!["test-1:key".into()],
                routes: other_routes.clone(),
            },
            cache_root: cache.path().into(),
            wait: Default::default(),
            wait_poll: Default::default(),
            publish: false,
            hints: vec![],
        },
    )
    .unwrap();
    assert_eq!(judged.answered, Some(Ok(true)), "{:?}", judged.answered);
    *nix.system.borrow_mut() = "test-system".into();
    let began = std::time::Instant::now();
    let report = gated(state.path(), here.path(), &gating_routes, 60_000);
    assert!(!report.admission.admitted);
    assert!(
        began.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
    let said = report.waited[0].said.clone().unwrap();
    assert!(said.starts_with("check unit: "), "{said}");
    let why = report.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.starts_with("the machine of other-system that was asked says it is not met there: "),
        "{why}"
    );
    // Which tests failed there is read from what the step said of each, into the type it
    // was sent as: the one that failed by name, and nothing a log line merely looks like.
    // What said it was a test event and does not read as one is counted, not passed over.
    assert!(
        why.contains("1 tests failed: app::divides") && !why.contains("app::adds") && !why.contains("only looks like"),
        "{why}"
    );
    assert!(
        why.contains("1 of its test events could not be read as one") && !why.contains("app::odd"),
        "{why}"
    );
}

/// A recheck behind a run tries passes again in the time it is given, where an answer is
/// worth most: a check whose pass failed a recheck before, then one never tried, then the
/// least tried. It runs nothing for the first time, starts nothing once its time is up, and
/// two of one checkout do not run together.
#[test]
fn a_recheck_behind_a_run_tries_passes_in_the_time_it_is_given() {
    use crate::recheck::{Rechecked, order, run};
    let seen: std::collections::BTreeMap<String, (usize, usize)> = [
        ("fmt".to_owned(), (3, 0)),
        ("clippy".to_owned(), (1, 0)),
        ("tests.one".to_owned(), (2, 1)),
        ("tests.two".to_owned(), (2, 0)),
    ]
    .into();
    let names: Vec<String> = ["clippy", "compile", "fmt", "proofs", "tests"]
        .map(str::to_owned)
        .into();
    assert_eq!(
        order(&names, &seen),
        [vec!["tests"], vec!["compile", "proofs"], vec!["clippy", "fmt"]]
    );

    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![spec("first", &pass, &src), spec("second", &pass, &src)],
    );
    let options = |only: &[&str]| Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: only.iter().map(|name| name.to_string()).collect(),
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // Only `first` has a pass.
    assert!(check(&nix, &options(&["first"])).unwrap().all_passed());
    let mut reports = vec![];
    let behind = |seconds: u64, reports: &mut Vec<Vec<(String, State)>>| {
        run(
            &nix,
            &options(&[]),
            std::time::Duration::from_secs(seconds),
            &mut |report| reports.push(states(report)),
        )
        .unwrap()
    };
    // Its pass is tried again; the check that never passed is not run for the first time.
    let done = behind(60, &mut reports);
    assert_eq!((done.tally.rechecked, done.tally.contradicted), (1, 0), "{done:?}");
    assert_eq!(
        reports,
        [[
            ("first".to_owned(), State::Succeeded),
            ("second".to_owned(), State::NotStarted)
        ]]
    );
    assert!(find_pass_of(state.path(), "second").is_none());
    // No time: nothing is started.
    reports.clear();
    let done = behind(0, &mut reports);
    assert_eq!(done, Rechecked::default());
    assert!(reports.is_empty());

    // While one recheck of the checkout runs, another does nothing; and a run in the
    // checkout stops the one that runs, which here is this test's own process playing it.
    let flake = PathBuf::from(".").canonicalize().unwrap();
    let lock = crate::recheck::lock_file(cache.path(), &flake);
    let mut holder = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::a_recheck_that_holds_its_lock", "--nocapture"])
        .env(RECHECK_LOCK, &lock)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while fs::read_to_string(&lock).is_ok_and(|named| named.trim() != holder.id().to_string()) {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the holder never said so"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(behind(60, &mut reports).another);
    assert!(reports.is_empty());
    assert!(crate::recheck::give_way(cache.path(), &flake).is_some());
    assert!(!holder.wait().unwrap().success(), "it was told to end");
    // Nothing runs now: nothing to stop, and no process is signalled.
    assert_eq!(crate::recheck::give_way(cache.path(), &flake), None);
}

/// The variable that makes this test binary, run again, hold a recheck's lock as a recheck
/// does: the lock's file.
const RECHECK_LOCK: &str = "PROVABLE_TEST_RECHECK_LOCK";

/// No test of its own: what this binary does when a test started it to hold a recheck's
/// lock. Without the variable it does nothing.
#[test]
fn a_recheck_that_holds_its_lock() {
    use std::io::Write as _;
    let Ok(file) = std::env::var(RECHECK_LOCK) else {
        return;
    };
    let mut lock = File::options().read(true).write(true).open(file).unwrap();
    lock.lock().unwrap();
    lock.set_len(0).unwrap();
    writeln!(lock, "{}", std::process::id()).unwrap();
    std::thread::sleep(std::time::Duration::from_secs(100));
}

/// The pass of the check `name` in `state`, if it has one.
fn find_pass_of(state: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(state.join("verdicts"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|file| fs::read_to_string(file).is_ok_and(|pass| pass.contains(&format!("\"check\":\"{name}\""))))
}

/// A recheck starts first what is expected to end in the time it has: a check that took
/// longer than that when it passed waits, however early its turn, and is then the one thing
/// started that may run past the time, so that it is tried at all.
#[test]
fn a_recheck_starts_what_fits_its_time_before_what_does_not() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let quick = acts(store.path(), "quick", &[]);
    let slow = acts(store.path(), "slow", &["sleep 1.5"]);
    // `a_slow` is declared first, and so reached first: both are quick, in the order checks
    // run in.
    let nix = FakeNix::new(
        store.path(),
        vec![spec("a_slow", &slow, &src), spec("b_quick", &quick, &src)],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let passed = check(&nix, &options).unwrap();
    assert!(passed.all_passed());
    // The time left is the test's, and does not pass: between how long the quick check took
    // when it passed and how long the slow one did, as their records say. So the quick one
    // fits and the slow one does not, however busy the machine was or is.
    let took = |name: &str| -> f64 {
        let outcome = passed.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        let phases = outcome.record.output["phases"].as_array().unwrap();
        phases.iter().filter_map(|phase| phase["seconds"].as_f64()).sum()
    };
    let (quick_took, slow_took) = (took("b_quick"), took("a_slow"));
    assert!(
        quick_took < slow_took,
        "the slow check sleeps: {quick_took} {slow_took}"
    );
    let left = (quick_took + slow_took) / 2.0;
    let mut reports = vec![];
    let done = crate::recheck::run_while(&nix, &options, &|| left, &mut |report| {
        let said: Vec<(String, State, String)> = report
            .outcomes
            .iter()
            .map(|outcome| {
                let why = outcome.record.cause.as_ref().map(|cause| cause.summary.clone());
                (outcome.name.clone(), outcome.record.state, why.unwrap_or_default())
            })
            .collect();
        reports.push(said);
    })
    .unwrap();
    assert_eq!(reports.len(), 2, "{reports:#?}");
    // In its turn the slow check is passed over, with why, and the quick one is tried.
    let (name, state_of, why) = &reports[0][0];
    assert_eq!((name.as_str(), *state_of), ("a_slow", State::NotStarted));
    assert!(
        why.contains("was not tried again yet: it took ") && why.contains("s when it passed"),
        "{why}"
    );
    assert_eq!(
        (reports[0][1].0.as_str(), reports[0][1].1),
        ("b_quick", State::Succeeded)
    );
    // Then, with time left, the slow one alone, though it is not expected to end in it.
    assert_eq!(reports[1].len(), 1, "{reports:#?}");
    assert_eq!(
        (reports[1][0].0.as_str(), reports[1][0].1),
        ("a_slow", State::Succeeded)
    );
    assert_eq!(done.tally.rechecked, 2);
}

/// What a machine knows of itself is read from one file: where its binary cache is, how it
/// has its authorities, which machines it tells to look. A machine with no such file knows
/// nothing from it, and a file that is not one says why.
#[test]
fn a_machine_says_what_it_knows_of_itself_in_one_file() {
    use crate::machine::{Machine, read};
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("machine.json");
    assert_eq!(read(&file).unwrap(), Machine::default());
    fs::write(
        &file,
        r#"{"schema":"provable.machine.v1","binary_cache":"file:///cache","authorities":"/etc/routes.json","hints":["builder:7377","other:7377"]}"#,
    )
    .unwrap();
    assert_eq!(
        read(&file).unwrap(),
        Machine {
            binary_cache: Some("file:///cache".into()),
            authorities: Some("/etc/routes.json".into()),
            hints: vec!["builder:7377".into(), "other:7377".into()],
            takers: vec![],
        }
    );
    fs::write(&file, r#"{"schema":"provable.routes.v1"}"#).unwrap();
    let why = read(&file).unwrap_err();
    assert!(
        why.contains("machine.json") && why.contains("provable.machine.v1"),
        "{why}"
    );
}

/// A launchd that is slow to let a job go, as the real one is: after `bootout` it still has
/// the job for a number of looks, and a `bootstrap` in that time fails as the real one's
/// does. What the restart steps were written for.
struct SlowLaunchd {
    loaded: std::cell::Cell<bool>,
    process: std::cell::Cell<Option<u32>>,
    /// How many more looks find the job after it was told to go.
    leaving: std::cell::Cell<u32>,
    /// How many looks a job takes to go.
    slow: u32,
    /// Whether a started job runs as a process.
    runs: bool,
    /// Whether what it starts exits at once, as a program does that finds a copy of itself
    /// already running outside the agent: seen running once, then not.
    quits: bool,
    calls: RefCell<Vec<String>>,
}

impl SlowLaunchd {
    fn new(loaded: bool, slow: u32, runs: bool) -> SlowLaunchd {
        SlowLaunchd {
            loaded: std::cell::Cell::new(loaded),
            process: std::cell::Cell::new((loaded && runs).then_some(100)),
            leaving: std::cell::Cell::new(0),
            slow,
            runs,
            quits: false,
            calls: RefCell::new(vec![]),
        }
    }
    fn started(&self) {
        self.loaded.set(true);
        let next = self.process.get().unwrap_or(100) + 1;
        self.process.set(self.runs.then_some(next));
    }
}

impl crate::service::Launchd for SlowLaunchd {
    fn print(&self, _: &str) -> Option<String> {
        if self.leaving.get() > 0 {
            self.leaving.set(self.leaving.get() - 1);
            return Some("state = exiting\n".into());
        }
        self.loaded.get().then(|| match self.process.get() {
            Some(process) => {
                if self.quits {
                    self.process.set(None);
                }
                format!("state = running\n\tpid = {process}\n")
            }
            None => "state = not running\n\tlast exit code = 0\n".into(),
        })
    }
    fn bootout(&self, _: &str) -> Result<(), String> {
        self.calls.borrow_mut().push("bootout".into());
        self.loaded.set(false);
        self.process.set(None);
        self.leaving.set(self.slow);
        Ok(())
    }
    fn bootstrap(&self, _: &str, _: &Path) -> Result<(), String> {
        self.calls.borrow_mut().push("bootstrap".into());
        if self.leaving.get() > 0 {
            return Err("Bootstrap failed: 5: Input/output error".into());
        }
        self.started();
        Ok(())
    }
    fn kickstart(&self, _: &str) -> Result<(), String> {
        self.calls.borrow_mut().push("kickstart".into());
        self.started();
        Ok(())
    }
}

/// A service is restarted in stages that are each confirmed. A job that is slow to go is
/// waited out before it is loaded again, where loading it at once fails and leaves it
/// unloaded; one that never goes is a failure at that stage, with its property list as it
/// was; only what changed is done; a service that should be running is confirmed to run as
/// a new process and still to be running a while later; what replaces its program runs
/// while it is stopped; and an agent that is idle may be left idle.
#[test]
fn a_service_is_restarted_in_stages_that_are_each_confirmed() {
    use crate::service::{Agent, Did, Hands, Stage, remove, restart};
    let folder = tempfile::tempdir().unwrap();
    let plist = folder.path().join("declared.plist");
    let installed = folder.path().join("agents/app.plist");
    fs::create_dir(folder.path().join("agents")).unwrap();
    fs::write(&plist, "new").unwrap();
    fs::set_permissions(&plist, fs::Permissions::from_mode(0o444)).unwrap();
    fs::write(&installed, "old").unwrap();
    let settle = std::time::Duration::from_secs(2);
    let agent = |running: bool| Agent {
        label: "app".into(),
        domain: "gui/501".into(),
        plist: plist.clone(),
        installed: installed.clone(),
        running: running.then_some(settle),
        if_running: false,
        while_stopped: None,
        program: None,
        within: std::time::Duration::from_secs(10),
    };
    // Waiting is counted, not done; and what is run while stopped is recorded.
    let looks = std::cell::Cell::new(0u32);
    let pause = |_: std::time::Duration| looks.set(looks.get() + 1);
    let ran: RefCell<Vec<String>> = RefCell::new(vec![]);
    let swap_ok = std::cell::Cell::new(true);
    let run = |command: &[String]| {
        ran.borrow_mut().push(command.join(" "));
        if swap_ok.get() {
            Ok(())
        } else {
            Err("install ended with exit status: 1".into())
        }
    };
    // The processes that run the program outside its agent, and whether they end when asked.
    let copies: RefCell<Vec<u32>> = RefCell::new(vec![]);
    let ends = std::cell::Cell::new(true);
    let running = |_: &Path| copies.borrow().clone();
    let end = |process: u32| {
        if ends.get() {
            copies.borrow_mut().retain(|copy| *copy != process);
        }
    };
    let hands = Hands {
        pause: &pause,
        run: &run,
        running: &running,
        end: &end,
    };

    // Its property list changed and the job takes five looks to go: it is waited out, the
    // list replaced as the declared one is kept, the job loaded, and it runs as another
    // process, still there after the settle.
    let launchd = SlowLaunchd::new(true, 5, true);
    let did = restart(&launchd, &agent(true), &hands).unwrap();
    assert_eq!(*launchd.calls.borrow(), ["bootout", "bootstrap"]);
    assert!(did.did == Did::Replaced && did.was_loaded);
    assert_eq!((did.before, did.now), (Some(100), Some(101)));
    assert_eq!(fs::read_to_string(&installed).unwrap(), "new");
    assert_eq!(fs::metadata(&installed).unwrap().permissions().mode() & 0o777, 0o444);
    let stages: Vec<Stage> = did.took.iter().map(|(stage, _)| *stage).collect();
    assert_eq!(stages, [Stage::Stop, Stage::Swap, Stage::Start, Stage::Confirm]);
    // Five looks for it to go, and one wait to see it settle.
    assert_eq!(looks.get(), 6);

    // One that never goes: a failure at that stage, nothing loaded over it, and its
    // property list as it was.
    fs::set_permissions(&installed, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(&installed, "old").unwrap();
    let launchd = SlowLaunchd::new(true, u32::MAX, true);
    let failed = restart(&launchd, &agent(true), &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Stop);
    assert!(failed.why.contains("still has gui/501/app 10s after"), "{}", failed.why);
    assert_eq!(*launchd.calls.borrow(), ["bootout"]);
    assert_eq!(fs::read_to_string(&installed).unwrap(), "old");

    // The same property list: restarted in place, never unloaded.
    fs::write(&installed, "new").unwrap();
    let launchd = SlowLaunchd::new(true, 5, true);
    let did = restart(&launchd, &agent(true), &hands).unwrap();
    assert_eq!(*launchd.calls.borrow(), ["kickstart"]);
    assert!(did.did == Did::Restarted && did.now == Some(101));

    // Found unloaded, as a restart that was walked away from leaves it: loaded.
    let launchd = SlowLaunchd::new(false, 5, true);
    let did = restart(&launchd, &agent(true), &hands).unwrap();
    assert_eq!(*launchd.calls.borrow(), ["bootstrap"]);
    assert!(did.did == Did::Loaded && !did.was_loaded && did.now.is_some());

    // What it starts exits at once, because the program already runs outside the agent: it
    // ran as a new process for an instant, and the restart restarted nothing. That is a
    // failure to confirm, which says what launchd last said of it.
    let mut launchd = SlowLaunchd::new(false, 0, true);
    launchd.quits = true;
    let failed = restart(&launchd, &agent(true), &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Confirm);
    assert!(
        failed
            .why
            .contains("started as process 101 and was not running as it 2s later")
            && failed.why.contains("last exit code = 0")
            && failed.why.contains("already runs outside the agent"),
        "{}",
        failed.why
    );

    // One that should be running and is only loaded: not confirmed. One that need not run
    // (started when something asks) is confirmed by being loaded.
    let launchd = SlowLaunchd::new(false, 0, false);
    let failed = restart(&launchd, &agent(true), &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Confirm);
    assert!(failed.why.contains("loaded and not running"), "{}", failed.why);
    let launchd = SlowLaunchd::new(false, 0, false);
    assert!(restart(&launchd, &agent(false), &hands).is_ok());

    // An agent that is loaded, unchanged and not running is left so, when asked: one that
    // an interval starts is not started for having a new program to start.
    let launchd = SlowLaunchd::new(true, 0, false);
    let idle = Agent {
        if_running: true,
        ..agent(false)
    };
    assert_eq!(restart(&launchd, &idle, &hands).unwrap().did, Did::Left);
    assert!(launchd.calls.borrow().is_empty());
    // One that runs is restarted all the same.
    let launchd = SlowLaunchd::new(true, 0, true);
    assert_eq!(restart(&launchd, &idle, &hands).unwrap().did, Did::Restarted);

    // What replaces its program runs while it is stopped, between the stop that was waited
    // out and the start, though its property list is the same.
    let launchd = SlowLaunchd::new(true, 3, true);
    let swapping = Agent {
        while_stopped: Some(vec!["install".into(), "the app".into()]),
        ..agent(true)
    };
    let did = restart(&launchd, &swapping, &hands).unwrap();
    assert_eq!(*launchd.calls.borrow(), ["bootout", "bootstrap"]);
    assert_eq!(*ran.borrow(), ["install the app"]);
    assert_eq!(did.did, Did::Replaced);
    // When that command fails the agent is left stopped, and that is said.
    swap_ok.set(false);
    let launchd = SlowLaunchd::new(true, 3, true);
    let failed = restart(&launchd, &swapping, &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Swap);
    assert!(
        failed.why.contains("left stopped") && failed.why.contains("exit status: 1"),
        "{}",
        failed.why
    );
    assert_eq!(*launchd.calls.borrow(), ["bootout"]);
    swap_ok.set(true);

    // A copy of the program that a person opened is not the agent's to stop, and what is
    // swapped would be swapped under it: told the program's place, the stop ends it too,
    // before the command runs, and says so.
    ran.borrow_mut().clear();
    *copies.borrow_mut() = vec![777];
    let launchd = SlowLaunchd::new(true, 0, true);
    let placed = Agent {
        program: Some(PathBuf::from("/Applications/app.app/Contents/MacOS/app")),
        ..swapping.clone()
    };
    let did = restart(&launchd, &placed, &hands).unwrap();
    assert_eq!(did.outside, [777]);
    assert!(copies.borrow().is_empty());
    assert_eq!(*ran.borrow(), ["install the app"]);
    // One that does not end when asked: a failure to stop, and nothing is swapped.
    ran.borrow_mut().clear();
    *copies.borrow_mut() = vec![778];
    ends.set(false);
    let launchd = SlowLaunchd::new(true, 0, true);
    let failed = restart(&launchd, &placed, &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Stop);
    assert!(failed.why.contains("started outside its agent"), "{}", failed.why);
    assert!(ran.borrow().is_empty());
    // And one that runs beside the agent's after the start: not confirmed.
    let launchd = SlowLaunchd::new(true, 0, true);
    let beside = Agent {
        while_stopped: None,
        ..placed.clone()
    };
    let failed = restart(&launchd, &beside, &hands).unwrap_err();
    assert_eq!(failed.stage, Stage::Confirm);
    assert!(failed.why.contains("which its agent did not start"), "{}", failed.why);
    copies.borrow_mut().clear();
    ends.set(true);

    // A property list that cannot be read is said before anything is stopped.
    let launchd = SlowLaunchd::new(true, 0, true);
    let missing = Agent {
        plist: folder.path().join("no_such.plist"),
        ..agent(true)
    };
    assert_eq!(restart(&launchd, &missing, &hands).unwrap_err().stage, Stage::Swap);
    assert!(launchd.calls.borrow().is_empty());

    // Taken away: unloaded, waited out, and its property list removed. A second time there
    // is nothing to take away, which is said and is no failure.
    let launchd = SlowLaunchd::new(true, 3, true);
    let within = std::time::Duration::from_secs(10);
    assert!(remove(&launchd, "gui/501", "app", &installed, within, &pause).unwrap());
    assert_eq!(*launchd.calls.borrow(), ["bootout"]);
    assert!(!installed.exists());
    assert!(!remove(&launchd, "gui/501", "app", &installed, within, &pause).unwrap());
    assert_eq!(
        crate::service::pid("\tstate = running\n\tpid = 4242\n\tprogram = /bin/x\n"),
        Some(4242)
    );
}

/// What a check is started behind on Linux: the whole filesystem read-only, a `/dev` and a
/// `/proc` of its own, each of its folders to write, a process namespace, and, with its
/// network cut, a network namespace; then the command, after `--`.
#[test]
fn the_namespaces_of_a_check_hold_only_its_folders_to_write() {
    let folders = [PathBuf::from("/scratch/run"), PathBuf::from("/slot")];
    let start = crate::confine::namespaces("/store/bin/bwrap", &folders, true, false, None);
    assert_eq!(
        start,
        [
            "/store/bin/bwrap",
            "--die-with-parent",
            "--unshare-pid",
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--bind",
            "/scratch/run",
            "/scratch/run",
            "--bind",
            "/slot",
            "/slot",
            "--unshare-net",
            "--"
        ]
    );
    // A check that declares a network keeps the machine's.
    let open = crate::confine::namespaces("/store/bin/bwrap", &folders, false, false, None);
    assert!(!open.contains(&"--unshare-net".to_owned()) && open.last().unwrap() == "--");
    // A check that declares it uses the graphics processor has the machine's render
    // devices in its `/dev`, laid over it; one that does not has none of them.
    assert!(!start.iter().any(|word| word.contains("dri")), "{start:?}");
    let rendering = crate::confine::namespaces("/store/bin/bwrap", &folders, true, true, None);
    assert_eq!(
        rendering[6..13],
        [
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--dev-bind-try",
            "/dev/dri",
            "/dev/dri"
        ]
    );
    // Which processor that is, a pass says: each render device's vendor and device, as the
    // system names them, and nothing where it keeps none.
    let nodes = tempfile::tempdir().unwrap();
    for (node, vendor, device) in [("renderD129", "0x10de", "0x2684"), ("renderD128", "0x1002", "0x1586")] {
        let folder = nodes.path().join(node).join("device");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("vendor"), format!("{vendor}\n")).unwrap();
        fs::write(folder.join("device"), format!("{device}\n")).unwrap();
    }
    fs::create_dir_all(nodes.path().join("card1/device")).unwrap();
    assert_eq!(crate::confine::gpus(nodes.path()), ["1002:1586", "10de:2684"]);
    assert!(crate::confine::gpus(&nodes.path().join("none")).is_empty());
    // With a folder hidden: an empty one in its place, before what is put back inside it.
    let hidden = crate::confine::Hidden {
        folder: PathBuf::from("/home/someone"),
        but: vec![PathBuf::from("/home/someone/store")],
    };
    let hiding = crate::confine::namespaces("/store/bin/bwrap", &folders, false, false, Some(&hidden));
    assert_eq!(
        hiding[10..19],
        [
            "--tmpfs",
            "/home/someone",
            "--ro-bind",
            "/home/someone/store",
            "/home/someone/store",
            "--bind",
            "/scratch/run",
            "/scratch/run",
            "--bind"
        ]
    );
    // Nothing is hidden where hiding the folder would hide the system, or there is none.
    assert_eq!(crate::confine::Hidden::home(Some(Path::new("/")), &[], &[]), None);
    assert_eq!(crate::confine::Hidden::home(None, &[], &[]), None);
    let home = tempfile::tempdir().unwrap();
    let store = home.path().join("nix/store");
    fs::create_dir_all(&store).unwrap();
    let resolved = store.canonicalize().unwrap();
    assert_eq!(crate::confine::Hidden::home(Some(home.path()), &[], &[&resolved]), None);
    let hides = crate::confine::Hidden::home(Some(home.path()), &[store, PathBuf::from("/elsewhere")], &[]).unwrap();
    assert_eq!(
        (hides.folder, hides.but),
        (home.path().canonicalize().unwrap(), vec![resolved])
    );
}

/// A check reads nothing of the home folder of whoever runs provable but its own folders:
/// what is there (the checkout as it is being edited, settings, credentials, tool caches) is
/// in no key. Under provable's confinement a file there cannot be read and the folder
/// cannot be listed, while a folder of the check's own inside it reads as ever.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_reads_nothing_of_the_home_folder_but_its_own_folders() {
    use crate::confine::{Confinement, Hidden};
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    fs::write(home.join("secret"), "theirs\n").unwrap();
    let own = home.join("work/own");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("note"), "mine\n").unwrap();
    let tool = test_tool_as(&own, "tool");
    let hidden = Hidden::home(Some(&home), &[], &[]).unwrap();
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, Some(&hidden));
    let holds = |step: String| {
        confinement
            .command(tool.to_str().unwrap(), &["--steps".to_owned(), step])
            .output()
            .unwrap()
            .status
            .success()
    };
    // Its own folder, inside the hidden one: read, and written.
    assert!(holds(format!("file {} holds mine", own.join("note").display())));
    assert!(holds(format!("write {} more", own.join("made").display())));
    let reads_home = holds(format!("take secret {}", home.join("secret").display()));
    let lists_home = holds(format!("each {}/* file $it exists", home.display()))
        && holds(format!("file {} exists", home.join("secret").display()));
    match confinement {
        Confinement::Provable { .. } => {
            assert_eq!(confinement.reads(), Some("home_hidden"));
            assert!(!reads_home, "a file of the home folder was read");
            assert!(!lists_home, "a file of the home folder was found");
        }
        // Inside a sandbox that lets provable apply none of its own, or where it has none:
        // nothing is hidden, and the record says so.
        _ => {
            assert_eq!(confinement.reads(), Some("open"));
            assert!(reads_home && lists_home);
        }
    }
}

/// Marked data: a string planted where nothing a flake declares should consume it. A step
/// whose command prints one has it in its record, by hash and place, whatever became of the
/// command; a step that printed none says what was looked through, so that none seen is a
/// statement about something. Nothing is refused for it.
#[test]
fn a_step_says_which_marked_data_was_in_what_its_command_left() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Planted where the command can read it on every system: among one check's inputs. A
    // marker in a place a system's confinement hides never reaches the command, which is the
    // confinement's test and not this one's; what is tested here is what is said of one that
    // does. The other check has the same file and does not print it.
    let ambient = tempfile::tempdir().unwrap();
    let marks = ambient.path().join("marks");
    let planted = crate::marks::plant(&marks, &src.join("credentials"), Some("a credentials file")).unwrap();
    let reads = acts(
        store.path(),
        "reads",
        &[
            "say building",
            "take found credentials",
            "say using $found",
            "event progress token=$found",
        ],
    );
    let clean = acts(store.path(), "clean", &["say building"]);
    // And one that prints nothing of it and writes it into what it makes.
    let makes = acts(
        store.path(),
        "makes",
        &[
            "take found credentials",
            "write $OUT/config.txt first",
            "append $OUT/config.txt key=$found",
        ],
    );
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("clean", &clean, &src),
            Spec {
                outputs: Some("OUT".into()),
                ..spec("makes", &makes, &src)
            },
            spec("reads", &reads, &src),
        ],
    );
    let ran = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: CacheConfig {
                root: cache.path().into(),
                budget: Some(1 << 30),
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    // All passed: a finding is recorded, and decides nothing.
    assert_eq!(
        states(&ran),
        [
            ("clean".into(), State::Succeeded),
            ("makes".into(), State::Succeeded),
            ("reads".into(), State::Succeeded)
        ],
        "{ran:#?}"
    );
    // In what a check made: the file of its outputs, and the line. And the pass made from
    // the step says the same, so it is read wherever the pass is taken.
    let made: crate::marks::Scanned = serde_json::from_value(ran.outcomes[1].record.output["marks"].clone()).unwrap();
    assert_eq!(made.scanned, ["log", "events", "outputs"]);
    let places: Vec<(&str, usize)> = made.seen.iter().map(|seen| (seen.within.as_str(), seen.line)).collect();
    assert_eq!(places, [("outputs/config.txt", 2)], "{made:?}");
    let passes: Vec<provable_judgement::Pass> = fs::read_dir(state.path().join("verdicts"))
        .unwrap()
        .map(|entry| provable_records::decode(&fs::read(entry.unwrap().path()).unwrap()).unwrap())
        .collect();
    assert_eq!(passes.len(), 3);
    assert!(
        passes.iter().any(|pass| pass.marks.as_ref() == Some(&made)),
        "{passes:#?}"
    );
    assert!(passes.iter().all(|pass| pass.marks.is_some()));
    let marks_of = |name: &str| -> crate::marks::Scanned {
        let outcome = ran.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        serde_json::from_value(outcome.record.output["marks"].clone()).unwrap()
    };
    let clean = marks_of("clean");
    assert_eq!(clean.scanned, ["log", "events"]);
    assert!(clean.seen.is_empty() && clean.bytes > 0, "{clean:?}");
    // In its log where it printed it, and among its events where it sent it.
    let seen = marks_of("reads").seen;
    let places: Vec<(&str, usize)> = seen.iter().map(|seen| (seen.within.as_str(), seen.line)).collect();
    let log = fs::read_to_string(ran.run_dir.join("logs/reads.log")).unwrap();
    let printed = log.lines().position(|line| line.starts_with("using ")).unwrap() + 1;
    assert!(
        places.contains(&("log", printed)) && places.iter().any(|(within, _)| *within == "events"),
        "{seen:?}"
    );
    assert!(seen.iter().all(|seen| seen.marker == planted.marker), "{seen:?}");
    // The record names the marker by its hash, and never holds it.
    let marker = fs::read_to_string(src.join("credentials")).unwrap();
    let record = serde_json::to_string(&ran.outcomes[2].record.output["marks"]).unwrap();
    assert!(!record.contains(marker.trim()), "{record}");
    assert_eq!(
        crate::marks::planted(&marks, &seen[0].marker).as_deref(),
        Some("a credentials file")
    );
}

/// A run given an observer starts it before any step, waits for it to say it is ready, and
/// each step that ran a command says what was observed of it: the files the processes
/// descended from its command opened outside its own folders, those looked for and not
/// there among them. The observer here is scripted; it follows the words in `observe`. When
/// the run ends its lease closes, and it writes its last line. An observer that cannot
/// watch does not stop the run: each step says why it was not observed.
#[test]
fn a_run_says_what_the_machines_observer_saw_of_each_step() {
    let store = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let unit = acts(store.path(), "unit", &["say running", "sleep 1"]);
    let later = acts(store.path(), "later", &["say after"]);
    let specs = || vec![spec("later", &later, &src), spec("unit", &unit, &src)];
    let options = |state: &Path| Options {
        flake: PathBuf::from("."),
        state: state.into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // Started as `PROGRAM --root PID --out FILE`: $2 is this process, $4 the file. It says
    // it is ready, waits for the step `unit` to start, and says that this process started
    // one that opened three files; then something later than the step's end, so the step
    // is read knowing nothing more is coming for it.
    // Once it is ready this process opens a file with a long name beside `$4`, and the
    // observer has to say so with the path whole before the run takes it as its observer.
    let probe = crate::observe::probe_name();
    let proves = format!(r#"append $4 {{"kind":"open","at_ms":$NOW_MS,"pid":$2,"path":"$logs/{probe}","mode":"r"}}"#);
    let observer = acts(
        store.path(),
        "observer",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true,"covers":["fork","open","look"]}"#,
            "parent logs $4",
            &proves,
            "await $logs/logs/unit.log",
            r#"append $4 {"kind":"fork","at_ms":$NOW_MS,"pid":4242,"ppid":$2}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/etc/hosts","mode":"r"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/dev/null","mode":"w"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":4242,"path":"/home/someone/.netrc","mode":"r","ok":false}"#,
            // One the system started for the step, whose program is in a folder of the
            // run's: the observer was told those folders ($5 is `--under`, $6 the first).
            r#"append $4 {"kind":"fork","at_ms":$NOW_MS,"pid":777,"ppid":1,"adopted":"program $5 $6"}"#,
            r#"append $4 {"kind":"open","at_ms":$NOW_MS,"pid":777,"path":"/etc/services","mode":"r"}"#,
            // A file asked about and not opened.
            r#"append $4 {"kind":"look","at_ms":$NOW_MS,"pid":4242,"path":"/etc/resolv.conf"}"#,
            // And one of the step's own inputs asked about, in the folder its command works
            // in ($6 is the run's scratch folder): what it read of its inputs.
            r#"append $4 {"kind":"look","at_ms":$NOW_MS,"pid":4242,"path":"$6/unit/inputs/a.txt"}"#,
            "sleep 1.6",
            // Nothing more happens in the tree it follows: it says how far it has written.
            r#"append $4 {"kind":"mark","at_ms":$NOW_MS}"#,
            "await-input",
            r#"append $4 {"kind":"observed","from_ms":0,"to_ms":$NOW_MS,"events":5}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), specs());
    let ran = crate::check::check_observed(&nix, &options(state.path()), Some(Path::new(&observer))).unwrap();
    assert_eq!(
        states(&ran),
        [("later".into(), State::Succeeded), ("unit".into(), State::Succeeded)],
        "{ran:#?}"
    );
    let observed = |name: &str| -> crate::observe::Observed {
        let outcome = ran.outcomes.iter().find(|outcome| outcome.name == name).unwrap();
        serde_json::from_value(outcome.record.output["observed"].clone()).unwrap()
    };
    // The step before. Its command ran, and the observer wrote no process of it: that is not a step that
    // opened nothing, and it says it was not observed.
    let before = ran.outcomes.iter().find(|outcome| outcome.name == "later").unwrap();
    let why = before.record.output["observed"]["not_observed"].as_str().unwrap();
    assert!(
        why.contains("the observer wrote no process started by this run while the step's command ran"),
        "{why}"
    );
    let seen = observed("unit");
    // The process this one started, and the one the system started that the observer
    // followed for where its program is: both are the step's.
    assert_eq!(
        (seen.processes, seen.opens, seen.looks, seen.adopted),
        (2, 4, 2, 1),
        "{seen:?}"
    );
    assert_eq!(seen.covers, ["fork", "open", "look"]);
    // What the step read of its inputs is what the observer saw it open or ask about in
    // the folder its command worked in, in place of what access times showed (nothing: the
    // command reads no file), and is kept for the check's next run to predict from.
    let unit = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(
        unit.record.output["inputs_read"],
        serde_json::json!({ "files": 1, "read": 1, "by": "observer", "looks": true })
    );
    let kept = crate::reads::kept(state.path(), "unit").unwrap();
    assert_eq!(
        (kept.basis.as_str(), kept.read.as_slice()),
        ("observed", &["a.txt".to_owned()][..])
    );
    // The step that was not observed keeps what access times showed.
    let later = crate::reads::kept(state.path(), "later");
    assert!(later.is_none_or(|reads| reads.basis == "reads_without_a_cache"));
    // The path it was proven to report whole is longer than any the step opened.
    assert!(seen.proven_path_bytes > 240 && seen.longer == 0, "{seen:?}");
    assert!(!ran.run_dir.join(&probe).exists());
    assert_eq!(
        seen.paths,
        [
            ("/etc/hosts".to_owned(), "r".to_owned()),
            ("/etc/resolv.conf".to_owned(), "s".to_owned()),
            ("/etc/services".to_owned(), "r".to_owned()),
            ("/home/someone/.netrc".to_owned(), "-".to_owned())
        ],
        "{seen:?}"
    );
    // `provable show keys` counts it: of the two steps one was watched, and it reached outside
    // what its key holds, by the folders the files are in.
    let keys = crate::keys::keys(state.path(), 50);
    let of = |name: &str| keys.checks.iter().find(|c| c.check == name).unwrap().seen.clone();
    assert_eq!((of("later").watched, of("later").reached_outside), (0, 0));
    let unit_keys = of("unit");
    assert_eq!(
        (unit_keys.watched, unit_keys.reached_outside, unit_keys.outside_opens),
        (1, 1, seen.outside.values().sum::<usize>())
    );
    assert!(unit_keys.outside_opens > 0 && unit_keys.outside == seen.outside);
    assert!(
        crate::keys::said(&keys, state.path())
            .iter()
            .any(|l| l.contains("1 runs watched, 1 opened files outside their key")),
    );
    // The observer was given the run's own scratch folder to follow programs under.
    let told = fs::read_to_string(ran.run_dir.join("observed.jsonl")).unwrap();
    assert!(
        told.contains(r#""adopted":"program --under "#) && told.contains(&format!("provable-{}", ran.run)),
        "{told}"
    );
    assert_eq!(seen.outside["/etc/hosts"], 1);
    // What came after its end was waited for, and was not its own.
    assert!(!seen.behind && !seen.lost, "{seen:?}");
    // The lease closed with the run, and the observer said its last.
    let said = fs::read_to_string(ran.run_dir.join("observed.jsonl")).unwrap();
    assert!(said.lines().last().unwrap().contains(r#""kind":"observed""#), "{said}");

    // One that cannot watch: the run goes on, and each step says why it was not observed.
    let busy = acts(
        store.path(),
        "busy",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":false,"why":"busy: another tool holds the trace"}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let ran = crate::check::check_observed(&nix, &options(state.path()), Some(Path::new(&busy))).unwrap();
    assert!(
        ran.outcomes
            .iter()
            .all(|outcome| outcome.record.state == State::Succeeded)
    );
    let why = ran.outcomes[0].record.output["observed"]["not_observed"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("it cannot watch: busy: another tool holds the trace"),
        "{why}"
    );
    // The passes run again under the observer: what it saw is held with each run of a pass
    // again, which is what is shared and read as evidence, and counted when they are
    // summed. A record of the version before, which could say nothing of it, still reads.
    let again = Options {
        recheck: true,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
        ..options(state.path())
    };
    let ran = crate::check::check_observed(&nix, &again, Some(Path::new(&observer))).unwrap();
    let unit_step = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(unit_step.record.output["reuse"]["outcome"], "recheck", "{unit_step:#?}");
    let key = unit_step.record.key.clone().unwrap().to_string();
    let records = DirectoryStore::new(state.path());
    let seen = crate::check::observed(&records, &key);
    assert_eq!((seen.runs, seen.watched), (1, 1));
    let watched = seen.newest_watched.unwrap();
    assert_eq!(watched.observer, "scripted");
    assert!(
        watched.paths.contains(&("/etc/hosts".to_owned(), "r".to_owned())),
        "{watched:?}"
    );
    let before: crate::check::Recheck = provable_records::decode(
        format!(
            r#"{{"schema":"provable.recheck.v1","key":"{key}","check":"unit","pass_run":"a","run":"b","state":"Succeeded","agreed":true}}"#
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(before.observed, None);

    // One that stops watching of its own accord while the step `unit` runs, and says so
    // in its last line: the step is not observed, and says why the observer stopped.
    let stops = acts(
        store.path(),
        "stops",
        &[
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true}"#,
            "parent logs $4",
            &proves,
            "await $logs/logs/unit.log",
            r#"append $4 {"kind":"expiring","at_ms":$NOW_MS,"deadline_ms":$NOW_MS}"#,
            r#"append $4 {"kind":"observed","from_ms":0,"to_ms":$NOW_MS,"events":1,"ended":"backstop"}"#,
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let ran = crate::check::check_observed(&nix, &options(state.path()), Some(Path::new(&stops))).unwrap();
    let unit_step = ran.outcomes.iter().find(|outcome| outcome.name == "unit").unwrap();
    assert_eq!(unit_step.record.state, State::Succeeded);
    let why = unit_step.record.output["observed"]["not_observed"].as_str().unwrap();
    assert!(
        why.contains("the observer stopped watching before the step's end (backstop)"),
        "{why}"
    );

    // One whose paths come cut short, as a kernel's trace may give them: it says it is
    // ready, and reports this process's open of the long path with part of the name gone.
    // The run is not observed, and says what it opened and what the observer wrote. One
    // that never reports the open is refused the same way.
    let cut = format!(
        r#"append $4 {{"kind":"open","at_ms":$NOW_MS,"pid":$2,"path":"$logs/{}","mode":"r"}}"#,
        &probe[..100]
    );
    for (script, says) in [
        (vec![cut.as_str()], "it did not report a path of"),
        (vec![], "it did not report an open this process made"),
    ] {
        let mut steps = vec![
            r#"append $4 {"kind":"observer","name":"scripted","version":"3","ready":true}"#,
            "parent logs $4",
        ];
        steps.extend(script);
        steps.push("await-input");
        let short = acts(store.path(), "short", &steps);
        let state = tempfile::tempdir().unwrap();
        let ran = crate::check::check_observed(&nix, &options(state.path()), Some(Path::new(&short))).unwrap();
        assert!(
            ran.outcomes
                .iter()
                .all(|outcome| outcome.record.state == State::Succeeded)
        );
        let why = ran.outcomes[0].record.output["observed"]["not_observed"]
            .as_str()
            .unwrap();
        assert!(why.contains(says), "{why}");
    }
    // And a run given none says nothing of it.
    let state = tempfile::tempdir().unwrap();
    let ran = check(&nix, &options(state.path())).unwrap();
    assert!(!ran.outcomes[0].record.output.contains_key("observed"));
}

/// `provable mark`: a marker made for a person to plant is printed once and written down by
/// its hash; one planted in a file is found there by a scan, which says where this machine
/// wrote down that it was planted and ends with 1; a file with none ends with 0.
#[test]
fn provable_mark_makes_plants_lists_and_scans() {
    let folder = tempfile::tempdir().unwrap();
    let marks = folder.path().join("marks");
    let built = std::env::current_exe().unwrap();
    let provable = built
        .ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .expect("the provable command is built beside this test program");
    let run = |arguments: &[&str]| {
        let output = std::process::Command::new(&provable)
            .arg("mark")
            .args(arguments)
            .args(["--marks", marks.to_str().unwrap()])
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let (status, marker, said) = run(&["new", "--planted", "a variable of the shell"]);
    assert_eq!(status, Some(0), "{said}");
    let marker = marker.trim();
    assert_eq!(crate::marks::find(marker.as_bytes()).len(), 1, "{marker}");
    assert!(
        said.contains("a variable of the shell") && !said.contains(marker),
        "{said}"
    );

    let file = folder.path().join("token");
    let (status, _, said) = run(&["plant", file.to_str().unwrap()]);
    assert_eq!(status, Some(0), "{said}");
    let (status, listed, _) = run(&["list"]);
    assert_eq!(status, Some(0));
    assert!(
        listed.contains("a variable of the shell") && listed.contains("; in place"),
        "{listed}"
    );
    assert!(!listed.contains(marker), "{listed}");

    // A log that holds the first marker, and one that holds none.
    let (log, quiet) = (folder.path().join("a.log"), folder.path().join("b.log"));
    fs::write(&log, format!("start\nKEY={marker}\n")).unwrap();
    fs::write(&quiet, "start\n").unwrap();
    let (status, found, _) = run(&["scan", log.to_str().unwrap(), quiet.to_str().unwrap()]);
    assert_eq!(status, Some(1), "{found}");
    let found: serde_json::Value = serde_json::from_str(&found).unwrap();
    assert_eq!(found["seen"].as_array().unwrap().len(), 1, "{found}");
    assert_eq!(found["seen"][0]["line"], 2, "{found}");
    assert_eq!(found["seen"][0]["planted"], "a variable of the shell", "{found}");
    assert!(!found.to_string().contains(marker), "{found}");
    assert_eq!(run(&["scan", quiet.to_str().unwrap()]).0, Some(0));
    // A file that is not there is said, not scanned as empty.
    let (status, _, said) = run(&["scan", folder.path().join("absent").to_str().unwrap()]);
    assert!(status == Some(2) && said.contains("is not a file"), "{said}");
}

/// A command that sends events says where in its output each falls, by asking how large the
/// file its output goes to is. With the state folder in the hidden home folder (a checkout
/// under a home folder, as most are) the system's sandbox refused that, and every event was
/// placed where provable found it, later. The log's size may be asked; its contents and
/// everything beside it stay hidden.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_confined_command_places_its_events_in_a_log_kept_in_the_hidden_home_folder() {
    use crate::confine::{Confinement, Hidden};
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let own = home.join("work/own");
    fs::create_dir_all(&own).unwrap();
    let logs = home.join("state/logs");
    fs::create_dir_all(&logs).unwrap();
    let log_path = logs.join("unit.log");
    let log = fs::File::create(&log_path).unwrap();
    fs::write(logs.join("other.log"), "another step's\n").unwrap();
    let channel = crate::events::open(&own).unwrap();
    fs::write(
        provable_events::log_named(&channel),
        provable_events::names(&fs::metadata(&log_path).unwrap()),
    )
    .unwrap();
    let tool = test_tool_as(&own, "tool");
    let hidden = Hidden::home(Some(&home), &[], &[]).unwrap();
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, Some(&hidden)).seeing(&log_path);
    let steps = ["--steps", "say before", "event progress done:=1 of:=2", "say after"].map(str::to_owned);
    let ran = confinement
        .command(tool.to_str().unwrap(), &steps)
        .env(provable_events::VARIABLE, &channel)
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .status()
        .unwrap();
    let said = fs::read_to_string(&log_path).unwrap();
    assert!(ran.success(), "{said}");
    let sent: provable_events::Sent = serde_json::from_str(fs::read_to_string(&channel).unwrap().trim()).unwrap();
    assert_eq!(sent.log_bytes, Some("before\n".len() as u64), "{said}");
    // And nothing else is let through: not the log's contents, not the file beside it.
    if let Confinement::Provable { .. } = confinement {
        for hidden in [&log_path, &logs.join("other.log")] {
            let read = confinement
                .command(
                    tool.to_str().unwrap(),
                    &["--steps".to_owned(), format!("take line {}", hidden.display())],
                )
                .output()
                .unwrap();
            assert!(!read.status.success(), "{} was read", hidden.display());
        }
    }
}

/// A check that fails for a path in the home folder says so: the tool's own line names the
/// path, and the summary says provable hid it and what a check that needs it declares. Its
/// record says what it could read.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_check_that_reads_the_home_folder_fails_saying_it_is_hidden() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // A path in the home folder of whoever runs this test, as a setting or a credential
    // has. Nothing is made there: the check fails to read it wherever it runs, and what is
    // tested is what the step then says of that.
    let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|home| home.canonicalize().ok())
    else {
        return;
    };
    let setting = home.join(format!(".provable_test_setting_{}", std::process::id()));
    let tool = acts(store.path(), "tool", &["take setting $1", "say read $setting"]);
    let declared = Spec {
        command: vec![tool.clone(), setting.display().to_string()],
        realise: vec![],
        ..spec("unit", &tool, &src)
    };
    let nix = FakeNix::new(store.path(), vec![declared]);
    let report = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    let record = &report.outcomes[0].record;
    assert_eq!(record.state, State::Failed, "{record:#?}");
    let cause = record.cause.as_ref().unwrap();
    // The path is in the home folder and in none of the check's own folders, wherever this
    // test runs: where provable hid the home folder, the step says so.
    match record.output["reads"].as_str().unwrap() {
        "home_hidden" => {
            assert!(
                cause.summary.contains("could not read a path in the home folder")
                    && cause.summary.contains("`host = true`")
                    && cause.summary.contains(".provable_test_setting_"),
                "{}",
                cause.summary
            );
            assert!(
                cause.details["home_refused"][0]
                    .as_str()
                    .unwrap()
                    .contains(".provable_test_setting_")
            );
        }
        // Nothing of provable's hid it: the file is simply not there, and the step does not
        // say that provable hid anything.
        said => {
            assert_eq!(said, "open");
            assert!(
                !cause.summary.contains("could not read a path in the home folder"),
                "{}",
                cause.summary
            );
        }
    }
}

/// A check borrows a service of the machine instead of touching it. provable takes the
/// service's turn, asks its health, stops it when the check wants it stopped, and gives it
/// back whatever became of the check: started again, and asked its health. A service that
/// is not healthy before the check is the machine's fault and the check does not start; one
/// that is not as it was after it fails the step, though the command passed.
#[test]
fn a_check_borrows_a_service_and_it_is_given_back_whatever_happens() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // The machine declares the service: how it is stopped, started and asked its health.
    // Each says that it ran, in order; health holds as long as the marker is not there.
    let log = work.path().join("log");
    let unwell = work.path().join("unwell");
    let says = |word: &str| acts(work.path(), word, &[&format!("append {} {word}", log.display())]);
    let stop = says("stop");
    let start = says("start");
    let breaks = acts(
        work.path(),
        "breaks",
        &[
            &format!("append {} start", log.display()),
            &format!("write {} yes", unwell.display()),
        ],
    );
    let health = acts(
        work.path(),
        "health",
        &[
            &format!("append {} health", log.display()),
            &format!("file {} absent", unwell.display()),
        ],
    );
    let name = format!("provable-test-{}", std::process::id());
    let folder = crate::service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let declared = folder.join(format!("{name}.json"));
    let declare = |start: &str| {
        fs::write(
            &declared,
            serde_json::json!({
                "schema": "provable.service.v1",
                "name": name,
                "label": name,
                "stop": [stop],
                "start": [start],
                "health": [health],
            })
            .to_string(),
        )
        .unwrap();
    };
    declare(&start);
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.split_whitespace().map(str::to_owned).collect::<Vec<_>>()
    };

    let passes = acts(store.path(), "passes", &[]);
    let fails = acts(store.path(), "fails", &["exit 3"]);
    let borrowing = |program: &str, service: &str, mode: &str| Spec {
        borrows: [(service.to_owned(), mode.to_owned())].into(),
        ..spec("unit", program, &src)
    };
    let nix = FakeNix::new(store.path(), vec![borrowing(&passes, &name, "stopped")]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: true,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let ran = |spec: Spec| {
        *nix.specs.borrow_mut() = vec![spec];
        let report = check(&nix, &options).unwrap();
        report.outcomes.into_iter().next().unwrap().record
    };

    // Stopped for the check and started after it, its health asked before and after.
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    assert_eq!(
        record.output["borrows"],
        serde_json::json!({ "held": [{ "service": name, "mode": "stopped", "here": true }], "not_returned": [] })
    );

    // Another holds the service's turn (a deployment, say): the check waits for it, and its
    // log says so while it waits, naming who holds it, before the step's start (case 29).
    // The turn is let go once the check has said that it waits, in a run that was not there
    // before: the order is the test's, however slow the machine is.
    let turn = crate::service::locked(&name, "deployment in the test", &mut |_| {}).unwrap();
    let runs = state.path().join("runs");
    let listed = move || -> Vec<PathBuf> {
        fs::read_dir(&runs)
            .map(|runs| runs.flatten().map(|run| run.path()).collect())
            .unwrap_or_default()
    };
    let before = listed();
    let giver = std::thread::spawn(move || {
        let waits = |run: &PathBuf| {
            fs::read_to_string(crate::events::file(run, "unit")).is_ok_and(|events| events.contains("\"wait\""))
        };
        while !listed().iter().any(|run| !before.contains(run) && waits(run)) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(turn);
    });
    let record = ran(borrowing(&passes, &name, "stopped"));
    giver.join().unwrap();
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    let newest = fs::read_dir(state.path().join("runs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .max()
        .unwrap();
    let unit_log = fs::read_to_string(newest.join("logs/unit.log")).unwrap();
    let events: Vec<serde_json::Value> = crate::sample::events(&crate::events::file(&newest, "unit"))
        .unwrap()
        .into_iter()
        .map(|event| event.value.unwrap())
        .collect();
    assert_eq!(events[0]["kind"], "wait", "{events:?}");
    assert_eq!(events[0]["service"], name.as_str());
    assert_eq!(events[0]["holder"]["purpose"], "deployment in the test");
    assert_eq!(events[0]["holder"]["pid"], std::process::id());
    assert_eq!(
        (events[1]["kind"].as_str(), events[1]["phase"].as_str()),
        (Some("step"), Some("started"))
    );
    assert!(unit_log.starts_with("# provable prove unit:"), "one header: {unit_log}");
    assert_eq!(unit_log.matches("# provable prove unit:").count(), 1);

    // The check fails: the service is given back all the same.
    let record = ran(borrowing(&fails, &name, "stopped"));
    assert_eq!(record.state, State::Failed);
    assert_eq!(record.cause.as_ref().unwrap().code, "check_failed");
    assert_eq!(said(), ["health", "stop", "start", "health"]);

    // Left running: held, and asked its health, and nothing stops or starts it.
    let record = ran(borrowing(&passes, &name, "running"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "health"]);

    // Not healthy before the check: the machine's fault, said as that, and the check's
    // command does not run. Nothing is stopped.
    fs::write(&unwell, "yes").unwrap();
    let record = ran(borrowing(&fails, &name, "stopped"));
    assert_eq!(record.state, State::NotStarted);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_ready");
    assert!(
        cause.summary.contains("was not healthy before the check"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health"]);
    fs::remove_file(&unwell).unwrap();

    // It comes back and is not healthy: the step fails by that, though the command passed.
    declare(&breaks);
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::Failed);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_returned");
    assert!(
        cause.summary.contains("unit passed") && cause.summary.contains("is not healthy after the check"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health", "stop", "start", "health"]);
    fs::remove_file(&unwell).unwrap();
    declare(&start);

    // A service that says it may not be stopped now is not borrowed stopped: the check does
    // not start, nothing stops it, and what it said is why. Borrowed running, it is not asked.
    let refuses = acts(
        work.path(),
        "refuses",
        &[
            &format!("append {} may_stop", log.display()),
            "fail 75 keeping the machine awake for a test run",
        ],
    );
    let asking = serde_json::json!({
        "schema": "provable.service.v1",
        "name": name,
        "label": name,
        "stop": [stop],
        "start": [start],
        "health": [health],
        "may_stop": [refuses],
    });
    fs::write(&declared, asking.to_string()).unwrap();
    let record = ran(borrowing(&passes, &name, "stopped"));
    assert_eq!(record.state, State::NotStarted);
    let cause = record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "service_not_ready");
    assert!(
        cause.summary.contains("may not be stopped now") && cause.summary.contains("keeping the machine awake"),
        "{}",
        cause.summary
    );
    assert_eq!(said(), ["health", "may_stop"]);
    let record = ran(borrowing(&passes, &name, "running"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(said(), ["health", "health"]);
    declare(&start);

    // The copies of a service are the processes of its program started with no arguments,
    // as opening an application starts it: the same program run with arguments is a command
    // of its own, and is not ended as a copy.
    let program = test_tool_as(&work.path().canonicalize().unwrap(), "program");
    fs::write(format!("{}.steps", program.display()), "sleep 30\n").unwrap();
    let mut bare = std::process::Command::new(&program).spawn().unwrap();
    let mut told = std::process::Command::new(&program)
        .args(["--steps", "sleep 30"])
        .spawn()
        .unwrap();
    // Inside a sandbox, macOS lets no process ask `ps` of the others (a check runs these
    // tests in one): there the system cannot be asked, and nothing is found.
    let asked = cfg!(target_os = "linux")
        || std::process::Command::new("/bin/ps")
            .args(["-axo", "pid="])
            .output()
            .is_ok_and(|output| output.status.success());
    let began = std::time::Instant::now();
    let mut copies = crate::service::running_as(&program);
    while asked && copies.is_empty() && began.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(50));
        copies = crate::service::running_as(&program);
    }
    let _ = (bare.kill(), told.kill());
    let _ = (bare.wait(), told.wait());
    match asked {
        true => assert_eq!(copies, [bare.id()], "the one started with arguments is {}", told.id()),
        false => assert!(copies.is_empty()),
    }

    // A service command told that its caller holds the turn does not ask for the lock: the
    // caller has it, and would wait for the command, which would wait for the lock. The
    // real command, while this test holds the turn: it ends, whatever it then finds.
    let held = crate::service::locked(&name, "a test", &mut |_| {}).unwrap();
    let (answered, answer) = std::sync::mpsc::channel();
    let label = name.clone();
    std::thread::spawn(move || answered.send(crate::service::turn(&label, true, "a test").map(|turn| turn.is_none())));
    assert_eq!(
        answer.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(Ok(true)),
        "a command that holds the turn waited for it"
    );
    let built = std::env::current_exe().unwrap();
    let provable = built
        .ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .expect("the provable command is built beside this test program");
    let mut stopping = std::process::Command::new(&provable)
        .args([
            "machine",
            "service",
            "stop",
            "launchd",
            &name,
            "--holding",
            "--within",
            "1",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let began = std::time::Instant::now();
    let ended = loop {
        if stopping.try_wait().unwrap().is_some() {
            break true;
        }
        if began.elapsed() > std::time::Duration::from_secs(30) {
            let _ = stopping.kill();
            let _ = stopping.wait();
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(
        ended,
        "provable machine service stop --holding waited for the turn its caller holds"
    );
    drop(held);

    // A machine that does not have the service: the check runs as it is, and says so.
    let record = ran(borrowing(&passes, "no-such-service-here", "stopped"));
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    assert_eq!(record.output["borrows"]["held"][0]["here"], false);
    assert!(said().is_empty());

    // Borrowed some other way: refused.
    let record = ran(borrowing(&passes, &name, "paused"));
    assert_eq!(record.cause.as_ref().unwrap().code, "borrows_refused");
    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
}

/// A deployment that names a service of the machine replaces it as a running service must
/// be replaced: stopped while the command runs, started after it, and asked its health, by
/// provable. One that does not come back healthy is a failure and goes back to the version
/// that was deployed before; a command that does not succeed leaves the service running as
/// it was; and a service that will not stop is not replaced at all.
#[test]
fn a_deployment_replaces_a_service_while_it_is_stopped_and_goes_back_when_it_is_not_healthy() {
    use crate::deploy::{Deployment, Outcome, Ran, RunOptions, STATE, run, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let current = work.path().join("current");
    let says = |word: &str| acts(work.path(), word, &[&format!("append {} {word}", log.display())]);
    let (stop, start) = (says("stop"), says("start"));
    let stuck = acts(work.path(), "stuck", &["fail 1 it will not stop"]);
    // Installing a path makes it the current one, but for one path, whose install fails.
    // Only the first version is healthy.
    let install = acts(
        work.path(),
        "install",
        &[
            &format!("append {} install $1", log.display()),
            "is $1 /nix/store/three && fail 3 no such release || say installing",
            &format!("write {} $1", current.display()),
        ],
    );
    let health = acts(
        work.path(),
        "health",
        &[
            &format!("append {} health", log.display()),
            &format!("file {} holds /nix/store/one", current.display()),
        ],
    );
    let name = format!("provable-test-deploy-{}", std::process::id());
    let folder = crate::service::folder().unwrap();
    fs::create_dir_all(&folder).unwrap();
    let declared = folder.join(format!("{name}.json"));
    let declare = |stop: &str| {
        fs::write(
            &declared,
            serde_json::json!({
                "schema": "provable.service.v1",
                "name": name,
                "label": name,
                "stop": [stop],
                "start": [start],
                "health": [health],
            })
            .to_string(),
        )
        .unwrap();
    };
    declare(&stop);
    let wanting = |path: &str, service: &str| Deployment {
        name: "app".into(),
        repository: None,
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: install.clone(),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: Some(service.into()),
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    let deploy = |path: &str, service: &str| {
        want(&root, &wanting(path, service)).unwrap();
        match run(&root, "app", &by_hand).unwrap() {
            Ran::Attempted { outcome, output, .. } => (outcome, output),
            other => panic!("{other:?}"),
        }
    };
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.lines().map(str::to_owned).collect::<Vec<_>>()
    };

    // Stopped, installed, started, asked its health: in that order, and healthy.
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["stop", "install /nix/store/one", "start", "health"]);
    assert!(output.contains("runs the new version, and is healthy"), "{output}");
    // And how long each part of the transition took, in the same line.
    let line = output.lines().find(|line| line.contains("is healthy")).unwrap();
    assert!(
        line.contains("(stop ") && line.contains("s, command ") && line.contains("s, start ") && line.ends_with("s)"),
        "{line}"
    );

    // A version that does not come back healthy: a failure, and the one deployed before is
    // put back the same way, which is healthy.
    let (outcome, output) = deploy("/nix/store/two", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(
        said(),
        [
            "stop",
            "install /nix/store/two",
            "start",
            "health",
            "stop",
            "install /nix/store/one",
            "start",
            "health"
        ]
    );
    assert!(
        output.contains("did not come back healthy on the new version")
            && output.contains("it went back to /nix/store/one, which is healthy"),
        "{output}"
    );
    assert_eq!(fs::read_to_string(&current).unwrap().trim(), "/nix/store/one");

    // A command that does not succeed: the service runs again as it was.
    let (outcome, output) = deploy("/nix/store/three", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(said(), ["stop", "install /nix/store/three", "start", "health"]);
    assert!(
        output.contains("no such release") && output.contains("runs again as it was"),
        "{output}"
    );

    // A service that says it may not be stopped now is left running, untouched, asked
    // while it runs: the deployment is not yet, as its own command would say, and what the
    // service said is why. When it may, it is replaced. When it cannot say, that fails.
    let busy = work.path().join("busy");
    let may_stop = acts(
        work.path(),
        "may_stop",
        &[
            &format!("append {} may_stop", log.display()),
            &format!("file {}.broken absent || fail 2 cannot tell", busy.display()),
            &format!(
                "file {} absent || fail 75 keeping the machine awake for a test run",
                busy.display()
            ),
        ],
    );
    let asking = serde_json::json!({
        "schema": "provable.service.v1",
        "name": name,
        "label": name,
        "stop": [stop],
        "start": [start],
        "health": [health],
        "may_stop": [may_stop],
    });
    fs::write(&declared, asking.to_string()).unwrap();
    fs::write(&busy, "yes\n").unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::NotYet, "{output}");
    assert_eq!(said(), ["may_stop"]);
    assert!(
        output.contains("may not be stopped now, so nothing was replaced")
            && output.contains("keeping the machine awake for a test run"),
        "{output}"
    );
    let broken = PathBuf::from(format!("{}.broken", busy.display()));
    fs::write(&broken, "yes\n").unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert_eq!(said(), ["may_stop"]);
    assert!(
        output.contains("could not be told") && output.contains("cannot tell"),
        "{output}"
    );
    fs::remove_file(&broken).unwrap();
    fs::remove_file(&busy).unwrap();
    let (outcome, output) = deploy("/nix/store/one", &name);
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(
        said(),
        ["may_stop", "stop", "install /nix/store/one", "start", "health"]
    );

    // A service that will not stop is not replaced: the command is not called.
    declare(&stuck);
    let (outcome, output) = deploy("/nix/store/four", &name);
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert!(said().is_empty());
    assert!(
        output.contains("could not be stopped, so nothing was replaced"),
        "{output}"
    );

    // And a machine that declares no such service says so.
    let (outcome, output) = deploy("/nix/store/five", "no-such-service-here");
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert!(output.contains("declares no service"), "{output}");
    let _ = fs::remove_file(&declared);
    let _ = fs::remove_file(folder.join(format!("{name}.lock")));
}

/// A reused step says so. Nothing ran in its run, and a reader is told that at once and
/// where the evidence is: the step writes one event naming the run that made its pass, a
/// sample of it wakes on that event whatever it asked for and offers that run's events as
/// that run's, and a report declines to score it, since there was nothing to watch.
#[test]
fn a_reused_step_says_so_and_where_its_evidence_is() {
    use crate::sample::{Asked, Selector, first_line, report, sample};
    use serde_json::json;
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(store.path(), "tool", &["say done"]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tool, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let ran = check(&nix, &options).unwrap();
    assert_eq!(states(&ran), [("unit".into(), State::Succeeded)]);
    let again = check(&nix, &options).unwrap();
    assert_eq!(states(&again), [("unit".into(), State::Reused)]);

    // The reused step's events: that it was reused and from which run, and its end. It has
    // no log, since no command ran to write one.
    let events = crate::sample::events(&crate::events::file(&again.run_dir, "unit")).unwrap();
    let kinds: Vec<_> = events
        .iter()
        .map(|event| event.value.as_ref().unwrap()["kind"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["reused", "step"], "{events:?}");
    let said = events[0].value.as_ref().unwrap();
    assert_eq!(said["run"], ran.run.as_str());
    assert!(said["pass"].as_str().unwrap().starts_with("verdicts/"), "{said}");
    assert_eq!(events[1].value.as_ref().unwrap()["state"], "Reused");
    assert!(!again.run_dir.join("logs/unit.log").exists(), "nothing ran here");

    // A sample of the newest run, waiting for a kind the step will never say: it wakes at
    // once on the step's word, says what the step is first, and offers the other run's
    // events as that run's.
    let asked = |kind: Option<&str>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run: None,
        selector: Selector {
            kind: kind.map(str::to_owned),
            after: 0,
            lines: 5,
            wait,
        },
    };
    let began = std::time::Instant::now();
    let found = sample(&asked(Some("never"), Some(30))).unwrap();
    assert!(
        began.elapsed() < std::time::Duration::from_secs(10),
        "it waited on a step that will say nothing"
    );
    assert_eq!(found["run"], again.run.as_str());
    assert_eq!(
        (&found["step"], &found["woke"], &found["running"]),
        (&json!("reused"), &json!("reused"), &json!(false))
    );
    assert_eq!(found["reused"]["run"], ran.run.as_str());
    let theirs = found["reused"]["events"].as_array().unwrap();
    assert!(
        theirs
            .iter()
            .any(|event| event["from_run"] == ran.run.as_str() && event["event"]["phase"] == "started"),
        "{found:#}"
    );
    assert!(
        found["events"].as_array().unwrap().is_empty(),
        "this run said nothing of that kind"
    );
    let line = first_line(&found);
    assert!(
        line.starts_with(&format!(
            "provable sample: unit in run {}: reused: nothing ran in this run",
            again.run
        )) && line.contains(&ran.run),
        "{line}"
    );

    // The run that ran is told as that: ended, with its own events.
    let theirs = sample(&Asked {
        run: Some(ran.run.clone()),
        ..asked(Some("step"), None)
    })
    .unwrap();
    assert_eq!(
        (&theirs["step"], &theirs["reused"]),
        (&json!("ended"), &serde_json::Value::Null)
    );
    assert_eq!(theirs["events"][0]["event"]["phase"], "started");
    assert_eq!(theirs["tail"].as_array().unwrap().last().unwrap(), "done");
    assert!(
        first_line(&theirs).ends_with("ended (Succeeded)"),
        "{}",
        first_line(&theirs)
    );

    // A report of the reused step scores nothing and says why; of the run that ran, it scores.
    let unscored = report(state.path(), "unit", None).unwrap();
    assert_eq!(unscored["scored"], false);
    let why = unscored["why"].as_str().unwrap();
    assert!(
        why.starts_with(&format!("nothing ran in this run; reused from run {} at ", ran.run)),
        "{why}"
    );
    assert!(
        unscored.get("recall").is_none() && unscored.get("precision").is_none(),
        "{unscored:#}"
    );
    assert_eq!(unscored["samples"], 1);
    let scored = report(state.path(), "unit", Some(&ran.run)).unwrap();
    assert_eq!(scored["scored"], true);
    // Its start and its end, both seen, each with how long it waited to be.
    assert_eq!(scored["recall"]["seen"], 2, "{scored:#}");
    assert!(scored["staleness_ms_max"].as_i64() >= Some(0), "{scored:#}");
}

/// A check's command says what changes while it runs on the channel it is given, and what
/// it sends is recorded among the step's events with when it happened and where in the
/// command's output it fell, exactly: the sender says how much it had printed. Nothing the
/// command prints is an event.
#[test]
fn a_command_sends_events_on_its_channel_and_they_are_placed_in_its_output() {
    use crate::sample::{Asked, Selector, sample};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let tool = acts(
        store.path(),
        "tool",
        &[
            "say before",
            "event progress done:=3 of:=10",
            r#"say provable-event: {"kind": "progress", "done": 9}"#,
            "event phase name=linking",
            "say after",
        ],
    );
    let nix = FakeNix::new(store.path(), vec![spec("unit", &tool, &src)]);
    let ran = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(states(&ran), [("unit".into(), State::Succeeded)], "{ran:#?}");
    let log = fs::read_to_string(ran.run_dir.join("logs/unit.log")).unwrap();
    let events = crate::sample::events(&crate::events::file(&ran.run_dir, "unit")).unwrap();
    let told: Vec<(&str, String)> = events
        .iter()
        .map(|event| {
            let value = event.value.as_ref().unwrap();
            let what = value["phase"].as_str().or(value["name"].as_str()).unwrap_or("");
            (event.by.as_str(), format!("{} {what}", value["kind"].as_str().unwrap()))
        })
        .collect();
    assert_eq!(
        told,
        [
            ("provable", "step started".to_owned()),
            ("command", "progress ".to_owned()),
            ("command", "phase linking".to_owned()),
            ("provable", "step ended".to_owned()),
        ],
        "{events:#?}"
    );
    // Typed as sent: numbers are numbers, text is text.
    assert_eq!(
        events[1].value.as_ref().unwrap(),
        &serde_json::json!({ "kind": "progress", "done": 3, "of": 10 })
    );
    // Each is where it fell in the output: after "before", and after the line that only
    // looks like an event, which is output and nothing more.
    let upto = |text: &str| (log.find(text).unwrap() + text.len()) as u64;
    assert_eq!(events[1].log_bytes, upto("before\n"), "{log}");
    assert_eq!(events[2].log_bytes, upto("\"done\": 9}\n"), "{log}");
    assert_eq!(events[3].log_bytes, log.len() as u64);
    assert!(log.ends_with("after\n") && !log.contains("linking"), "{log}");
    // And in time: each no earlier than the one before.
    assert!(events.windows(2).all(|pair| pair[0].at <= pair[1].at), "{events:#?}");

    // What the run measured of itself for a later wait: how long its command went between
    // one event and the next, since it sent some.
    let normal = crate::sample::history(state.path(), "unit", "another-run");
    assert_eq!(normal.runs, 1);
    assert!(
        normal
            .longest_event_gap_seconds
            .is_some_and(|gap| (0.0..5.0).contains(&gap)),
        "{normal:?}"
    );

    // A sample asks for a kind and is given the command's own event of it.
    let found = sample(&Asked {
        state: state.path().into(),
        check: "unit".into(),
        run: None,
        selector: Selector {
            kind: Some("progress".into()),
            after: 0,
            lines: 0,
            wait: None,
        },
    })
    .unwrap();
    assert_eq!(found["events"].as_array().unwrap().len(), 1, "{found:#}");
    assert_eq!(
        (&found["events"][0]["by"], &found["events"][0]["event"]["done"]),
        (&serde_json::json!("command"), &serde_json::json!(3))
    );
}

/// The event tools are built as a package in a workspace of their own, whose manifest says
/// of the workspace what the repository's says: every line of it but its members is a line
/// of the repository's `Cargo.toml`, and its members are the two event crates.
#[test]
fn the_event_tools_workspace_says_what_the_repositorys_does() {
    let whole = include_str!("../../../Cargo.toml");
    let tools = include_str!("../../../nix/event_tools/Cargo.toml");
    let lines = |text: &'static str| -> Vec<&'static str> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect()
    };
    // Its members are on one line, as the formatter writes a list that short; the
    // repository's, a longer list, are one to a line.
    let whole = lines(whole);
    let (members, rest): (Vec<&str>, Vec<&str>) =
        lines(tools).into_iter().partition(|line| line.starts_with("members"));
    for line in rest {
        assert!(
            whole.contains(&line),
            "nix/event_tools/Cargo.toml says {line:?}, which Cargo.toml does not"
        );
    }
    assert_eq!(
        members,
        [r#"members = ["crates/provable_events", "crates/provable_event_tools"]"#]
    );
    for member in ["\"crates/provable_events\",", "\"crates/provable_event_tools\","] {
        assert!(whole.contains(&member), "Cargo.toml has no member {member}");
    }
}

/// When a step's silence is worth a look comes from what its recorded runs make normal: it
/// is overdue past half again its longest run and a little, quiet past twice its longest
/// silence and no less than a floor, each doubled for every earlier wake of the step; and
/// with no recorded run there is nothing to compare with, which is said.
#[test]
fn a_steps_silence_is_judged_by_its_recorded_runs() {
    use crate::sample::{History, Silence, due, thresholds};
    use std::time::Duration;
    let seconds = Duration::from_secs_f64;
    // A step that has run for `elapsed`, printed nothing for `quiet`, and sent no event for
    // `eventless`.
    let silent = |elapsed: f64, quiet: f64, eventless: f64| Silence {
        elapsed: Some(seconds(elapsed)),
        quiet: Some(seconds(quiet)),
        eventless: Some(seconds(eventless)),
    };
    let none = History::default();
    let after = thresholds(&none, 0);
    assert!(
        after.overdue.is_none()
            && after.quiet.is_none()
            && after.eventless.is_none()
            && after.from.starts_with("none: no recorded run"),
        "{after:?}"
    );
    assert_eq!(due(&none, 0, &silent(9000.0, 9000.0, 9000.0)), None);

    let normal = History {
        runs: 3,
        longest_seconds: Some(60.0),
        longest_quiet_seconds: Some(20.0),
        longest_event_gap_seconds: Some(15.0),
        // Two tests it said the result of: one quick, one that takes a while.
        tests: [("app::quick".to_owned(), (3, 0.4)), ("app::slow".to_owned(), (3, 14.0))].into(),
    };
    // One test of a running step, past twice the longest it ever took (and no less than the
    // floor), is said by name, long before the step itself is overdue. One never seen
    // before has nothing to be compared with.
    let running = |tests: &[(&str, f64)]| -> Vec<(String, Duration)> {
        tests
            .iter()
            .map(|(test, ran)| (test.to_string(), seconds(*ran)))
            .collect()
    };
    use crate::sample::test_overdue;
    assert_eq!(
        test_overdue(&normal, 0, &running(&[("app::quick", 9.0), ("app::slow", 27.0)])),
        None
    );
    assert_eq!(test_overdue(&normal, 0, &running(&[("app::new", 9000.0)])), None);
    let wake = test_overdue(&normal, 0, &running(&[("app::quick", 11.0), ("app::slow", 20.0)])).unwrap();
    assert_eq!(
        (
            wake.reason.as_str(),
            wake.test.as_deref(),
            wake.observed_ms,
            wake.threshold_ms
        ),
        ("test_overdue", Some("app::quick"), 11_000, 10_000)
    );
    assert!(
        wake.from.contains("app::quick has run 11.0 s")
            && wake.from.contains("3 recorded runs")
            && wake.from.contains("0.4 s"),
        "{}",
        wake.from
    );
    // Of two past theirs, the one furthest past; and doubled for a reader woken before.
    let wake = test_overdue(&normal, 0, &running(&[("app::quick", 11.0), ("app::slow", 60.0)])).unwrap();
    assert_eq!((wake.test.as_deref(), wake.threshold_ms), (Some("app::slow"), 28_000));
    assert_eq!(
        test_overdue(&normal, 1, &running(&[("app::quick", 19.0), ("app::slow", 55.0)])),
        None
    );
    let after = thresholds(&normal, 0);
    assert_eq!(
        (after.overdue, after.quiet, after.eventless),
        (Some(seconds(95.0)), Some(seconds(40.0)), Some(seconds(30.0)))
    );
    assert!(
        ["3 recorded runs", "60.0 s", "20.0 s", "15.0 s"]
            .iter()
            .all(|said| after.from.contains(said)),
        "{}",
        after.from
    );
    // Inside what is normal: no wake. Past any: a wake that says which, and by how much.
    assert_eq!(due(&normal, 0, &silent(94.0, 39.0, 29.0)), None);
    let wake = due(&normal, 0, &silent(50.0, 41.0, 1.0)).unwrap();
    assert_eq!(
        (wake.reason.as_str(), wake.observed_ms, wake.threshold_ms),
        ("quiet", 41_000, 40_000)
    );
    let wake = due(&normal, 0, &silent(96.0, 1.0, 1.0)).unwrap();
    assert_eq!((wake.reason.as_str(), wake.threshold_ms), ("overdue", 95_000));
    // A command that prints all the while and has sent no event for longer than it ever
    // went between two: it is busy saying that nothing has changed.
    let wake = due(&normal, 0, &silent(50.0, 0.5, 31.0)).unwrap();
    assert_eq!(
        (wake.reason.as_str(), wake.observed_ms, wake.threshold_ms),
        ("eventless", 31_000, 30_000)
    );
    // A reader that was woken and went back to waiting is woken next at twice as long.
    assert_eq!(due(&normal, 1, &silent(96.0, 41.0, 31.0)), None);
    let after = thresholds(&normal, 1);
    assert_eq!(
        (after.overdue, after.quiet, after.eventless),
        (Some(seconds(190.0)), Some(seconds(80.0)), Some(seconds(60.0)))
    );
    assert!(after.from.contains("doubled 1 times"), "{}", after.from);
    // A command that was always chatty is not looked at for a pause under the floor, and one
    // whose silences were never measured, or that never sent an event, is judged by the rest.
    let chatty = History {
        longest_quiet_seconds: Some(0.3),
        longest_event_gap_seconds: Some(0.2),
        ..normal.clone()
    };
    let after = thresholds(&chatty, 0);
    assert_eq!(
        (after.quiet, after.eventless),
        (Some(seconds(10.0)), Some(seconds(10.0)))
    );
    let unmeasured = History {
        longest_quiet_seconds: None,
        longest_event_gap_seconds: None,
        ..normal
    };
    assert_eq!(due(&unmeasured, 0, &silent(10.0, 9000.0, 9000.0)), None);
}

/// A test that hangs is said by name. A step's command says when each test starts and
/// ends; one that started and has not ended is running, and a sample says which and for how
/// long. A wait ends when one has run past twice the longest it ever took, naming it, well
/// before the step is overdue. And a step stopped with a test still running says which
/// never finished, in its cause and to whoever reads it after.
#[test]
fn a_test_that_hangs_is_named_while_it_runs_and_after() {
    use crate::sample::{Asked, Selector, first_line, history, sample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // Two tests, as a test runner's relay says them: one quick, one that takes four
    // seconds, and hangs when a file its key does not hold is there.
    let hang = store.path().join("hang");
    let tool = acts(
        store.path(),
        "tool",
        &[
            "event test_started name=app::quick",
            "event test name=app::quick outcome=passed seconds:=0.1",
            "event test_started name=app::slow",
            "sleep 4",
            "say still here",
            &format!("file {} absent || sleep 120", hang.display()),
            "event test name=app::slow outcome=passed seconds:=4",
        ],
    );
    let run = |stop: Arc<AtomicBool>| {
        let (store, state, tool, src) = (
            store.path().to_path_buf(),
            state.path().to_path_buf(),
            tool.clone(),
            src.clone(),
        );
        std::thread::spawn(move || {
            let nix = FakeNix::new(&store, vec![spec("unit", &tool, &src)]);
            let options = Options {
                flake: PathBuf::from("."),
                state,
                only: vec![],
                cache: no_cache(),
                interrupted: stop,
                recheck: true,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            };
            let report = check(&nix, &options).unwrap();
            (report.run.clone(), report.outcomes.into_iter().next().unwrap().record)
        })
    };
    let asked = |run: Option<String>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run,
        selector: Selector {
            kind: Some("never".into()),
            after: 0,
            lines: 5,
            wait,
        },
    };

    // It passes: what each test took is what the next run's are compared with.
    let (_, record) = run(Default::default()).join().unwrap();
    assert_eq!(record.state, State::Succeeded, "{record:#?}");
    let normal = history(state.path(), "unit", "another-run");
    assert_eq!(
        normal.tests,
        [("app::quick".to_owned(), (1, 0.1)), ("app::slow".to_owned(), (1, 4.0))].into()
    );

    // It hangs in the slow test. A wait of two minutes ends on that test, by name, when it
    // has run past twice its four seconds and the floor, before the step is overdue.
    fs::write(&hang, "").unwrap();
    let runs = || fs::read_dir(state.path().join("runs")).unwrap().count();
    let before = runs();
    let stop = Arc::new(AtomicBool::new(false));
    let hung = run(stop.clone());
    let began = Instant::now();
    while runs() == before || !sample(&asked(None, None)).is_ok_and(|found| found["step"] == "running") {
        assert!(began.elapsed() < Duration::from_secs(30), "the run never began");
        std::thread::sleep(Duration::from_millis(50));
    }
    let found = sample(&asked(None, Some(120))).unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "it waited out a test that hung"
    );
    assert_eq!(found["woke"], "silence", "{found:#}");
    let wake = &found["wake"];
    assert_eq!(
        (&wake["reason"], &wake["test"]),
        (&serde_json::json!("test_overdue"), &serde_json::json!("app::slow")),
        "{found:#}"
    );
    assert!(
        wake["from"]
            .as_str()
            .unwrap()
            .contains("the longest it took in the 1 recorded runs"),
        "{wake}"
    );
    // What is running, and for how long: the one test, the other having ended.
    let tests = &found["tests"];
    assert_eq!(
        (&tests["ended"], &tests["failed"]),
        (&serde_json::json!(1), &serde_json::json!([]))
    );
    assert_eq!(tests["running"][0]["name"], "app::slow");
    assert!(tests["running"][0]["running_ms"].as_u64() >= Some(10_000), "{tests}");
    let line = first_line(&found);
    assert!(
        line.contains("running; 1 tests running, the longest app::slow for "),
        "{line}"
    );

    // Stopped with it still running: the step's cause names the test that never finished,
    // and so does a reader of it afterwards.
    stop.store(true, Ordering::SeqCst);
    let (stopped, record) = hung.join().unwrap();
    assert_ne!(record.state, State::Succeeded);
    let cause = record.cause.as_ref().unwrap();
    assert!(
        cause.summary.contains("1 tests did not finish: app::slow"),
        "{}",
        cause.summary
    );
    assert_eq!(
        cause.details["tests"],
        serde_json::json!({ "failed": [], "unfinished": ["app::slow"] })
    );
    let after = sample(&asked(Some(stopped), None)).unwrap();
    assert_eq!(after["tests"]["unfinished"], serde_json::json!(["app::slow"]));
    assert!(
        first_line(&after).ends_with("; 1 tests did not finish: app::slow"),
        "{}",
        first_line(&after)
    );
}

/// A wait on a running step ends early when the step has run longer than its recorded runs
/// make normal: the reader is woken to look while a slow step and a stuck one still look
/// alike, and is told the threshold and where it came from. The wake is recorded, and the
/// report judges it by what became of the step: found, when the step did not pass; early,
/// when it was only slow. A step with no recorded run to compare with waits as before, and
/// says so.
#[test]
fn a_wait_ends_when_a_step_is_silent_past_what_its_runs_make_normal() {
    use crate::sample::{Asked, Selector, history, report, sample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    // What the command does is told by files its key does not hold: nothing, a hang, or a
    // run slower than any before it that still passes.
    let (hang, slow) = (store.path().join("hang"), store.path().join("slow"));
    let tool = acts(
        store.path(),
        "tool",
        &[
            "say working",
            &format!("file {} absent || sleep 120", hang.display()),
            &format!("file {} absent || sleep 8", slow.display()),
        ],
    );
    let stop = Arc::new(AtomicBool::new(false));
    // A run of the check, from its own thread, though it has a pass: its report's run.
    let run = |stop: Arc<AtomicBool>| {
        let (store, state, tool, src) = (
            store.path().to_path_buf(),
            state.path().to_path_buf(),
            tool.clone(),
            src.clone(),
        );
        std::thread::spawn(move || {
            let nix = FakeNix::new(&store, vec![spec("unit", &tool, &src)]);
            let options = Options {
                flake: PathBuf::from("."),
                state,
                only: vec![],
                cache: no_cache(),
                interrupted: stop,
                recheck: true,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            };
            let report = check(&nix, &options).unwrap();
            (report.run.clone(), report.outcomes[0].record.state)
        })
    };
    let runs = || {
        fs::read_dir(state.path().join("runs"))
            .map(|runs| runs.count())
            .unwrap_or(0)
    };
    let asked = |run: Option<String>, wait: Option<u64>| Asked {
        state: state.path().into(),
        check: "unit".into(),
        run,
        selector: Selector {
            kind: Some("never".into()),
            after: 0,
            lines: 5,
            wait,
        },
    };
    // Its next run has begun: a sample without a run would otherwise read the one before.
    let begun = |before: usize| {
        let began = Instant::now();
        while runs() == before || !sample(&asked(None, None)).is_ok_and(|found| found["step"] == "running") {
            assert!(began.elapsed() < Duration::from_secs(30), "the run never began");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // The first run: nothing to compare with. A wait says so, and ends on the step's end.
    let (first, state_of_first) = run(stop.clone()).join().unwrap();
    assert_eq!(state_of_first, State::Succeeded);
    let found = sample(&asked(Some(first.clone()), Some(1))).unwrap();
    assert_eq!(found["woke"], "end");
    assert!(
        found["policy"].as_str().unwrap().starts_with("none: no recorded run"),
        "{found:#}"
    );
    // What it measured of itself is what the next run is compared with.
    let normal = history(state.path(), "unit", "another-run");
    assert_eq!(normal.runs, 1);
    let longest = normal.longest_seconds.unwrap();
    assert!(
        longest < 5.0 && normal.longest_quiet_seconds.is_some_and(|quiet| quiet <= longest + 1.0),
        "{normal:?}"
    );

    // It hangs: a wait of two minutes ends in seconds, on the silence, saying by how much
    // and from what.
    fs::write(&hang, "").unwrap();
    let before = runs();
    let hung = run(stop.clone());
    begun(before);
    let began = Instant::now();
    let found = sample(&asked(None, Some(120))).unwrap();
    assert!(
        began.elapsed() < Duration::from_secs(60),
        "it waited out a step that hung"
    );
    assert_eq!(
        (&found["woke"], &found["step"]),
        (&serde_json::json!("silence"), &serde_json::json!("running"))
    );
    let wake = &found["wake"];
    assert_eq!(wake["reason"], "overdue");
    assert!(wake["observed_ms"].as_u64() > wake["threshold_ms"].as_u64(), "{wake}");
    assert!(
        wake["from"].as_str().unwrap().contains("1 recorded runs that passed"),
        "{wake}"
    );
    // Woken once, a reader that waits again is not woken at once: the threshold has doubled.
    let again = sample(&asked(None, Some(1))).unwrap();
    assert_eq!(again["woke"], "time", "{again:#}");
    assert!(
        again["policy"].as_str().unwrap().contains("doubled 1 times"),
        "{again:#}"
    );
    stop.store(true, Ordering::SeqCst);
    let (hung, state_of_hung) = hung.join().unwrap();
    assert_ne!(state_of_hung, State::Succeeded);
    // The report: the wake found a step that did not pass.
    let judged = report(state.path(), "unit", Some(&hung)).unwrap();
    let wakes = judged["wakes"].as_array().unwrap();
    assert_eq!(wakes.len(), 1, "{judged:#}");
    assert_eq!(
        (&wakes[0]["found"], &wakes[0]["reason"]),
        (&serde_json::json!(true), &serde_json::json!("overdue"))
    );
    assert!(
        wakes[0]["then"].as_str().unwrap().starts_with("the step ended "),
        "{judged:#}"
    );
    assert!(judged["precision"]["useful"].as_u64() >= Some(1), "{judged:#}");
    fs::remove_file(&hang).unwrap();

    // It is only slow, and passes: the wake was early, and the report says so.
    fs::write(&slow, "").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let before = runs();
    let slower = run(stop);
    begun(before);
    let found = sample(&asked(None, Some(120))).unwrap();
    assert_eq!(found["woke"], "silence", "{found:#}");
    let (slower, state_of_slower) = slower.join().unwrap();
    assert_eq!(state_of_slower, State::Succeeded);
    let judged = report(state.path(), "unit", Some(&slower)).unwrap();
    let wake = &judged["wakes"][0];
    assert_eq!(wake["found"], false, "{judged:#}");
    assert!(
        wake["then"]
            .as_str()
            .unwrap()
            .contains("slow, not stuck, and the threshold was early"),
        "{judged:#}"
    );
    // And the slow run is now part of what is normal: the next one is compared with it.
    assert!(history(state.path(), "unit", "another-run").longest_seconds.unwrap() >= 8.0);
}

/// A deployment may say where its path is fetched from. The path is then brought into this
/// machine's store and held, before the command is called, by the deployment and not by
/// the configuration that wants it: so that configuration can be evaluated on a machine
/// that has no such path. A path that cannot be fetched is not yet, with nothing called.
#[test]
fn a_deployment_fetches_its_path_from_where_it_is_said_to_be() {
    use crate::deploy::{Deployment, Outcome, Ran, RunOptions, STATE, run_fetching, want};
    use std::cell::RefCell;
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let install = acts(
        work.path(),
        "install",
        &[&format!("append {} install $1", log.display())],
    );
    // What the channel's record names for what the path holds, and what the fetch brings.
    let named: RefCell<Option<String>> = Default::default();
    let brings = RefCell::new("sha256-what-came".to_owned());
    let wanting = |path: &str, from: Option<&str>| Deployment {
        name: "app".into(),
        repository: None,
        target: "main".into(),
        commit: "c0ffee".into(),
        path: path.into(),
        command: install.clone(),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: None,
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: from.map(str::to_owned),
        from_authority: None,
        nar_hash: named.borrow().clone(),
        verify_detached: false,
        state: STATE,
    };
    // What fetching was asked, in order with what the command did; and whether it works.
    let reachable = std::cell::Cell::new(false);
    let asked: RefCell<Vec<String>> = Default::default();
    let fetch = |from: &str, path: &str, folder: &Path| {
        asked.borrow_mut().push(format!("fetch {path} from {from}"));
        assert!(folder.ends_with("app"), "{folder:?}");
        match reachable.get() {
            true => {
                fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .and_then(|mut file| std::io::Write::write_all(&mut file, b"fetched\n"))
                    .unwrap();
                Ok(brings.borrow().clone())
            }
            false => Err(format!(
                "{path} is not in this machine's store and could not be fetched from {from}: no answer"
            )),
        }
    };
    let deploy = |path: &str, from: Option<&str>| {
        want(&root, &wanting(path, from)).unwrap();
        let by_hand = RunOptions {
            agent: false,
            force: false,
        };
        match run_fetching(&root, "app", &by_hand, &fetch).unwrap() {
            Ran::Attempted { outcome, output, .. } => (outcome, output),
            other => panic!("{other:?}"),
        }
    };
    let said = || {
        let said = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        said.lines().map(str::to_owned).collect::<Vec<_>>()
    };

    // The store it comes from does not answer: not yet, said why, and the command is not
    // called with a path that is not there.
    let (outcome, output) = deploy("/nix/store/one-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::NotYet, "{output}");
    assert!(
        output.starts_with("provable: /nix/store/one-app is not in this machine's store")
            && output.contains("http://cache.example"),
        "{output}"
    );
    assert!(said().is_empty());
    // It answers: fetched and held first, then installed.
    reachable.set(true);
    let (outcome, output) = deploy("/nix/store/two-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["fetched", "install /nix/store/two-app"]);
    // A deployment that names no such store is brought by its configuration, as before:
    // nothing is fetched.
    let before = asked.borrow().len();
    let (outcome, _) = deploy("/nix/store/three-app", None);
    assert_eq!(outcome, Outcome::Deployed);
    assert_eq!(said(), ["install /nix/store/three-app"]);
    assert_eq!(asked.borrow().len(), before);
    assert_eq!(
        *asked.borrow(),
        [
            "fetch /nix/store/one-app from http://cache.example",
            "fetch /nix/store/two-app from http://cache.example"
        ]
    );
    // The channel's record names what the path holds, and what came holds something else:
    // whoever made the cache say it was the path is not deployed, the command is not called,
    // and the attempt failed, since fetching again brings the same.
    *named.borrow_mut() = Some("sha256-named".into());
    let (outcome, output) = deploy("/nix/store/four-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Failed, "{output}");
    assert!(
        output.contains(
            "/nix/store/four-app holds sha256-what-came, not sha256-named, the hash the channel's record names"
        ),
        "{output}"
    );
    assert_eq!(said(), ["fetched"]);
    // What came is what it names: deployed.
    *brings.borrow_mut() = "sha256-named".into();
    let (outcome, output) = deploy("/nix/store/five-app", Some("http://cache.example"));
    assert_eq!(outcome, Outcome::Deployed, "{output}");
    assert_eq!(said(), ["fetched", "install /nix/store/five-app"]);

    // With real Nix: a path that is in the store already is fetched from nowhere and held,
    // by a root in the deployment's folder that names the whole store path, whatever is
    // inside it that is wanted; and what is no store path is refused.
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let folder = home.path().join("held-here");
    fs::create_dir(&folder).unwrap();
    crate::deploy::held_here(
        "http://cache.example",
        &format!("{nixpkgs}/lib/default.nix"),
        &folder,
        None,
        None,
    )
    .unwrap();
    assert_eq!(fs::read_link(folder.join("fetched")).unwrap(), PathBuf::from(&nixpkgs));
    let refused =
        crate::deploy::held_here("http://cache.example", "/tmp/not-in-the-store", &folder, None, None).unwrap_err();
    assert!(refused.contains("is not a path in the Nix store"), "{refused}");
    // A cache that asks for credentials is read as the authority the deployment names: the
    // copy is then Nix as this program gives that authority to one command.
    let copy = [
        "nix",
        "--extra-experimental-features",
        "nix-command",
        "copy",
        "--from",
        "s3://cache",
        "/nix/store/x",
    ];
    assert_eq!(
        crate::deploy::fetch_command("/bin/provable", "s3://cache", "/nix/store/x", None, Some("/routes")),
        copy
    );
    assert_eq!(
        crate::deploy::fetch_command(
            "/bin/provable",
            "s3://cache",
            "/nix/store/x",
            Some("cache-read"),
            Some("/routes")
        ),
        [
            &[
                "/bin/provable",
                "authority",
                "with",
                "cache-read",
                "--routes",
                "/routes",
                "--"
            ][..],
            &copy[..]
        ]
        .concat()
    );
    // The root is the garbage collector's: let it go with the test.
    fs::remove_file(folder.join("fetched")).unwrap();
}

/// A deployment's log holds every run of it, whoever ran it. The agent's standard output is
/// the log; a run by hand, or by a configuration's activation, says what it did on its own
/// standard output and in the log as well.
/// A deployment's attempt is a run of one step, read as a check's is: provable's own events
/// and the command's, the command's output as the log, a wait that returns on an event
/// while the command still runs, and the attempts kept held to their number.
#[test]
fn a_deployments_attempt_is_sampled_as_a_checks_step_is() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let install = acts(
        work.path(),
        "install",
        &[
            "say installing $1",
            "event progress done:=1 of:=2",
            "sleep 1.5",
            "event progress done:=2 of:=2",
        ],
    );
    let built = std::env::current_exe().unwrap();
    let provable = built
        .ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .expect("the provable command is built beside this test program");
    let command = |arguments: &[&str]| {
        let mut command = std::process::Command::new(&provable);
        command
            .args(arguments)
            .env("XDG_STATE_HOME", home.path())
            .env("HOME", home.path());
        command
    };
    let run = |arguments: &[&str]| {
        let output = command(arguments).output().unwrap();
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let want = |path: &str| {
        let (wanted, _, said) = run(&[
            "deploy",
            "want",
            "app",
            "--target",
            "main",
            "--commit",
            "c0ffee",
            "--path",
            path,
            "--command",
            &install,
        ]);
        assert!(wanted, "{said}");
    };

    // Before any attempt there is nothing to read, and the sample says where it looked.
    let (found, _, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(!found && said.contains("has recorded no attempt"), "{said}");
    // And a deployment has only its two steps.
    let (found, _, said) = run(&["sample", "--deployment", "app", "tests"]);
    assert!(!found && said.contains("deploy and verify"), "{said}");

    // A wait started before any attempt, with none coming, ends when its time is up and
    // says how long it waited and what was there instead.
    let (found, _, said) = run(&["sample", "--deployment", "app", "--wait", "1", "deploy"]);
    assert!(
        !found && said.contains("waited 1.") && said.contains("no run began that has deploy"),
        "{said}"
    );

    // While the command runs: a wait returns on its first event, with the step running. The
    // reader is started beside the attempt and waits for it to begin: nothing here waits
    // for the attempt's folder first.
    want("/nix/store/one");
    let runs = home.path().join(".local/state/provable-deploy/app/runs");
    let mut deploying = command(&["deploy", "run", "app"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let (found, sampled, said) = run(&[
        "sample",
        "--deployment",
        "app",
        "--kind",
        "progress",
        "--wait",
        "20",
        "deploy",
    ]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["woke"], "event", "{sampled}");
    assert_eq!(sampled["step"], "running", "{sampled}");
    assert_eq!(sampled["events"][0]["by"], "command", "{sampled}");
    assert_eq!(sampled["events"][0]["event"]["done"], 1, "{sampled}");
    assert!(said.contains("provable sample: deploy in run"), "{said}");
    assert!(deploying.wait().unwrap().success());

    // After it: the step ended, the log is what the command printed and nothing else, and
    // the events are provable's own with the command's between them, in order.
    let (found, sampled, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["state"], "Succeeded", "{sampled}");
    assert_eq!(
        sampled["tail"],
        serde_json::json!(["installing /nix/store/one"]),
        "{sampled}"
    );
    let kinds: Vec<String> = sampled["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| {
            format!(
                "{} {}{}",
                event["by"].as_str().unwrap(),
                event["event"]["kind"].as_str().unwrap(),
                event["event"]["phase"]
                    .as_str()
                    .map(|phase| format!(" {phase}"))
                    .unwrap_or_default()
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "provable step started",
            "command progress",
            "command progress",
            "provable command ended",
            "provable step ended",
        ],
        "{sampled}"
    );
    let ended = &sampled["events"][4]["event"];
    assert_eq!(
        (&ended["outcome"], &ended["exit"]),
        (&"deployed".into(), &0.into()),
        "{sampled}"
    );
    // The step's record is there in the fields a wait's history reads, and nothing is left
    // of the channel or of the old output file.
    let run_dir = fs::read_dir(&runs).unwrap().next().unwrap().unwrap().path();
    let step: serde_json::Value =
        serde_json::from_slice(&fs::read(run_dir.join("steps/01_deploy.json")).unwrap()).unwrap();
    assert_eq!(step["schema"], "provable.deploy_step.v1", "{step}");
    assert_eq!(step["processes"][0]["exit_code"], 0, "{step}");
    assert!(step["output"]["quiet_seconds"].as_f64().unwrap() >= 1.0, "{step}");
    assert!(!run_dir.join(".provable").exists() && !runs.with_file_name("output.log").exists());
    // The samples taken are recorded beside the runs, and the report reads them.
    let (found, report, said) = run(&["sample", "--report", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["check"], "deploy", "{report}");

    // An attempt that fails for want of its command is one too, and says so.
    fs::remove_file(&install).unwrap();
    want("/nix/store/two");
    let (deployed, _, _) = run(&["deploy", "run", "app"]);
    assert!(!deployed);
    let (found, sampled, said) = run(&["sample", "--deployment", "app", "deploy"]);
    assert!(found, "{said}");
    let sampled: serde_json::Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["state"], "Failed", "{sampled}");

    // Attempts that did not succeed are kept to their number, however many there are; the
    // one that succeeded stays, to say what is normal.
    for _ in 0..12 {
        let _ = run(&["deploy", "run", "app", "--force"]);
    }
    let kept: Vec<String> = fs::read_dir(&runs)
        .unwrap()
        .map(|entry| {
            let step = entry.unwrap().path().join("steps/01_deploy.json");
            let step: serde_json::Value = serde_json::from_slice(&fs::read(step).unwrap()).unwrap();
            step["state"].as_str().unwrap().to_owned()
        })
        .collect();
    assert_eq!(kept.len(), 11, "{kept:?}");
    assert_eq!(kept.iter().filter(|state| *state == "Succeeded").count(), 1, "{kept:?}");
}

#[test]
fn a_deployment_run_by_hand_is_in_the_deployments_log_too() {
    let home = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("deploy.log");
    let install = acts(work.path(), "install", &["say installing $1"]);
    let built = std::env::current_exe().unwrap();
    let provable = built
        .ancestors()
        .map(|folder| folder.join("provable"))
        .find(|provable| provable.is_file())
        .expect("the provable command is built beside this test program");
    let run = |arguments: &[&str]| {
        let output = std::process::Command::new(&provable)
            .args(arguments)
            .env("XDG_STATE_HOME", home.path())
            .env("HOME", home.path())
            .output()
            .unwrap();
        (
            output.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    let (wanted, said) = run(&[
        "deploy",
        "want",
        "app",
        "--target",
        "main",
        "--commit",
        "c0ffee",
        "--path",
        "/nix/store/one",
        "--command",
        &install,
        "--log",
        log.to_str().unwrap(),
    ]);
    assert!(wanted, "{said}");
    let (deployed, said) = run(&["deploy", "run", "app"]);
    assert!(
        deployed && said.contains("provable deploy app: Deployed (exit 0)"),
        "{said}"
    );
    let logged = fs::read_to_string(&log).unwrap();
    assert!(
        logged.contains("installing /nix/store/one") && logged.contains("provable deploy app: Deployed (exit 0)"),
        "{logged}"
    );
    // The agent's run says nothing twice: its standard output is the log, and it writes
    // there only by that.
    fs::remove_file(&log).unwrap();
    let (wanted, said) = run(&[
        "deploy",
        "want",
        "app",
        "--target",
        "main",
        "--commit",
        "c0ffee",
        "--path",
        "/nix/store/two",
        "--command",
        &install,
        "--log",
        log.to_str().unwrap(),
    ]);
    assert!(wanted, "{said}");
    let (ran, said) = run(&["deploy", "run", "app", "--agent"]);
    assert!(ran && said.contains("provable deploy app: Deployed (exit 0)"), "{said}");
    assert!(
        !log.exists(),
        "the agent wrote the log itself, beside its standard output"
    );
}

/// The records behind an admitted commit are read together afterwards: the admission names
/// the pass each check rests on, the pass is read under that key with what was seen of it
/// since, and the channel's move that named the commit is found, wherever the channel is
/// now, with whether a pinned key signed it. A pass that last failed, or is gone, or a
/// commit no move names, breaks the chain and is said. And Lean judges each chain as this
/// does: the model the theorems are about is the one the command reads by.
#[test]
fn the_records_behind_an_admitted_commit_are_read_as_one_chain() {
    use crate::evidence::{Chain, Options as Asked, complete, gaps, gather, lean_term};
    use crate::gate::{GateOptions, gate};
    use crate::nix::{Offered, Target};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let (key, public) = ssh_key(keys.path(), "channel");
    let ids = commits(repo.path(), &["one", "two"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let nix = FakeNix::new(store.path(), vec![spec("unit", &pass, &src)]);
    let out = store.path().join("tool-out").display().to_string();
    fs::create_dir(&out).unwrap();
    nix.cached.borrow_mut().insert(out.clone());
    let tool = crate::nix::Entry {
        outputs: [("out".to_owned(), out)].into(),
        ..entry("tool", false)
    };
    nix.targets.borrow_mut().insert(
        "main".into(),
        Target {
            checks: [("test-system".to_owned(), vec!["unit".to_owned()])].into(),
            builds: [("test-system".to_owned(), vec!["tool".to_owned()])].into(),
            channel: [(
                "test-system".to_owned(),
                [("tool".to_owned(), Offered::Build { build: "tool".into() })].into(),
            )]
            .into(),
            channel_keys: vec![public.clone()],
            channel_authority: Some("channel".into()),
            ..Default::default()
        },
    );
    let gated = |commit: &str| {
        *nix.builds.borrow_mut() = Some(builds(Some(commit), vec![tool.clone()]));
        gate(
            &nix,
            &GateOptions {
                flake: repo.path().into(),
                state: state.path().into(),
                target: "main".into(),
                commit: Some(commit.to_owned()),
                cache: crate::nix::CacheOverride {
                    routes: provable_trust::Routes::parse(&format!("channel={}", key.display())).unwrap(),
                    ..Default::default()
                },
                cache_root: cache.path().into(),
                wait: Default::default(),
                wait_poll: Default::default(),
                publish: true,
                hints: vec![],
            },
        )
        .unwrap()
    };
    let chain = |commit: &str| {
        gather(&Asked {
            flake: repo.path().into(),
            state: state.path().into(),
            target: "main".into(),
            commit: Some(commit.to_owned()),
            shared: false,
        })
    };
    // Each chain judged here, for Lean to judge too.
    let mut judged: Vec<Chain> = vec![];
    let mut keep = |chain: &Chain| judged.push(chain.clone());

    // Nothing judged the commit yet: there is no chain to read, and the way to one is said.
    let none = chain(&ids[0]).unwrap_err();
    assert!(
        none.contains("no admission") && none.contains("provable admit --only-judge main --rev"),
        "{none}"
    );

    // Refused, for want of a pass: the chain is of that refusal, and not complete.
    assert!(!gated(&ids[0]).admission.admitted);
    let refused = chain(&ids[0]).unwrap();
    assert!(!complete(&refused) && !refused.admitted, "{refused:#?}");
    assert!(
        gaps(&refused)
            .iter()
            .any(|gap| gap.contains("check test-system/unit is not met"))
    );
    keep(&refused);

    // The check passes and the gate admits: every link is there.
    let checked = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: state.path().into(),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert!(checked.all_passed());
    let report = gated(&ids[0]);
    assert!(
        report.admission.admitted && matches!(report.channel, Some(Ok(_))),
        "{report:#?}"
    );
    let whole = chain(&ids[0]).unwrap();
    assert!(complete(&whole) && gaps(&whole).is_empty(), "{whole:#?}");
    // For a program the same chain is one document, judged the same way.
    let said = crate::evidence::json(&whole);
    assert_eq!(
        (&said["schema"], &said["complete"], &said["gaps"]),
        (&"provable.evidence.v1".into(), &true.into(), &serde_json::json!([]))
    );
    assert_eq!(said["chain"]["commit"], ids[0].as_str());
    let requirement = &said["chain"]["requirements"][0];
    assert_eq!(
        (&requirement["met"], &requirement["pass"]["named"].is_string()),
        (&true.into(), &true)
    );
    let refused_said = crate::evidence::json(&refused);
    assert_eq!(refused_said["complete"], false);
    assert!(
        refused_said["gaps"].as_array().is_some_and(|gaps| !gaps.is_empty()),
        "{refused_said}"
    );
    assert_eq!(
        whole.admission,
        report.record.to_string(),
        "the newest that admitted it"
    );
    assert_eq!(
        (&whole.admission_target, &whole.admission_commit),
        (&"main".to_owned(), &ids[0])
    );
    let unit = whole
        .requirements
        .iter()
        .find(|r| r.name == "check test-system/unit")
        .unwrap();
    let link = unit.pass.clone().unwrap();
    assert_eq!(
        link.held.as_ref(),
        Some(&link.named),
        "the record is under the key the admission names"
    );
    assert!(
        link.confined.is_some() && link.signed_by.is_none() && link.runs == 0,
        "{link:?}"
    );
    assert!(
        whole
            .requirements
            .iter()
            .any(|r| r.name == "build test-system/tool" && r.pass.is_none())
    );
    let named = whole.channel.clone().unwrap();
    assert!(named.names == ids[0] && named.signed, "{named:?}");
    keep(&whole);

    // The pass runs again and fails: the newest observation decides, and the chain breaks
    // though no record of it changed. It passes again: whole, with the failure counted.
    let again = |run: &str, agreed: bool| {
        let name = provable_records::Name::new(format!("rechecks/{}/{run}.json", link.named)).unwrap();
        let observed = crate::check::Recheck {
            key: link.named.clone(),
            check: "unit".into(),
            pass_run: link.run.clone().unwrap(),
            run: run.into(),
            state: if agreed { "Succeeded" } else { "Failed" }.into(),
            agreed,
            outputs_agreed: None,
            observed: None,
        };
        provable_records::create(&DirectoryStore::new(state.path()), &name, &observed).unwrap();
    };
    again("20300101T000000000Z-1", false);
    let failed = chain(&ids[0]).unwrap();
    assert!(!complete(&failed), "{failed:#?}");
    assert!(
        gaps(&failed)
            .iter()
            .any(|gap| gap.contains("failed the last time it ran again")),
        "{:?}",
        gaps(&failed)
    );
    keep(&failed);
    again("20300101T000000000Z-2", true);
    let passed = chain(&ids[0]).unwrap();
    let seen = passed.requirements.iter().find_map(|r| r.pass.clone()).unwrap();
    assert!(
        complete(&passed) && (seen.runs, seen.failed, seen.newest_failed) == (2, 1, false),
        "{seen:?}"
    );
    keep(&passed);

    // The channel moves on to the next commit: the first commit's chain is still whole, by
    // the move that named it, and the second has its own.
    assert!(gated(&ids[1]).admission.admitted);
    let earlier = chain(&ids[0]).unwrap();
    let later = chain(&ids[1]).unwrap();
    assert!(complete(&earlier) && complete(&later), "{earlier:#?} {later:#?}");
    assert_ne!(earlier.channel.as_ref().unwrap().at, later.channel.as_ref().unwrap().at);
    keep(&later);

    // A key the target does not pin signed nothing: the same move, judged by another key.
    let (_, other_public) = ssh_key(keys.path(), "other");
    let by_other = crate::channel::named(repo.path(), "main", &ids[0], &[other_public])
        .unwrap()
        .unwrap();
    assert!(by_other.names == ids[0] && !by_other.signed, "{by_other:?}");
    // And a commit no move named is said to be so, with what the channel names now.
    let unnamed = crate::channel::named(
        repo.path(),
        "main",
        "0000000000000000000000000000000000000000",
        &[public],
    )
    .unwrap()
    .unwrap();
    assert!(unnamed.names == ids[1] && !unnamed.signed, "{unnamed:?}");

    // The pass record goes: the admission still names it, and nothing stands behind that.
    fs::remove_file(state.path().join(format!("verdicts/{}.json", link.named))).unwrap();
    let gone = chain(&ids[0]).unwrap();
    assert!(!complete(&gone), "{gone:#?}");
    assert!(
        gaps(&gone)
            .iter()
            .any(|gap| gap.contains("is not among this machine's records")),
        "{:?}",
        gaps(&gone)
    );
    keep(&gone);

    // What records here did not show, made by hand from the whole chain: each way a link
    // can fail to hold, and each way it holds.
    let with = |change: &dyn Fn(&mut Chain)| {
        let mut changed = whole.clone();
        change(&mut changed);
        changed
    };
    let pass_of = |chain: &mut Chain, change: &dyn Fn(&mut crate::evidence::PassLink)| {
        change(chain.requirements.iter_mut().find_map(|r| r.pass.as_mut()).unwrap())
    };
    let made: Vec<(Chain, bool)> = vec![
        (with(&|c| c.admission_commit = ids[1].clone()), false),
        (with(&|c| c.admission_target = "other".into()), false),
        (with(&|c| c.channel.as_mut().unwrap().signed = false), false),
        (with(&|c| c.channel.as_mut().unwrap().names = ids[1].clone()), false),
        (with(&|c| c.channel = None), true),
        (with(&|c| pass_of(c, &|p| p.held = Some("another".into()))), false),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("inherited".into()))
            }),
            false,
        ),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("none".into()))
            }),
            false,
        ),
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = Some("provable".into()))
            }),
            true,
        ),
        // A host check's pass says nothing of confinement.
        (
            with(&|c| {
                c.require_confined = true;
                pass_of(c, &|p| p.confined = None)
            }),
            true,
        ),
        // Unconfined, where the target does not ask.
        (with(&|c| pass_of(c, &|p| p.confined = Some("none".into()))), true),
        // Another machine's, taken signed; and one nothing vouches for.
        (
            with(&|c| {
                pass_of(c, &|p| {
                    p.held = None;
                    p.confined = None;
                    p.signed_by = Some("mldsa65 \"quoted\\key".into())
                })
            }),
            true,
        ),
        (with(&|c| pass_of(c, &|p| p.held = None)), false),
    ];
    for (chain, expected) in &made {
        assert_eq!(complete(chain), *expected, "{chain:#?}");
        assert_eq!(gaps(chain).is_empty(), *expected, "{:?} {chain:#?}", gaps(chain));
        judged.push(chain.clone());
    }
    for chain in &judged {
        assert_eq!(complete(chain), gaps(chain).is_empty(), "{chain:#?}");
    }

    // Lean judges every one of them by `Chain.complete`, and each file's statement is what
    // this judged: the file checks only where the two agree.
    let proofs = tempfile::tempdir().unwrap();
    let model = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../proofs/evidence.lean");
    fs::copy(&model, proofs.path().join("evidence.lean")).unwrap_or_else(|e| panic!("{}: {e}", model.display()));
    let mut chains = String::from("import evidence\nopen Provable\n\n");
    for (index, chain) in judged.iter().enumerate() {
        chains.push_str(&lean_term(chain, &format!("chain_{index}")));
        chains.push('\n');
    }
    fs::write(proofs.path().join("chains.lean"), &chains).unwrap();
    let lean = |args: &[&str]| {
        let output = std::process::Command::new("lean")
            .args(args)
            .current_dir(proofs.path())
            .env("LEAN_PATH", proofs.path())
            .output()
            .expect("lean, which the flake's shell has");
        assert!(
            output.status.success(),
            "lean {args:?}: {}{}\n{chains}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    lean(&["-o", "evidence.olean", "evidence.lean"]);
    lean(&["chains.lean"]);
    // And a statement that is not so does not check: the file is no formality.
    let wrong = chains.replacen("chain_0.complete = false", "chain_0.complete = true", 1);
    assert_ne!(wrong, chains);
    fs::write(proofs.path().join("wrong.lean"), wrong).unwrap();
    let refused = std::process::Command::new("lean")
        .arg("wrong.lean")
        .current_dir(proofs.path())
        .env("LEAN_PATH", proofs.path())
        .output()
        .unwrap();
    assert!(!refused.status.success());
}

/// After a take, the repository's checks that ended otherwise than at the commit the branch
/// was at are named beside the claims of what it brings that might explain them: a
/// `refactor` claims that nothing ends otherwise, so it is contradicted; the other kinds
/// might explain it. A check with no run at that commit, or one that ended the same, is not
/// named. The step records are scripted, as a check writes them.
#[test]
fn a_take_names_the_checks_that_ended_otherwise_beside_the_claims() {
    use crate::take::{differed, differed_said};
    let state = tempfile::tempdir().unwrap();
    let (before, after) = ("b".repeat(40), "t".repeat(40));
    let step = |run: &str, n: usize, check: &str, at: &str, dirty: bool, ended: &str| {
        let steps = state.path().join("runs").join(run).join("steps");
        fs::create_dir_all(&steps).unwrap();
        fs::write(
            steps.join(format!("{n:02}_{check}.json")),
            format!(
                r#"{{"step":"{check}","state":"{ended}","output":{{"source":{{"revision":"{at}","dirty":{dirty}}}}}}}"#
            ),
        )
        .unwrap();
    };
    // At the branch's commit: an older run, and a newer one that counts.
    step("20261201T000000000Z-1", 1, "unit", &before, false, "Failed");
    step("20261202T000000000Z-1", 1, "unit", &before, false, "Succeeded");
    step("20261202T000000000Z-1", 2, "lint", &before, false, "Reused");
    step("20261202T000000000Z-1", 3, "e2e", &before, false, "Failed");
    // With changes in the tree: not the branch's commit.
    step("20261203T000000000Z-1", 1, "docs", &before, true, "Succeeded");
    // The take's run.
    let take = "20261204T000000000Z-1";
    step(take, 1, "unit", &after, false, "Failed");
    step(take, 2, "lint", &after, false, "Succeeded");
    step(take, 3, "e2e", &after, false, "Succeeded");
    step(take, 4, "docs", &after, false, "Failed");
    step(take, 5, "new", &after, false, "Failed");
    let found = differed(state.path(), take, &before);
    let named: Vec<(&str, &str, &str)> = found
        .iter()
        .map(|d| (d.check.as_str(), d.before.as_str(), d.after.as_str()))
        .collect();
    assert_eq!(named, [("e2e", "Failed", "Succeeded"), ("unit", "Succeeded", "Failed")]);
    assert_eq!(found[1].run_before, "20261202T000000000Z-1");

    let change = |commit: char, subject: &str, kind: &str| crate::claims::Change {
        commit: commit.to_string().repeat(40),
        subject: subject.into(),
        claims: crate::claims::claims(&format!("S\n\nChange: {kind}")),
    };
    let span = crate::claims::Span {
        from: "a".repeat(40),
        to: "c".repeat(40),
        commits: vec![
            change('1', "Hold the lock once", "fix"),
            change('2', "Tidy the reader", "refactor"),
            crate::claims::Change {
                commit: "3".repeat(40),
                subject: "Wording".into(),
                claims: Default::default(),
            },
        ],
        more: 0,
    };
    assert_eq!(
        differed_said(&found, Some(&span)).unwrap(),
        "ended otherwise than before the take: e2e (Failed then, Succeeded now), unit (Succeeded then, Failed now); \
         what might explain it: 111111111111 fix (Hold the lock once); \
         it contradicts what these claim, that nothing ends otherwise: 222222222222 refactor (Tidy the reader)"
    );
    assert_eq!(differed_said(&[], Some(&span)), None);
    assert_eq!(
        differed_said(&found[..1], None).unwrap(),
        "ended otherwise than before the take: e2e (Failed then, Succeeded now); \
         no commit it brings claims a change that might explain that"
    );
}

/// A deployment's command, and its verify command, are told the commit that wants the path
/// they are given (`PROVABLE_DEPLOY_COMMIT`): a command that switches to a configuration
/// says it to that configuration's own deployments, so the configuration holds no commit.
#[test]
fn a_deployments_commands_are_told_the_commit_that_wants_the_path() {
    use crate::deploy::{Deployment, Ran, RunOptions, STATE, qualify, run, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let work = tempfile::tempdir().unwrap();
    let log = work.path().join("log");
    let told = |name: &str| {
        acts(
            work.path(),
            name,
            &[&format!("append {} {name} $1 $PROVABLE_DEPLOY_COMMIT", log.display())],
        )
    };
    let wanted = Deployment {
        name: "configuration".into(),
        repository: None,
        target: "box".into(),
        commit: "c0ffee".into(),
        path: "/nix/store/x-system".into(),
        command: told("switch"),
        log: None,
        timeout: None,
        retry_interval: None,
        verify: Some(told("verify")),
        qualified_authority: None,
        routes: None,
        qualified_remote: None,
        approved_by: vec![],
        approve_authority: None,
        service: None,
        from: None,
        from_authority: None,
        nar_hash: None,
        verify_detached: false,
        state: STATE,
    };
    want(&root, &wanted).unwrap();
    let by_hand = RunOptions {
        agent: false,
        force: false,
    };
    assert!(matches!(
        run(&root, "configuration", &by_hand).unwrap(),
        Ran::Attempted {
            outcome: crate::deploy::Outcome::Deployed,
            ..
        }
    ));
    qualify(&root, "configuration", false).unwrap();
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "switch /nix/store/x-system c0ffee\nverify /nix/store/x-system c0ffee\n"
    );
}

/// `provable admit --due`: a target that says a branch is admitted, with nobody asking, at
/// each commit that lands there, in a checkout of the look's own. A target whose admission
/// may yet end otherwise with no new commit (another system's part was not made yet) is
/// asked again at the next look, and one that is settled is not; when all are, a look does
/// nothing, not even an evaluation, until the branch moves. Git is real here; admitting
/// is `admit`'s part and is scripted.
#[test]
fn a_target_that_judges_a_branch_is_admitted_at_each_commit_that_lands_there() {
    use crate::admit::Ended;
    use crate::landed::{Judged, Looked, Options, look};
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(dir, "git", &with).trim().to_owned()
    };
    // Where the branch is, and a checkout of it that a person works in.
    let upstream = all_path.join("upstream");
    fs::create_dir(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "main"]);
    let lands = |text: &str| {
        git(&upstream, &["commit", "-q", "--allow-empty", "-m", text]);
        git(&upstream, &["rev-parse", "HEAD"])
    };
    let first = lands("one");
    let work = all_path.join("work");
    git(&all_path, &["clone", "-q", upstream.to_str().unwrap(), "work"]);
    let state = all_path.join("state");

    // Two configurations' targets judge main, one judges another branch, one judges none.
    let nix = FakeNix::new(&all_path.join("store"), vec![]);
    let on = |branch: &str| crate::nix::Target {
        on: Some(crate::nix::OnBranch { branch: branch.into() }),
        ..Default::default()
    };
    *nix.targets.borrow_mut() = [
        ("box".to_owned(), on("main")),
        ("mac".to_owned(), on("main")),
        ("release".to_owned(), on("release")),
        ("main".to_owned(), Default::default()),
    ]
    .into();
    // The time of each look is the test's to say.
    let clock = std::cell::Cell::new(1_000i64);
    let options = |branch: &str| Options {
        flake: work.clone(),
        state: state.clone(),
        remote: "origin".into(),
        branch: branch.into(),
        now: clock.get(),
    };
    // What each admission is scripted to come to, and each one asked for: the target, and
    // the commit the checkout it was given is at.
    let comes = RefCell::new(std::collections::BTreeMap::<&str, Judged>::new());
    let asked = RefCell::new(vec![]);
    let mut admit = |checkout: &Path, target: &str| {
        asked
            .borrow_mut()
            .push((target.to_owned(), git(checkout, &["rev-parse", "HEAD"])));
        comes.borrow().get(target).cloned().ok_or("not scripted".to_owned())
    };
    let judged = |ended, again| Judged { ended, again };
    let took = |asked: &RefCell<Vec<(String, String)>>| std::mem::take(&mut *asked.borrow_mut());

    // The first look: both are asked, at the commit the branch names. The Mac's part was
    // not made yet, which a machine of that system may still do.
    comes.borrow_mut().insert("box", judged(Ended::Admitted, false));
    comes.borrow_mut().insert("mac", judged(Ended::Refused, true));
    let Looked::Admitted { commit, targets } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(commit, first);
    assert_eq!(
        targets,
        [
            ("box".to_owned(), Ok(judged(Ended::Admitted, false))),
            ("mac".to_owned(), Ok(judged(Ended::Refused, true)))
        ]
    );
    assert_eq!(
        took(&asked),
        [("box".to_owned(), first.clone()), ("mac".to_owned(), first.clone())]
    );
    // The look's checkout is gone, and the one a person works in was not touched.
    assert!(!state.join("landed/checkout").exists());
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // A look half a minute later: what was asked is left a minute, so nothing is asked and
    // nothing evaluated; a look a second short of the minute waits that second.
    comes.borrow_mut().insert("mac", judged(Ended::Refused, true));
    let evaluated = nix.evaluated_at.borrow().len();
    for (at, left) in [(1_030, 30), (1_059, 1)] {
        clock.set(at);
        assert_eq!(
            look(&nix, &options("main"), &mut admit).unwrap(),
            Looked::Waiting {
                commit: first.clone(),
                seconds: left
            }
        );
    }
    assert!(took(&asked).is_empty());
    assert_eq!(nix.evaluated_at.borrow().len(), evaluated);
    // At the minute it is asked again, and still lacks its part: the next pause is twice as
    // long, and each after it, up to a quarter of an hour.
    clock.set(1_060);
    look(&nix, &options("main"), &mut admit).unwrap();
    assert_eq!(took(&asked), [("mac".to_owned(), first.clone())]);
    clock.set(1_060 + 119);
    assert!(matches!(
        look(&nix, &options("main"), &mut admit).unwrap(),
        Looked::Waiting { seconds: 1, .. }
    ));
    assert_eq!(
        [1, 2, 3, 4, 5, 6, 60].map(crate::landed::pause),
        [60, 120, 240, 480, 900, 900, 900]
    );

    // The next look once that pause is over, the branch where it was: only what may end
    // otherwise is asked again.
    clock.set(1_060 + 120);
    comes.borrow_mut().insert("mac", judged(Ended::Admitted, false));
    let Looked::Admitted { targets, .. } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(targets, [("mac".to_owned(), Ok(judged(Ended::Admitted, false)))]);
    assert_eq!(took(&asked), [("mac".to_owned(), first.clone())]);

    // Every target settled: a look asks nothing and evaluates nothing.
    let evaluated = nix.evaluated_at.borrow().len();
    assert_eq!(
        look(&nix, &options("main"), &mut admit).unwrap(),
        Looked::Settled { commit: first.clone() }
    );
    assert!(took(&asked).is_empty());
    assert_eq!(nix.evaluated_at.borrow().len(), evaluated);

    // A commit lands: both are asked at it. One refused for what only another commit
    // changes is settled as it is, and not asked again; one that could not be judged is.
    let second = lands("two");
    comes.borrow_mut().insert("box", judged(Ended::Refused, false));
    comes.borrow_mut().remove("mac");
    let Looked::Admitted { commit, targets } = look(&nix, &options("main"), &mut admit).unwrap() else {
        panic!()
    };
    assert_eq!(commit, second);
    assert_eq!(targets[1], ("mac".to_owned(), Err("not scripted".to_owned())));
    assert_eq!(
        took(&asked),
        [("box".to_owned(), second.clone()), ("mac".to_owned(), second.clone())]
    );
    comes.borrow_mut().insert("mac", judged(Ended::Admitted, false));
    clock.set(clock.get() + 60);
    look(&nix, &options("main"), &mut admit).unwrap();
    assert_eq!(took(&asked), [("mac".to_owned(), second.clone())]);
    // The checkout a person works in is still where they left it.
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), first);

    // A branch no target says: nothing is asked.
    git(&upstream, &["branch", "quiet"]);
    assert_eq!(
        look(&nix, &options("quiet"), &mut admit).unwrap(),
        Looked::NoTarget { commit: second }
    );
    assert!(took(&asked).is_empty());
}

/// `provable take`: a repository takes the commit of an input that the input's gate
/// admitted, on a commit of its own that goes through its own gate. Refused, nothing is
/// pushed, the record says which commit of the input it does not pass with and at what, and
/// it is not tried again until the channel or the branch moves. Admitted, the commit that
/// moves the lock is pushed to the branch. The checkout a person works in is never written
/// to. Git is real here; moving a lock is Nix's part and admitting is `admit`'s, and both
/// are scripted.
#[test]
fn a_repository_takes_what_an_inputs_gate_admitted_through_its_own_gate() {
    use crate::admit::Ended;
    use crate::take::{TakeEnded, TakeOptions, Taken, Took, takes};
    // What the repository says moves with the input is run in the take's checkout: here it
    // writes another lock that names the input's commit.
    let also_ran = RefCell::new(vec![]);
    let take = |nix: &FakeNix, options: &TakeOptions, admit: &mut dyn FnMut(&Path) -> Result<Taken, String>| {
        crate::take::take(nix, options, admit, &mut |checkout, words, commit| {
            also_ran.borrow_mut().push((words.to_vec(), commit.to_owned()));
            fs::write(checkout.join("other.lock"), commit).map_err(|e| e.to_string())
        })
    };
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let git = |dir: &Path, args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(dir, "git", &with).trim().to_owned()
    };
    // The publisher: a commit, and a channel whose record says the gate admitted it.
    let publisher = all_path.join("publisher");
    fs::create_dir(&publisher).unwrap();
    git(&publisher, &["init", "-q", "-b", "main"]);
    let publish = |text: &str| {
        fs::write(publisher.join("a.txt"), text).unwrap();
        git(&publisher, &["add", "a.txt"]);
        git(&publisher, &["commit", "-q", "-m", text]);
        let admitted = git(&publisher, &["rev-parse", "HEAD"]);
        git(&publisher, &["checkout", "-q", "-B", "channel"]);
        fs::write(publisher.join("channel.json"), format!(r#"{{"commit":"{admitted}"}}"#)).unwrap();
        git(&publisher, &["add", "channel.json"]);
        git(&publisher, &["commit", "-q", "-m", "channel"]);
        git(&publisher, &["update-ref", "refs/provable/channel/main", "HEAD"]);
        git(&publisher, &["checkout", "-q", "main"]);
        admitted
    };
    let first = publish("one");
    // Between the two it admits, a commit that says what it is (`crate::claims`).
    git(
        &publisher,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Hold the lock once\n\nWhy, in prose.\n\nChange: fix\nRule: a lock is held once\nTest: a_lock_is_held_once",
        ],
    );
    let claimed = git(&publisher, &["rev-parse", "HEAD"]);
    let second = publish("two");

    // The repository that takes: its remote, and the checkout a person works in, whose
    // lock names the publisher's first commit.
    let origin = all_path.join("origin.git");
    git(
        &all_path,
        &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()],
    );
    let work = all_path.join("work");
    git(
        &all_path,
        &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()],
    );
    git(&work, &["config", "user.name", "test"]);
    git(&work, &["config", "user.email", "test@example.invalid"]);
    git(&work, &["checkout", "-q", "-b", "main"]);
    let lock = serde_json::json!({
        "nodes": {
            "root": { "inputs": { "dep": "dep" } },
            "dep": { "locked": { "type": "git", "url": format!("file://{}", publisher.display()), "rev": first } }
        },
        "root": "root", "version": 7
    });
    fs::write(work.join("flake.lock"), serde_json::to_string_pretty(&lock).unwrap()).unwrap();
    git(&work, &["add", "flake.lock"]);
    git(&work, &["commit", "-q", "-m", "lock"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let began = git(&work, &["rev-parse", "HEAD"]);
    // Work a person has not committed, which no take may touch.
    fs::write(work.join("notes.txt"), "mine").unwrap();

    let state = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let options = TakeOptions {
        flake: work.clone(),
        state: state.path().into(),
        input: "dep".into(),
        branch: "main".into(),
        remote: "origin".into(),
        channel: "main".into(),
        signed_by: vec![],
    };
    let remote_main = || git(&origin, &["rev-parse", "refs/heads/main"]);
    let asked = std::cell::Cell::new(0);
    let ends = |ended: Ended, failed: &[&str]| {
        let failed: Vec<String> = failed.iter().map(|name| (*name).to_owned()).collect();
        let second = second.clone();
        let asked = &asked;
        move |checkout: &Path| -> Result<Taken, String> {
            asked.set(asked.get() + 1);
            // What is admitted is a commit of the checkout made for it, whose lock names
            // the admitted commit.
            let lock = fs::read_to_string(checkout.join("flake.lock")).unwrap();
            assert!(lock.contains(&second), "{lock}");
            assert_eq!(run_in(checkout, "git", &["status", "--porcelain"]), "");
            Ok(Taken {
                ended,
                run: Some("run-1".into()),
                failed: failed.clone(),
            })
        }
    };

    // The channel named the commit, and what the input names still fetches the commit the
    // lock has: the publisher's branch lands after its channel moves, and this take looked
    // between the two. Nothing is learnt of the two commits, so nothing is recorded and
    // nothing is held: the same look again finds the same, and is not refused as held.
    *nix.updates_to.borrow_mut() = Some(first.clone());
    for _ in 0..2 {
        assert_eq!(
            take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap(),
            Took::NotYet {
                commit: second.clone(),
                fetches: first.clone()
            }
        );
    }
    assert!(takes(state.path(), "dep").is_empty() && asked.get() == 0);
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // And so it is when what the input fetches is another commit before the admitted one,
    // not the one the lock has: the input's source lags the channel. It is the same look
    // made too early, and holds nothing; held, the repository would stay where it is until
    // the publisher's channel next moved.
    *nix.updates_to.borrow_mut() = Some(claimed.clone());
    assert!(
        matches!(
            take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap(),
            Took::NotYet { .. }
        ),
        "a source that lags the channel is not yet, not a hold"
    );
    assert!(takes(state.path(), "dep").is_empty() && asked.get() == 0);

    // The input's source names something the channel did not admit: nothing is committed.
    *nix.updates_to.borrow_mut() = Some("f".repeat(40));
    let Took::Tried(record) = take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap() else {
        panic!("not tried");
    };
    assert_eq!((&record.ended, asked.get()), (&TakeEnded::LockNotMoved, 0));
    assert!(record.ended.holds() && record.ended.made().is_none());
    assert!(
        record.said.contains("is not what the channel admitted"),
        "{}",
        record.said
    );

    // It fetches the admitted commit, and this repository's checks do not pass with it:
    // nothing is pushed, and the record says which commit and which checks.
    *nix.updates_to.borrow_mut() = Some(second.clone());
    // (The lock case above holds this commit until something moves; the branch does.)
    fs::write(work.join("b.txt"), "b").unwrap();
    git(&work, &["add", "b.txt"]);
    git(&work, &["commit", "-q", "-m", "work"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let pushed = git(&work, &["rev-parse", "HEAD"]);
    // A take stopped from outside while its checks ran learnt nothing of the commit: it
    // is written down as that, holds nothing, and the next take tries the same commit.
    let Took::Tried(record) = take(&nix, &options, &mut ends(Ended::Checks { interrupted: true }, &[])).unwrap() else {
        panic!("not tried");
    };
    assert!(
        matches!(record.ended, TakeEnded::Interrupted { .. }) && !record.ended.holds(),
        "{record:?}"
    );
    let Took::Tried(record) = take(
        &nix,
        &options,
        &mut ends(Ended::Checks { interrupted: false }, &["unit"]),
    )
    .unwrap() else {
        panic!("not tried");
    };
    assert_eq!(
        (record.commit.as_str(), record.from.as_str()),
        (second.as_str(), first.as_str())
    );
    let TakeEnded::ChecksFailed { commit, failed } = &record.ended else {
        panic!("{record:?}");
    };
    assert_eq!(
        (failed.clone(), commit.run.clone(), commit.moved.clone()),
        (
            vec!["unit".to_owned()],
            Some("run-1".to_owned()),
            vec!["flake.lock".to_owned()]
        )
    );
    assert_eq!(record.branch_at, pushed);
    assert!(
        record.said.contains("these checks do not pass: unit"),
        "{}",
        record.said
    );
    // What it brings is the publisher's commits after the one the lock named, oldest
    // first, each with what it claims; said beside the checks that do not pass.
    let span = record.span.as_ref().expect("the span was read");
    assert_eq!(record.span_unread, None);
    assert_eq!(
        (span.from.as_str(), span.to.as_str(), span.more),
        (first.as_str(), second.as_str(), 0)
    );
    let brought: Vec<(&str, &str)> = span
        .commits
        .iter()
        .map(|change| (change.commit.as_str(), change.subject.as_str()))
        .collect();
    assert_eq!(
        brought,
        [(claimed.as_str(), "Hold the lock once"), (second.as_str(), "two")]
    );
    assert_eq!(span.commits[0].claims.changes, ["fix"]);
    assert_eq!(span.commits[0].claims.tests, ["a_lock_is_held_once"]);
    assert!(span.commits[1].claims.is_empty());
    assert!(
        record.said.ends_with("; it brings 2 commits, claiming fix"),
        "{}",
        record.said
    );
    // The commit that moves the lock says it too, and claims what it is itself.
    let message = git(&work, &["log", "-1", "--format=%B", &commit.made]);
    assert!(
        message.contains("It brings 2 commits, claiming fix:")
            && message.contains("fix (rule a lock is held once; test a_lock_is_held_once): Hold the lock once")
            && message.contains("- 1 more that claim nothing"),
        "{message}"
    );
    assert_eq!(crate::claims::claims(&message).changes, ["dependency"]);
    assert_eq!(remote_main(), pushed);
    // The publisher's repository, here, whose gate admitted the commit, is told: a
    // contradiction of its admission, which its status says until it no longer holds.
    let cache = tempfile::tempdir().unwrap();
    let admitted = publisher.join(".provable/admissions/main").join(&second);
    fs::create_dir_all(&admitted).unwrap();
    fs::write(
        admitted.join("run1.json"),
        format!(r#"{{"admitted":true,"commit":"{second}","at":"2026-12-10T00:00:00.000Z"}}"#),
    )
    .unwrap();
    crate::status::publish(cache.path(), &publisher.join(".provable")).unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let publisher_status = || {
        let status = crate::status::status_with(
            std::slice::from_ref(&publisher),
            Some(cache.path()),
            Some(deploy.path()),
            1_765_324_800_000,
        );
        status.repositories[0].targets[0].clone()
    };
    assert_eq!(publisher_status().level, crate::status::Level::Ok);
    let told = crate::take::tell_input(cache.path(), &work, "main", &record);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].starts_with(publisher.join(".provable/taken_by/main").join(&second)));
    let target = publisher_status();
    assert_eq!(target.level, crate::status::Level::Attention);
    assert_eq!(target.refused_by, [work.display().to_string()]);
    assert_eq!(
        target.why.as_deref(),
        Some(format!("work took {} and its checks unit did not pass", &second[..12]).as_str())
    );
    // Told nothing of an ending that says nothing of the commit.
    let stopped = crate::take::TakeRecord {
        ended: TakeEnded::Error,
        ..record.clone()
    };
    assert!(crate::take::tell_input(cache.path(), &work, "main", &stopped).is_empty());
    // The person's checkout is as it was, and the take's own is gone.
    assert_eq!(git(&work, &["rev-parse", "HEAD"]), pushed);
    assert_eq!(git(&work, &["status", "--porcelain"]), "?? notes.txt");
    assert_eq!(git(&work, &["worktree", "list"]).lines().count(), 1);

    // Nothing moved: it is held, and nothing runs.
    let before = asked.get();
    let Took::Held(held) = take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap() else {
        panic!("not held");
    };
    assert_eq!((held.ended.name(), asked.get()), ("checks_failed", before));

    // The branch moves (someone made it pass): tried again, admitted, and pushed on top.
    fs::write(work.join("b.txt"), "fixed").unwrap();
    git(&work, &["commit", "-q", "-am", "fix"]);
    git(&work, &["push", "-q", "origin", "main"]);
    let fixed = git(&work, &["rev-parse", "HEAD"]);
    // The repository now says what else names the input's commit and how it is moved:
    // that runs in the same checkout, and what it changes is in the same commit.
    assert!(also_ran.borrow().is_empty());
    *nix.also.borrow_mut() = vec!["move-other-lock".into()];
    let Took::Tried(record) = take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap() else {
        panic!("not tried");
    };
    let TakeEnded::Admitted { commit } = &record.ended else {
        panic!("{record:?}");
    };
    assert_eq!(
        *also_ran.borrow(),
        [(vec!["move-other-lock".to_owned()], second.clone())]
    );
    assert_eq!(commit.moved, ["flake.lock", "other.lock"]);
    let made = commit.made.clone();
    assert_eq!(remote_main(), made);
    assert_eq!(git(&origin, &["rev-parse", &format!("{made}^")]), fixed);
    assert!(git(&origin, &["show", &format!("{made}:flake.lock")]).contains(&second));
    assert_eq!(
        git(&origin, &["show", "--name-only", "--format=", &made]),
        "flake.lock\nother.lock"
    );
    assert_eq!(git(&origin, &["show", &format!("{made}:other.lock")]), second);
    assert_eq!(git(&work, &["status", "--porcelain"]), "?? notes.txt");
    // Told that the consumer's newer take of it was admitted, the publisher's target no
    // longer wants attention for it.
    assert_eq!(crate::take::tell_input(cache.path(), &work, "main", &record).len(), 1);
    let target = publisher_status();
    assert_eq!((target.level, target.refused_by.len()), (crate::status::Level::Ok, 0));

    // And then the lock names what the channel admitted.
    assert_eq!(
        take(&nix, &options, &mut ends(Ended::Admitted, &[])).unwrap(),
        Took::Current { commit: second.clone() }
    );
    // Every take was written down, in the order they were made.
    let ended: Vec<&str> = takes(state.path(), "dep")
        .iter()
        .map(|take| take.ended.name())
        .collect();
    assert_eq!(ended, ["lock_not_moved", "interrupted", "checks_failed", "admitted"]);
    assert_ne!(began, made);
    // The record says its ending under `ended`, with what there was by then beside it.
    let written = fs::read_dir(state.path().join("takes/dep"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .find(|text| text.contains(r#""ended":"checks_failed""#))
        .unwrap();
    let written: serde_json::Value = serde_json::from_str(&written).unwrap();
    assert_eq!(written["schema"], "provable.take.v5");
    assert_eq!(written["span"]["commits"][0]["claims"]["changes"][0], "fix");
    assert_eq!(
        (&written["failed"][0], &written["run"]),
        (&"unit".into(), &"run-1".into())
    );
    assert!(written["made"].is_string(), "{written}");

    // Records of the versions before are read into the same endings: each old name is one
    // of the new, and whether it holds is what the ending says, not a comparison of words.
    let old = |schema: &str, ended: &str, rest: &str| -> crate::take::TakeRecord {
        provable_records::decode(
            format!(
                r#"{{"schema":"{schema}","input":"dep","commit":"c","channel_commit":"d","from":"a","branch":"main","branch_at":"b","at":"t","said":"s","ended":"{ended}"{rest}}}"#
            )
            .as_bytes(),
        )
        .unwrap()
    };
    let checks = old(
        "provable.take.v1",
        "checks",
        r#","made":"m","run":"r","failed":["pin"]"#,
    );
    assert!(
        matches!(&checks.ended, TakeEnded::ChecksFailed { failed, .. } if failed == &["pin"]) && checks.ended.holds()
    );
    assert_eq!(old("provable.take.v1", "lock", "").ended, TakeEnded::LockNotMoved);
    assert_eq!(old("provable.take.v2", "also", "").ended, TakeEnded::CompanionFailed);
    let refused = old("provable.take.v2", "refused", r#","made":"m","moved":["flake.lock"]"#);
    assert!(matches!(refused.ended, TakeEnded::GateRefused { .. }) && refused.ended.holds());
    let admitted = old(
        "provable.take.v2",
        "admitted",
        r#","made":"m","run":"r","moved":["flake.lock"]"#,
    );
    assert!(matches!(admitted.ended, TakeEnded::Admitted { .. }) && !admitted.ended.holds());
    assert!(!old("provable.take.v1", "error", "").ended.holds());
    assert!(!old("provable.take.v2", "not_pushed", r#","made":"m""#).ended.holds());

    // Where several repositories are with the newest commit any of them has a take of is
    // read from their records alone. Four repositories: one took it, one is held by its
    // checks, one was interrupted after an earlier refusal of the same commit (the newest
    // record of the commit decides), and one only has a take of the commit before.
    let folders = tempfile::tempdir().unwrap();
    let wrote = |folder: &str, at: &str, commit: &str, ended: &str, rest: &str| {
        let record = format!(
            r#"{{"schema":"provable.take.v3","input":"dep","commit":"{commit}","channel_commit":"d","from":"a","branch":"main","branch_at":"b","at":"{at}","said":"s","ended":"{ended}"{rest}}}"#
        );
        let takes = folders.path().join(folder).join(".provable/takes/dep");
        fs::create_dir_all(&takes).unwrap();
        fs::write(takes.join(format!("{at}-{commit}.json")), record).unwrap();
    };
    wrote("took", "t1", "old", "admitted", r#","made":"m""#);
    wrote("took", "t3", "new", "admitted", r#","made":"m""#);
    wrote("held", "t2", "new", "checks_failed", r#","made":"m","failed":["unit"]"#);
    wrote("again", "t2", "new", "gate_refused", r#","made":"m""#);
    wrote("again", "t4", "new", "interrupted", r#","made":"m""#);
    wrote("behind", "t1", "old", "admitted", r#","made":"m""#);
    fs::create_dir(folders.path().join("none")).unwrap();
    let asked: Vec<PathBuf> = ["took", "held", "again", "behind", "none"]
        .iter()
        .map(|folder| folders.path().join(folder))
        .collect();
    use crate::take::Stands;
    let (newest, stands) = crate::take::taken("dep", &asked);
    assert_eq!(newest.as_deref(), Some("new"));
    let stands: Vec<Stands> = stands.into_iter().map(|(_, stands)| stands).collect();
    assert!(
        matches!(&stands[..], [
            Stands::At(took),
            Stands::Held(held),
            Stands::Unsettled(again),
            Stands::Behind(Some(behind)),
            Stands::Behind(None),
        ] if took.at == "t3" && held.ended.name() == "checks_failed" && again.at == "t4" && behind.commit == "old"),
        "{stands:?}"
    );
    let said = crate::take::stands_said(Path::new("held"), &stands[1]);
    assert_eq!(said, "held: held at a: new was tried t2 and ended checks_failed: s");
    // For a program the same is one document: each repository's folder, where it stands,
    // and the take that says so, as its record has it (or null).
    let named: Vec<(PathBuf, Stands)> = ["took", "held", "again", "behind", "none"]
        .iter()
        .map(PathBuf::from)
        .zip(stands.iter().cloned())
        .collect();
    let json = crate::take::taken_json("dep", Some("new"), &named);
    assert_eq!(
        (&json["schema"], &json["newest"]),
        (&"provable.taken.v1".into(), &"new".into())
    );
    let repositories = json["repositories"].as_array().unwrap();
    let each: Vec<(&str, &str)> = repositories
        .iter()
        .map(|r| (r["folder"].as_str().unwrap(), r["stands"].as_str().unwrap()))
        .collect();
    assert_eq!(
        each,
        [
            ("took", "at"),
            ("held", "held"),
            ("again", "unsettled"),
            ("behind", "behind"),
            ("none", "behind")
        ]
    );
    assert_eq!(repositories[1]["take"]["ended"], "checks_failed");
    assert_eq!(repositories[1]["take"]["failed"][0], "unit");
    assert!(repositories[4]["take"].is_null(), "{json}");
    // With no take anywhere there is no newest commit, and nobody is at it.
    let (newest, stands) = crate::take::taken("other", &asked);
    assert!(newest.is_none() && stands.iter().all(|(_, stands)| stands == &Stands::Behind(None)));

    // A channel commit no named key signed is not taken.
    let pinned = TakeOptions {
        signed_by: vec!["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ7d0u0xq0s9l9W1l3yqg1mJ8p0m0l3c9v6Yk5Xw2s4a".into()],
        ..options
    };
    let refused = take(&nix, &pinned, &mut ends(Ended::Admitted, &[])).unwrap_err();
    assert!(refused.contains("not signed by a key named for it"), "{refused}");
    // Nor one whose keys name a post-quantum co-signer, when the channel is not co-signed:
    // a take requires what a deployment of the channel requires, both signatures.
    let cosigned = TakeOptions {
        signed_by: vec!["mldsa65 AAAA".into()],
        ..pinned
    };
    let refused = take(&nix, &cosigned, &mut ends(Ended::Admitted, &[])).unwrap_err();
    assert!(
        refused.contains("not co-signed by a co-signing key named for it"),
        "{refused}"
    );
}

/// Of the checks that may run next, the one that failed in its newest run goes first, so
/// that whether it still fails is known soonest; checks quicker than `QUICK` keep their order
/// by name, whatever their timing happened to be. The first run, with nothing recorded, goes
/// by name; a reused check keeps the time its last run took. (Which of two slower checks goes
/// first is held where the times are given: `a_check_with_more_work_behind_it_goes_first`.)
#[test]
fn what_failed_last_runs_first_then_the_quickest() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src-1");
    fs::create_dir(&src).unwrap();
    // Slower than the others, and still quick: it keeps its place by name.
    let slow = acts(store.path(), "slow", &["sleep 1.2", "say slow"]);
    let fails = acts(store.path(), "fails", &["exit 1"]);
    let quick = acts(store.path(), "quick", &["say quick"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("a_slow", &slow, &src),
            spec("b_fails", &fails, &src),
            spec("c_quick", &quick, &src),
        ],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let names = |report: &crate::check::Report| -> Vec<String> {
        report.outcomes.iter().map(|outcome| outcome.name.clone()).collect()
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(names(&first), ["a_slow", "b_fails", "c_quick"]);

    let second = check(&nix, &options).unwrap();
    assert_eq!(names(&second), ["b_fails", "a_slow", "c_quick"]);
    assert_eq!(
        states(&second),
        [
            ("b_fails".into(), State::Failed),
            ("a_slow".into(), State::Reused),
            ("c_quick".into(), State::Reused),
        ]
    );
    let ranks = crate::check::ranks(state.path(), &["a_slow".into(), "b_fails".into(), "c_quick".into()]);
    assert!(ranks["b_fails"].failed && !ranks["a_slow"].failed);
    assert!(ranks["a_slow"].seconds.unwrap() >= 1.2, "{ranks:?}");
}

/// A commit's claims say what it predicts: a fix's named test, a performance change's
/// measure. The check whose recent runs observed it runs first, before one that failed
/// last, so a claim that misses is said first; a commit that claims nothing is ordered as
/// before.
#[test]
fn a_check_that_observes_what_the_commit_predicts_runs_first() {
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "Start"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let fails = acts(store.path(), "fails", &["exit 1"]);
    let tests = acts(
        store.path(),
        "tests",
        &["event test name=app::tests::guards outcome=passed"],
    );
    let measures = acts(store.path(), "measures", &["event measure name=wakeups value:=3"]);
    let always = |name: &str, program: &str| Spec {
        always: true,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            always("a_fails", &fails),
            always("m_measures", &measures),
            always("t_tests", &tests),
        ],
    );
    let run = |message: &str| -> Vec<String> {
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        *nix.head.borrow_mut() = Some(git(&["rev-parse", "HEAD"]));
        let report = check(
            &nix,
            &Options {
                flake: repo.path().into(),
                state: state.clone(),
                only: vec![],
                cache: no_cache(),
                interrupted: Default::default(),
                recheck: false,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap();
        report.outcomes.iter().map(|o| o.name.clone()).collect()
    };
    // Nothing recorded yet: by name. Then what failed last goes first.
    assert_eq!(run("One"), ["a_fails", "m_measures", "t_tests"]);
    assert_eq!(run("Two"), ["a_fails", "m_measures", "t_tests"]);
    // A fix naming a test t_tests observed: it goes first.
    assert_eq!(
        run("Guard\n\nChange: fix\nRule: r\nTest: guards"),
        ["t_tests", "a_fails", "m_measures"]
    );
    // A performance change naming a measure, with its way.
    assert_eq!(
        run("Wake less\n\nChange: performance\nMeasure: wakeups down"),
        ["m_measures", "a_fails", "t_tests"]
    );
    // Claiming nothing: as before.
    assert_eq!(run("Three"), ["a_fails", "m_measures", "t_tests"]);
}

/// Whatever the checks need of each other and whatever their runs recorded, every check runs
/// once and after each check it needs; a check that observes what the commit's claims
/// predict and needs nothing runs before every check that does not and needs nothing; and
/// of those alike in that, one that failed last runs before one that did not.
#[test]
fn the_order_keeps_what_a_check_needs_whatever_was_recorded() {
    use crate::check::{Rank, order_by};
    use proptest::prelude::*;
    let inputs = prop::collection::vec(
        (
            prop::collection::vec(any::<bool>(), 8),
            any::<bool>(),
            prop::option::of(0u16..600),
            any::<bool>(),
        ),
        1..8,
    );
    crate::properties::holds(&inputs, |checks| {
        let src = Path::new("/nix/store/src");
        let specs: Vec<Spec> = checks
            .iter()
            .enumerate()
            .map(|(index, (needs, _, _, _))| {
                let mut made = spec(&format!("c{index}"), "/nix/store/tool", src);
                // Only checks declared before it, so the declarations can be ordered.
                made.needs = (0..index).filter(|n| needs[*n]).map(|n| format!("c{n}")).collect();
                made
            })
            .collect();
        let ranks = checks
            .iter()
            .enumerate()
            .map(|(index, (_, failed, seconds, predicted))| {
                (
                    format!("c{index}"),
                    Rank {
                        predicted: *predicted,
                        failed: *failed,
                        seconds: seconds.map(|s| f64::from(s) / 10.0),
                    },
                )
            })
            .collect();
        let order = order_by(&specs, &ranks).unwrap();
        let mut sorted = order.clone();
        sorted.sort();
        prop_assert_eq!(sorted, (0..specs.len()).collect::<Vec<_>>());
        let at = |index: usize| order.iter().position(|placed| *placed == index).unwrap();
        for (index, spec) in specs.iter().enumerate() {
            for need in &spec.needs {
                let needed: usize = need[1..].parse().unwrap();
                prop_assert!(
                    at(needed) < at(index),
                    "{:?} before {:?} in {:?}",
                    need,
                    spec.name,
                    order
                );
            }
        }
        let free: Vec<usize> = (0..specs.len())
            .filter(|index| specs[*index].needs.is_empty())
            .collect();
        for predicted in free.iter().filter(|index| checks[**index].3) {
            for other in free.iter().filter(|index| !checks[**index].3) {
                prop_assert!(at(*predicted) < at(*other), "{:?}", order);
            }
        }
        for failed in free.iter().filter(|index| checks[**index].1) {
            for other in free
                .iter()
                .filter(|index| !checks[**index].1 && checks[**index].3 == checks[*failed].3)
            {
                prop_assert!(at(*failed) < at(*other), "{:?}", order);
            }
        }
        Ok(())
    });
}

/// Steps that need nothing of each other run at once, as many as the run allows; two that
/// keep their folders in one cache slot never do, the second waiting for the first. Each
/// step's record says what ran beside it and what it waited for.
#[test]
fn steps_that_need_nothing_of_each_other_run_at_once_and_a_shared_slot_one_at_a_time() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let sleeps = acts(store.path(), "sleeps", &["sleep 1"]);
    let slotted = |name: &str| Spec {
        cache: vec!["BUILD_CACHE".into()],
        cache_slot: Some("shared".into()),
        ..spec(name, &sleeps, &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            spec("a_free", &sleeps, &src),
            spec("b_free", &sleeps, &src),
            slotted("c_slot"),
            slotted("d_slot"),
        ],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 4,
        select: Default::default(),
        of: Default::default(),
    };
    let report = check(&nix, &options).unwrap();
    assert!(report.all_passed(), "{report:#?}");
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    let window = |name: &str| {
        let process = &record(name).processes[0];
        (
            crate::sample::millis(&process.started).unwrap(),
            crate::sample::millis(process.ended.as_deref().unwrap()).unwrap(),
        )
    };
    let overlap = |a: &str, b: &str| {
        let ((a0, a1), (b0, b1)) = (window(a), window(b));
        a0 < b1 && b0 < a1
    };
    assert!(
        overlap("a_free", "b_free"),
        "{:?} {:?}",
        window("a_free"),
        window("b_free")
    );
    assert!(overlap("a_free", "c_slot"));
    assert!(
        !overlap("c_slot", "d_slot"),
        "{:?} {:?}",
        window("c_slot"),
        window("d_slot")
    );
    let scheduled = &record("d_slot").output["scheduled"];
    assert_eq!(
        scheduled["waited_for"],
        serde_json::json!([{ "for": "resource", "resource": "slot:shared", "held_by": "c_slot" }]),
        "{scheduled}"
    );
    assert!(scheduled["waited_seconds"].as_f64().unwrap() >= 1.0, "{scheduled}");
    let beside = record("b_free").output["scheduled"]["beside"].clone();
    assert!(beside.as_array().unwrap().contains(&"a_free".into()), "{beside}");
    assert_eq!(record("a_free").output["scheduled"]["capacity"], 4);
    // Positions are given as steps start, each once.
    let mut positions: Vec<u32> = report.outcomes.iter().map(|o| o.record.position).collect();
    positions.sort();
    assert_eq!(positions, [1, 2, 3, 4]);
}

/// A check that others follow goes before a quicker one that nothing follows, when the
/// checks after it took longer: what waits on it starts sooner, and the run ends sooner.
#[test]
fn a_check_with_more_work_behind_it_goes_first() {
    use crate::check::{Rank, order_by};
    let src = Path::new("/nix/store/src");
    let tests = Spec {
        needs: vec!["compile".into()],
        ..spec("tests", "/nix/store/tool", src)
    };
    let specs = vec![
        spec("clippy", "/nix/store/tool", src),
        spec("compile", "/nix/store/tool", src),
        tests,
    ];
    let took = |seconds: f64| Rank {
        predicted: false,
        failed: false,
        seconds: Some(seconds),
    };
    let ranks = [("clippy", 20.0), ("compile", 70.0), ("tests", 440.0)]
        .into_iter()
        .map(|(name, seconds)| (name.to_string(), took(seconds)))
        .collect();
    let names = |order: Vec<usize>| -> Vec<&str> { order.into_iter().map(|i| specs[i].name.as_str()).collect() };
    assert_eq!(names(order_by(&specs, &ranks).unwrap()), ["compile", "clippy", "tests"]);
    // With nothing after it, the quicker goes first.
    let alone: Vec<Spec> = specs[..2].to_vec();
    let order: Vec<&str> = order_by(&alone, &ranks)
        .unwrap()
        .into_iter()
        .map(|i| alone[i].name.as_str())
        .collect();
    assert_eq!(order, ["clippy", "compile"]);
    // What failed last still goes first.
    let mut failed = ranks.clone();
    failed.insert(
        "clippy".into(),
        Rank {
            failed: true,
            ..took(20.0)
        },
    );
    assert_eq!(
        names(order_by(&specs, &failed).unwrap()),
        ["clippy", "compile", "tests"]
    );
}

/// A check that runs of itself (`on.every`) is left out of a run of every check; it runs
/// when it is due, which is when it has never run here or its newest run here ended longer
/// ago than its `every`, read from the step records; and it runs when named.
#[test]
fn a_check_that_runs_of_itself_runs_when_due_and_not_with_every_check() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let collect = acts(store.path(), "collect", &["say collected"]);
    let weekly = Spec {
        on: crate::nix::On {
            every: Some(7 * 86_400),
            ..Default::default()
        },
        always: true,
        ..spec("collect", &collect, &src)
    };
    let nix = FakeNix::new(store.path(), vec![weekly, spec("unit", &pass, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let every = check(&nix, &options).unwrap();
    assert_eq!(states(&every), [("unit".into(), State::Succeeded)]);
    assert_eq!(last_ran(state.path(), "collect"), None);

    // Never run here: due now.
    let Ok(Due::Ran(ran)) = due(&nix, &options) else {
        panic!("collect was due")
    };
    assert_eq!(states(&ran), [("collect".into(), State::Succeeded)]);
    let ended = last_ran(state.path(), "collect").expect("it ran");
    // Run a moment ago: not due for a week, and nothing runs.
    let Ok(Due::Nothing(next)) = due(&nix, &options) else {
        panic!("nothing was due")
    };
    assert_eq!(next.len(), 1);
    assert!(next[0].1 > 7 * 86_400 - 60 && next[0].1 <= 7 * 86_400, "{next:?}");
    // The records say when it ran: a week and a day later it is due again.
    let later = ended + 8 * 86_400 * 1000;
    let specs = nix.checks(Path::new("."), "test-system").unwrap();
    let scheduled = crate::due::schedule(state.path(), &specs, later);
    assert_eq!(scheduled.len(), 1);
    assert!(scheduled[0].2.unwrap() < 0, "{scheduled:?}");
    // Named, it runs whenever asked.
    let named = check(
        &nix,
        &Options {
            only: vec!["collect".into()],
            jobs: 1,
            interrupted: Default::default(),
            flake: PathBuf::from("."),
            state: state.path().into(),
            cache: no_cache(),
            recheck: false,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(states(&named), [("collect".into(), State::Succeeded)]);
    let passed = last_ran(state.path(), "collect").unwrap();

    // A run that fails does not hold the schedule: what it was to do is not done, so it is
    // due again at the next look, and the run before it that passed still says when it last
    // did.
    let broken = acts(store.path(), "broken", &["exit 1"]);
    *nix.specs.borrow_mut() = vec![
        Spec {
            on: crate::nix::On {
                every: Some(7 * 86_400),
                ..Default::default()
            },
            always: true,
            ..spec("collect", &broken, &src)
        },
        spec("unit", &pass, &src),
    ];
    let failed = check(
        &nix,
        &Options {
            only: vec!["collect".into()],
            ..options
        },
    )
    .unwrap();
    assert_eq!(states(&failed), [("collect".into(), State::Failed)]);
    assert_eq!(last_ran(state.path(), "collect"), Some(passed));
}

/// A check that runs only when named (`on.named`): left out of a run of every check, never
/// due, run when named and reused when named again with nothing it reads changed. Its
/// status says when it last passed, and it is never overdue.
#[test]
fn a_check_that_runs_only_when_named_is_never_due_and_runs_when_asked() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    let state = repository.path().join(".provable");
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let measure = acts(store.path(), "measure", &["say measured"]);
    let on_demand = Spec {
        on: crate::nix::On {
            named: true,
            ..Default::default()
        },
        ..spec("view_cost", &measure, &src)
    };
    let nix = FakeNix::new(store.path(), vec![on_demand, spec("unit", &pass, &src)]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.clone(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // A run of every check leaves it out, and nothing makes it due.
    let every = check(&nix, &options).unwrap();
    assert_eq!(states(&every), [("unit".into(), State::Succeeded)]);
    let Ok(Due::Nothing(scheduled)) = due(&nix, &options) else {
        panic!("a check that runs only when named is never due")
    };
    assert!(scheduled.is_empty(), "{scheduled:?}");
    assert_eq!(last_ran(&state, "view_cost"), None);

    // Named, it runs; named again with nothing changed, its pass is reused.
    let named = Options {
        only: vec!["view_cost".into()],
        ..options
    };
    let ran = check(&nix, &named).unwrap();
    assert_eq!(states(&ran), [("view_cost".into(), State::Succeeded)]);
    assert_eq!(
        ran.outcomes[0].record.output["on"],
        serde_json::json!({ "named": true })
    );
    let again = check(&nix, &named).unwrap();
    assert_eq!(states(&again), [("view_cost".into(), State::Reused)]);
    let Ok(Due::Nothing(_)) = due(&nix, &named) else {
        panic!("still never due")
    };

    // Its status says when it last passed, and it is never overdue, however long ago.
    let years_later = last_ran(&state, "view_cost").unwrap() + 3 * 365 * 86_400 * 1000;
    let status = crate::status::status(&[repository.path().to_path_buf()], None, years_later);
    let seen = status.repositories[0]
        .checks
        .iter()
        .find(|c| c.check == "view_cost")
        .expect("its newest outcome is shown");
    assert_eq!(seen.level, crate::status::Level::Ok);
    assert!(seen.last_passed.is_some() && seen.due_in_seconds.is_none(), "{seen:?}");
}

/// A check that declares the exit code by which it says it could not observe now (`notNow`)
/// and exits with it is not started: no failure, no pass, and no hold on its schedule, so it
/// is due again at the next look. Any other code of it fails, and the same code from a check
/// that declares none is a failure as any other.
#[test]
fn a_check_that_could_not_observe_now_is_due_again_and_failed_nothing() {
    use crate::due::{Due, due, last_ran};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measure = acts(store.path(), "measure", &["fail 75 the display sleeps"]);
    let hourly = |name: &str, program: &str, not_now: Option<i32>| Spec {
        on: crate::nix::On {
            every: Some(3600),
            ..Default::default()
        },
        always: true,
        not_now,
        ..spec(name, program, &src)
    };
    let nix = FakeNix::new(store.path(), vec![hourly("idle", &measure, Some(75))]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let Ok(Due::Ran(asleep)) = due(&nix, &options) else {
        panic!("idle was due")
    };
    assert_eq!(states(&asleep), [("idle".into(), State::NotStarted)]);
    let cause = asleep.outcomes[0].record.cause.clone().unwrap();
    assert_eq!(cause.code, "not_now", "{cause:?}");
    assert!(cause.summary.contains("could not observe now"), "{cause:?}");
    assert!(
        cause.details["log_tail"].to_string().contains("the display sleeps"),
        "{cause:?}"
    );
    assert!(!asleep.all_passed() && asleep.only_not_now());
    // It holds no schedule: due again at once, and run again.
    assert_eq!(last_ran(state.path(), "idle"), None);
    let Ok(Due::Ran(again)) = due(&nix, &options) else {
        panic!("idle was due again")
    };
    assert_eq!(states(&again), [("idle".into(), State::NotStarted)]);
    // Awake, it observes, and that holds the schedule.
    fs::write(format!("{measure}.steps"), "say measured").unwrap();
    let Ok(Due::Ran(awake)) = due(&nix, &options) else {
        panic!("idle was due until it observed")
    };
    assert_eq!(states(&awake), [("idle".into(), State::Succeeded)]);
    assert!(last_ran(state.path(), "idle").is_some());
    let Ok(Due::Nothing(_)) = due(&nix, &options) else {
        panic!("nothing was due")
    };

    // Another code of a check that declares one, or its code from a check that declares
    // none, is a failure.
    let broken = acts(store.path(), "broken", &["fail 3 no such display"]);
    let undeclared = acts(store.path(), "undeclared", &["fail 75 the display sleeps"]);
    let nix = FakeNix::new(
        store.path(),
        vec![
            hourly("broken", &broken, Some(75)),
            hourly("undeclared", &undeclared, None),
        ],
    );
    let Ok(Due::Ran(failed)) = due(&nix, &options) else {
        panic!("both were due")
    };
    let mut ended = states(&failed);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [("broken".into(), State::Failed), ("undeclared".into(), State::Failed)]
    );
    assert!(!failed.only_not_now());
}

/// A quiet check runs while no other step of provable's runs its command on the machine, of
/// any run that shares the cache folder: it waits for the steps running and says which, and
/// a step that starts while it runs waits for it. Nothing of the two overlaps.
#[test]
fn an_exclusive_check_runs_alone_on_the_machine_and_says_what_it_waited_for() {
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let sleeps = acts(store.path(), "sleeps", &["sleep 1"]);
    let quiet = FakeNix::new(
        store.path(),
        vec![Spec {
            alone: true,
            always: true,
            ..spec("measure", &sleeps, &src)
        }],
    );
    let busy = FakeNix::new(
        store.path(),
        vec![Spec {
            always: true,
            ..spec("heavy", &sleeps, &src)
        }],
    );
    let options = |state: &Path| Options {
        flake: PathBuf::from("."),
        state: state.into(),
        only: vec![],
        cache: CacheConfig {
            root: cache.path().into(),
            ..no_cache()
        },
        interrupted: Default::default(),
        recheck: false,
        jobs: 4,
        select: Default::default(),
        of: Default::default(),
    };
    let window = |report: &crate::check::Report| {
        let process = &report.outcomes[0].record.processes[0];
        (
            crate::sample::millis(&process.started).unwrap(),
            crate::sample::millis(process.ended.as_deref().unwrap()).unwrap(),
        )
    };
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());

    // The heavy step runs first; the quiet one, started while it runs, waits for it.
    let (heavy, measured) = std::thread::scope(|scope| {
        let heavy = scope.spawn(|| check(&busy, &options(one.path())).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(400));
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        (heavy.join().unwrap(), measured.join().unwrap())
    });
    let ((h0, h1), (m0, m1)) = (window(&heavy), window(&measured));
    assert!(h1 <= m0 || m1 <= h0, "heavy {h0}..{h1}, measure {m0}..{m1}");
    let machine = &measured.outcomes[0].record.output["machine"];
    assert_eq!(machine["exclusive"], true, "{machine}");
    assert!(machine["waited_seconds"].as_f64().unwrap() > 0.3, "{machine}");
    assert!(
        machine["waited_for"][0].as_str().unwrap().contains("check heavy"),
        "{machine}"
    );
    assert!(!heavy.outcomes[0].record.output.contains_key("machine"));

    // The quiet one runs first; the heavy one, started while it runs, waits for it.
    let (measured, heavy) = std::thread::scope(|scope| {
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        std::thread::sleep(std::time::Duration::from_millis(400));
        let heavy = scope.spawn(|| check(&busy, &options(one.path())).unwrap());
        (measured.join().unwrap(), heavy.join().unwrap())
    });
    let ((h0, h1), (m0, m1)) = (window(&heavy), window(&measured));
    assert!(h1 <= m0 || m1 <= h0, "heavy {h0}..{h1}, measure {m0}..{m1}");
    let machine = &heavy.outcomes[0].record.output["machine"];
    assert_eq!(machine["exclusive"], false, "{machine}");
    assert!(machine["waited_seconds"].as_f64().unwrap() > 0.3, "{machine}");

    // A heavy step runs; a quiet one waits for it, holding the gate; a second heavy one,
    // held at the gate, names the quiet one it waits for first, then what that waits for.
    // The first holds the machine until the test lets it go, so each comes in its turn
    // however slowly the machine starts them: each is started once the one before is seen.
    let three = tempfile::tempdir().unwrap();
    let release = store.path().join("release");
    let holds = acts(store.path(), "holds", &[&format!("await {}", release.display())]);
    let holding = FakeNix::new(
        store.path(),
        vec![Spec {
            always: true,
            ..spec("heavy", &holds, &src)
        }],
    );
    let seen = |what: &dyn Fn() -> bool| {
        let began = std::time::Instant::now();
        while !what() {
            assert!(began.elapsed().as_secs() < 30, "never seen");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let notes = |name: &str| crate::roots::notes_in(&cache.path().join("machine").join(name));
    let (_, _, later) = std::thread::scope(|scope| {
        let first = scope.spawn(|| check(&holding, &options(one.path())).unwrap());
        seen(&|| !notes("held").is_empty());
        let measured = scope.spawn(|| check(&quiet, &options(two.path())).unwrap());
        seen(&|| !notes("waiting").is_empty());
        let later = scope.spawn(|| check(&busy, &options(three.path())).unwrap());
        // Begun, it is at the gate in a moment: only its first step lies between.
        seen(&|| fs::read_dir(three.path().join("runs")).is_ok_and(|mut runs| runs.next().is_some()));
        std::thread::sleep(std::time::Duration::from_millis(500));
        fs::write(&release, "").unwrap();
        (first.join().unwrap(), measured.join().unwrap(), later.join().unwrap())
    });
    let waited_for = &later.outcomes[0].record.output["machine"]["waited_for"];
    assert!(
        waited_for[0].as_str().unwrap().contains("check measure"),
        "{waited_for}"
    );
    assert!(waited_for[1].as_str().unwrap().contains("check heavy"), "{waited_for}");
    // And the notes go with their holders.
    assert_eq!(fs::read_dir(cache.path().join("machine/held")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(cache.path().join("machine/waiting")).unwrap().count(), 0);
}

/// A deployment's verify declared detached is started by the machine's service manager, as
/// a detached check's command is: on macOS a job of launchd's, given the path, whose exit
/// says whether the deployment qualifies and whose output is the step's log; the job is gone
/// when it ends. On another system it cannot be, and the deployment does not qualify, saying
/// why.
#[test]
fn a_detached_verify_is_started_by_the_service_manager() {
    use crate::deploy::{Deployment, Proof, Qualified, RunOptions, STATE, qualify, run, want};
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("state/provable-deploy");
    let bin = home.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = |name: &str, text: &str| {
        let path = bin.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path.display().to_string()
    };
    let install = script("install", "#!/bin/sh\nexit 0\n");
    let verify = script(
        "verify",
        "#!/bin/sh\necho \"verifying $1 for $PROVABLE_DEPLOY_COMMIT\"\n\
         echo parent=$PPID; echo in=$(pwd); echo caller=${NEXTEST_RUN_ID:-none}\nexit 3\n",
    );
    want(
        &root,
        &Deployment {
            name: "app".into(),
            repository: None,
            target: "main".into(),
            commit: "c0ffee".into(),
            path: "/nix/store/one".into(),
            command: install,
            log: None,
            timeout: Some(20),
            verify: Some(verify),
            verify_detached: true,
            retry_interval: None,
            qualified_authority: None,
            routes: None,
            qualified_remote: None,
            approved_by: vec![],
            approve_authority: None,
            service: None,
            from: None,
            from_authority: None,
            nar_hash: None,
            state: STATE,
        },
    )
    .unwrap();
    run(
        &root,
        "app",
        &RunOptions {
            agent: false,
            force: false,
        },
    )
    .unwrap();
    let Qualified::Attempted {
        outcome, exit, output, ..
    } = qualify(&root, "app", false).unwrap()
    else {
        panic!("the verify command was not called")
    };
    // Either way it does not qualify: the command says no, or it could not be started.
    assert_eq!(outcome, Proof::Failed);
    // Run as a check of provable's own, these tests are confined, and launchd takes no job
    // from a confined process (as for a detached check).
    let confined = std::env::var(provable_events::VARIABLE).is_ok();
    if cfg!(target_os = "macos") && confined {
        assert!(output.contains("launchd would not take the job"), "{output}");
    } else if cfg!(target_os = "macos") {
        assert_eq!(exit, Some(3), "{output}");
        // Given the path and the commit, as a verify is, and started by launchd, not provable.
        assert!(output.contains("verifying /nix/store/one for c0ffee"), "{output}");
        assert!(output.contains("parent=1"), "{output}");
        // In the deployment's folder, with none of the caller's environment.
        assert!(
            output.contains("in=/") && output.contains("/state/provable-deploy/app\n"),
            "{output}"
        );
        assert!(output.contains("caller=none"), "{output}");
        let jobs = std::process::Command::new("/bin/launchctl")
            .arg("list")
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&jobs.stdout).contains("provable.deploy.app."));
    } else {
        assert!(output.contains("only macOS has"), "{output}");
    }
}

/// A detached host check's command is started by the machine's service manager, apart from
/// provable's processes: on macOS a job of launchd's, run by the system's shell, whose exit
/// status and output are the step's, and which is removed when its time is up. On another
/// system it cannot be, and the step says why.
#[test]
fn a_detached_host_check_is_started_by_the_service_manager() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let detached = |name: &str, script: &str, timeout: Option<u64>| Spec {
        host: true,
        detached: true,
        always: true,
        timeout,
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        realise: vec![],
        ..spec(name, "/bin/sh", &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            detached("seen", "cat a.txt; echo; echo parent=$PPID; exit 3", None),
            detached("slow", "sleep 30", Some(1)),
        ],
    );
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let began = std::time::Instant::now();
    let report = check(&nix, &options).unwrap();
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    // Run as a check of provable's own (given an event channel, `PROVABLE_EVENTS`), these
    // tests are confined, and launchd takes no job from a confined process: the step fails,
    // saying so. That is the confinement holding, and what is held here then; run
    // unconfined, the job runs.
    let confined = std::env::var(provable_events::VARIABLE).is_ok();
    if cfg!(target_os = "macos") && confined {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed, "{seen:#?}");
        let said = serde_json::to_string(&seen.cause).unwrap();
        assert!(said.contains("launchd would not take the job"), "{said}");
    } else if cfg!(target_os = "macos") {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed, "{seen:#?}");
        assert_eq!(seen.processes[0].exit_code, Some(3), "{:#?}", seen.cause);
        let log = fs::read_to_string(report.run_dir.join("logs/seen.log")).unwrap();
        // Its folder is the check's, and the shell that ran it was launchd's, not provable's.
        assert!(log.contains("one") && log.contains("parent=1"), "{log}");
        assert!(log.starts_with("# provable prove seen"), "{log}");
        assert_eq!(seen.output["supervision"]["containment"], "service_manager");
        // Its time up, the job is removed, and with it what it ran.
        let slow = record("slow");
        assert_eq!(slow.state, State::Failed, "{slow:#?}");
        assert_eq!(slow.output["supervision"]["reason"], "timed_out");
        assert!(began.elapsed() < std::time::Duration::from_secs(20));
        let jobs = std::process::Command::new("/bin/launchctl")
            .arg("list")
            .output()
            .unwrap();
        let listed = String::from_utf8_lossy(&jobs.stdout);
        assert!(!listed.contains(&format!("provable.check.{}", report.run)), "{listed}");
    } else {
        let seen = record("seen");
        assert_eq!(seen.state, State::Failed);
        assert!(
            serde_json::to_string(seen).unwrap().contains("only macOS has"),
            "{seen:#?}"
        );
    }
}

/// `provable show costs` says where the time of a repository's checks goes, from its records
/// alone: each check by what its command took in all, with how often a pass stood in for
/// it, and each test a command said the end of, the slowest first. A check's tests are
/// summed apart from its longest test, which no run of the check is shorter than.
#[test]
fn costs_say_which_checks_and_tests_the_time_is_in() {
    use crate::costs::{costs, said};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let tree = |name: &str| {
        let src = store.path().join(name);
        fs::create_dir(&src).unwrap();
        fs::write(src.join("a.txt"), name).unwrap();
        src
    };
    // A suite that says how each of its tests ended and how long it took, and a check that
    // says nothing of tests.
    let suite = acts(
        store.path(),
        "suite",
        &[
            "event test name=quick outcome=passed seconds:=0.5",
            "event test name=slow outcome=passed seconds:=4",
            "event test name=middling outcome=passed seconds:=1.5",
        ],
    );
    let lint = acts(store.path(), "lint", &[]);
    let nix = FakeNix::new(store.path(), vec![]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let run = |src: &Path| {
        *nix.specs.borrow_mut() = vec![spec("unit", &suite, src), spec("lint", &lint, src)];
        assert!(check(&nix, &options).unwrap().all_passed());
    };
    // Two runs of each, then a run in which passes stand in for both; `slow` takes longer
    // the second time.
    let (one, two) = (tree("one"), tree("two"));
    run(&one);
    fs::write(
        format!("{suite}.steps"),
        "event test name=quick outcome=passed seconds:=0.5\nevent test name=slow outcome=passed seconds:=6\n\
         event test name=middling outcome=passed seconds:=1.5",
    )
    .unwrap();
    run(&two);
    run(&two);

    let found = costs(state.path(), 50);
    assert_eq!(found.runs, 3);
    let unit = found.checks.iter().find(|c| c.check == "unit").unwrap();
    assert_eq!((unit.ran, unit.reused), (2, 1));
    let tests = unit.tests.as_ref().unwrap();
    // Six seconds of tests one run and eight the other; `slow` is five on the mean.
    assert_eq!(
        (
            tests.count,
            tests.seconds,
            tests.longest.as_str(),
            tests.longest_seconds
        ),
        (3.0, 7.0, "slow", 5.0)
    );
    let lint = found.checks.iter().find(|c| c.check == "lint").unwrap();
    assert_eq!((lint.ran, lint.reused), (2, 1));
    assert!(lint.tests.is_none());
    // The slowest first, each with the runs that ran it, its mean and its most.
    let listed: Vec<(&str, usize, f64, f64)> = found
        .tests
        .iter()
        .map(|t| (t.test.as_str(), t.ran, t.mean_seconds, t.max_seconds))
        .collect();
    assert_eq!(
        listed,
        [("slow", 2, 5.0, 6.0), ("middling", 2, 1.5, 1.5), ("quick", 2, 0.5, 0.5)]
    );
    assert!(found.tests.iter().all(|t| t.check == "unit"));
    // Only the newest runs asked for are read: the last ran nothing.
    let newest = costs(state.path(), 1);
    assert!(newest.runs == 1 && newest.checks.is_empty() && newest.tests.is_empty());
    let lines = said(&found, state.path());
    assert!(
        lines.iter().any(|l| l.contains("slow") && l.contains("ran 2")),
        "{lines:#?}"
    );
    assert!(
        said(&newest, state.path())
            .iter()
            .any(|l| l.contains("no check ran its command")),
    );
    // The document a program reads names the same.
    let json = serde_json::to_value(&found).unwrap();
    assert_eq!(json["schema"], "provable.costs.v1");
    assert_eq!(json["tests"][0]["test"], "slow");
}

/// `provable show keys` says how right each check's key has been, from records alone: how often
/// its command ran and how often a pass stood in for it, and, of the passes run again, how
/// many ended otherwise. A pass that fails when it is run again is one whose key did not
/// hold what its command read, and is counted against that check and no other.
#[test]
fn keys_say_how_often_a_pass_run_again_ended_otherwise() {
    use crate::keys::{keys, said};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "a").unwrap();
    let steady = acts(store.path(), "steady", &[]);
    let fickle = acts(store.path(), "fickle", &[]);
    let nix = FakeNix::new(
        store.path(),
        vec![spec("steady", &steady, &src), spec("fickle", &fickle, &src)],
    );
    let options = |recheck: bool| Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    // Each runs once, a pass stands in for each once, and each pass is run again and holds.
    assert!(check(&nix, &options(false)).unwrap().all_passed());
    assert!(check(&nix, &options(false)).unwrap().all_passed());
    assert!(check(&nix, &options(true)).unwrap().all_passed());
    let found = keys(state.path(), 50);
    assert_eq!(found.runs, 3);
    let of = |found: &crate::keys::Keys, name: &str| {
        let seen = &found.checks.iter().find(|c| c.check == name).unwrap().seen;
        (seen.ran, seen.reused, seen.again, seen.ended_otherwise)
    };
    assert_eq!(of(&found, "steady"), (2, 1, 1, 0));
    assert_eq!(of(&found, "fickle"), (2, 1, 1, 0));
    assert_eq!((found.all.again, found.all.ended_otherwise), (2, 0));

    // The same key, and one command now ends otherwise: its pass, run again, does not hold.
    fs::write(format!("{fickle}.steps"), "exit 1").unwrap();
    assert!(!check(&nix, &options(true)).unwrap().all_passed());
    let found = keys(state.path(), 50);
    assert_eq!(of(&found, "steady"), (3, 1, 2, 0));
    assert_eq!(of(&found, "fickle"), (3, 1, 2, 1));
    assert_eq!((found.all.again, found.all.ended_otherwise), (4, 1));
    let lines = said(&found, state.path());
    assert!(
        lines
            .iter()
            .any(|l| l.contains("4 passes run again, 1 ended otherwise")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|l| l.contains("no run was watched by an observer")));
    // Only the newest runs asked for are read for what ran; every pass run again is kept.
    let newest = keys(state.path(), 1);
    assert_eq!(of(&newest, "fickle"), (1, 0, 2, 1));
    // The document a program reads names the same.
    let json = serde_json::to_value(&found).unwrap();
    assert_eq!(json["schema"], "provable.keys.v1");
    assert_eq!(json["all"]["ended_otherwise"], 1);
    assert_eq!(json["checks"][0]["check"], "fickle");
    // A state folder with no records says so.
    let empty = tempfile::tempdir().unwrap();
    assert!(
        said(&keys(empty.path(), 50), empty.path())
            .iter()
            .any(|l| l.contains("the records say nothing of any check")),
    );
}

/// A check whose key moved only by files the run of its last pass never read is predicted,
/// before it runs, to end as that pass did, and how it ends is counted: that is how far
/// its key is from the narrowest that would do. A file the pass read, a file added, or
/// reads kept of another pass predict nothing; a predicted step that fails is counted as
/// ending otherwise. Where the file system keeps no access times, the step says its reads
/// were not observed and nothing is predicted.
#[test]
fn a_key_moved_by_files_the_last_pass_never_read_predicts_the_same_end() {
    use crate::reads::{Predicted, Seen, keep, kept, of_step, predicted, tally};
    use provable_judgement::{FileChanges, Reuse};
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();

    // The prediction, from what is kept and why the key moved.
    let moved = |compared_with: &str, changed: &[&str], added: &[&str]| Reuse::Miss {
        compared_with: compared_with.into(),
        changed: vec!["inputs"],
        files: Some(FileChanges {
            added: added.iter().map(|f| (*f).to_owned()).collect(),
            removed: vec![],
            changed: changed.iter().map(|f| (*f).to_owned()).collect(),
            omitted: 0,
        }),
        consumed: vec![],
        item: None,
        earlier_source: None,
    };
    let only = tempfile::tempdir().unwrap();
    assert_eq!(
        predicted(only.path(), "unit", &moved("verdicts/p.json", &["b.txt"], &[])),
        None
    );
    let seen = Seen {
        files: 3,
        read: vec!["a.txt".into()],
    };
    keep(
        only.path(),
        "unit",
        "verdicts/p.json",
        "r1",
        &seen,
        "reads_without_a_cache",
    )
    .unwrap();
    assert_eq!(
        predicted(
            only.path(),
            "unit",
            &moved("verdicts/p.json", &["b.txt", "sub/c.txt"], &[])
        ),
        Some(Predicted {
            ends: "same".into(),
            basis: "reads_without_a_cache".into(),
            pass: "verdicts/p.json".into(),
            run: "r1".into(),
            unread: vec!["b.txt".into(), "sub/c.txt".into()],
        })
    );
    // One of them was read; a file was added; the reads are of another pass; another check.
    assert_eq!(
        predicted(only.path(), "unit", &moved("verdicts/p.json", &["a.txt", "b.txt"], &[])),
        None
    );
    assert_eq!(
        predicted(only.path(), "unit", &moved("verdicts/p.json", &["b.txt"], &["d.txt"])),
        None
    );
    assert_eq!(
        predicted(only.path(), "unit", &moved("verdicts/q.json", &["b.txt"], &[])),
        None
    );
    assert_eq!(
        predicted(only.path(), "lint", &moved("verdicts/p.json", &["b.txt"], &[])),
        None
    );
    assert_eq!(predicted(only.path(), "unit", &Reuse::FirstRun), None);

    // A real run: the command reads `a.txt`, asks only whether `sub/c.txt` exists, and
    // never touches `b.txt`.
    let tree = |name: &str, a: &str, b: &str, more: Option<&str>| {
        let src = store.path().join(name);
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), a).unwrap();
        // As a file of the Nix store is: last changed one second after 1970. A file system
        // moves an access time only when it is older than that, so a mark must be.
        fs::File::options()
            .write(true)
            .open(src.join("a.txt"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        fs::write(src.join("b.txt"), b).unwrap();
        fs::write(src.join("sub/c.txt"), "c").unwrap();
        if let Some(more) = more {
            fs::write(src.join(more), "more").unwrap();
        }
        src
    };
    let reader = acts(store.path(), "reader", &["take A a.txt", "file sub/c.txt exists"]);
    let nix = FakeNix::new(store.path(), vec![]);
    let options = Options {
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let run = |src: &Path| {
        *nix.specs.borrow_mut() = vec![spec("unit", &reader, src)];
        let report = check(&nix, &options).unwrap();
        serde_json::to_value(&report.outcomes[0].record).unwrap()
    };
    // A check that keeps a cache between runs is not watched, whatever the file system: a
    // command that finds its work done there reads less than it depends on (a build that
    // is up to date opens none of its sources), so its reads would predict what is false.
    let kept_cache = tempfile::tempdir().unwrap();
    let caching = Options {
        cache: CacheConfig {
            root: kept_cache.path().into(),
            budget: Some(1 << 30),
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        flake: PathBuf::from("."),
        state: state.path().into(),
        only: vec![],
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    *nix.specs.borrow_mut() = vec![Spec {
        cache: vec!["BUILD_CACHE".into()],
        ..spec("built", &reader, &tree("zero", "a", "b", None))
    }];
    let built = serde_json::to_value(&check(&nix, &caching).unwrap().outcomes[0].record).unwrap();
    assert_eq!(built["state"], "Succeeded", "{built}");
    let why = built["output"]["inputs_read"]["unobserved"].as_str().unwrap();
    assert!(why.contains("keeps a cache between runs"), "{why}");
    assert_eq!(kept(state.path(), "built"), None);

    let first = run(&tree("one", "a", "b", None));
    assert_eq!(first["state"], "Succeeded");
    // What this machine's file system does, asked as the run asks it.
    let keeps_access_times = {
        let probe = state.path().join("probe");
        fs::write(&probe, "x").unwrap();
        let past = std::time::UNIX_EPOCH;
        fs::File::open(&probe)
            .unwrap()
            .set_times(fs::FileTimes::new().set_accessed(past))
            .unwrap();
        fs::read(&probe).unwrap();
        fs::metadata(&probe).unwrap().accessed().unwrap() != past
    };
    if !keeps_access_times {
        let why = first["output"]["inputs_read"]["unobserved"].as_str().unwrap();
        assert!(why.contains("does not move a file's access time"), "{why}");
        assert_eq!(kept(state.path(), "unit"), None);
        let second = run(&tree("two", "a", "B", None));
        assert_eq!(second["state"], "Succeeded");
        assert!(second["output"]["predicted"].is_null(), "{second}");
        return;
    }
    assert_eq!(
        first["output"]["inputs_read"],
        serde_json::json!({ "files": 3, "read": 1 })
    );
    let reads = kept(state.path(), "unit").unwrap();
    assert_eq!(reads.read, ["a.txt"]);
    assert!(first["output"]["predicted"].is_null());

    // A file it never read changes: the key moves, the step says what is predicted, runs,
    // and ends as predicted.
    let second = run(&tree("two", "a", "B", None));
    assert_eq!(second["state"], "Succeeded");
    assert_eq!(second["output"]["predicted"]["ends"], "same");
    assert_eq!(second["output"]["predicted"]["unread"], serde_json::json!(["b.txt"]));
    assert_eq!(second["output"]["predicted"]["pass"], reads.pass);
    let counted = of_step(&second).unwrap();
    assert_eq!((counted.predicted, counted.ended_otherwise), (1, 0));

    // The file it read changes, and then a file is added: nothing is predicted.
    let third = run(&tree("three", "A", "B", None));
    assert!(third["output"]["predicted"].is_null(), "{third}");
    let fourth = run(&tree("four", "A", "B", Some("d.txt")));
    assert!(fourth["output"]["predicted"].is_null(), "{fourth}");

    // The unread file changes again and the command fails, for something reading does not
    // show: predicted the same, and counted as ending otherwise.
    fs::write(format!("{reader}.steps"), "take A a.txt\nfail 1 it depends on more").unwrap();
    let fifth = run(&tree("five", "A", "b again", Some("d.txt")));
    assert_eq!(fifth["state"], "Failed");
    assert_eq!(fifth["output"]["predicted"]["ends"], "same");
    let all = tally(state.path());
    assert_eq!((all.predicted, all.ended_otherwise), (2, 1));
}

/// A step predicted to write nothing to its standard error, a check that declares `silent`
/// or a deployment's verify command, that passes and writes there is said by `provable
/// status` as a notice, which is never part of the level. The same words from run after run
/// are one notice with a count; other words begin it again; a run that writes none ends it;
/// a reuse, which ran nothing, neither counts nor ends it. A check that does not declare it
/// is not watched, and a step that failed has its standard error as what it has to say.
#[test]
fn a_pass_that_wrote_to_standard_error_is_a_notice_until_a_run_writes_none() {
    use crate::deploy::{Deployment, Proof, Qualified, RunOptions, STATE, qualify, want};
    use crate::status::{Level, status, status_with};
    let store = tempfile::tempdir().unwrap();
    let all = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let run = |specs: Vec<Spec>| {
        let only = specs.iter().map(|spec| spec.name.clone()).collect();
        let nix = FakeNix::new(store.path(), specs);
        check(
            &nix,
            &Options {
                flake: PathBuf::from("."),
                state: repository.join(".provable"),
                only,
                cache: no_cache(),
                interrupted: Default::default(),
                recheck: false,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap()
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    let loop_a = "warn Directory loop detected: a";
    let loud = acts(
        store.path(),
        "loud",
        &["say compared", loop_a, "warn Directory loop detected: b"],
    );
    let plain = acts(store.path(), "plain", &["warn building"]);
    let kept = acts(store.path(), "kept", &["warn deprecated flag"]);
    let specs = || {
        vec![
            Spec {
                silent: true,
                always: true,
                ..spec("loud", &loud, &src)
            },
            Spec {
                always: true,
                ..spec("plain", &plain, &src)
            },
            Spec {
                silent: true,
                ..spec("kept", &kept, &src)
            },
        ]
    };
    let seen = || status(std::slice::from_ref(&repository), None, now());
    let noise = |seen: &crate::status::Status, name: &str| {
        seen.repositories[0]
            .checks
            .iter()
            .find(|c| c.check == name)
            .unwrap_or_else(|| panic!("{name} ran"))
            .noise
            .clone()
    };

    // Each passes and writes to its standard error: the two that declared they would not
    // are noticed, nothing wants anybody, and the log holds what was written with the rest.
    let first = run(specs());
    assert!(first.all_passed());
    let stood = seen();
    assert_eq!(stood.level, Level::Ok);
    assert!(stood.reasons.is_empty(), "{:?}", stood.reasons);
    assert_eq!(stood.notices.len(), 2, "{:?}", stood.notices);
    let heard = noise(&stood, "loud").expect("loud wrote to its standard error");
    assert_eq!((heard.lines, heard.runs), (2, 1));
    assert_eq!(
        heard.first,
        ["Directory loop detected: a", "Directory loop detected: b"]
    );
    let log = fs::read_to_string(&heard.log).unwrap();
    assert!(
        log.contains("compared") && log.contains("Directory loop detected: b"),
        "{log}"
    );
    assert!(noise(&stood, "plain").is_none());
    let notice = stood.notices.iter().find(|n| n.starts_with("app: loud ")).unwrap();
    assert!(
        notice.contains("passed and wrote 2 lines to standard error") && notice.contains("Directory loop detected: a"),
        "{notice}"
    );
    assert!(
        crate::status::said(&stood)
            .iter()
            .any(|line| line.starts_with("notice: app: loud ")),
        "{:?}",
        crate::status::said(&stood)
    );

    // Again, the same words: one notice still, now of two runs. The pass that is reused ran
    // nothing: what its run wrote is still said, once.
    let second = run(specs());
    assert_eq!(
        second
            .outcomes
            .iter()
            .find(|o| o.record.step == "kept")
            .unwrap()
            .record
            .state,
        State::Reused
    );
    let stood = seen();
    assert_eq!(stood.notices.len(), 2, "{:?}", stood.notices);
    let heard = noise(&stood, "loud").unwrap();
    assert_eq!(heard.runs, 2);
    assert!(stood.notices.iter().any(|n| n.contains("the same in its last 2 runs")));
    let reused = noise(&stood, "kept").expect("the pass reused wrote to its standard error");
    assert_eq!((reused.lines, reused.runs), (1, 1));

    // Other words: the notice begins again. A long line is whole in the record and cut in
    // the one line said of it.
    let long = format!("Directory loop detected: {}", "c".repeat(150));
    fs::write(format!("{loud}.steps"), format!("warn {long}")).unwrap();
    run(specs());
    let stood = seen();
    let heard = noise(&stood, "loud").unwrap();
    assert_eq!((heard.lines, heard.runs), (1, 1));
    assert_eq!(heard.first, std::slice::from_ref(&long));
    let notice = stood.notices.iter().find(|n| n.starts_with("app: loud ")).unwrap();
    assert!(
        notice.contains(&format!("{}…", &long[..100])) && !notice.contains(&long),
        "{notice}"
    );

    // It fails: what it wrote there is why, and no notice.
    fs::write(format!("{loud}.steps"), "fail 1 it broke").unwrap();
    run(specs());
    let stood = seen();
    assert_eq!(stood.level, Level::Failing);
    assert!(noise(&stood, "loud").is_none());

    // It passes and writes nothing there: the notice is gone, and the other's stays.
    fs::write(format!("{loud}.steps"), "say compared").unwrap();
    run(specs());
    let stood = seen();
    assert_eq!(stood.level, Level::Ok);
    assert!(noise(&stood, "loud").is_none());
    assert_eq!(stood.notices.len(), 1, "{:?}", stood.notices);
    assert!(stood.notices[0].starts_with("app: kept "), "{:?}", stood.notices);

    // A deployment's verify command is watched without declaring anything.
    let root = all.path().join("state/provable-deploy");
    let install = acts(store.path(), "install", &["warn installing"]);
    let verify = acts(store.path(), "verify", &["say looking", loop_a]);
    want(
        &root,
        &Deployment {
            name: "phone".into(),
            repository: None,
            target: "main".into(),
            commit: "c0ffee".into(),
            path: "/nix/store/one".into(),
            command: install,
            log: None,
            timeout: None,
            verify: Some(verify.clone()),
            retry_interval: None,
            qualified_authority: None,
            routes: None,
            qualified_remote: None,
            approved_by: vec![],
            approve_authority: None,
            service: None,
            from: None,
            from_authority: None,
            nar_hash: None,
            verify_detached: false,
            state: STATE,
        },
    )
    .unwrap();
    crate::deploy::run(
        &root,
        "phone",
        &RunOptions {
            agent: false,
            force: false,
        },
    )
    .unwrap();
    let qualified = || {
        let Qualified::Attempted { outcome, .. } = qualify(&root, "phone", true).unwrap() else {
            panic!("the verify command ran")
        };
        outcome
    };
    let machine = || status_with(&[], None, Some(&root), now());
    assert_eq!(qualified(), Proof::Qualified);
    assert_eq!(qualified(), Proof::Qualified);
    let stood = machine();
    assert_eq!(stood.level, Level::Ok);
    let [heard] = &stood.machine.noise[..] else {
        panic!("one deployment's verify wrote: {:?}", stood.machine.noise)
    };
    assert_eq!(
        (heard.deployment.as_deref(), heard.lines, heard.runs),
        (Some("phone"), 1, 2)
    );
    assert!(
        stood.notices[0].starts_with("phone: verify passed and wrote 1 line to standard error"),
        "{:?}",
        stood.notices
    );
    // The deploy command's standard error is its output, and is not watched.
    assert_eq!(stood.notices.len(), 1);
    // It cannot tell now, saying why there: that is its answer, and no notice.
    fs::write(format!("{verify}.steps"), "fail 75 the phone is out of reach").unwrap();
    assert_eq!(qualified(), Proof::NotYet);
    assert!(machine().notices.is_empty());
    // It qualifies and writes nothing there: nothing to notice.
    fs::write(format!("{verify}.steps"), loop_a).unwrap();
    assert_eq!(qualified(), Proof::Qualified);
    assert_eq!(machine().machine.noise.len(), 1);
    fs::write(format!("{verify}.steps"), "say looking").unwrap();
    assert_eq!(qualified(), Proof::Qualified);
    let stood = machine();
    assert!(stood.machine.noise.is_empty() && stood.notices.is_empty());
}

/// `provable status` judges where each repository stands from its records alone: a check
/// whose newest outcome failed is failing; a take that did not end admitted, a scheduled
/// check not passed for more than an interval past due, and a folder that is not there
/// want attention; a "not now" is no failure; what a take's own runs found is the take's,
/// not the branch's; and the machine's notes say who holds it.
#[test]
fn status_says_where_each_repository_stands_from_its_records() {
    use crate::status::{Level, status};
    use crate::take::{Made, TakeEnded, TakeRecord};
    let store = tempfile::tempdir().unwrap();
    let all = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let pass = acts(store.path(), "pass", &[]);
    let fail = acts(store.path(), "fail", &["fail 1 it broke"]);
    let asleep = acts(store.path(), "asleep", &["fail 75 the display sleeps"]);
    // Every check of `specs`, named, so that one that runs of itself runs too (as `due`
    // runs it).
    let run = |folder: &Path, specs: Vec<Spec>| {
        let only = specs.iter().map(|spec| spec.name.clone()).collect();
        let nix = FakeNix::new(store.path(), specs);
        check(
            &nix,
            &Options {
                flake: PathBuf::from("."),
                state: folder.join(".provable"),
                only,
                cache: no_cache(),
                interrupted: Default::default(),
                recheck: false,
                jobs: 1,
                select: Default::default(),
                of: Default::default(),
            },
        )
        .unwrap()
    };
    let always = |name: &str, program: &str| Spec {
        always: true,
        ..spec(name, program, &src)
    };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };

    // One repository: a check passes, another fails.
    let broken = all.path().join("broken");
    fs::create_dir(&broken).unwrap();
    run(&broken, vec![always("unit", &pass), always("lint", &fail)]);
    // Another: its check passed, and then failed in a take's run, which is not the branch.
    let taking = all.path().join("taking");
    fs::create_dir(&taking).unwrap();
    run(&taking, vec![always("unit", &pass)]);
    let took = run(&taking, vec![always("unit", &fail)]);
    let run_json = took.run_dir.join("run.json");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&run_json).unwrap()).unwrap();
    record["command"] = "take".into();
    fs::write(&run_json, serde_json::to_vec(&record).unwrap()).unwrap();
    // Its take was refused, and says what it brought.
    let take = TakeRecord {
        input: "dep".into(),
        commit: "c".repeat(40),
        channel_commit: "d".repeat(40),
        from: "a".repeat(40),
        branch: "main".into(),
        branch_at: "b".repeat(40),
        at: "2026-12-09T00:00:00.000Z".into(),
        said: "with dep at cccccccccccc the gate did not admit the commit".into(),
        span: Some(crate::claims::Span {
            from: "a".repeat(40),
            to: "c".repeat(40),
            commits: vec![crate::claims::Change {
                commit: "c".repeat(40),
                subject: "Hold the lock once".into(),
                claims: crate::claims::claims("S\n\nChange: fix"),
            }],
            more: 0,
        }),
        span_unread: None,
        differed: vec![],
        ended: TakeEnded::GateRefused {
            commit: Made {
                made: "e".repeat(40),
                moved: vec!["flake.lock".into()],
                run: Some(took.run.clone()),
            },
        },
    };
    let records = provable_records::DirectoryStore::new(taking.join(".provable"));
    let name = provable_records::Name::new("takes/dep/20261209T000000000Z-cccccccccccc.json").unwrap();
    provable_records::create(&records, &name, &take).unwrap();
    // A third: a scheduled check that could not observe now, and has never passed.
    let measured = all.path().join("measured");
    fs::create_dir(&measured).unwrap();
    let hourly = |program: &str| Spec {
        on: crate::nix::On {
            every: Some(3600),
            ..Default::default()
        },
        not_now: Some(75),
        ..always("idle", program)
    };
    run(&measured, vec![hourly(&asleep)]);
    // A fourth, where nothing has run; and a fifth that is not there.
    let fresh = all.path().join("fresh");
    fs::create_dir(&fresh).unwrap();
    let missing = all.path().join("missing");
    // The machine: a step holds it, and a quiet check waits for it.
    let cache = all.path().join("cache");
    fs::create_dir_all(cache.join("machine/held")).unwrap();
    fs::create_dir_all(cache.join("machine/waiting")).unwrap();
    fs::write(cache.join("machine/held/1-0"), "run r1 check compile in /a\n").unwrap();
    fs::write(cache.join("machine/waiting/2-0"), "run r2 check idle in /b\n").unwrap();

    let folders = [
        broken.clone(),
        taking.clone(),
        measured.clone(),
        fresh.clone(),
        missing.clone(),
    ];
    let seen = status(&folders, Some(&cache), now());
    assert_eq!(seen.schema, "provable.status.v3");
    assert_eq!(seen.level, Level::Failing);
    let levels: Vec<Level> = seen.repositories.iter().map(|r| r.level).collect();
    assert_eq!(
        levels,
        [
            Level::Failing,
            Level::Attention,
            Level::Attention,
            Level::Ok,
            Level::Attention
        ]
    );
    let checks = |at: usize| -> Vec<(String, Level)> {
        seen.repositories[at]
            .checks
            .iter()
            .map(|c| (c.check.clone(), c.level))
            .collect()
    };
    assert_eq!(checks(0), [("lint".into(), Level::Failing), ("unit".into(), Level::Ok)]);
    let lint = &seen.repositories[0].checks[0];
    assert!(
        lint.why.as_deref().unwrap().contains("ended with exit code 1"),
        "{lint:?}"
    );
    // The take's failing run is not the branch's: the branch's check passed.
    assert_eq!(checks(1), [("unit".into(), Level::Ok)]);
    let take = &seen.repositories[1].takes[0];
    assert_eq!((take.level, take.ended.as_str()), (Level::Attention, "gate_refused"));
    assert_eq!(take.brings.as_deref(), Some("1 commit, claiming fix"));
    // "Not now" is no failure; never having passed is what wants a look.
    let idle = &seen.repositories[2].checks[0];
    assert_eq!((idle.state.as_str(), idle.level), ("NotStarted", Level::Attention));
    assert_eq!(idle.cause.as_ref().unwrap().code, "not_now");
    assert_eq!(
        (idle.every, idle.why.as_deref()),
        (Some(3600), Some("never passed here"))
    );
    assert!(seen.repositories[3].checks.is_empty() && seen.repositories[3].unread.is_none());
    assert!(
        seen.repositories[4]
            .unread
            .as_deref()
            .unwrap()
            .contains("is not a folder")
    );
    assert_eq!(seen.machine.held, ["run r1 check compile in /a"]);
    assert_eq!(seen.machine.waiting, ["run r2 check idle in /b"]);
    // A quiet check that waits stops every step that starts after it: the status wants a
    // look for that alone, and says which check, what it stops and what it waits for.
    let stops = seen
        .reasons
        .iter()
        .find(|reason| reason.contains("an exclusive check waits for the machine"))
        .unwrap_or_else(|| panic!("{:#?}", seen.reasons));
    assert!(
        stops.contains("every step that starts now waits behind it: run r2 check idle in /b")
            && stops.ends_with("it waits for run r1 check compile in /a"),
        "{stops}"
    );
    let lines = crate::status::said(&seen);
    let at = lines
        .iter()
        .position(|line| line.starts_with("attention: an exclusive check waits for the machine"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(lines[at + 1], "  it waits for: run r1 check compile in /a");

    // It passes: due again in an hour, and nothing wants a look there.
    run(&measured, vec![hourly(&pass)]);
    let seen = status(std::slice::from_ref(&measured), None, now());
    let idle = &seen.repositories[0].checks[0];
    assert_eq!(
        (idle.state.as_str(), idle.level, seen.level),
        ("Succeeded", Level::Ok, Level::Ok)
    );
    let due = idle.due_in_seconds.unwrap();
    assert!((3590..=3600).contains(&due), "{due}");
    // Then it is not measured for two hours past its due time: it wants a look, though
    // every run of it said "not now".
    run(&measured, vec![hourly(&asleep)]);
    let later = now() + 3 * 3600 * 1000 + 60_000;
    let idle = &status(std::slice::from_ref(&measured), None, later).repositories[0].checks[0];
    assert_eq!((idle.state.as_str(), idle.level), ("NotStarted", Level::Attention));
    assert!(idle.why.as_deref().unwrap().starts_with("not passed since"), "{idle:?}");
    // The JSON a program reads names the same.
    let json = serde_json::to_value(status(&folders, Some(&cache), now())).unwrap();
    assert_eq!(json["repositories"][2]["checks"][0]["cause"]["code"], "not_now");
    assert_eq!(json["repositories"][1]["takes"][0]["brings"], "1 commit, claiming fix");
    // Why, in one line each, for whatever shows the level; each check's record is named.
    assert!(
        json["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason.as_str().unwrap().starts_with("broken: lint ")),
        "{}",
        json["reasons"]
    );
    let lint = &json["repositories"][0]["checks"][0];
    assert!(Path::new(lint["record"].as_str().unwrap()).is_file(), "{lint}");
    assert!(json["repositories"][0]["updated_at"].is_string());

    // Failing twice in a row: failing since the first of the two; a pass ends that.
    let first_failure = lint["failing_since"].as_str().unwrap().to_owned();
    run(&broken, vec![always("unit", &pass), always("lint", &fail)]);
    let lint = &status(std::slice::from_ref(&broken), None, now()).repositories[0].checks[0];
    assert_eq!(lint.failing_since.as_deref(), Some(first_failure.as_str()));
    assert_ne!(lint.ended.as_deref(), Some(first_failure.as_str()));
    run(&broken, vec![always("lint", &pass)]);
    run(&broken, vec![always("lint", &fail)]);
    let lint = &status(std::slice::from_ref(&broken), None, now()).repositories[0].checks[0];
    assert_eq!(lint.failing_since, lint.ended);

    // Published: each repository a run happens in is named, and the machine's status is
    // written whole where a program watches for it.
    let published = all.path().join("published");
    fs::create_dir(&published).unwrap();
    for folder in [&broken, &measured] {
        crate::status::publish(&published, &folder.join(".provable")).unwrap();
    }
    let read = || -> serde_json::Value {
        serde_json::from_slice(&fs::read(crate::status::file(&published)).unwrap()).unwrap()
    };
    let document = read();
    assert_eq!(document["schema"], "provable.status.v3");
    let named: Vec<&str> = document["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["folder"].as_str().unwrap())
        .collect();
    let canonical = |folder: &Path| folder.canonicalize().unwrap().display().to_string();
    let mut expected = vec![canonical(&broken), canonical(&measured)];
    expected.sort();
    assert_eq!(named, expected);
    // Nothing is left beside it.
    let beside: Vec<String> = fs::read_dir(&published)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    assert_eq!(beside.len(), 2, "{beside:?}");
    // A repository whose state folder is gone is dropped at the next publish.
    fs::remove_dir_all(measured.join(".provable")).unwrap();
    crate::status::publish(&published, &broken.join(".provable")).unwrap();
    assert_eq!(read()["repositories"].as_array().unwrap().len(), 1);
    // And a run with a cache folder publishes when it ends, of itself.
    let nix = FakeNix::new(store.path(), vec![always("unit", &pass)]);
    check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: fresh.join(".provable"),
            only: vec![],
            cache: CacheConfig {
                root: published.clone(),
                ..no_cache()
            },
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    let document = read();
    let fresh_status = document["repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["folder"] == canonical(&fresh))
        .expect("the run's repository is named");
    assert_eq!(fresh_status["checks"][0]["state"], "Succeeded");
}

/// A check that declares `summary` may say what it found in a line: its first line is
/// recorded whatever the step's outcome, cut short and without control characters, never
/// when it holds marked data, and `provable status` shows it. The variable is one the check
/// uses for nothing else.
#[test]
fn a_check_says_what_it_found_in_a_line() {
    let store = tempfile::tempdir().unwrap();
    let repository = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let long = format!("{}\u{1b}{}", "a".repeat(150), "b".repeat(150));
    let marker = crate::marks::new().unwrap();
    let said = |name: &str, steps: &[&str]| Spec {
        always: true,
        summary: Some("SUMMARY".into()),
        not_now: Some(75),
        ..spec(name, &acts(store.path(), name, steps), &src)
    };
    let nix = FakeNix::new(
        store.path(),
        vec![
            said("measured", &["write $SUMMARY 45.5 M instr/s · 1.02% CPU"]),
            said(
                "asleep",
                &["write $SUMMARY input 51 s ago", "fail 75 someone is using it"],
            ),
            said("long", &[&format!("write $SUMMARY {long}")]),
            said("marked", &[&format!("write $SUMMARY found {marker}")]),
            said("silent", &[]),
            Spec {
                generates: Some("SUMMARY".into()),
                ..said("clash", &[])
            },
        ],
    );
    let report = check(
        &nix,
        &Options {
            flake: PathBuf::from("."),
            state: repository.path().join(".provable"),
            only: vec![],
            cache: no_cache(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: Default::default(),
        },
    )
    .unwrap();
    let record = |name: &str| &report.outcomes.iter().find(|o| o.name == name).unwrap().record;
    assert_eq!(record("measured").output["summary"], "45.5 M instr/s · 1.02% CPU");
    // Said too when it could not observe now.
    let asleep = record("asleep");
    assert_eq!(
        (asleep.state, &asleep.output["summary"]),
        (State::NotStarted, &serde_json::json!("input 51 s ago"))
    );
    let long_said = record("long").output["summary"].as_str().unwrap().to_owned();
    assert!(long_said.len() <= crate::check::SUMMARY_BYTES, "{long_said}");
    assert!(
        long_said.starts_with(&"a".repeat(150)) && !long_said.contains('\u{1b}'),
        "{long_said}"
    );
    let marked = record("marked");
    assert!(!marked.output.contains_key("summary"), "{:?}", marked.output);
    assert_eq!(marked.output["summary_withheld"], "it holds marked data");
    assert!(!record("silent").output.contains_key("summary"));
    let clash = record("clash");
    assert_eq!(clash.state, State::Failed);
    assert_eq!(clash.cause.as_ref().unwrap().code, "summary_refused");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let seen = crate::status::status(&[repository.path().to_path_buf()], None, now);
    let shown = |name: &str| {
        seen.repositories[0]
            .checks
            .iter()
            .find(|c| c.check == name)
            .unwrap()
            .summary
            .clone()
    };
    assert_eq!(shown("measured").as_deref(), Some("45.5 M instr/s · 1.02% CPU"));
    assert_eq!(shown("marked"), None);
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
            qualified_authority: None,
            routes: None,
            qualified_remote: None,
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
        },
    )
    .unwrap();
}

/// `provable status` says what each target last admitted and which of the machine's
/// deployments run it. A deployment that asks a channel names no repository: it is of the
/// repository here that admitted the commit it wants, for the target it asks. One that
/// still wants an earlier admitted commit wants a look once the newer one is older than a
/// machine takes to ask; one that wants a commit no repository here admitted, or asks
/// another target, is listed as the machine's and judged for no target.
#[test]
fn status_finds_the_repository_of_a_deployment_that_asks_a_channel_by_what_it_admitted() {
    use crate::status::{BEHIND_SECONDS, Level, status_with};
    let all = tempfile::tempdir().unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let (earlier, newer) = ("1".repeat(40), "2".repeat(40));
    let now = std::time::SystemTime::now();
    let millis = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    // The gate admitted both, the newer last.
    let admit = |commit: &str, at: std::time::SystemTime| {
        let folder = repository.join(".provable/admissions/main").join(commit);
        fs::create_dir_all(&folder).unwrap();
        let when = provable_steps::timestamp(at);
        fs::write(
            folder.join(format!("{}.json", when.replace([':', '.'], ""))),
            format!(r#"{{"admitted":true,"commit":"{commit}","at":"{when}"}}"#),
        )
        .unwrap();
        fs::File::open(&folder).unwrap().set_modified(at).unwrap();
    };
    let minute = std::time::Duration::from_secs(60);
    admit(&earlier, now - 60 * minute);
    admit(&newer, now - minute);
    // The machine's deployments, each asking a channel: one runs the newer, one still wants
    // the earlier, one wants a commit admitted elsewhere, and one asks another target.
    let root = all.path().join("provable-deploy");
    deploys(&root, "app", None, "main", &newer, "exit 0");
    deploys(&root, "app-phone", None, "main", &earlier, "exit 0");
    deploys(&root, "elsewhere", None, "main", &"e".repeat(40), "exit 0");
    deploys(&root, "preview", None, "preview", &newer, "exit 0");

    let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), millis(now));
    let names: Vec<(&str, &str, bool)> = seen
        .machine
        .deploying
        .iter()
        .map(|d| (d.name.as_str(), d.commit.as_str(), d.in_place))
        .collect();
    assert_eq!(
        names,
        [
            ("app", newer.as_str(), true),
            ("app-phone", earlier.as_str(), true),
            ("elsewhere", "e".repeat(40).as_str(), true),
            ("preview", newer.as_str(), true),
        ]
    );
    // What another machine reads of this one: each deployment's commit and whether it runs.
    let document = serde_json::to_value(&seen).unwrap();
    let said = &document["machine"]["deploying"][0];
    assert_eq!(
        (&said["name"], &said["target"], &said["commit"], &said["in_place"]),
        (
            &serde_json::json!("app"),
            &serde_json::json!("main"),
            &serde_json::json!(newer),
            &serde_json::json!(true)
        )
    );
    assert!(said.get("repository").is_none() && said["wanted"].is_string(), "{said}");
    let target = &seen.repositories[0].targets[0];
    assert_eq!(
        (target.target.as_str(), target.commit.as_str()),
        ("main", newer.as_str())
    );
    assert_eq!(target.deployed_by, ["app"]);
    assert_eq!(target.behind, ["app-phone"]);
    // Admitted a minute ago: the phone has time to move.
    assert_eq!((target.level, seen.level), (Level::Ok, Level::Ok));
    // Later than a machine takes to ask, it wants a look, and says which.
    let later = millis(now) + BEHIND_SECONDS * 1000;
    let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), later);
    let target = &seen.repositories[0].targets[0];
    assert_eq!((target.level, seen.level), (Level::Attention, Level::Attention));
    assert!(
        target
            .why
            .as_deref()
            .unwrap()
            .contains("app-phone still runs an earlier commit"),
        "{target:?}"
    );
    assert!(
        seen.reasons.iter().any(|r| r.starts_with("app: main ")),
        "{:?}",
        seen.reasons
    );
}

/// A machine's jobs are separate processes that each ask for a turn, and the answers are
/// one schedule: as many run as the machine's capacity, a job another machine waits for
/// goes before one nobody waits for however long that has wanted, a place that comes free
/// is kept for whoever is first, and no job runs beside itself or beside one that holds
/// what it holds. A job that stopped asking stops being waited for, and one whose process
/// ended without saying so is not running.
#[test]
fn a_machines_jobs_take_turns_and_what_another_machine_waits_for_goes_first() {
    use crate::schedule::Wait;
    use crate::turn::{Asked, turn, wanted};
    let root = tempfile::tempdir().unwrap();
    let asks = |name: &str, asked: bool, holds: &[&str], now: u64| {
        turn(&Asked {
            root: root.path().into(),
            name: name.into(),
            asked,
            holds: holds.iter().map(|held| (*held).to_owned()).collect(),
            capacity: 2,
            interval: 30,
            now,
        })
        .unwrap()
    };
    let ask = |name: &str, asked: bool, now: u64| asks(name, asked, &[], now);
    let full = Wait::Capacity { running: 2 };

    // Two takes run, which is all this machine runs at a time: a third waits, and so does
    // a build another machine asked for. Each says why in its file.
    let one = ask("take-one", false, 100).unwrap();
    let two = ask("take-two", false, 100).unwrap();
    assert_eq!(ask("take-three", false, 101).unwrap_err(), full);
    assert_eq!(ask("build-app", true, 102).unwrap_err(), full);
    let said: Vec<(String, bool, bool)> = {
        let mut all = wanted(root.path(), 102);
        all.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        all.into_iter()
            .map(|(job, runs)| (job.name, runs, job.waits.is_some()))
            .collect()
    };
    assert_eq!(
        said,
        [
            ("build-app".to_owned(), false, true),
            ("take-one".to_owned(), true, false),
            ("take-three".to_owned(), false, true),
            ("take-two".to_owned(), true, false),
        ]
    );
    // A take ends. The place is the build's, though the third take wanted one first and
    // asks first: it is kept until the build asks again.
    one.end();
    assert_eq!(ask("take-three", false, 103).unwrap_err(), full);
    let build = ask("build-app", true, 104).unwrap();
    // A job does not run beside itself.
    assert_eq!(
        ask("take-two", false, 105).unwrap_err(),
        Wait::Resource {
            resource: "take-two".into(),
            held_by: "take-two".into()
        }
    );
    // The build ends, and the take that waited has its turn.
    build.end();
    let three = ask("take-three", false, 106).unwrap();
    two.end();

    // Two jobs that hold one thing do not run at once, whatever the capacity.
    assert_eq!(asks("take-four", false, &["/checkout"], 107).map(drop), Ok(()));
    three.end();
    let held = asks("due-four", false, &["/checkout"], 108);
    assert!(
        matches!(&held, Err(Wait::Resource { resource, held_by }) if resource == "/checkout" && held_by == "take-four"),
        "{held:?}"
    );
    // That take's turn was dropped without its end being said, as when its process is
    // stopped: it is not running, and it starts again when it next asks. Until then it
    // still wants its turn and wanted it first, so the other goes after it.
    assert!(asks("due-four", false, &["/checkout"], 109).is_err());
    asks("take-four", false, &["/checkout"], 109).unwrap().end();
    let due = asks("due-four", false, &["/checkout"], 109).unwrap();

    // A build that wanted a turn and never asked again (its job was removed) is waited for
    // only as long as two of its intervals.
    let other = ask("take-five", false, 110).unwrap();
    assert_eq!(ask("build-gone", true, 111).unwrap_err(), full);
    due.end();
    assert_eq!(ask("take-six", false, 112).unwrap_err(), full);
    let six = ask("take-six", false, 111 + 61).unwrap();
    other.end();

    // What a removed job left is gone once it lapsed: the build that only waited, and the
    // takes that ended long ago. A job that runs keeps its files, and so does one that
    // still waits; and one that asks again makes its files anew.
    let left = || {
        let mut names: Vec<String> = fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "deciding")
            .collect();
        names.sort();
        names
    };
    assert_eq!(ask("take-seven", false, 111 + 62).map(drop), Ok(()));
    assert_eq!(
        left(),
        ["take-seven.json", "take-seven.lock", "take-six.json", "take-six.lock"],
        "the files of every job that neither runs nor wants a turn are gone"
    );
    six.end();
}

#[test]
fn status_says_a_target_runs_once_its_deployment_has_put_it_in_place() {
    use crate::deploy::{Deployment, RunOptions, run, want};
    use crate::status::{BEHIND_SECONDS, Level, status_with};
    let all = tempfile::tempdir().unwrap();
    let repository = all.path().join("app");
    fs::create_dir(&repository).unwrap();
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(&repository, "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    let (earlier, newer) = ("1".repeat(40), "2".repeat(40));
    let now = std::time::SystemTime::now();

    let millis = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let minute = std::time::Duration::from_secs(60);
    for (commit, at) in [(&earlier, now - 60 * minute), (&newer, now - minute)] {
        let folder = repository.join(".provable/admissions/main").join(commit);
        fs::create_dir_all(&folder).unwrap();
        let when = provable_steps::timestamp(at);
        fs::write(
            folder.join(format!("{}.json", when.replace([':', '.'], ""))),
            format!(r#"{{"admitted":true,"commit":"{commit}","at":"{when}"}}"#),
        )
        .unwrap();
        fs::File::open(&folder).unwrap().set_modified(at).unwrap();
    }
    // The deployments, each with its own install command.
    let root = all.path().join("provable-deploy");
    let bin = all.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let deployment = |name: &str, commit: &str, script: &str| {
        let command = bin.join(name);
        fs::write(&command, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&command, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        want(
            &root,
            &Deployment {
                name: name.into(),
                repository: Some(repository.display().to_string()),
                target: "main".into(),
                commit: commit.into(),
                path: format!("/nix/store/{name}-{commit}"),
                command: command.display().to_string(),
                log: None,
                timeout: None,
                verify: None,
                retry_interval: None,
                qualified_authority: None,
                routes: None,
                qualified_remote: None,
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
        run(
            &root,
            name,
            &RunOptions {
                agent: true,
                force: false,
            },
        )
        .unwrap();
    };
    let look = |at: i64| {
        let seen = status_with(std::slice::from_ref(&repository), None, Some(&root), at);
        let target = seen.repositories[0].targets[0].clone();
        (seen, target)
    };

    // The app's command says not now: wanted and waiting, which is as it should be.
    deployment("app", &newer, "echo installing\necho 'app is busy' >&2\nexit 75");
    let (seen, target) = look(millis(now));
    assert!(target.deployed_by.is_empty(), "{target:?}");
    let waiting: Vec<_> = target
        .waiting
        .iter()
        .map(|w| {
            (
                w.deployment.as_str(),
                w.outcome.as_deref(),
                w.attempts,
                w.why.as_deref(),
            )
        })
        .collect();
    assert_eq!(waiting, [("app", Some("not_yet"), 1, Some("app is busy"))]);
    assert_eq!((target.level, seen.level), (Level::Ok, Level::Ok));
    assert!(
        crate::status::said(&seen)
            .iter()
            .any(|line| line.contains("app waits (not_yet, 1 attempts") && line.ends_with(": app is busy")),
        "{:?}",
        crate::status::said(&seen)
    );
    // What a command prints is its own, and no reason; one it reports as its reason is, its
    // first line, from the latest attempt (`why` stays the first attempt's last line).
    assert_eq!(target.waiting[0].reason, None);
    deployment(
        "app",
        &newer,
        "echo 'checking 3 windows'\nprintf '{\"reason\": \"the app is keeping the machine awake\\\\nuntil 23:00\"}' > \"$PROVABLE_DEPLOY_REPORT\"\nexit 75",
    );
    let (_, target) = look(millis(now));
    assert_eq!(
        (target.waiting[0].why.as_deref(), target.waiting[0].reason.as_deref()),
        (Some("app is busy"), Some("the app is keeping the machine awake"))
    );
    assert_eq!(target.waiting[0].attempts, 2);
    // Its command succeeds: in place.
    deployment("app", &newer, "exit 0");
    let (_, target) = look(millis(now));
    assert_eq!(target.deployed_by, ["app"]);
    assert!(target.waiting.is_empty(), "{target:?}");

    // A phone's deployment still wants the earlier commit, a tablet's failed to put the newer
    // in place, and one the configuration no longer declares was last wanted days ago.
    deployment("app-phone", &earlier, "exit 0");
    deployment("app-tablet", &newer, "echo 'no space left' >&2\nexit 1");
    deployment("app-old", &earlier, "exit 0");
    fs::File::options()
        .write(true)
        .open(root.join("app-old/deployment.json"))
        .unwrap()
        .set_modified(now - 3 * 24 * 60 * minute)
        .unwrap();
    let (seen, target) = look(millis(now));
    assert_eq!(target.deployed_by, ["app"]);
    assert_eq!(target.behind, ["app-phone"]);
    // A failure wants a look at once.
    assert_eq!((target.level, seen.level), (Level::Attention, Level::Attention));
    let why = target.why.clone().unwrap();
    assert!(why.contains("app-tablet failed to put"), "{why}");
    assert!(why.ends_with(": no space left"), "{why}");
    assert!(!why.contains("app-phone"), "{why}");
    // Later than a deployment takes to be wanted, the one behind wants a look too.
    let (_, target) = look(millis(now) + BEHIND_SECONDS * 1000);
    assert!(
        target
            .why
            .as_deref()
            .unwrap()
            .contains("app-phone still runs an earlier commit"),
        "{target:?}"
    );
}

/// What a commit claims is judged from the passes its admission and its parent's stand
/// on: the runs that made them say each test's end. Git is real; the records are as the
/// gate and a check write them, scripted, since what is judged is only their reading.
#[test]
fn an_admitted_commits_claims_are_judged_from_its_and_its_parents_passes() {
    use crate::claims::{Bearing, judge};
    let repo = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    let pin = |rev: char| {
        format!(
            "[dependencies]\ntool = {{ git = \"x\", rev = \"{}\" }}\n",
            rev.to_string().repeat(40)
        )
    };
    // A commit with these files and this message, admitted with passes whose runs saw
    // these tests end so (`None`: not admitted here).
    let mut n = 0;
    let mut commit = |files: &[(&str, &str)], message: &str, tests: Option<&[(&str, &str)]>| {
        for (file, content) in files {
            fs::write(repo.path().join(file), content).unwrap();
        }
        git(&["add", "-A"]);
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        let id = git(&["rev-parse", "HEAD"]);
        if let Some(tests) = tests {
            n += 1;
            let (run, key) = (format!("run{n}"), format!("{n:064}"));
            let events = state.join("runs").join(&run).join("events");
            fs::create_dir_all(&events).unwrap();
            let lines: Vec<String> = tests
                .iter()
                .map(|(name, outcome)| {
                    format!(r#"{{"event":{{"kind":"test","name":"app::tests::{name}","outcome":"{outcome}"}}}}"#)
                })
                .collect();
            fs::write(events.join("tests.jsonl"), lines.join("\n")).unwrap();
            fs::create_dir_all(state.join("verdicts")).unwrap();
            fs::write(
                state.join("verdicts").join(format!("{key}.json")),
                format!(r#"{{"run":"{run}"}}"#),
            )
            .unwrap();
            let admitted = state.join("admissions/main").join(&id);
            fs::create_dir_all(&admitted).unwrap();
            fs::write(
                admitted.join(format!("{run}.json")),
                format!(
                    r#"{{"admitted":true,"requirements":[{{"kind":"check","met":true,"system":"s","name":"tests","pass":"{key}"}}]}}"#
                ),
            )
            .unwrap();
        }
        id
    };
    let said = |commit: &str| -> Vec<(String, Bearing, String)> {
        judge(&state, repo.path(), "main", commit)
            .unwrap()
            .verdicts
            .into_iter()
            .map(|v| (v.kind, v.bearing, v.said))
            .collect()
    };
    let old = [("old", "passed")];
    let both = [("old", "passed"), ("added", "passed")];
    commit(
        &[("Cargo.toml", &pin('a')), ("flake.lock", "1"), ("app.rs", "1")],
        "Start",
        Some(&old),
    );

    // A feature whose test is new and passes.
    let feature = commit(&[("app.rs", "2")], "Add\n\nChange: feature\nTest: added", Some(&both));
    assert_eq!(
        said(&feature),
        [("feature".into(), Bearing::BorneOut, "added new and passing".into())]
    );
    // A refactor after which every test of the parent's ended the same.
    let refactor = commit(&[("app.rs", "3")], "Tidy\n\nChange: refactor", Some(&both));
    let judged = said(&refactor);
    assert_eq!(
        (judged[0].1, judged[0].2.as_str()),
        (
            Bearing::BorneOut,
            "the 1 checks and 2 tests of the parent ended the same here"
        )
    );
    // One that lost a test is not.
    let lost = commit(&[("app.rs", "4")], "Tidy more\n\nChange: refactor", Some(&old));
    let judged = said(&lost);
    assert_eq!(judged[0].1, Bearing::NotBorneOut, "{judged:?}");
    assert!(judged[0].2.ends_with("the first app::tests::added"), "{judged:?}");

    // A fix whose test is new: green is seen, red is not, since that needs the test run
    // against the parent's code.
    let fixed = [("old", "passed"), ("guards", "passed")];
    let fix = commit(
        &[("app.rs", "5")],
        "Guard\n\nChange: fix\nRule: r\nTest: guards",
        Some(&fixed),
    );
    let judged = said(&fix);
    assert_eq!(judged[0].1, Bearing::Unobserved, "{judged:?}");
    assert!(
        judged[0]
            .2
            .starts_with("green: guards passed; red: not observed, the test is new"),
        "{judged:?}"
    );
    // A fix whose named test did not run at the commit is not borne out.
    let unrun = commit(
        &[("app.rs", "6")],
        "Guard again\n\nChange: fix\nTest: missing",
        Some(&fixed),
    );
    assert_eq!(said(&unrun)[0].1, Bearing::NotBorneOut);
    // A fix whose parent the parent's passes saw fail: red, then green.
    let failing = [("old", "failed")];
    commit(&[("app.rs", "7")], "Break", Some(&failing));
    let mended = commit(&[("app.rs", "8")], "Mend\n\nChange: fix\nTest: old", Some(&old));
    assert_eq!(said(&mended)[0].1, Bearing::BorneOut);

    // A dependency that moves the lock and the commit a manifest pins, and one that also
    // changes the tree's own code.
    let take = commit(
        &[("Cargo.toml", &pin('b')), ("flake.lock", "2")],
        "Take\n\nChange: dependency",
        Some(&old),
    );
    assert_eq!(
        said(&take),
        [(
            "dependency".into(),
            Bearing::BorneOut,
            "only flake.lock changed, and the commits Cargo.toml pins".into()
        )]
    );
    let sneaked = commit(
        &[("flake.lock", "3"), ("app.rs", "9")],
        "Take\n\nChange: dependency",
        Some(&old),
    );
    assert_eq!(said(&sneaked)[0].2, "files other than locks changed: app.rs");

    // A parent not admitted here: what needs it is unobserved; a commit not admitted is not judged.
    commit(&[("app.rs", "10")], "Unadmitted", None);
    let orphan = commit(&[("app.rs", "11")], "Tidy\n\nChange: refactor", Some(&old));
    assert_eq!(said(&orphan)[0].1, Bearing::Unobserved);
    let unadmitted = commit(&[("app.rs", "12")], "Tidy\n\nChange: refactor", None);
    assert!(judge(&state, repo.path(), "main", &unadmitted).is_err());
}

/// A claim that a measure moves is judged by the readings a measuring check sends: its runs
/// on the parent's inputs against its runs on the commit's, three at least on each side, the
/// commit's all beyond the parent's. The gate judges before the measuring check has run at
/// the commit (it runs of itself, later), so each run of the check at the commit judges the
/// claim again, and records it when the verdict changed, until it is no longer unobserved.
#[test]
fn a_measures_claim_is_judged_again_as_its_check_reads_the_commit() {
    use crate::claims::{Bearing, judge, judge_again, record};
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Start"]);
    let parent = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake less\n\nChange: performance\nMeasure: wakeups down",
    ]);
    let commit = git(&["rev-parse", "HEAD"]);
    // Admitted, with nothing measured yet: what the gate records.
    let admitted = state.path().join("admissions/main").join(&commit);
    fs::create_dir_all(&admitted).unwrap();
    fs::write(admitted.join("run0.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
    let gated = judge(state.path(), repo.path(), "main", &commit).unwrap();
    assert_eq!(gated.verdicts[0].bearing, Bearing::Unobserved);
    assert_eq!(
        gated.verdicts[0].said,
        "no check here read wakeups on the parent's or the commit's inputs"
    );
    record(state.path(), &gated).unwrap();

    // The measuring check, as the parent has it and as the commit does.
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measuring = |name: &str, wakeups: &str| Spec {
        always: true,
        ..spec(
            "idle",
            &acts(
                store.path(),
                name,
                &[
                    &format!("event measure name=wakeups value:={wakeups} unit=/s"),
                    "event measure name=cpu value:=1.5 unit=%",
                ],
            ),
            &src,
        )
    };
    let nix = FakeNix::new(store.path(), vec![measuring("before", "12")]);
    let options = Options {
        flake: repo.path().into(),
        state: state.path().into(),
        only: vec!["idle".into()],
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    *nix.head.borrow_mut() = Some(parent.clone());
    for _ in 0..3 {
        let ran = check(&nix, &options).unwrap();
        assert_eq!(states(&ran), [("idle".into(), State::Succeeded)]);
        assert!(ran.claims.is_none(), "the parent claims nothing");
    }
    *nix.specs.borrow_mut() = vec![measuring("after", "6.5")];
    *nix.head.borrow_mut() = Some(commit.clone());
    let judged = |ran: crate::check::Report| ran.claims.expect("judged again").unwrap().verdicts[0].clone();
    let first = judged(check(&nix, &options).unwrap());
    assert_eq!(first.bearing, Bearing::Unobserved);
    assert_eq!(
        first.said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (1) here: too few readings, 3 on each side are compared"
    );
    judged(check(&nix, &options).unwrap());
    let third = judged(check(&nix, &options).unwrap());
    assert_eq!(third.bearing, Bearing::BorneOut);
    assert_eq!(
        third.said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (3) here: down by about 46%"
    );
    assert_eq!(third.measures[0].moved.as_deref(), Some("down"));
    // Borne out: nothing more is judged, and each change was recorded once.
    assert!(check(&nix, &options).unwrap().claims.is_none());
    assert!(judge_again(state.path(), repo.path(), &commit).is_none());
    assert_eq!(
        fs::read_dir(state.path().join("claims").join(&commit)).unwrap().count(),
        4
    );
    let newest = crate::claims::newest(state.path(), &commit).unwrap();
    assert_eq!(newest.verdicts[0].bearing, Bearing::BorneOut);
}

/// A measure's claim short of readings on the parent's side, where no run reads the
/// parent's code of itself any more: each `provable prove --due` look runs the measuring check once
/// on the parent's code, checked out apart and recorded apart from the branch's runs, and
/// judges the claim again, until it has its readings. A check that cannot read there is
/// run no more than `PARENT_RUNS` times on one parent.
#[test]
fn a_measures_claim_short_of_readings_on_the_parent_is_given_them_by_due() {
    use crate::claims::{Bearing, judge, record};
    use crate::due::{PARENT_RUNS, parent_readings, parent_state};
    let repo = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), ".provable\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "Start"]);
    let parent = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake less\n\nChange: performance\nMeasure: wakeups down",
    ]);
    let commit = git(&["rev-parse", "HEAD"]);
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let measuring = |name: &str, steps: &[&str]| Spec {
        always: true,
        ..spec("idle", &acts(store.path(), name, steps), &src)
    };
    let reads = |wakeups: &str| format!("event measure name=wakeups value:={wakeups} unit=/s");
    let nix = FakeNix::new(store.path(), vec![]);
    *nix.by_commit.borrow_mut() = Some(
        [
            (parent.clone(), vec![measuring("before", &[&reads("12")])]),
            (commit.clone(), vec![measuring("after", &[&reads("6.5")])]),
        ]
        .into(),
    );
    let options_for = |only: &[&str]| Options {
        flake: repo.path().into(),
        state: state.clone(),
        only: only.iter().map(|name| name.to_string()).collect(),
        cache: no_cache(),
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Default::default(),
    };
    let options = options_for(&[]);
    // The check run at HEAD, as its own schedule runs it.
    let at_head = || {
        for _ in 0..3 {
            check(&nix, &options_for(&["idle"])).unwrap();
        }
    };
    let admitted = |commit: &str| {
        let folder = state.join("admissions/main").join(commit);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("run0.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
        record(&state, &judge(&state, repo.path(), "main", commit).unwrap()).unwrap();
    };
    admitted(&commit);
    // The commit's side reads, as its check runs at the commit; the parent's side, never.
    at_head();
    let newest = || crate::claims::newest(&state, &commit).unwrap().verdicts[0].clone();
    assert_eq!(newest().bearing, Bearing::Unobserved);
    assert_eq!(newest().measures[0].at_parent.n, 0, "{:?}", newest());

    // Each look runs the check once on the parent's code, until the parent has three.
    for n in 1..=3 {
        let ran = parent_readings(&nix, &options);
        assert_eq!(ran.len(), 1);
        assert_eq!(
            (ran[0].check.as_str(), ran[0].parent.as_str()),
            ("idle", parent.as_str())
        );
        let report = ran[0].ran.as_ref().unwrap();
        assert_eq!(states(report), [("idle".into(), State::Succeeded)]);
        assert_eq!(newest().measures[0].at_parent.n, n);
    }
    assert_eq!(newest().bearing, Bearing::BorneOut);
    assert_eq!(
        newest().said,
        "idle.wakeups 12/s (3) at the parent, 6.5/s (3) here: down by about 46%"
    );
    assert!(parent_readings(&nix, &options).is_empty(), "nothing is short");
    // Kept apart from the branch's runs, whose steps were all at the commit; the checkout
    // made for them is gone.
    let revisions = |runs: &Path| -> Vec<String> {
        fs::read_dir(runs)
            .unwrap()
            .flatten()
            .flat_map(|run| fs::read_dir(run.path().join("steps")).unwrap().flatten())
            .map(|file| {
                let record: serde_json::Value = serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap();
                record["output"]["source"]["revision"].as_str().unwrap().to_owned()
            })
            .collect()
    };
    assert!(revisions(&state.join("runs")).iter().all(|at| *at == commit));
    assert_eq!(revisions(&parent_state(&state).join("runs")), [parent.as_str(); 3]);
    assert!(!state.join("parent/checkout").exists());

    // A check that cannot read on the parent's code (here one never measured) is run there
    // no more than its bound.
    git(&["commit", "-q", "--allow-empty", "-m", "Unmeasured"]);
    let unmeasured = git(&["rev-parse", "HEAD"]);
    git(&[
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Wake more\n\nChange: performance\nMeasure: wakeups up",
    ]);
    let next = git(&["rev-parse", "HEAD"]);
    nix.by_commit.borrow_mut().as_mut().unwrap().extend([
        (unmeasured.clone(), vec![measuring("broken", &["exit 1"])]),
        (next.clone(), vec![measuring("more", &[&reads("20")])]),
    ]);
    admitted(&next);
    at_head();
    let mut runs = 0;
    while !parent_readings(&nix, &options).is_empty() {
        runs += 1;
        assert!(runs <= PARENT_RUNS, "ran past its bound");
    }
    assert_eq!(runs, PARENT_RUNS);
    let verdict = crate::claims::newest(&state, &next).unwrap().verdicts[0].clone();
    assert_eq!(verdict.bearing, Bearing::Unobserved, "{verdict:?}");
}

/// How the readings decide a measure's claim: the way it moved against the way claimed, a
/// spread they overlap in, inputs the commit did not change, a check that sends no reading,
/// and a fix proven by a measure rather than a test. A step at no commit, or with changes
/// not committed, reads a commit's inputs when its key is one a clean step at that commit
/// had. The records are scripted, as a check writes them.
#[test]
fn a_measures_claim_is_judged_by_the_readings_on_either_side() {
    use crate::claims::{Bearing, judge};
    let repo = tempfile::tempdir().unwrap();
    let state = repo.path().join(".provable");
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(repo.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    // A commit with this message, admitted.
    let commit = |message: &str| {
        git(&["commit", "-q", "--allow-empty", "-m", message]);
        let id = git(&["rev-parse", "HEAD"]);
        let admitted = state.join("admissions/main").join(&id);
        fs::create_dir_all(&admitted).unwrap();
        fs::write(admitted.join("run.json"), r#"{"admitted":true,"requirements":[]}"#).unwrap();
        id
    };
    // Steps of `check` under `key`, at `at` (none: no commit) and dirty or not, each reading
    // these values of `wakeups`.
    let mut n = 0;
    let mut steps = |check: &str, key: &str, at: Option<&str>, dirty: bool, values: &[f64]| {
        for value in values {
            n += 1;
            let run = state.join("runs").join(format!("run{n:03}"));
            fs::create_dir_all(run.join("steps")).unwrap();
            fs::create_dir_all(run.join("events")).unwrap();
            let source = match at {
                Some(at) => format!(r#"{{"revision":"{at}","dirty":{dirty}}}"#),
                None => "null".into(),
            };
            fs::write(
                run.join("steps").join(format!("01_{check}.json")),
                format!(r#"{{"step":"{check}","key":"{key}","state":"Failed","output":{{"source":{source}}}}}"#),
            )
            .unwrap();
            let reading = match check {
                "silent" => String::new(),
                _ => format!(r#"{{"by":"command","event":{{"kind":"measure","name":"wakeups","value":{value}}}}}"#),
            };
            fs::write(run.join("events").join(format!("{check}.jsonl")), reading).unwrap();
        }
    };
    let said = |commit: &str| {
        let verdict = judge(&state, repo.path(), "main", commit).unwrap().verdicts[0].clone();
        (verdict.bearing, verdict.said)
    };

    let start = commit("Start");
    steps("idle", "k1", Some(&start), false, &[10.0, 11.0]);
    // A reading at no commit and one with changes, under the parent's key: they count.
    steps("idle", "k1", None, false, &[12.0]);
    steps("idle", "k1", Some(&start), true, &[10.5]);
    // Claimed down, and it went up.
    let worse = commit("Slower\n\nChange: performance\nMeasure: idle.wakeups down");
    steps("idle", "k2", Some(&worse), false, &[14.0, 15.0, 16.0]);
    // A dirty step under a key no clean step at the commit had: not the commit's.
    steps("idle", "k9", Some(&worse), true, &[1.0]);
    assert_eq!(
        said(&worse),
        (
            Bearing::NotBorneOut,
            // Medians 10.75 and 15; nearest 12 to 14, farthest 10 to 16.
            "idle.wakeups 10–12 (4) at the parent, 14–16 (3) here: up by about 40% (17–60%), not down".into()
        )
    );
    // Overlapping the parent's spread.
    let same = commit("Tune\n\nChange: performance\nMeasure: wakeups lower");
    steps("idle", "k3", Some(&same), false, &[13.0, 14.5, 15.0]);
    assert_eq!(said(&same).0, Bearing::NotBorneOut);
    assert!(
        said(&same).1.ends_with("within the parent's spread"),
        "{:?}",
        said(&same)
    );
    // Inputs the commit did not change: the check's key is the parent's.
    let unchanged = commit("Docs\n\nChange: performance\nMeasure: idle");
    steps("idle", "k3", Some(&unchanged), false, &[13.0, 14.0, 15.0]);
    assert_eq!(said(&unchanged).0, Bearing::NotBorneOut);
    assert!(
        said(&unchanged)
            .1
            .ends_with("so the commit changed nothing it measures")
    );
    // A fix proven by a measure, no way claimed: it moved, so it is borne out.
    let fix = commit("Mend\n\nChange: fix\nMeasure: wakeups");
    steps("idle", "k4", Some(&fix), false, &[6.0, 6.5, 7.0]);
    assert_eq!(
        said(&fix),
        (
            Bearing::BorneOut,
            // Medians 14 and 6.5; nearest 13 to 7, farthest 15 to 6.
            "idle.wakeups 13–15 (6) at the parent, 6–7 (3) here: down by about 54% (46–60%)".into()
        )
    );
    // A check that ran and sent no reading: unobserved, saying how it would be read.
    commit("Quiet");
    let unread = commit("Quieter\n\nChange: performance\nMeasure: silent");
    steps("silent", "k5", Some(&unread), false, &[0.0]);
    let (bearing, why) = said(&unread);
    assert_eq!(bearing, Bearing::Unobserved);
    assert!(
        why.starts_with("silent sent no reading: a check sends each number"),
        "{why}"
    );
    // A performance claim that names no measure.
    let vague = commit("Faster\n\nChange: performance");
    assert_eq!(
        said(&vague),
        (Bearing::Unobserved, "it names no measure (Measure:)".into())
    );
}

/// Real Nix and real pytest: a project whose fixes say which test states them is admitted,
/// and each fix's test, as the fix has it, is run against the parent's code (red). The
/// project declares its suite with `provable.lib.pytest` and which files are tests
/// (`testFiles`), and writes nothing for provable in it: provable's pytest plugin sends each
/// test's end and runs only the tests it is told to, so red runs only the named test. A fix whose test fails on the
/// parent's code is borne out; one whose test passes there too is not; one whose test needs
/// what the fix added is unobserved, and says how the test could show red.
#[test]
fn real_nix_a_pytest_fixs_test_is_run_against_the_parents_code() {
    use crate::admit::{AdmitOptions, Step, admit};
    use crate::claims::{Bearing, Judgement};
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let system = NixCli.system().unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; }};
    in {{
      provable.checks.{system:?} = plib.pytest {{
        inherit pkgs;
        python = pkgs.python3.withPackages (p: [ p.pytest ]);
        src = ./project;
        testFiles = [ "project/tests/**" ];
        args = [ "-q" ];
      }};
      provable.targets.main.checks.{system:?} = [ "tests" ];
    }};
}}
"#,
            helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
                .join("../../nix")
                .canonicalize()
                .unwrap()
                .display()
        ),
    )
    .unwrap();
    let code = project.path().join("project");
    fs::create_dir_all(code.join("tests")).unwrap();
    let write = |file: &str, text: &str| fs::write(code.join(file), text).unwrap();
    // A bug: the absolute value of a negative number is itself.
    write("calc.py", "def absolute(x):\n    return x\n");
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n",
    );
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(project.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    run_in(
        project.path(),
        "nix",
        &[
            "flake",
            "lock",
            "--override-input",
            "nixpkgs",
            &format!("path:{nixpkgs}"),
        ],
    );
    let options = AdmitOptions {
        flake: project.path().into(),
        state: state.path().into(),
        target: "main".into(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        binary_cache: Default::default(),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        of: Default::default(),
    };
    // Commit what is written with `message`, admit it, and return what its claims came to.
    let admitted = |message: &str| -> Option<Judgement> {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", message]);
        let mut judged = None;
        let ended = admit(&NixCli, &options, &mut |step| {
            if let Step::Gated(report) = step {
                judged = report.claims.clone().map(|claims| claims.unwrap());
            }
        })
        .unwrap();
        assert_eq!(ended, crate::admit::Ended::Admitted, "{message}");
        judged
    };
    let fix = |judged: Option<Judgement>| {
        let verdict = judged.unwrap().verdicts.into_iter().find(|v| v.kind == "fix").unwrap();
        (verdict.bearing, verdict.said)
    };
    assert!(admitted("Start").is_none());

    // The fix, with a test that fails on the code before it: red, then green, and only the
    // named test ran against the parent's code.
    write("calc.py", "def absolute(x):\n    return -x if x < 0 else x\n");
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n\n\ndef test_negative():\n    assert absolute(-3) == 3\n",
    );
    let (bearing, said) = fix(admitted(
        "Mend negatives\n\nChange: fix\nRule: an absolute value is never negative\nTest: test_negative",
    ));
    assert_eq!(bearing, Bearing::BorneOut, "{said}");
    assert!(
        said.contains("test_negative failed against the parent's code"),
        "{said}"
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).unwrap();
    assert_eq!(red.taken, ["project/tests/test_calc.py"]);
    let run = state
        .path()
        .join("red")
        .join(&head)
        .join("state/runs")
        .join(red.run.unwrap());
    let step: serde_json::Value = serde_json::from_slice(&fs::read(run.join("steps/01_tests.json")).unwrap()).unwrap();
    assert_eq!(
        step["output"]["selected"],
        serde_json::json!(["tests/test_calc.py::test_negative"])
    );

    // A fix whose test passes on the code before it too does not show what was broken.
    write(
        "calc.py",
        "def absolute(x):\n    return -x if x < 0 else x\n\n\ndef double(x):\n    return 2 * x\n",
    );
    write(
        "tests/test_calc.py",
        "from calc import absolute\n\n\ndef test_positive():\n    assert absolute(3) == 3\n\n\ndef test_negative():\n    assert absolute(-3) == 3\n\n\ndef test_zero():\n    assert absolute(0) == 0\n",
    );
    let (bearing, said) = fix(admitted("Zero\n\nChange: fix\nTest: test_zero"));
    assert_eq!(bearing, Bearing::NotBorneOut, "{said}");
    assert!(said.contains("passes against the parent's code too"), "{said}");

    // A fix whose test calls what the fix adds cannot run against the code before it:
    // unobserved, saying how a test could show red.
    write(
        "calc.py",
        "def absolute(x):\n    return -x if x < 0 else x\n\n\ndef double(x):\n    return 2 * x\n\n\ndef halve(x):\n    return x / 2\n",
    );
    write(
        "tests/test_halve.py",
        "from calc import halve\n\n\ndef test_halves():\n    assert halve(4) == 2\n",
    );
    let (bearing, said) = fix(admitted("Halve\n\nChange: fix\nTest: test_halves"));
    assert_eq!(bearing, Bearing::Unobserved, "{said}");
    assert!(said.contains("needs what the fix added"), "{said}");
}

/// A Rust file's test modules are told from its code, whatever the code holds that looks
/// like a brace or an attribute: in a comment, a string (raw or not), a character, a byte,
/// a lifetime, a nested module, a module that is `pub` or not under test.
#[test]
fn a_rust_files_test_modules_are_told_from_its_code() {
    use crate::inline_tests::{splice, test_modules};
    let code = r##"//! A crate. #[cfg(test)] mod no { }
use std::fmt;

/* a } brace /* nested { */ in a comment */
pub fn brace() -> &'static str {
    let _ = '{';
    let _ = b'}';
    let _ = b'\'';
    let _ = '\'';
    let _ = '\u{7D}';
    let _: &[u8] = b"}";
    let _ = r#"} "and" a quote"#;
    "{"
}

pub(crate) mod inner {
    #[cfg(test)]
    mod nested_tests {
        #[test]
        fn not_top_level() {}
    }
    pub fn f<'a>(x: &'a str) -> &'a str { x }
}

#[cfg(not(test))]
mod production {}

mod plain { fn g() {} }
"##;
    let tests = "#[cfg(test)]\n#[allow(unused)]\nmod tests {\n    use super::*;\n    #[test]\n    fn brace_is_open() {\n        assert_eq!(brace(), \"{\");\n        let _ = '}';\n    }\n}\n";
    let more = "#[allow(dead_code)]\n#[cfg(test)]\npub(crate) mod more_tests {\n    #[test]\n    fn one() { let _ = r\"}\"; }\n}";
    let file = format!("{code}\n{tests}\n{more}\n");
    let found = test_modules(&file);
    assert_eq!(
        found.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["tests", "more_tests"],
        "{found:?}"
    );
    assert_eq!(&file[found[0].span.clone()], tests.trim_end());
    assert_eq!(&file[found[1].span.clone()], more);

    // The parent's code with the commit's tests: the code the fix changed is the parent's,
    // a test module it changed is its own, one it added is put at the end, one it removed
    // goes.
    let fixed = code.replace("\"{\"\n}", "\"{\" // mended\n}");
    let changed_tests = tests.replace("brace_is_open", "brace_still_open");
    let added = "#[cfg(test)]\nmod added {\n    #[test]\n    fn new() {}\n}";
    let parent = format!("{code}\n{tests}\n{more}\n");
    let commit = format!("{fixed}\n{changed_tests}\n{added}\n");
    let spliced = splice(&parent, &commit).unwrap();
    assert_eq!(spliced, format!("{code}\n{changed_tests}\n\n\n{added}\n"));
    assert!(!spliced.contains("mended") && !spliced.contains("more_tests"));
    // Tests unchanged, or none on either side: nothing to take.
    assert_eq!(splice(&parent, &format!("{fixed}\n{tests}\n{more}\n")), None);
    assert_eq!(splice(code, &fixed), None);
}

/// Whatever the code and the tests, the parent's file with the commit's test modules is the
/// parent's code and the commit's tests.
#[test]
fn a_splice_is_the_parents_code_and_the_commits_tests() {
    use proptest::prelude::*;
    let pieces = [
        "fn a() {}",
        "pub fn b<'a>(x: &'a str) -> &'a str { x }",
        "const C: char = '}';",
        "const D: &str = \"{ #[cfg(test)] mod e {\";",
        "const R: &str = r#\"}\"#;",
        "// } a comment {",
        "/* #[cfg(test)] mod f { */",
        "mod g { #[cfg(test)] mod h { fn i() {} } }",
        "#[cfg(not(test))]\nmod j {}",
        "impl std::fmt::Debug for K { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, \"{{}}\") } }",
    ];
    let module = |name: &str, body: &str| format!("#[cfg(test)]\nmod {name} {{\n    {body}\n}}");
    let bodies = [
        "#[test] fn t() {}",
        "fn u() { let _ = '{'; }",
        "use super::*; #[test] fn v() { assert!(true) }",
    ];
    let code = prop::collection::vec(0..pieces.len(), 0..6)
        .prop_map(move |chosen| chosen.iter().map(|i| pieces[*i]).collect::<Vec<_>>().join("\n"));
    let tests = (0..bodies.len()).prop_map(move |i| module("tests", bodies[i]));
    let inputs = (code.clone(), code, tests.clone(), tests);
    crate::properties::holds(&inputs, |(parent_code, commit_code, parent_tests, commit_tests)| {
        let parent = format!("{parent_code}\n{parent_tests}\n");
        let commit = format!("{commit_code}\n{commit_tests}\n");
        let expected = (parent_tests != commit_tests).then(|| format!("{parent_code}\n{commit_tests}\n"));
        prop_assert_eq!(crate::inline_tests::splice(&parent, &commit), expected);
        Ok(())
    });
}

/// Real Nix: a Rust crate declared with `lib.cargo` whose tests are written beside their
/// code (`#[cfg(test)] mod tests` in `src/lib.rs`), and which declares no `testFiles`. A
/// fix's test is run against the parent's code all the same: the parent's file with the
/// commit's test module in it. Red, then green.
#[test]
fn real_nix_a_fixs_test_written_beside_its_code_is_run_against_the_parents_code() {
    use crate::admit::{AdmitOptions, Step, admit};
    use crate::claims::{Bearing, Judgement};
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let krate = project.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{ inherit pkgs shell; src = ./crate; }};
      provable.targets.main = {{
        checks.{system:?} = [ "tests" ];
        claims = "uncontradicted";
      }};
    }};
}}
"#,
            helpers = helpers.display(),
            crates = crates.display()
        ),
    )
    .unwrap();
    // A bug: half of a number is a third of it. Its test module beside it.
    let lib = |code: &str, tests: &str| {
        fs::write(
            krate.join("src/lib.rs"),
            format!(
                "pub fn halve(x: u32) -> u32 {{\n    {code}\n}}\n\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{tests}}}\n"
            ),
        )
        .unwrap()
    };
    let zero = "\n    #[test]\n    fn zero() {\n        assert_eq!(halve(0), 0);\n    }\n";
    let four = "\n    #[test]\n    fn four() {\n        assert_eq!(halve(4), 2);\n    }\n";
    lib("x / 3", zero);
    let git = |args: &[&str]| {
        let mut with = vec!["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
        with.extend(args);
        run_in(project.path(), "git", &with).trim().to_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    run_in(project.path(), "nix", &["flake", "lock"]);
    let options = AdmitOptions {
        flake: project.path().into(),
        state: state.path().into(),
        target: "main".into(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        binary_cache: Default::default(),
        wait: Default::default(),
        hints: vec![],
        interrupted: Default::default(),
        jobs: 1,
        of: Default::default(),
    };
    let admitted = |message: &str| -> Option<Judgement> {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", message]);
        let mut judged = None;
        let ended = admit(&NixCli, &options, &mut |step| {
            if let Step::Gated(report) = step {
                judged = report.claims.clone().map(|claims| claims.unwrap());
            }
        })
        .unwrap();
        assert_eq!(ended, crate::admit::Ended::Admitted, "{message}");
        judged
    };
    assert!(admitted("Start").is_none());

    // The fix changes the code and adds a test in the same file: only the test is taken
    // into the parent's file, and it fails there.
    lib("x / 2", &format!("{zero}{four}"));
    let judged = admitted("Halve\n\nChange: fix\nRule: half of a number is half of it\nTest: four").unwrap();
    let verdict = judged.verdicts.into_iter().find(|v| v.kind == "fix").unwrap();
    assert_eq!(verdict.bearing, Bearing::BorneOut, "{}", verdict.said);
    assert!(
        verdict.said.contains("four failed against the parent's code"),
        "{}",
        verdict.said
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).unwrap();
    assert_eq!(
        (red.taken.clone(), red.spliced.clone()),
        (vec![], vec!["crate/src/lib.rs".to_owned()])
    );
    // What ran is the parent's code with the commit's tests.
    let ran = git(&["show", &format!("{}:crate/src/lib.rs", red.tree.unwrap())]);
    assert!(ran.contains("x / 3") && ran.contains("fn four()"), "{ran}");

    // The target requires claims no observation contradicts, and red is part of that: a
    // fix whose test passes on the code before it too is refused before it is published.
    let six = "\n    #[test]\n    fn six() {\n        assert_eq!(halve(6), 3);\n    }\n";
    lib("x >> 1", &format!("{zero}{four}{six}"));
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-q",
        "-m",
        "Shift\n\nChange: fix\nRule: halving is a shift\nTest: six",
    ]);
    let mut judged = None;
    let ended = admit(&NixCli, &options, &mut |step| {
        if let Step::Gated(report) = step {
            judged = Some(report.admission.requirements.clone());
        }
    })
    .unwrap();
    assert_eq!(ended, crate::admit::Ended::Refused);
    let requirements = judged.unwrap();
    let claims = requirements.iter().find(|r| r.kind == "claims").unwrap();
    assert!(!claims.met, "{claims:?}");
    assert!(
        claims.why.as_deref().unwrap_or_default()
            == "fix: green: six passed; red: it passes against the parent's code too, so it does not show what was broken",
        "{claims:?}"
    );

    // The target now requires the check on another system too, whose part no machine has
    // made: the gate that looks before red does not wait for it, so it does not admit.
    // Red runs all the same, from this system's part, which is met: the commit's test ran
    // here, and against the parent's code.
    let other = match system.as_str() {
        "x86_64-linux" => "aarch64-darwin",
        _ => "x86_64-linux",
    };
    let flake_file = project.path().join("flake.nix");
    let declared = fs::read_to_string(&flake_file).unwrap();
    let both = declared
        .replace(
            "      provable.targets.main = {",
            &format!(
                "      provable.checks.{other:?} = plib.cargo {{\n        pkgs = nixpkgs.legacyPackages.{other:?};\n        shell = nixpkgs.legacyPackages.{other:?}.mkShell {{ }};\n        src = ./crate;\n      }};\n      provable.targets.main = {{"
            ),
        )
        .replace(
            "        claims = \"uncontradicted\";",
            &format!("        checks.{other:?} = [ \"tests\" ];\n        claims = \"uncontradicted\";"),
        );
    assert_ne!(both, declared);
    fs::write(&flake_file, both).unwrap();
    let eight = "\n    #[test]\n    fn eight() {\n        assert_eq!(halve(8), 4);\n    }\n";
    lib("x / 2", &format!("{zero}{four}{six}{eight}"));
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-q",
        "-m",
        "Divide\n\nChange: fix\nRule: halving is a division\nTest: eight",
    ]);
    let mut unmet = vec![];
    let ended = admit(&NixCli, &options, &mut |step| {
        if let Step::Gated(report) = step {
            unmet = report
                .admission
                .requirements
                .iter()
                .filter(|r| !r.met)
                .map(|r| (r.kind, r.system.clone()))
                .collect();
        }
    })
    .unwrap();
    // Refused for the other system's part alone.
    assert_eq!(ended, crate::admit::Ended::Refused);
    assert!(
        !unmet.is_empty() && unmet.iter().all(|(kind, on)| *kind == "check" && on == other),
        "{unmet:?}"
    );
    let head = git(&["rev-parse", "HEAD"]);
    let red = crate::red::newest(state.path(), &head).expect("red ran though the first gate did not admit");
    assert_eq!(red.spliced, ["crate/src/lib.rs"]);
    let [ran] = &red.tests[..] else {
        panic!("{:?}", red.tests)
    };
    assert_eq!(
        (ran.test.as_str(), ran.outcome.as_deref()),
        ("eight", Some("passed")),
        "{}",
        red.said
    );
}
