//! Which checks a run looks at, and in what order: those asked for by name, and what they
//! follow.

use provable_judgement::declared::Spec;
use provable_judgement::keying::named;
use provable_judgement::order::{before, order_by, predicting, ranks};
use provable_records::Name;
use std::collections::BTreeMap;
use std::path::Path;

/// `wanted`, and every check that one of them follows.
pub(crate) fn with_followed(specs: &[Spec], mut wanted: Vec<String>) -> Vec<String> {
    let mut next = 0;
    while let Some(name) = wanted.get(next).cloned() {
        for producer in specs.iter().filter(|s| s.name == name).flat_map(before) {
            if !wanted.iter().any(|existing| existing == producer) {
                wanted.push(producer.to_owned());
            }
        }
        next += 1;
    }
    wanted
}

/// That every one of `only` is a check of `declared`, or a member of one.
pub(crate) fn known(declared: &[Spec], only: &[String]) -> Result<(), String> {
    let unknown: Vec<_> = only.iter().filter(|n| named(declared, n).is_none()).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let known: Vec<_> = declared.iter().map(|s| s.name.as_str()).collect();
    Err(format!("no check named {unknown:?}; the flake declares {known:?}"))
}

/// The checks a run is asked for, among those declared.
pub(crate) struct Chosen {
    /// Those to look at: the ones asked for, and what they follow, since a check needs the
    /// outputs it consumes.
    pub specs: Vec<Spec>,
    /// The checks named whole: naming one asks for its outputs, unless the run was told
    /// which to keep.
    pub whole: Vec<String>,
    /// The members named of each family that is not named whole.
    pub members: BTreeMap<String, Vec<String>>,
}

impl Chosen {
    pub fn of(declared: &[Spec], only: &[String]) -> Result<Chosen, String> {
        let mut whole: Vec<String> = vec![];
        let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut wanted: Vec<String> = vec![];
        known(declared, only)?;
        for (spec, item) in only.iter().filter_map(|name| named(declared, name)) {
            match item {
                Some(item) => members.entry(spec.name.clone()).or_default().push(item.to_owned()),
                None => whole.push(spec.name.clone()),
            }
            if !wanted.contains(&spec.name) {
                wanted.push(spec.name.clone());
            }
        }
        members.retain(|family, _| !whole.contains(family));
        if only.is_empty() {
            // A check that runs of itself (`on.every`) runs when it is due or named, and one
            // that runs only when named (`on.named`) when named: neither in a run of every
            // check, unless a check that does run follows it.
            let every = declared.iter().filter(|s| !s.on.apart());
            wanted = every.map(|s| s.name.clone()).collect();
        }
        let wanted = with_followed(declared, wanted);
        let specs = declared.iter().filter(|s| wanted.contains(&s.name)).cloned().collect();
        Ok(Chosen { specs, whole, members })
    }
}

/// Every check after the checks whose outputs it consumes; of the rest, what observes what
/// the claims of `commit` predict first (its named tests, its metrics), then what failed
/// last, then the quickest, by what earlier runs here recorded.
pub(crate) fn in_order(state: &Path, flake: &Path, commit: Option<&str>, specs: &[Spec]) -> Result<Vec<Spec>, String> {
    let names: Vec<String> = specs.iter().map(|spec| spec.name.clone()).collect();
    let mut ranked = ranks(state, &names);
    let claimed: Vec<String> = match commit {
        Some(commit) => {
            let message = crate::git::message(flake, commit).unwrap_or_default();
            let claims = provable_steps::claims::claims(&message);
            // A test by each of its words (a trailer may name its file too); a metric by its
            // name, its way (`down`, `up`) no part of it.
            let tests = claims.tests.iter().flat_map(|test| test.split_whitespace());
            let metrics = claims.metrics.iter();
            let metrics = metrics.filter_map(|metric| metric.split_whitespace().next());
            tests.chain(metrics).map(str::to_owned).collect()
        }
        None => vec![],
    };
    // And what those follow, so nothing holds them back.
    let predicted = predicting(state, &names, &claimed).into_iter().collect();
    for name in with_followed(specs, predicted) {
        ranked.entry(name).or_default().predicted = true;
    }
    let order = order_by(specs, &ranked)?.into_iter();
    let specs: Vec<Spec> = order.map(|index| specs[index].clone()).collect();
    // A check's name is one record-name segment, so it names files and never a path.
    for spec in &specs {
        if spec.name.contains('/') || Name::new(&spec.name).is_err() || spec.command.is_empty() {
            return Err(format!(
                "check {:?}: a name is ASCII letters, digits, '.', '_' and '-', not starting with '.', \
                 and a command has a program",
                spec.name
            ));
        }
    }
    Ok(specs)
}
