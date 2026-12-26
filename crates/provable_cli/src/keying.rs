//! What a check's key binds, and the members a family stands for: the same whoever asks, a
//! run, the gate or `provable run`. What a check consumes is read from its producers' passes
//! where nothing has run.

use crate::nix::{Nix, Spec};
use crate::order::each_source;
use crate::passes::Records;
use crate::steps::Origin;
use provable_judgement::{Consumed, Item, KeyInputs, Pass, find_pass, read_manifest, record_manifest};
use provable_records::{Name, Store};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// The runner contract, part of every check's key. Raise it when something a check can
/// observe changes: its environment, its working directory, how its program is found, where it may write,
/// what it may reach. A
/// pass made under another contract is then not reused.
const RUNNER: u32 = 5;

/// The runner contract of a check on `system`: one number for all, but for a confined check
/// on Linux, which since 6 finds files of provable's in place of the machine's own
/// (`confine::GIVEN`) and runs as one user on a machine of one name.
pub fn runner(system: &str, host: bool) -> u32 {
    let given = system.ends_with("-linux") && !host;
    if given { 6 } else { RUNNER }
}

/// What `spec`'s key binds on `system`, given the outputs it consumes and, for a member of a
/// family (whose `spec` has the member's name), its item.
pub fn key_inputs(spec: &Spec, system: &str, consumes: BTreeMap<String, Consumed>, item: Option<Item>) -> KeyInputs {
    KeyInputs {
        check: spec.name.clone(),
        system: system.into(),
        command: spec.command.clone(),
        inputs: spec.inputs.clone(),
        shell: spec.shell.as_ref().map(|s| s.path.clone()),
        env: spec.env.clone(),
        outputs: spec.outputs.clone(),
        consumes,
        copies: {
            let mut copies = spec.copies.clone();
            copies.sort();
            copies.dedup();
            copies
        },
        item,
        generates: spec.generates.clone(),
        host: spec.host,
        network: spec.network,
        gpu: spec.gpu,
        borrows: spec.borrows.clone(),
        selected: spec.selected.clone(),
        runner: runner(system, spec.host),
    }
}

/// For a confined check whose `pass` is found on a machine with a version of the system it
/// has not passed on: the version the pass was made on, when it says, and the machine's. A
/// host check asks more of the machine than a version says, and says so by being one.
pub(crate) fn system_updated(
    nix: &dyn Nix,
    store: &Records,
    spec: &Spec,
    pass: &Pass,
) -> Option<(Option<String>, String)> {
    if spec.host {
        return None;
    }
    let now = nix.system_version()?;
    if pass.system_version.as_ref() == Some(&now) || store.passed_on(&pass.key.to_string(), &now) {
        return None;
    }
    Some((pass.system_version.clone(), now))
}

/// Why a check could not be prepared: a cause code, a summary and details.
#[derive(Debug)]
pub struct Refused {
    pub code: &'static str,
    pub summary: String,
    pub details: serde_json::Value,
}

/// One member of a family: an item of a producer's outputs, and where it is.
#[derive(Debug, Clone)]
pub struct Member {
    pub item: Item,
    /// The item in the store, inside the producer's outputs.
    pub from: String,
    /// Where this run has the producer's outputs from, when a run found the member.
    pub origin: Option<Origin>,
}

/// The check a name given on the command line means, and for `<family>.<item>` the item:
/// a declared check's own name first, else the longest family name the name starts with.
pub fn named<'a, 'b>(specs: &'a [Spec], name: &'b str) -> Option<(&'a Spec, Option<&'b str>)> {
    if let Some(spec) = specs.iter().find(|s| s.name == name) {
        return Some((spec, None));
    }
    specs
        .iter()
        .filter(|s| !s.each.is_empty())
        .filter_map(|s| {
            let item = name.strip_prefix(&s.name)?.strip_prefix('.')?;
            (!item.is_empty()).then_some((s, Some(item)))
        })
        .max_by_key(|(s, _)| s.name.len())
}

/// `family` as the one member `member`: the same check under the member's name,
/// `<family>.<item>`, with the variables declared for that member beside the family's. Every
/// reader of a member (a run, the gate, `provable run`) takes it from here.
pub fn member_spec(family: &Spec, member: &Member) -> Spec {
    let mut spec = Spec {
        name: format!("{}.{}", family.name, member.item.name),
        ..family.clone()
    };
    if let Some(own) = spec.members.remove(&member.item.name) {
        spec.env.extend(own.env);
        spec.realise.extend(own.realise);
    }
    spec.members.clear();
    spec
}

