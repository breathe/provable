//! A check's key, its stored passes, and why a key missed.
//!
//! A check is a command and the inputs it reads, optionally run in a development shell. Its
//! [`KeyInputs`] bind the check's name, the system it runs on, every word of its command, the
//! store path of its inputs, the store path of its shell, the variable naming the folder
//! of its outputs, the outputs of other checks that it consumes and, for a member of a
//! family, the content of its one item. Every one of those that names a
//! file names a store path, or for an item the hash of its manifest, so the key covers the bytes of everything the check runs and
//! reads, through Nix, rather than through a list of files someone keeps. A bare program
//! name is allowed only with a shell, whose `PATH` (bound by the shell's path) resolves it.
//!
//! When a check passes, a [`Pass`] is created under its key (`passes/<key>.json`), naming
//! the [`Manifest`] of its inputs, the outputs it made (their store path and manifest), the
//! source revision it was run from and the provable that ran it. A later run with the same
//! key reuses the pass instead of running the check. When the key misses, [`explain`]
//! compares it with the newest pass of the same check and names
//! what moved it: the system, the command, the inputs, the shell, the outputs, what it consumes,
//! its item or the runner, and, for the inputs, what it consumes and its item, the files that
//! changed, from the manifests alone.

mod admission;
pub mod chosen;
mod claims;
pub mod declared;
mod deploying;
mod ending;
mod explain;
pub mod keying;
mod manifest;
mod metrics;
mod moving;
pub mod order;
mod recheck;
pub mod schedule;
pub mod slower;
mod standing;
mod stopping;
mod taking;
mod target;

pub use claims::{AgainstParent, Changed, JudgedClaim, Observed, TestSeen, TestsSeen, judge_claim, names_test};
pub use deploying::{
    Attempted, Because, Before, Came, Due, MayDeploy, MayNotDeploy, NotDue, Place, Proven, count_attempt, judge_due,
    judge_putting_back, judge_undo,
};
pub use ending::{CameTo, Ending, MayKeep, NotCommitted, Stopped, judge_ending, judge_generated};
pub use metrics::{How, Measured, MetricSeen, Moved, READINGS, Read, Readings, Series, Unseen, series};
pub use moving::{MayMove, Move, Named, judge_move};
pub use recheck::{NotTried, Recheck, Tally, all_rechecks, judge_trying, rechecked, rechecks, seen_since, tally};
pub use standing::{Found, Missing, Since, judge_build, judge_missing, judge_pass, short, since};
pub use stopping::{Answer, MayNotStop, MayStop, judge_going_back, judge_stop};
pub use taking::{Fetched, MayLand, NotTaken, Offer, differed_said, judge_landing};
pub use target::{
    Bearing, BuildOffer, CheckOffer, ClaimsRequired, HeldBuild, LockedAuthority, Verifies, endorsed, judge_authorities,
    judge_build_offer, judge_check_offer, judge_claims, judge_lock,
};

pub use admission::{Admission, Reason, Refusal, Requirement, SharedFrom, WaitedFor, admits};
pub use explain::{ConsumedChange, FILE_LIMIT, FileChanges, ItemChange, Reuse, compare, explain};
pub use manifest::{Entry, Manifest, read_manifest, record_manifest};

