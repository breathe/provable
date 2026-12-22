//! Declared authorities (docs/design.md, Declared authorities): the keys a configuration's
//! trust rests on, declared once in its flake (`provable.authorities.<name>`: the machine
//! that holds it, its algorithm, whether it asks for its holder's presence), made on the
//! machine that holds them, and their public keys committed beside the flake in
//! `authorities.lock`, from which every pin is read.
//!
//! A key that is new in the lock, or replaced, is a trust decision: it stands only once a
//! key the lock already trusted (one that asks for its holder's presence) signed for it, an
//! endorsement, which the gate checks against the parent's lock (`authorities` of a target).
//! The first lock is the one step a person takes by hand: what it holds is trusted as
//! committed. A key held here that no longer matches the lock is said, never re-pinned.

use crate::nix::Nix;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The lock's file, at the flake's root.
pub const LOCK: &str = "authorities.lock";

/// One authority as the flake declares it (`provable.authorities.<name>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declared {
    /// The machine that holds it, by the name `provable authority sync --machine` is given.
    pub holder: String,
    /// `mldsa65` (what the hardware holds and the trust model signs with), or none for the
    /// hardware's first kind.
    #[serde(default)]
    pub algorithm: Option<String>,
    /// It asks for its holder's presence at each signature.
    #[serde(default)]
    pub presence: bool,
}

/// One authority as the lock has it: as declared, with its public key, and what endorsed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locked {
    pub holder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    #[serde(default)]
    pub presence: bool,
    /// Its public key line, as the helper prints it (`mldsa65 <base64>`).
    pub public: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endorsement: Option<Endorsement>,
}

impl Locked {
    /// What an endorsement signs: every field but the endorsement, each on a line.
    pub fn statement(&self, name: &str) -> Vec<u8> {
        format!(
            "provable-authority-endorsement-v1\n{name}\n{}\n{}\n{}\n{}\n",
            self.holder,
            self.algorithm.as_deref().unwrap_or("-"),
            self.presence,
            self.public
        )
        .into_bytes()
    }

    /// Whether `other` is the same key, declared the same: what an endorsement covers.
    fn same(&self, other: &Locked) -> bool {
        (&self.holder, &self.algorithm, self.presence, &self.public)
            == (&other.holder, &other.algorithm, other.presence, &other.public)
    }
}

/// A key the lock trusted, signing that another is what its entry says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endorsement {
    /// The endorsing authority, by its name in the lock.
    pub by: String,
    /// Its signature over the entry's statement, in base64.
    pub signature: String,
}

/// `authorities.lock`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub version: u32,
    pub authorities: BTreeMap<String, Locked>,
}

