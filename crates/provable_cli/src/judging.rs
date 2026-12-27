//! What the checks a target requires of a commit come to, read from the passes there are.
//!
//! Nothing here runs anything or writes: each required check is keyed as the flake at the
//! commit declares it, its pass is looked for under that key, and whether it is met is the
//! judgement crate's to say. The gate decides from this, and `provable show due` says from
//! it what is missing.

use crate::nix::Nix;
use crate::shared::{Place, Runs, Shared};
use provable_judgement::declared::Spec;
use provable_judgement::keying::{consumed_from_passes, member_spec, members_from_passes, named};
use provable_judgement::order::order;
use provable_judgement::{
    Consumed, Found, Item, Manifest, Missing, Reason, Requirement, explain, find_pass, judge_missing, judge_pass,
    pass_name,
};
use provable_steps::runs;
use std::collections::BTreeMap;
use std::path::Path;

/// How a requirement says that its pass is there and could not be read: a wait knows such a
/// requirement by it.
pub(crate) const UNREADABLE_PASS: &str = "its pass cannot be read: ";

/// Whether a request that names `named` asks for the check `name`: by its own name, or a
/// member of a family by the family's. One that names none asks for all.
pub(crate) fn names(named: &[String], name: &str) -> bool {
    named.is_empty() || named.iter().any(|asked| runs::is_of(name, asked))
}

/// A pass by its record's name, with its outputs.
pub(crate) type PassedAs = (String, Option<provable_judgement::Outputs>);

/// The pass of each required check that is no family, by system and name: what the channel
/// may offer.
pub(crate) type Passed = BTreeMap<(String, String), PassedAs>;

/// What a check consumes, and each check to be keyed with it: a family's members, with the
/// item each is of.
type Units = (BTreeMap<String, Consumed>, Vec<(Spec, Option<Item>)>);

/// The requirement of the check `name` before anything is known of it.
fn unmet(system: &str, name: &str) -> Requirement {
    Requirement {
        kind: "check".into(),
        system: system.to_owned(),
        name: name.to_owned(),
        ..Default::default()
    }
}

/// What the checks a target requires of a commit are judged from.
pub(crate) struct Judging<'a> {
    pub nix: &'a dyn Nix,
    /// The flake at the commit.
    pub at: &'a str,
    pub commit: &'a str,
    pub target: &'a provable_judgement::declared::Target,
    pub local_system: &'a str,
    /// This machine's own records.
    pub store: &'a crate::passes::Records,
    /// Those, then what is shared.
    pub records: &'a Shared<'a>,
    pub place: Option<&'a Place>,
    /// Why what is shared cannot be read, when it cannot.
    pub unshared: Option<&'a str>,
}

