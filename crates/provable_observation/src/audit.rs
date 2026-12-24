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

use provable_steps::runs::{self, Unread};
use provable_trust::algorithms::{Surface, bare, migration, standing};
use provable_trust::{FAMILIES, Form, Had, Refusal, Route, Routes};
use serde::Serialize;
use std::collections::BTreeMap;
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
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

/// When each authority was last used by a step recorded under `state`, and by which step:
/// a step's `trust` lines name the chain, the authority last. And what could not be read,
/// since an authority nothing used is one a person may remove.
pub fn last_uses(state: &Path) -> (BTreeMap<String, (String, String)>, Unread) {
    let mut uses: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut unread = Unread::default();
    let runs = unread.or_count(state, runs::newest(state)).unwrap_or_default();
    for run in &runs {
        for step in unread.or_count(&run.folder, run.steps()).unwrap_or_default() {
            let Some(record) = unread.or_count(&step.path, step.read()) else {
                continue;
            };
            let ended = record.ended.unwrap_or_default();
            let named = step
                .path
                .strip_prefix(state)
                .unwrap_or(&step.path)
                .display()
                .to_string();
            for line in &record.trust {
                // `<domain>: <root> > … > <authority> (<kept> <source>)`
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
    (uses, unread)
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
    let mut audit = Audit::default();
    for (name, route) in routes.named() {
        let named: Vec<&Use> = declared.authorities.iter().filter(|u| u.authority == *name).collect();
        audit.authority(name, route, routes.check(name), &named, public);
    }
    for authority in &mut audit.authorities {
        authority.last_used = uses.get(&authority.name).cloned();
    }
    for used in &declared.authorities {
        if !routes.named().any(|(name, _)| *name == used.authority) {
            audit.findings.push(format!(
                "{}: {} names it, and this machine has no route for it",
                used.authority, used.by
            ));
        }
    }
    for (list, key) in &declared.keys {
        let bare = bare(key);
        let holds = |a: &&Authority| a.public_key.as_deref() == Some(bare.as_str());
        audit.keys.push(Key {
            list: list.clone(),
            algorithm: algorithm_of(key),
            standing: standing(&algorithm_of(key)).said().to_owned(),
            held_by: audit.authorities.iter().find(holds).map(|a| a.name.clone()),
            key: bare,
        });
    }
    audit.lists(&declared.unpinned);
    audit.signers();
    audit.ambient(variables);
    audit
}

impl Audit {
    /// What the route `name` is, whether what it needs is here (`had`), and what the flake
    /// names it for.
    fn authority(
        &mut self,
        name: &str,
        route: &Route,
        had: Result<Had, Refusal>,
        named: &[&Use],
        public: &dyn Fn(&str) -> Result<String, String>,
    ) {
        let (mut algorithm, mut public_key) = (named.iter().find_map(|u| u.algorithm.clone()), None);
        if route.form == Form::Hardware && had.is_ok() {
            match public(name) {
                Ok(line) => {
                    algorithm = Some(algorithm_of(&line));
                    public_key = Some(bare(&line));
                }
                Err(why) => self.findings.push(format!(
                    "{name}: its hardware key could not be asked for its public key: {why}"
                )),
            }
        }
        if let Err(refusal) = &had {
            self.findings.push(format!("{name}: {refusal}"));
        }
        if route.form == Form::File {
            let found = format!(
                "{name}: a key in a file ({}); seal it to this machine (provable authority seal) or make it a key the hardware holds (provable authority make-key)",
                route.source.display()
            );
            self.replaceable.push(found.clone());
            self.findings.push(found);
        }
        if named.is_empty() {
            self.findings.push(format!(
                "{name}: nothing this flake declares names it; if no other project on this machine does either, its route and what it keeps can go"
            ));
        }
        self.authorities.push(Authority {
            name: name.to_owned(),
            domain: route.domain.clone(),
            chain: had.as_ref().map(|had| had.chain.clone()).unwrap_or_default(),
            form: match route.form {
                Form::File => "file",
                Form::Sealed => "sealed",
                Form::Hardware => "hardware",
                Form::Vault => "vault",
            }
            .to_owned(),
            source: route.source.clone(),
            refusal: had.as_ref().err().map(ToString::to_string),
            algorithm,
            public_key,
            named_by: named.iter().map(|u| u.by.clone()).collect(),
            last_used: None,
        });
    }

    /// Each list of pinned keys is at some step of its way to post-quantum keys: the next
    /// step is a finding until there is none. A channel that pins no key (`unpinned`) has no
    /// step of a migration to take: it has a key to get.
    fn lists(&mut self, unpinned: &[String]) {
        let mut lists: Vec<&String> = self.keys.iter().map(|key| &key.list).collect();
        lists.dedup();
        lists.extend(
            unpinned
                .iter()
                .filter(|list| !self.keys.iter().any(|key| key.list == **list)),
        );
        for list in lists {
            let algorithms = self.keys.iter().filter(|key| key.list == *list);
            let algorithms = algorithms.map(|key| key.algorithm.clone());
            // A shared pass is signed by one algorithm, which is post-quantum: its keys have no
            // way to go, and a key of another algorithm among them signs nothing a gate takes.
            if list.ends_with("passKeys") {
                let signs = provable_trust::algorithms::COSIGN;
                self.findings.extend(algorithms.filter(|algorithm| algorithm != signs).map(|algorithm| format!(
                    "{list} pins a key of {algorithm}: only an {signs} key signs a shared pass, so nothing this one signs is taken; remove it"
                )));
                continue;
            }
            let surface = match list.ends_with("channelKeys") {
                true => Surface::Channel,
                false => Surface::Build,
            };
            let step = migration(surface, &algorithms.collect::<Vec<_>>());
            if let Some(next) = step.next(list) {
                // A list that waits on a replacement nobody has built is not one to clear.
                if !matches!(step, provable_trust::algorithms::Migration::Waiting { .. }) {
                    self.replaceable.push(next.clone());
                }
                self.findings.push(next);
            }
        }
    }

    /// A hardware key the flake names as a channel's signer is one of that channel's keys, and
    /// one it names to sign shared passes is one of the keys a gate takes them from.
    fn signers(&mut self) {
        let named = |by: &[&str]| {
            let signs = move |a: &&Authority| a.named_by.iter().any(|named| by.iter().any(|by| named.ends_with(by)));
            let signers = self.authorities.iter().filter(signs);
            signers
                .filter_map(|a| Some((&a.name, a.public_key.as_ref()?)))
                .collect::<Vec<_>>()
        };
        let pinned = |public: &str, list: &str| self.keys.iter().any(|k| k.list.ends_with(list) && k.key == public);
        let mut findings = vec![];
        for (name, public) in named(&["channelAuthority", "channelCosigner"]) {
            if !pinned(public, "") {
                findings.push(format!(
                    "{name}: the flake names it to sign a channel, and its public key ({public}) is in no channelKeys"
                ));
            }
        }
        for (name, public) in named(&["passAuthority"]) {
            if !pinned(public, "passKeys") {
                findings.push(format!(
                    "{name}: the flake names it to sign shared passes, and its public key ({public}) is in no passKeys, so no gate takes what it signs"
                ));
            }
        }
        self.findings.extend(findings);
    }

    /// The credentials set in the environment, whose names are `variables`.
    fn ambient(&mut self, variables: &[String]) {
        for family in FAMILIES {
            for variable in family.remove.iter().flat_map(|pattern| {
                variables
                    .iter()
                    .filter(move |variable| match pattern.strip_suffix('*') {
                        Some(prefix) => variable.starts_with(prefix),
                        None => variable == pattern,
                    })
            }) {
                if self.ambient.iter().any(|found| found.variable == *variable) {
                    continue;
                }
                self.findings.push(format!(
                    "{variable} is set in this environment ({}): a credential no route names; provable removes it from the tools it starts, and nothing removes it from the others",
                    family.name
                ));
                self.ambient.push(Ambient {
                    family: family.name.to_owned(),
                    variable: variable.clone(),
                });
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// `provable authority audit` reads the machine's routes, the flake's declarations, the
    /// environment and the records of what was used, and names what to act on: a key in a
    /// file, a route nothing names, an authority the flake names that the machine lacks, a
    /// channel signer whose key is not pinned, and a credential in the environment that no
    /// route names. It reads; it changes nothing.
    #[test]
    fn the_audit_names_what_a_machine_can_act_as_and_what_to_act_on() {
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
        let step: provable_steps::StepRecord = serde_json::from_value(serde_json::json!({
            "run": "r", "position": 1, "step": "unit", "attempt": 1, "kind": "computation",
            "acts_as": "nobody", "state": "Succeeded", "output": {}, "processes": [],
            "ended": "2026-01-02T03:04:05.000Z",
            "trust": ["home: build-key (sealed in /somewhere), signing with ed25519"],
        }))
        .unwrap();
        fs::write(
            state.join("runs/r1/steps/01_tool.json"),
            provable_records::encode(&step).unwrap(),
        )
        .unwrap();
        let (uses, unread) = last_uses(&state);
        assert!(unread.is_none(), "{unread:?}");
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
}
