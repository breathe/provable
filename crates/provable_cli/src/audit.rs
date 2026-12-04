//! `provable authority audit`: what this machine can act as, set beside what the flake asks
//! for and what the records say was used. It reports and changes nothing.
//!
//! Three lists. The machine's authorities: each route with its chain, its form, whether what
//! it keeps is there, the algorithm it signs with where that can be told, what in the flake
//! names it, and when a step of this state folder last used it. The flake's pinned keys: each
//! key a channel must be signed by and each key a build must be signed by, with its
//! algorithm and the authority of this machine that holds it, if one does. And what is
//! ambient: variables in this environment through which a tool would find credentials no
//! route names. Under them, the findings: each line something to act on.

use provable_trust::algorithms::{Surface, migration, standing};
use provable_trust::{FAMILIES, Form, Routes};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// What a flake asks of a machine's authorities and pins of its keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Declared {
    /// Each authority the flake names, with what names it and the algorithm that use signs
    /// with, when the use says (a Nix signing key is Ed25519; a credential signs nothing).
    pub authorities: Vec<Use>,
    /// Each key the flake pins, with the list it is in.
    pub keys: Vec<(String, String)>,
    /// Each list of keys that is there to pin a channel's signer and pins none: a channel
    /// published unsigned.
    pub unpinned: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub authority: String,
    /// What in the flake names it, for example `provable.binaryCache.signAuthority`.
    pub by: String,
    /// The algorithm that use signs with, when the use itself says.
    pub algorithm: Option<String>,
}

/// One authority of this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Authority {
    pub name: String,
    pub domain: Option<String>,
    /// Root first, itself last; empty when the chain is broken.
    pub chain: Vec<String>,
    pub form: String,
    pub source: PathBuf,
    /// Why it cannot be had, when it cannot.
    pub refusal: Option<String>,
    /// What it signs with: a hardware key's own type, or what its use in the flake says.
    pub algorithm: Option<String>,
    /// For a hardware key, its public key.
    pub public_key: Option<String>,
    /// What in the flake names it.
    pub named_by: Vec<String>,
    /// When a step of the state folder last used it, and that step's record.
    pub last_used: Option<(String, String)>,
}

/// One key the flake pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Key {
    /// The list it is in.
    pub list: String,
    pub key: String,
    pub algorithm: String,
    /// Where the algorithm stands against a quantum computer: `post-quantum`,
    /// `quantum-vulnerable` or `unknown`.
    pub standing: String,
    /// The authority of this machine that holds it.
    pub held_by: Option<String>,
}

/// A variable of this environment that a family of tools reads credentials through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ambient {
    pub family: String,
    pub variable: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Audit {
    pub authorities: Vec<Authority>,
    pub keys: Vec<Key>,
    pub ambient: Vec<Ambient>,
    /// What to act on, one line each.
    pub findings: Vec<String>,
    /// Those of the findings that are a mechanism still in use which has a replacement that
    /// is built: a key in a file, or pinned keys with a step of their migration left to
    /// take. None of these is what refusal waits for: see `--check`.
    pub replaceable: Vec<String>,
}

/// The algorithm of a pinned key, from how it is written: an SSH public key line says its
/// type first; a Nix public key (`name:base64`) is Ed25519.
pub fn algorithm_of(key: &str) -> String {
    let first = key.split_whitespace().next().unwrap_or_default();
    if key.split_whitespace().count() >= 2 {
        first.to_owned()
    } else if first.contains(':') {
        "ed25519 (a Nix signing key)".to_owned()
    } else {
        "unknown".to_owned()
    }
}