use provable_records::{Created, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Everything a check's key binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyInputs {
    pub check: String,
    pub system: String,
    /// The program and its arguments. The program is a store path, or with a shell, a name
    /// without a `/` found on the shell's `PATH`.
    pub command: Vec<String>,
    /// The store path of everything the check reads.
    pub inputs: String,
    /// The store path of the development shell the check runs in, if any.
    pub shell: Option<String>,
    /// The variables the check declares for its command (`env`), a family member's own among
    /// them: the store paths in their values bind what the command reads there. Absent when
    /// there are none, so a key made before there was a choice is the same key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The variable the check declares as its outputs, if any: provable sets it to a folder
    /// the command fills, so the command can see it, and a pass under the key has outputs.
    pub outputs: Option<String>,
    /// The outputs of other checks that the check consumes, by the variable provable sets to
    /// each: the producer, the store path of its outputs and their manifest. Outputs are
    /// addressed by content, so the key moves when what is consumed does, and not when a
    /// producer ran again and made the same.
    pub consumes: BTreeMap<String, Consumed>,
    /// The variables of `consumes` given as a writable copy and not as the store path, in
    /// order: the command can tell, since it can write there.
    pub copies: Vec<String>,
    /// For a member of a family, the one item of a producer's outputs it stands for.
    pub item: Option<Item>,
    /// The variable the check declares for what it generates, if any: provable sets it to a
    /// folder the command fills with files that must equal the committed ones in its inputs.
    pub generates: Option<String>,
    /// Whether the check is a host check: its program may be outside the store, and it is
    /// given the caller's home folder and the system's `PATH`. What it reads there is
    /// outside the key; the key says only that it may.
    pub host: bool,
    /// Whether the check declares that it reaches a network: what it finds there is outside
    /// the key, which says only that it may.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub network: bool,
    /// Whether the check declares that it uses the machine's graphics processor: which one
    /// it finds is outside the key, which says only that it may. Absent when it does not,
    /// so a key made before there was a choice is the same key.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gpu: bool,
    /// The services of the machine the check borrows, each with whether it is `stopped` or
    /// `running` meanwhile: the command can tell. Which version of one it finds is outside
    /// the key. Absent when it borrows none, so a key made before there was a choice is the
    /// same key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub borrows: BTreeMap<String, String>,
    /// The tests the command was told to run, when it was told to run only some
    /// (`selectTests`): a pass of them is not a pass of the check. Empty, and absent from
    /// the record, for a run of them all, so a key made before there was a choice is the
    /// same key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<String>,
    /// The runner contract: a number provable raises when something a check can observe
    /// changes (its environment, its working directory, how its program is found), so a
    /// pass made under an older contract is not reused.
    pub runner: u32,
}

impl Schema for KeyInputs {
    const SCHEMA: &'static str = "provable.key.v9";
}

/// A check's key: the SHA-256 of its [`KeyInputs`]' canonical record, in lower-case hex.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Key(String);

impl Key {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Key inputs that cannot be keyed: the reason says which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unkeyable(pub String);

impl fmt::Display for Unkeyable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unkeyable {}

fn in_store(path: &str, store: &str) -> bool {
    path.strip_prefix(store)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|rest| !rest.is_empty() && !rest.split('/').any(|s| s == ".."))
}

impl KeyInputs {
    /// The key, refused unless the program, the inputs and the shell are under `store` (for
    /// example `/nix/store`): a key binds only what the store makes immutable. With a shell,
    /// the program may instead be a bare name, which the shell's path binds.
    pub fn key(&self, store: &str) -> Result<Key, Unkeyable> {
        let Some(program) = self.command.first() else {
            return Err(Unkeyable("the command is empty".into()));
        };
        if let Some(shell) = &self.shell
            && !in_store(shell, store)
        {
            return Err(Unkeyable(format!("the shell {shell:?} is not in the store {store}")));
        }
        let bare = !program.is_empty() && !program.contains('/');
        let on_host = self.host && program.starts_with('/');
        if !(in_store(program, store) || bare && self.shell.is_some() || on_host) {
            let found = if bare {
                "is a bare name and the check has no shell to find it on"
            } else {
                "is not in the store, and the check is not a host check,"
            };
            return Err(Unkeyable(format!("the program {program:?} {found} {store}")));
        }
        if !in_store(&self.inputs, store) {
            return Err(Unkeyable(format!(
                "the inputs {:?} are not in the store {store}",
                self.inputs
            )));
        }
        for (variable, consumed) in &self.consumes {
            if !in_store(&consumed.path, store) {
                return Err(Unkeyable(format!(
                    "{variable}, the outputs of {}, is {:?}, not in the store {store}",
                    consumed.check, consumed.path
                )));
            }
        }
        let bytes = provable_records::encode(self).map_err(|e| Unkeyable(e.to_string()))?;
        Ok(Key(provable_records::hash(bytes)))
    }
}

