//! Inputs given when checks are asked for (`prove --given`; docs/design.md, One task model
//! for CI and production): a folder stands in for the outputs of the check that would have
//! made it, which then does not run.
//!
//! The folder is added to the store as those outputs are, so a key made from it is the key
//! of the same bytes made by that check. A run given something says nothing of how the
//! commit's checks stand, so its records are kept in a state folder of its own
//! (`given/`), where no reader takes it for a run of the commit. It still finds the passes
//! made in this checkout, as every state folder finds those of the machine's.

use crate::nix::Nix;
use crate::steps::Made;
use provable_judgement::chosen::{known, with_followed};
use provable_judgement::declared::Spec;
use provable_judgement::keying::Origin;
use provable_judgement::keying::named;
use provable_judgement::order::producers;
use provable_judgement::{Consumed, Manifest, record_manifest};
use provable_records::Store;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The folder given for each variable, by which a check that was named, or one it follows,
/// reads another's outputs: so what a line of checks begins with is given to its last.
pub type Given = BTreeMap<String, PathBuf>;

/// Read what was typed, each `VARIABLE=FOLDER`.
pub fn read(typed: &[String]) -> Result<Given, String> {
    let mut given = Given::new();
    for one in typed {
        let (variable, folder) = one
            .split_once('=')
            .filter(|(variable, folder)| !variable.is_empty() && !folder.is_empty())
            .ok_or(format!("{one:?} is not VARIABLE=FOLDER"))?;
        if given.insert(variable.to_owned(), folder.into()).is_some() {
            return Err(format!("{variable} is given twice"));
        }
    }
    Ok(given)
}

/// Where the records of runs given something are, for the state folder `state`.
pub fn state(state: &Path) -> PathBuf {
    state.join("given")
}

/// The check that each folder stands in for, by the variable the checks named in `only`, or
/// those they follow, read its outputs by.
fn stands_for(declared: &[Spec], only: &[String], given: &Given) -> Result<BTreeMap<String, PathBuf>, String> {
    if given.is_empty() {
        return Ok(BTreeMap::new());
    }
    if only.is_empty() {
        return Err("an input is given to a check: name the checks that read it, or that follow one that does".into());
    }
    known(declared, only)?;
    let asked = || {
        only.iter()
            .filter_map(|name| Some(named(declared, name)?.0.name.clone()))
    };
    // What a run of `specs` for the checks named looks at.
    let run = |specs: &[Spec]| -> Vec<Spec> {
        let names = with_followed(specs, asked().collect());
        specs
            .iter()
            .filter(|spec| names.contains(&spec.name))
            .cloned()
            .collect()
    };
    let looked_at = run(declared);
    let mut stands: BTreeMap<String, PathBuf> = BTreeMap::new();
    for (variable, folder) in given {
        let mut read = looked_at.iter().flat_map(|spec| read_by(spec, variable));
        let producer = read.next().ok_or_else(|| {
            let by: BTreeSet<&String> = looked_at
                .iter()
                .flat_map(|spec| spec.consumes.keys().chain(spec.each.keys()))
                .collect();
            format!("no check of the run reads another's outputs by {variable}; they are read by {by:?}")
        })?;
        if let Some(other) = read.find(|other| *other != producer) {
            return Err(format!(
                "{variable} is the outputs of {producer} to one check of the run and of {other} to another"
            ));
        }
        if asked().any(|name| name == producer) {
            return Err(format!(
                "{variable} is given in place of the outputs of {producer}, which is named too: it would not run"
            ));
        }
        let folder = folder
            .canonicalize()
            .map_err(|error| format!("what is given for {variable}, {}: {error}", folder.display()))?;
        if !folder.is_dir() {
            return Err(format!(
                "what is given for {variable}, {}, is not a folder",
                folder.display()
            ));
        }
        if stands.insert(producer.to_owned(), folder).is_some() {
            return Err(format!(
                "the outputs of {producer} are given twice, by two variables: give one"
            ));
        }
    }
    // Something given may stand in for a check whose own input is given too: that one would
    // be read by nobody, which whoever gave it did not mean.
    let left = run(&without_theirs(declared, &stands));
    let still_read = |check: &String| {
        left.iter()
            .filter(|spec| !stands.contains_key(&spec.name))
            .any(|spec| producers(spec).any(|producer| producer == check))
    };
    if let Some(unread) = stands.keys().find(|check| !still_read(check)) {
        return Err(format!(
            "what is given for the outputs of {unread} would be read by no check: the rest that is given stands in \
             for those that would"
        ));
    }
    Ok(stands)
}

/// The check whose outputs `spec` reads by `variable`, when it does.
fn read_by<'a>(spec: &'a Spec, variable: &str) -> Option<&'a str> {
    spec.consumes.get(variable).map(String::as_str).or_else(|| {
        spec.each
            .get(variable)
            .map(|value| provable_judgement::order::each_source(value).0)
    })
}

/// What is given, in the store, by the check whose outputs it stands in for. Nothing holds
/// it there but the caller.
pub(crate) fn take(
    nix: &dyn Nix,
    store: &dyn Store,
    declared: &[Spec],
    only: &[String],
    given: &Given,
) -> Result<BTreeMap<String, Made>, String> {
    let mut taken = BTreeMap::new();
    for (check, folder) in stands_for(declared, only, given)? {
        let unread = |why: String| format!("{}, given for the outputs of {check}: {why}", folder.display());
        let path = nix.add_to_store(&outputs_name(&check), &folder).map_err(unread)?;
        let manifest = Manifest::of(Path::new(&path)).map_err(|error| unread(error.to_string()))?;
        let manifest = record_manifest(store, &manifest).map_err(|error| unread(error.to_string()))?;
        let consumed = Consumed {
            check: check.clone(),
            path,
            manifest: manifest.to_string(),
        };
        let from = Origin::Given(folder);
        taken.insert(check, Made { consumed, from });
    }
    Ok(taken)
}

/// What the outputs of `check` are called in the store, a part of their path there.
pub(crate) fn outputs_name(check: &str) -> String {
    format!("{check}-outputs")
}

/// `declared`, with each check that something `given` stands in for following nothing: it
/// does not run, so nothing runs for it.
pub(crate) fn without_theirs<T>(declared: &[Spec], given: &BTreeMap<String, T>) -> Vec<Spec> {
    let mut specs = declared.to_vec();
    for spec in specs.iter_mut().filter(|spec| given.contains_key(&spec.name)) {
        spec.consumes.clear();
        spec.needs.clear();
    }
    specs
}