impl Judging<'_> {
    /// Each check the target requires, of every system: whether it is met by a pass there
    /// is, and why not. Nothing runs and nothing is written.
    pub fn checks(&self) -> Result<(Vec<Requirement>, Passed), String> {
        let mut requirements = vec![];
        let mut passed: Passed = BTreeMap::new();
        for (system, names) in &self.target.checks {
            let specs = self.nix.checks_at(self.at, system)?;
            for name in names {
                match self.units(&specs, system, name) {
                    Ok((consumed, units)) => {
                        for (spec, item) in units {
                            let (requirement, pass) = self.unit(system, &spec, item.clone(), &consumed);
                            if item.is_none()
                                && let Some(pass) = pass
                            {
                                passed.insert((system.clone(), spec.name), pass);
                            }
                            requirements.push(requirement);
                        }
                    }
                    Err(why) => requirements.push(Requirement {
                        why: Some(why),
                        // One that is not declared at all waits for nothing.
                        reason: named(&specs, name).map(|_| Reason::Blocked),
                        ..unmet(system, name)
                    }),
                }
            }
        }
        Ok((requirements, passed))
    }

    /// What the check `name` has to have passes for, and what each of them consumes: itself,
    /// or the members of a family, which is required member by member. A consumer's key holds
    /// its producers' outputs, which their passes name, and a family's members are the items
    /// of its producer's outputs, which that pass's manifest lists: nothing runs to learn
    /// either.
    fn units(&self, specs: &[Spec], system: &str, name: &str) -> Result<Units, String> {
        let Some((declared, item)) = named(specs, name) else {
            return Err(format!("no check {name:?} is declared for {system} at {}", self.commit));
        };
        let (records, store) = (self.records, self.nix.store());
        // What each check consumes must be well formed before any key can be known.
        let known = order(specs).and_then(|_| {
            let consumed = consumed_from_passes(records, store, specs, system, declared)?;
            if declared.each.is_empty() {
                return Ok((consumed, vec![(declared.clone(), None)]));
            }
            let members: Vec<_> = members_from_passes(records, store, specs, system, declared)?
                .into_iter()
                .filter(|member| item.is_none_or(|item| member.item.name == item))
                .map(|member| (member_spec(declared, &member), Some(member.item)))
                .collect();
            match members.is_empty() {
                true => Err(format!("{} has no such item", declared.name)),
                false => Ok((consumed, members)),
            }
        });
        known.map_err(|why| format!("its key cannot be known: {why}"))
    }

    /// Whether the pass of one check, or of one member of a family, is here and stands; and
    /// that pass, with its outputs, when it does.
    fn unit(
        &self,
        system: &str,
        spec: &Spec,
        item: Option<Item>,
        consumed: &BTreeMap<String, Consumed>,
    ) -> (Requirement, Option<PassedAs>) {
        let mut requirement = unmet(system, &spec.name);
        let shared_in = self.place.map(|place| place.url.as_str());
        let key_inputs = provable_judgement::keying::key_inputs(spec, system, consumed.clone(), item);
        let key = match key_inputs.key(self.nix.store()) {
            Ok(key) => key,
            Err(error) => {
                requirement.why = Some(format!("it cannot be keyed: {error}"));
                requirement.reason = Some(Reason::Unreadable);
                return (requirement, None);
            }
        };
        // What the pass and the runs since come to is the judgement crate's to say; finding
        // them is this function's.
        match find_pass(self.records, &key) {
            Ok(Some(pass)) => {
                // What was seen of the key since its pass: this machine's runs of it again,
                // and, for a pass taken from another machine, the runs shared beside it, each
                // signed by a pinned key.
                let name = pass_name(&key);
                let signed_by = self.records.taken(&name);
                let again = Runs::of(self.store, &key.to_string(), signed_by.and(self.place));
                let requirement = judge_pass(
                    requirement,
                    &Found {
                        check: &spec.name,
                        key: &key,
                        pass: &pass,
                        since: &again.since(),
                        here: &again.here,
                        unseen: again.unseen.as_deref(),
                        signed_by: self.records.taken(&name),
                        shared_in,
                        host: spec.host,
                        require_confined: self.target.require_confined,
                    },
                );
                let passed = requirement.met.then(|| (name.to_string(), pass.outputs));
                (requirement, passed)
            }
            Ok(None) => {
                // The gate builds nothing, so inputs that are a derivation's output may not be
                // in the store to compare.
                let explained = Manifest::of(Path::new(&spec.inputs))
                    .map_err(|error| format!("its inputs {} cannot be read: {error}", spec.inputs))
                    .and_then(|manifest| {
                        explain(self.store, &key_inputs, &manifest)
                            .map_err(|error| format!("earlier passes unreadable: {error}"))
                    });
                let missing = Missing {
                    key: &key,
                    explained,
                    failed: provable_observation::failed::under(self.store.root(), &spec.name, &key.to_string()),
                    system,
                    local_system: self.local_system,
                    shared_in,
                    unshared: self.unshared,
                };
                (judge_missing(requirement, &missing), None)
            }
            Err(error) => {
                requirement.why = Some(format!("{UNREADABLE_PASS}{error}"));
                requirement.reason = Some(Reason::Unreadable);
                (requirement, None)
            }
        }
    }
}