/// The members of `family`, from the manifest of `produced`, the outputs of the check its
/// `each` names: one for each entry at the top of those outputs, in name order. Each item's
/// own manifest is stored, since a member's key names it. Outputs with no entry, an entry
/// whose name cannot name a step, and a member named as a declared check is are refused.
pub fn members(
    store: &dyn Store,
    declared: &[Spec],
    family: &Spec,
    produced: &Consumed,
) -> Result<Vec<Member>, Refused> {
    let (variable, source) = family.each.iter().next().expect("a family has each");
    let (producer, under) = each_source(source);
    let name = &family.name;
    let unreadable = |error: provable_records::Error| Refused {
        code: "passes_unreadable",
        summary: format!(
            "the manifest of the outputs of {producer}, whose items {name} runs on, cannot be read: {error}"
        ),
        details: json!({ "manifest": produced.manifest }),
    };
    let manifest = read_manifest(store, &produced.manifest).map_err(unreadable)?;
    let items = manifest.children(under);
    if items.is_empty() {
        return Err(Refused {
            code: "no_items",
            summary: format!("{name} has no members: the outputs of {source} hold nothing"),
            details: json!({ "outputs": produced.path }),
        });
    }
    // A declaration for no member would be read by nobody: a name misspelt, or an item gone.
    // For `<check>/<folder>`, a shared `members` entry is accepted when a sibling folder
    // projection of the same producer both declares and holds that item.
    let sibling_folders: Vec<(&Spec, Vec<String>)> = if under.is_some() {
        declared
            .iter()
            .filter_map(|other| {
                let (p, u) = each_source(other.each.values().next()?);
                (p == producer && u.is_some()).then(|| (other, manifest.children(u)))
            })
            .collect()
    } else {
        vec![]
    };
    let nobody: Vec<&String> = family
        .members
        .keys()
        .filter(|item| {
            !items.contains(item)
                && !sibling_folders.iter().any(|(other, children)| {
                    other.name != family.name && other.members.contains_key(*item) && children.contains(item)
                })
        })
        .collect();
    if !nobody.is_empty() {
        let held: Vec<String> = if under.is_some() {
            sibling_folders
                .into_iter()
                .flat_map(|(_, children)| children)
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect()
        } else {
            items.clone()
        };
        return Err(Refused {
            code: "no_such_item",
            summary: format!(
                "{name} declares `members` {nobody:?}, which are no items of the outputs of {source}; they hold {held:?}"
            ),
            details: json!({ "absent": nobody, "items": held, "outputs": produced.path }),
        });
    }
    for (item, own) in &family.members {
        if !items.contains(item) {
            continue;
        }
        if let Some(variable) = own.env.keys().find(|variable| family.env.contains_key(*variable)) {
            return Err(Refused {
                code: "env_refused",
                summary: format!(
                    "{name}: {variable:?} is declared for the whole family and for its member {item:?}; declare it once"
                ),
                details: json!({ "variable": variable, "item": item }),
            });
        }
    }
    let mut found = vec![];
    for item in items {
        let member = format!("{name}.{item}");
        let item_refused = |why: &str| Refused {
            code: "item_refused",
            summary: format!(
                "{name}: the item {item:?} of the outputs of {source} cannot be the step {member:?}; {why}"
            ),
            details: json!({ "item": item, "outputs": produced.path }),
        };
        if Name::new(&item).is_err() {
            return Err(item_refused(
                "an item's name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
            ));
        }
        if declared.iter().any(|s| s.name == member) {
            return Err(item_refused("a check of that name is declared"));
        }
        let target_path = match under {
            Some(dir) => manifest
                .resolve_internal(&format!("{dir}/{item}"))
                .map_err(|why| item_refused(&why))?,
            None => item.clone(),
        };
        let own = manifest.under(&target_path).expect("an entry in the manifest");
        found.push(Member {
            item: Item {
                variable: variable.clone(),
                check: producer.to_owned(),
                manifest: record_manifest(store, &own).map_err(unreadable)?.to_string(),
                name: item.clone(),
            },
            from: format!("{}/{target_path}", produced.path),
            origin: None,
        });
    }
    Ok(found)
}

/// The outputs `spec` consumes, read from its producers' stored passes: each producer's key
/// as the flake now gives it, the pass under that key, and the outputs that pass names.
/// Nothing runs. The error says which producer has no such pass. `specs` must be in an
/// [`order`], so no check consumes its own outputs.
pub fn consumed_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<BTreeMap<String, Consumed>, String> {
    let mut consumed = BTreeMap::new();
    for (variable, producer) in &spec.consumes {
        let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
        consumed.insert(variable.clone(), produced);
    }
    Ok(consumed)
}

/// The outputs of `producer`, which `consumer` reads, from its stored pass as the flake now
/// gives it. A family has no one pass, so it is never a producer ([`order`] refuses it).
fn produced_from_pass(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    consumer: &str,
    producer: &str,
) -> Result<Consumed, String> {
    let whose = format!("{producer}, whose outputs {consumer} consumes,");
    let declared = specs
        .iter()
        .find(|s| s.name == producer)
        .ok_or(format!("{whose} is not declared"))?;
    let theirs = consumed_from_passes(store, nix_store, specs, system, declared)?;
    let key = key_inputs(declared, system, theirs, None)
        .key(nix_store)
        .map_err(|error| format!("{whose} cannot be keyed: {error}"))?;
    let outputs = find_pass(store, &key)
        .map_err(|error| format!("the pass of {whose} cannot be read: {error}"))?
        .ok_or(format!("{whose} has no pass as it is now"))?
        .outputs
        .ok_or(format!("{whose} has a pass that names no outputs"))?;
    Ok(Consumed {
        check: producer.into(),
        path: outputs.path,
        manifest: outputs.manifest,
    })
}

/// The members of the family `spec`, read from its producer's stored pass: the pass names
/// the outputs, whose manifest lists the items. Nothing runs.
pub fn members_from_passes(
    store: &dyn Store,
    nix_store: &str,
    specs: &[Spec],
    system: &str,
    spec: &Spec,
) -> Result<Vec<Member>, String> {
    let producer = spec
        .each
        .values()
        .next()
        .map(|source| each_source(source).0)
        .ok_or(format!("{} is not a family", spec.name))?;
    let produced = produced_from_pass(store, nix_store, specs, system, &spec.name, producer)?;
    members(store, specs, spec, &produced).map_err(|refused| refused.summary)
}