impl Lock {
    /// The lock in `flake`'s folder; an empty one when there is none.
    pub fn read(flake: &Path) -> Result<Lock, String> {
        let file = flake.join(LOCK);
        match fs::read(&file) {
            Ok(bytes) => Lock::parse(&bytes).map_err(|e| format!("{}: {e}", file.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Lock {
                version: 1,
                ..Lock::default()
            }),
            Err(error) => Err(format!("{}: {error}", file.display())),
        }
    }

    pub fn parse(bytes: &[u8]) -> Result<Lock, String> {
        let lock: Lock = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        match lock.version {
            1 => Ok(lock),
            other => Err(format!("a lock of version {other}; this provable reads version 1")),
        }
    }

    /// Write it to `flake`'s folder, keys sorted, so the same lock is the same bytes.
    pub fn write(&self, flake: &Path) -> Result<(), String> {
        let file = flake.join(LOCK);
        let text = serde_json::to_string_pretty(self).expect("plain data") + "\n";
        fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The keys it trusts to endorse another: each that asks for its holder's presence.
    fn endorsers(&self) -> BTreeMap<&str, &Locked> {
        self.authorities
            .iter()
            .filter(|(_, locked)| locked.presence && locked.algorithm.as_deref() == Some(crate::root::ALGORITHM))
            .map(|(name, locked)| (name.as_str(), locked))
            .collect()
    }
}

/// What `sync` did for one authority held here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Synced {
    pub authority: String,
    /// `made` (a new key), `adopted` (one already here, now in the lock), `unchanged`, or
    /// `differs` (here is not what the lock has: said, never re-pinned).
    pub what: String,
    pub public: String,
}

/// For each authority `declared` that `machine` holds: make its key, where the machine's
/// `routes` say it is kept, when there is none; and put its public key in the lock, unless
/// the lock already has another for it, which is said and left. The lock is written when it
/// changed. An authority the routes do not name is an error: the routes say where its key is
/// kept, and nothing is made where nothing says.
pub fn sync(
    flake: &Path,
    declared: &BTreeMap<String, Declared>,
    machine: &str,
    routes: &provable_trust::Routes,
) -> Result<Vec<Synced>, String> {
    sync_with(flake, declared, machine, routes, true)
}

/// As [`sync`], and the lock is left as it is: the keys held here are made where they are
/// missing, and each is said (`made`, `unchanged`, `differs`, or `unlocked`: here, and not
/// in the lock). What an activation runs unattended: making a key is this machine's;
/// putting it in the lock is a commit someone endorses.
pub fn make_keys(
    flake: &Path,
    declared: &BTreeMap<String, Declared>,
    machine: &str,
    routes: &provable_trust::Routes,
) -> Result<Vec<Synced>, String> {
    sync_with(flake, declared, machine, routes, false)
}

fn sync_with(
    flake: &Path,
    declared: &BTreeMap<String, Declared>,
    machine: &str,
    routes: &provable_trust::Routes,
    write: bool,
) -> Result<Vec<Synced>, String> {
    let mut lock = Lock::read(flake)?;
    let helper = routes
        .helper
        .clone()
        .map(|program| provable_trust::hardware::Helper { program });
    let mut synced = vec![];
    for (name, wanted) in declared.iter().filter(|(_, d)| d.holder == machine) {
        let route = routes.route(name).ok_or_else(|| {
            format!(
                "{name} is held here, and this machine's routes name no route for it: declare where its key is kept"
            )
        })?;
        if route.form != provable_trust::Form::Hardware {
            return Err(format!(
                "{name} is {:?} in this machine's routes: a declared key is one the hardware holds",
                route.form
            ));
        }
        let helper = helper
            .as_ref()
            .ok_or("this machine's routes name no helper, which makes a hardware key")?;
        let made = !route.source.exists();
        if made {
            let (handle, _) = match (&wanted.algorithm, wanted.presence) {
                (Some(algorithm), true) => helper.make_key_asking(algorithm)?,
                (Some(algorithm), false) => helper.make_key_of(algorithm)?,
                (None, false) => helper.make_key()?,
                (None, true) => {
                    return Err(format!(
                        "{name}: a key that asks for its holder is of an algorithm (mldsa65)"
                    ));
                }
            };
            provable_trust::hardware::keep(&route.source, handle.as_bytes())?;
        }
        if provable_trust::hardware::asks_presence(&route.source) != wanted.presence {
            return Err(format!(
                "{name}: the key at {} {} for its holder, and the declaration says it {}",
                route.source.display(),
                if wanted.presence { "does not ask" } else { "asks" },
                if wanted.presence { "does" } else { "does not" }
            ));
        }
        let public = helper.public(&route.source)?;
        let here = Locked {
            holder: wanted.holder.clone(),
            algorithm: wanted.algorithm.clone(),
            presence: wanted.presence,
            public: public.clone(),
            endorsement: None,
        };
        let what = match lock.authorities.get(name) {
            Some(locked) if locked.same(&here) => "unchanged",
            Some(_) => "differs",
            None if !write => match made {
                true => "made",
                false => "unlocked",
            },
            None => {
                lock.authorities.insert(name.clone(), here);
                if made { "made" } else { "adopted" }
            }
        };
        synced.push(Synced {
            authority: name.clone(),
            what: what.into(),
            public,
        });
    }
    if write && synced.iter().any(|s| s.what == "made" || s.what == "adopted") {
        lock.write(flake)?;
    }
    Ok(synced)
}

/// Endorse `name`'s entry in the lock with the key of the authority `by`, which the lock
/// trusts to endorse, as this machine's `routes` have it: the prompt names what is endorsed.
pub fn endorse(flake: &Path, name: &str, by: &str, routes: Option<&str>) -> Result<(), String> {
    let mut lock = Lock::read(flake)?;
    let entry = lock
        .authorities
        .get(name)
        .ok_or_else(|| format!("{LOCK} has no {name}"))?
        .clone();
    let endorser = lock
        .endorsers()
        .get(by)
        .map(|locked| locked.public.clone())
        .ok_or_else(|| format!("{by} may not endorse: the lock trusts to endorse only its keys that ask for their holder (mldsa65, presence)"))?;
    // The system writes it as "<program> is trying to <this>". It names the key and not its
    // bytes, which nobody can check there; the signature is over all of them.
    let reason = format!(
        "approve the key {name}, held by the machine {}: what it signs will be trusted",
        entry.holder
    );
    let signed = crate::root::sign(by, routes, &entry.statement(name), &reason)?;
    if format!("{} {}", signed.algorithm, signed.public) != endorser {
        return Err(format!(
            "the key of {by} on this machine is not the one {LOCK} has for it"
        ));
    }
    lock.authorities.get_mut(name).expect("read").endorsement = Some(Endorsement {
        by: by.to_owned(),
        signature: signed.signature,
    });
    lock.write(flake)
}

/// Whether `commit`'s lock may stand on `parent`'s: each entry new or replaced since the
/// parent is endorsed by a key the parent's lock trusted to endorse. The first lock (the
/// parent has none, or none it trusts) stands as committed: the one step a person takes by
/// hand. None when it may; why not, otherwise. Removing an entry needs nothing.
pub fn judge(parent: &Lock, commit: &Lock) -> Result<Option<String>, String> {
    // The locks are read here; what they come to is judged where nothing can run, given
    // the one thing that needs a key's arithmetic: whether a signature verifies.
    let endorsers: Vec<(&str, &str)> = parent
        .endorsers()
        .into_iter()
        .map(|(name, locked)| (name, locked.public.split_whitespace().last().unwrap_or_default()))
        .collect();
    let authorities: Vec<provable_judgement::LockedAuthority> = commit
        .authorities
        .iter()
        .map(|(name, locked)| provable_judgement::LockedAuthority {
            name,
            as_parent: parent.authorities.get(name).is_some_and(|before| before.same(locked)),
            statement: locked.statement(name),
            endorsement: locked
                .endorsement
                .as_ref()
                .map(|endorsement| (endorsement.by.as_str(), endorsement.signature.as_str())),
        })
        .collect();
    provable_judgement::endorsed(&authorities, &endorsers, &crate::shared::verifies)
}

/// The keys held on this machine (each the lock names and this machine's `routes` have)
/// that are not what the lock has: missing, or another key. Each a line for a person.
pub fn drift(lock: &Lock, routes: &provable_trust::Routes) -> Vec<String> {
    let helper = routes
        .helper
        .clone()
        .map(|program| provable_trust::hardware::Helper { program });
    let mut said = vec![];
    for (name, locked) in &lock.authorities {
        let Some(route) = routes.route(name) else { continue };
        if !route.source.exists() {
            said.push(format!(
                "{name}'s key, which {LOCK} has, is not here ({})",
                route.source.display()
            ));
            continue;
        }
        let Some(helper) = &helper else { continue };
        match helper.public(&route.source) {
            Ok(public) if public == locked.public => {}
            Ok(_) => said.push(format!(
                "{name}'s key here ({}) is not the one {LOCK} has: it is not re-pinned by itself",
                route.source.display()
            )),
            Err(why) => said.push(format!("{name}'s key here could not be read: {why}")),
        }
    }
    said
}

/// What the flake at `reference` declares (`provable.authorities`).
pub fn declared(nix: &dyn Nix, reference: &str) -> Result<BTreeMap<String, Declared>, String> {
    nix.authorities(reference)
}