/// Another check's outputs, as a check that consumes them binds them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Consumed {
    /// The check that made them.
    pub check: String,
    /// Their store path.
    pub path: String,
    /// The name of their [`Manifest`] among the records.
    pub manifest: String,
}

/// One item of another check's outputs, as the family member that stands for it binds it:
/// its content, never the store path of the outputs that hold it, so the member's key moves
/// only when its own item does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// The variable provable sets to a copy of the item.
    pub variable: String,
    /// The check whose outputs hold it.
    pub check: String,
    /// Its name: one entry at the top of those outputs.
    pub name: String,
    /// The name of the item's own [`Manifest`] among the records, which is its content's hash.
    pub manifest: String,
}

/// A check that passed under its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    pub key: Key,
    pub key_inputs: KeyInputs,
    /// The run that observed the pass, and its step record's name in the store.
    pub run: String,
    pub step_record: String,
    /// When the check passed, as `provable_steps::timestamp` writes it.
    pub at: String,
    /// The name of the inputs' [`Manifest`] in the store.
    pub inputs_manifest: String,
    /// What the command left in its outputs folder, for a check that declares one.
    pub outputs: Option<Outputs>,
    /// The commit the flake was evaluated from, when its source is a Git repository.
    pub source: Option<Source>,
    /// The provable that ran the check: its executable's path, as evidence. The key holds
    /// the runner contract, not this.
    pub provable: String,
    /// What kept the run that made the pass to its own folders: `provable`, `inherited` or
    /// `none`; a host check's says nothing. A pass is true of its key wherever it was made,
    /// and a reader that asks for more than that reads here how it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confined: Option<String>,
    /// And that run's network: `cut`, `declared` or `open`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// What the run that made the pass left was scanned for marked data, and what was in
    /// it; none for a pass made before steps were scanned. It travels with the pass, so a
    /// machine that takes the pass reads what was seen where it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks: Option<Scanned>,
    /// How each test ended in the run that made the pass (`passed`, `failed`, `ignored`), by
    /// the name its runner gave it: empty when the command said nothing of any, none for a
    /// pass made before passes said. It travels with the pass and outlives the run, so what
    /// a commit claims of its tests can be judged on another machine and later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<BTreeMap<String, String>>,
    /// The version of the system the check passed on, as `provable_supervise::system_version`
    /// says it: what a check asks of the kernel is in no key. None for a pass made before
    /// passes said, or where the system does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_version: Option<String>,
}

impl Schema for Pass {
    const SCHEMA: &'static str = "provable.pass.v13";
    /// v12 says nothing of the system's version, v11 nothing of its tests either, and v10
    /// nothing of marked data; each is a pass all the same.
    const BEFORE: &'static [&'static str] = &["provable.pass.v12", "provable.pass.v11", "provable.pass.v10"];
}

/// One marker of marked data seen in something scanned: a string planted where nothing a
/// flake declares should consume it, named by its hash and never held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// The marker's SHA-256, in hex.
    pub marker: String,
    /// What it was in: `log`, `events`, or a file's path (`outputs/…` for a file a check
    /// left in its outputs).
    #[serde(rename = "in")]
    pub within: String,
    /// The line it was on, from 1, and the byte it started at.
    pub line: usize,
    pub byte: usize,
}

/// What was scanned for marked data and how much, so that "none seen" is a statement
/// about something, and each marker seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Scanned {
    pub scanned: Vec<String>,
    pub bytes: u64,
    pub seen: Vec<Seen>,
    /// Why something that should have been scanned was not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

/// A pass's outputs: the folder its command filled, added to the Nix store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outputs {
    /// The store path, content-addressed: the same bytes give the same path. The pass does
    /// not keep it in the store; whoever needs it holds it.
    pub path: String,
    /// The name of the outputs' [`Manifest`] among the records.
    pub manifest: String,
}

/// The commit a flake was evaluated from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub revision: String,
    /// Whether the tree differed from that commit: its contents are then in no commit.
    pub dirty: bool,
}