/// An SSH public key line without its comment, or the key as it is.
fn bare(key: &str) -> String {
    key.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// When each authority was last used by a step recorded under `state`, and by which step:
/// a step's `trust` lines name the chain, the authority last.
pub fn last_uses(state: &Path) -> BTreeMap<String, (String, String)> {
    let mut uses: BTreeMap<String, (String, String)> = BTreeMap::new();
    let Ok(runs) = fs::read_dir(state.join("runs")) else {
        return uses;
    };
    for run in runs.flatten() {
        let Ok(steps) = fs::read_dir(run.path().join("steps")) else {
            continue;
        };
        for step in steps.flatten() {
            let Ok(bytes) = fs::read(step.path()) else { continue };
            let Ok(record) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            let ended = record["ended"].as_str().unwrap_or_default().to_owned();
            let named = format!(
                "runs/{}/steps/{}",
                run.file_name().to_string_lossy(),
                step.file_name().to_string_lossy()
            );
            for line in record["trust"].as_array().into_iter().flatten() {
                // `<domain>: <root> > … > <authority> (<kept> <source>)`
                let Some(line) = line.as_str() else { continue };
                let chain = line.split(" (").next().unwrap_or_default();
                let chain = chain.split_once(": ").map_or(chain, |(_, chain)| chain);
                let Some(authority) = chain.split(" > ").last() else {
                    continue;
                };
                let newer = uses.get(authority).is_none_or(|(at, _)| *at < ended);
                if newer && !authority.is_empty() {
                    uses.insert(authority.to_owned(), (ended.clone(), named.clone()));
                }
            }
        }
    }
    uses
}

/// The audit of `routes` against what the flake declares. `public` gives a hardware route's
/// SSH public key line (the machine's helper, asked for the key's public half only);
/// `variables` are the names set in the environment; `uses` is [`last_uses`].
pub fn audit(
    routes: &Routes,
    declared: &Declared,
    uses: &BTreeMap<String, (String, String)>,
    variables: &[String],
    public: &dyn Fn(&str) -> Result<String, String>,
) -> Audit {
    let mut findings = vec![];
    let mut replaceable = vec![];
    let mut authorities = vec![];
    for (name, route) in routes.named() {
        let had = routes.check(name);
        let named: Vec<&Use> = declared.authorities.iter().filter(|u| u.authority == *name).collect();
        let (mut algorithm, mut public_key) = (named.iter().find_map(|u| u.algorithm.clone()), None);
        let form = match route.form {
            Form::File => "file",
            Form::Sealed => "sealed",
            Form::Hardware => "hardware",
            Form::Vault => "vault",
        };
        if route.form == Form::Hardware && had.is_ok() {
            match public(name) {
                Ok(line) => {
                    algorithm = Some(algorithm_of(&line));
                    public_key = Some(bare(&line));
                }
                Err(why) => findings.push(format!(
                    "{name}: its hardware key could not be asked for its public key: {why}"
                )),
            }
        }
        if let Err(refusal) = &had {
            findings.push(format!("{name}: {refusal}"));
        }
        if route.form == Form::File {
            let found = format!(
                "{name}: a key in a file ({}); seal it to this machine (provable authority seal) or make it a key the hardware holds (provable authority make-key)",
                route.source.display()
            );
            replaceable.push(found.clone());
            findings.push(found);
        }
        if named.is_empty() {
            findings.push(format!(
                "{name}: nothing this flake declares names it; if no other project on this machine does either, its route and what it keeps can go"
            ));
        }
        authorities.push(Authority {
            name: name.clone(),
            domain: route.domain.clone(),
            chain: had.as_ref().map(|had| had.chain.clone()).unwrap_or_default(),
            form: form.to_owned(),
            source: route.source.clone(),
            refusal: had.as_ref().err().map(ToString::to_string),
            algorithm,
            public_key,
            named_by: named.iter().map(|u| u.by.clone()).collect(),
            last_used: uses.get(name).cloned(),
        });
    }
    for used in &declared.authorities {
        if !routes.named().any(|(name, _)| *name == used.authority) {
            findings.push(format!(
                "{}: {} names it, and this machine has no route for it",
                used.authority, used.by
            ));
        }
    }
    let mut keys = vec![];
    for (list, key) in &declared.keys {
        let held_by = authorities
            .iter()
            .find(|a| a.public_key.as_deref() == Some(bare(key).as_str()))
            .map(|a| a.name.clone());
        keys.push(Key {
            list: list.clone(),
            key: bare(key),
            algorithm: algorithm_of(key),
            standing: standing(&algorithm_of(key)).said().to_owned(),
            held_by,
        });
    }
    // Each list of pinned keys is at some step of its way to post-quantum keys: the next
    // step is a finding until there is none.
    let mut lists: Vec<&String> = keys.iter().map(|key| &key.list).collect();
    lists.dedup();
    // A channel that pins no key has no step of a migration to take: it has a key to get.
    lists.extend(
        declared
            .unpinned
            .iter()
            .filter(|list| !keys.iter().any(|key| key.list == **list)),
    );
    for list in lists {
        // A shared pass is signed by one algorithm, which is post-quantum: its keys have no
        // way to go, and a key of another algorithm among them signs nothing a gate takes.
        if list.ends_with("passKeys") {
            let signs = provable_trust::algorithms::COSIGN;
            for key in keys.iter().filter(|key| key.list == *list && key.algorithm != signs) {
                findings.push(format!(
                    "{list} pins a key of {}: only an {signs} key signs a shared pass, so nothing this one signs is taken; remove it",
                    key.algorithm
                ));
            }
            continue;
        }
        let surface = if list.ends_with("channelKeys") {
            Surface::Channel
        } else {
            Surface::Build
        };
        let algorithms: Vec<String> = keys
            .iter()
            .filter(|key| key.list == *list)
            .map(|key| key.algorithm.clone())
            .collect();
        let step = migration(surface, &algorithms);
        if let Some(next) = step.next(list) {
            // A list that waits on a replacement nobody has built is not one to clear.
            if !matches!(step, provable_trust::algorithms::Migration::Waiting { .. }) {
                replaceable.push(next.clone());
            }
            findings.push(next);
        }
    }
    // A hardware key the flake names as a channel's signer is one of that channel's keys.
    for authority in &authorities {
        let signs = authority
            .named_by
            .iter()
            .any(|by| by.ends_with("channelAuthority") || by.ends_with("channelCosigner"));
        if let (true, Some(public)) = (signs, &authority.public_key)
            && !keys.iter().any(|key| key.key == *public)
        {
            findings.push(format!(
                "{}: the flake names it to sign a channel, and its public key ({public}) is in no channelKeys",
                authority.name
            ));
        }
    }
    // And one it names to sign shared passes is one of the keys a gate takes them from.
    for authority in &authorities {
        let signs = authority.named_by.iter().any(|by| by.ends_with("passAuthority"));
        if let (true, Some(public)) = (signs, &authority.public_key)
            && !keys
                .iter()
                .any(|key| key.list.ends_with("passKeys") && key.key == *public)
        {
            findings.push(format!(
                "{}: the flake names it to sign shared passes, and its public key ({public}) is in no passKeys, so no gate takes what it signs",
                authority.name
            ));
        }
    }
    let mut ambient = vec![];
    for family in FAMILIES {
        for pattern in family.remove {
            for variable in variables {
                let matches = match pattern.strip_suffix('*') {
                    Some(prefix) => variable.starts_with(prefix),
                    None => variable == pattern,
                };
                if matches && !ambient.iter().any(|a: &Ambient| a.variable == *variable) {
                    findings.push(format!(
                        "{variable} is set in this environment ({}): a credential no route names; provable removes it from the tools it starts, and nothing removes it from the others",
                        family.name
                    ));
                    ambient.push(Ambient {
                        family: family.name.to_owned(),
                        variable: variable.clone(),
                    });
                }
            }
        }
    }
    Audit {
        authorities,
        keys,
        ambient,
        findings,
        replaceable,
    }
}

impl std::fmt::Display for Audit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "authorities of this machine: {}", self.authorities.len())?;
        for a in &self.authorities {
            let none = || "-".to_owned();
            writeln!(
                f,
                "  {}  {}  {}  {}",
                a.name,
                a.form,
                a.algorithm.clone().unwrap_or_else(|| "no algorithm known".into()),
                a.domain
                    .as_ref()
                    .map(|d| format!("{d}: {}", a.chain.join(" > ")))
                    .unwrap_or_else(|| a.chain.join(" > "))
            )?;
            writeln!(
                f,
                "      named by: {}",
                if a.named_by.is_empty() {
                    none()
                } else {
                    a.named_by.join(", ")
                }
            )?;
            writeln!(
                f,
                "      last used: {}",
                a.last_used
                    .as_ref()
                    .map(|(at, step)| format!("{at} ({step})"))
                    .unwrap_or_else(|| "by no step recorded here".into())
            )?;
        }
        writeln!(f, "keys the flake pins: {}", self.keys.len())?;
        for key in &self.keys {
            writeln!(
                f,
                "  {}  {} ({})  {}",
                key.list,
                key.algorithm,
                key.standing,
                key.held_by
                    .as_ref()
                    .map(|by| format!("held here as {by}"))
                    .unwrap_or_else(|| if key.key.contains(' ') {
                        "held by no hardware key of this machine".into()
                    } else {
                        "not looked for here: a sealed key is not opened to compare".into()
                    })
            )?;
        }
        writeln!(f, "findings: {}", self.findings.len())?;
        for finding in &self.findings {
            writeln!(f, "  {finding}")?;
        }
        writeln!(
            f,
            "replaceable and still in use: {}{}",
            self.replaceable.len(),
            if self.replaceable.is_empty() {
                " (nothing here would be refused were refusal turned on)"
            } else {
                " (each is among the findings above)"
            }
        )?;
        Ok(())
    }
}