/// Whether `error` is a pass of a schema this provable does not read, which an earlier or a
/// later provable wrote. Such a pass is not compared with: a checkout is worked in by more
/// than one provable, and what another wrote of one check says nothing against running this
/// one. Under the very key that is asked for, it is an error still ([`find_pass`]).
fn another_pass_schema(error: &provable_records::Error) -> bool {
    match error {
        provable_records::Error::Schema { found: Some(found), .. } => found
            .strip_prefix("provable.pass.v")
            .is_some_and(|version| version.parse::<u32>().is_ok()),
        _ => false,
    }
}

const PASSES: &str = "passes";

/// The name a pass under `key` is stored at.
pub fn pass_name(key: &Key) -> Name {
    Name::new(format!("{PASSES}/{key}.json")).expect("a key is lower-case hex")
}

/// The pass stored under `key`, if any. A stored record that is not a pass for that key is
/// an error, never a miss.
pub fn find_pass(store: &dyn Store, key: &Key) -> Result<Option<Pass>, provable_records::Error> {
    let name = pass_name(key);
    let pass: Option<Pass> = provable_records::read(store, &name)?;
    match pass {
        Some(pass) if &pass.key != key => Err(provable_records::Error::Schema {
            expected: Pass::SCHEMA,
            found: Some(format!("a pass for key {} stored under {name}", pass.key)),
        }),
        Some(mut pass) => {
            // Outputs made again under the key stand for the ones the pass names.
            if pass.outputs.is_some()
                && let Some(remade) = newest_remade(store, key)?
            {
                pass.outputs = Some(remade.outputs);
            }
            Ok(Some(pass))
        }
        None => Ok(None),
    }
}

/// Outputs a check made again under a key that already holds a pass, when they are not the
/// ones the pass names: the store no longer had those, or the check runs every time, and
/// what it makes does not repeat byte for byte. A pass is never rewritten, so this says
/// what its outputs are from that run on: `remade/<key>/<run>.json`, the newest counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remade {
    pub key: Key,
    pub run: String,
    pub at: String,
    pub outputs: Outputs,
}

impl Schema for Remade {
    const SCHEMA: &'static str = "provable.remade.v1";
}

/// Record `remade`; its name.
pub fn record_remade(store: &dyn Store, remade: &Remade) -> Result<Name, provable_records::Error> {
    let name = Name::new(format!("remade/{}/{}.json", remade.key, remade.run)).expect("a key and a run id");
    provable_records::create(store, &name, remade)?;
    Ok(name)
}

/// The newest outputs made again under `key`, if any: run ids sort by when they began.
fn newest_remade(store: &dyn Store, key: &Key) -> Result<Option<Remade>, provable_records::Error> {
    let prefix = Name::new(format!("remade/{key}")).expect("a key is lower-case hex");
    match store.list(&prefix)?.into_iter().max() {
        Some(name) => provable_records::read(store, &name),
        None => Ok(None),
    }
}

/// Store `pass` under its key. A second pass of the same key keeps the first one's record:
/// the outcome is then a conflict on bytes, reported as `Created::Confirmed` since the key
/// already holds a pass.
pub fn record_pass(store: &dyn Store, pass: &Pass) -> Result<Created, provable_records::Error> {
    match provable_records::create(store, &pass_name(&pass.key), pass) {
        Err(provable_records::Error::Conflict { .. }) => Ok(Created::Confirmed),
        other => other,
    }
}

/// The newest stored pass of `check`, by its `at`, of those this provable reads.
pub fn newest_pass(store: &dyn Store, check: &str) -> Result<Option<Pass>, provable_records::Error> {
    let mut newest: Option<Pass> = None;
    for name in store.list(&Name::new(PASSES).expect("a plain name"))? {
        let pass = match provable_records::read::<Pass>(store, &name) {
            Ok(Some(pass)) => pass,
            Ok(None) => continue,
            Err(error) if another_pass_schema(&error) => continue,
            Err(error) => return Err(error),
        };
        if pass.key_inputs.check == check && newest.as_ref().is_none_or(|n| pass.at > n.at) {
            newest = Some(pass);
        }
    }
    Ok(newest)
}

#[cfg(test)]
mod tests;
