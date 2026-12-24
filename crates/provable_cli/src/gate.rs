//! The gate, `provable admit --only-judge`: whether a commit meets a target, read from evidence, running and building
//! nothing.
//!
//! The gate evaluates the flake at the commit and looks up what that evaluation names: each
//! required check's pass by its key, each required build's outputs in the binary cache. Keys
//! and output paths are content, so evidence made earlier from identical content counts,
//! from an uncommitted tree or not. A check with no pass is explained (which key field, which
//! files differ from its nearest pass). The answer is an admission record; when the cache
//! holds every declared entry of a system, the commit's lock is written or confirmed from the
//! same evaluation.

use crate::build::{LockOutcome, write_lock};
use crate::channel::{Channel, Offer, Publication, Published, want};
use crate::check::{consumed_from_passes, member_spec, members_from_passes, named};
use crate::nix::{CacheOverride, Nix, Offered, Spec, at_commit};
use crate::order::order;
use crate::publish::{ToPublish, publish};
use crate::shared::{Place, Runs, Shared, Sharing, share};
use provable_judgement::{
    Admission, BuildOffer, CheckOffer, Consumed, Found, HeldBuild, Item, Manifest, Missing, Refusal, Requirement,
    SharedFrom, WaitedFor, admits, explain, find_pass, judge_authorities, judge_build, judge_build_offer,
    judge_check_offer, judge_claims, judge_lock, judge_missing, judge_pass, pass_name,
};
use provable_records::{Name, files};
use provable_steps::runs::run_id;
use provable_steps::{State, runs, timestamp};
use provable_trust::algorithms::{Surface, migration};
use provable_trust::hardware::Key;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

pub struct GateOptions {
    pub flake: PathBuf,
    /// Where passes are read and admissions and locks written.
    pub state: PathBuf,
    pub target: String,
    /// The commit to admit; the repository's HEAD when unset.
    pub commit: Option<String>,
    /// The binary cache for this judgement, over the flake's.
    pub cache: CacheOverride,
    /// The cache folder, where the roots that hold a channel's offers are.
    pub cache_root: PathBuf,
    /// How long to wait for a required build of another system that the binary cache
    /// lacks, once the machines that build it have been asked; zero: ask none, and judge at
    /// once. As long as the target declares, when it is not said.
    pub wait: Option<std::time::Duration>,
    /// How long between looks at the cache while waiting.
    pub wait_poll: std::time::Duration,
    /// Whether an admitted commit moves the target's channel. A machine that only makes its
    /// system's part of the evidence judges and shares its passes, and publishes nothing.
    pub publish: bool,
    /// The machines to tell to look (`host:port`), when this gate asks for a build or
    /// moves a channel: see `hint`.
    pub hints: Vec<String>,
}

/// A wait as an admission records it (the record and the decision are
/// `provable_judgement`'s; finding what a requirement stands on is this module's).
impl From<&Waited> for WaitedFor {
    fn from(waited: &Waited) -> WaitedFor {
        WaitedFor {
            system: waited.system.clone(),
            what: if waited.passes { "passes" } else { "builds" }.into(),
            seconds: waited.seconds,
            asked: waited.asked.clone().ok(),
            not_asked: waited.asked.clone().err(),
            taken: waited.taken.clone(),
            met: waited.held,
            said: waited.said.clone(),
        }
    }
}

#[derive(Debug)]
pub struct GateReport {
    pub admission: Admission,
    pub record: Name,
    /// The lock of each system whose declared entries the cache holds, or why there is none.
    pub locks: Vec<(String, LockOutcome)>,
    /// What publishing the target's channel did, or why it could not be published, when
    /// the target declares one and the commit is admitted.
    pub channel: Option<Result<Published, String>>,
    /// Where what the channel holds was written in the binary cache, or why it was not,
    /// when the channel was published.
    pub holds: Option<crate::holds::HoldsSaid>,
    /// Why that was not recorded beside the admission, when it was not.
    pub holds_unrecorded: Option<String>,
    /// Why nothing was published, for an admitted commit of a target that declares
    /// something of a channel (its keys, who signs it, where it goes) and has none.
    pub no_channel: Option<String>,
    /// What publishing the commit needs, when it is admitted and is to be published, until
    /// that is done (`publish`). The five fields that say what came of it are empty till then.
    pub to_publish: Option<ToPublish>,
    /// The next step of each list of pinned keys on its way to post-quantum keys (see
    /// `provable_trust::algorithms`): said at every gate until there is none.
    pub trust: Vec<String>,
    /// Each wait for another system's builds: see [`Waited`].
    pub waited: Vec<Waited>,
    /// Each machine told to look, and whether the hint reached it.
    pub hinted: Vec<(String, Result<(), String>)>,
    /// How many of the passes this judgement read were taken from those other machines
    /// shared (see `shared`).
    pub taken: usize,
    /// What sharing this machine's own passes did, or why they were not shared, when the
    /// target names keys for shared passes.
    pub shared: Option<Result<Sharing, String>>,
    /// Whether the target asks for a recheck behind an admit (`recheckAfter`).
    pub recheck_after: bool,
    /// What became of this machine's answer, for a gate that publishes nothing and so makes
    /// its system's part for a gate elsewhere: whether it was written, or why it was not.
    pub answered: Option<Result<bool, String>>,
    /// What landing the commit did, when the target says where an admitted commit lands and
    /// its channel, if it has one, was published: the ref it was pushed to, or why not.
    pub landed: Option<Result<String, String>>,
    /// What an admitted commit claims and whether its records bear it out
    /// (`claims/<commit>/<run>.json`), or why it could not be judged; none when it was not
    /// admitted or claims nothing.
    pub claims: Option<Result<crate::claims::Judgement, String>>,
    /// A line of the commit's message that says a kind of change and is not read as a claim,
    /// and why, admitted or not; an error when the message could not be read. Refuses nothing.
    pub unread_claim: Result<Option<String>, String>,
    /// The run that was of this commit's tree before it was a commit, and how much of what
    /// the target requires it proved: said, and no part of the judgement.
    pub earlier: Option<provable_observation::earlier::Earlier>,
}

impl GateReport {
    /// Why an admitted commit's channel or branch is not at it, when that is so: the channel
    /// could not be published, or names a commit this one is not after, or the branch was
    /// not moved.
    pub fn unpublished(&self) -> Option<String> {
        match (&self.channel, &self.landed) {
            (Some(Err(why)), _) => Some(why.clone()),
            (Some(Ok(Published::NotAfter { reference, names })), _) => {
                Some(format!("{reference} names {names}, which this commit is not after"))
            }
            (_, Some(Err(why))) => Some(why.clone()),
            _ => None,
        }
    }

    /// What was not met, for whoever is told only that the commit was refused: the first,
    /// with its reason, and how many more there are.
    pub fn unmet(&self) -> Option<String> {
        let mut unmet = self.admission.requirements.iter().filter(|r| !r.met);
        let first = unmet.next()?;
        let why = first.why.as_deref().unwrap_or("not met");
        let more = match unmet.count() {
            0 => String::new(),
            n => format!(" (and {n} more not met)"),
        };
        Some(format!("{} {}/{}: {why}{more}", first.kind, first.system, first.name))
    }
}

/// A wait for the builds of a system this machine is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waited {
    pub system: String,
    pub seconds: u64,
    /// The request that asked for them (its commit on the wanted ref), or why none was made.
    pub asked: Result<String, String>,
    /// Whether the cache held them all when the wait ended.
    pub held: bool,
    /// Whether the wait was for that system's passes, shared, and not for its builds.
    pub passes: bool,
    /// What the machine asked said was unmet there, when it answered so: the wait ended on
    /// that, since waiting longer would get nothing. Or what else ended it early.
    pub said: Option<String>,
    /// Whether it ended since that machine answered that nothing is unmet there, and no pass
    /// was found: another release of provable here or there may find one.
    pub other_keys: bool,
    /// When a machine of that system said it took the request, if one did: a request nobody
    /// took is no machine's work, and one that was taken and not answered is a machine
    /// still working, or one that stopped.
    pub taken: Option<String>,
    /// When a machine of that system said it has the request and waits for its turn, and
    /// for what, if one did.
    pub waits: Option<(String, String)>,
}

impl Waited {
    /// Which kind of silence it was, when no answer came.
    pub fn silence(&self) -> String {
        silence(&self.system, self.taken.as_deref(), self.waits.as_ref())
    }

    /// What a build that was waited for says of the wait.
    fn after(&self) -> String {
        let answered = match (&self.asked, &self.said) {
            (Err(why), _) => format!(" (none was asked: {why})"),
            (Ok(_), Some(unmet)) => format!(", which says it does not meet: {unmet}"),
            (Ok(_), None) => String::new(),
        };
        format!(
            "after waiting {}s for a machine of {} to build it{answered}",
            self.seconds, self.system
        )
    }
}

/// What is known of a machine of `system` that gave no answer: that it is at work, that it
/// is busy, or nothing.
fn silence(system: &str, taken: Option<&str>, waits: Option<&(String, String)>) -> String {
    match (taken, waits) {
        (Some(at), _) => {
            format!("a machine of {system} took the request at {at} and had not answered when the wait ended")
        }
        (None, Some((at, on))) => format!(
            "a machine of {system} has the request and had not started on it when the wait ended: at {at} it said it waits, since {on}"
        ),
        (None, None) => format!(
            "no machine of {system} said it has the request: none builds for this repository, or none was reached"
        ),
    }
}

/// What it means that the machine asked met everything and no pass of it was found: its
/// passes were shared before it answered, so they are there, under other keys.
fn under_other_keys(answer: &crate::shared::Answer) -> String {
    format!(
        "the machine of {} answered at {} that nothing is unmet there, so no pass is still coming, and what it made is \
         under a key this gate does not compute: a check's key holds how the provable that runs it runs a check, so \
         look first at whether both machines have one release of provable",
        answer.system, answer.at
    )
}

/// Whether this machine already refused `commit` on this very answer: an earlier admission
/// here ended a wait on what the answer says, and lists it by its time (two refusals can
/// say the same words).
fn refused_here(state: &Path, target: &str, commit: &str, answer: &crate::shared::Answer) -> bool {
    let said = answer.said();
    let any = |admission: &serde_json::Value, field: &str, key: &str, value: &str| {
        admission[field]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| entry["system"] == answer.system.as_str() && entry[key] == value)
    };
    !answer.unmet.is_empty()
        && files::within(&state.join("admissions").join(target).join(commit))
            .iter()
            .filter_map(|record| files::json::<serde_json::Value>(record))
            .any(|admission| any(&admission, "waited", "said", &said) && any(&admission, "refusals", "at", &answer.at))
}

/// How the newest run of the check `name` in this state folder ended, when it failed: its
/// cause's summary and the lines of its log that name a failure, a few at most. For an
/// answer to a gate elsewhere, which has only this to go on.
fn failed_here(state: &Path, name: &str) -> Option<String> {
    for run in runs::newest(state).ok()? {
        // A recheck tries passes again and says nothing of a check that has none: the run
        // that says how the check ended is the newest that was not one.
        if matches!(run.record(), Ok(Some(said)) if said.command == "recheck") {
            continue;
        }
        let Ok(Some(step)) = run.step(name) else { continue };
        let id = &run.id;
        let record = match step.read() {
            Ok(record) => record,
            Err(error) => return Some(format!("its newest run there (run {id}) cannot be read: {error}")),
        };
        let cause = record.cause.filter(|_| record.state == State::Failed)?;
        let summary = &cause.summary;
        // The tests that failed, where the step said each test's result as an event: read
        // as what they are, and not found by what a log line looks like.
        // Each is read into the type its sender made it from: one of a test event's kinds
        // that does not read as one was sent wrongly, and is counted, never passed over.
        // And a test that started and never ended, where the step was stopped, is named.
        let said = provable_steps::events::read(&run.events(name)).unwrap_or_default();
        if let Some(tests) = provable_observation::events::tests(&said)
            && (!tests.failed.is_empty() || !tests.running.is_empty() || tests.unread > 0)
        {
            let some = |names: Vec<&String>| {
                let more = match names.len().saturating_sub(6) {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                let named: Vec<&str> = names.iter().take(6).map(|name| name.as_str()).collect();
                format!("{}{more}", named.join(", "))
            };
            let mut parts = vec![];
            if !tests.failed.is_empty() {
                parts.push(format!(
                    "{} tests failed: {}",
                    tests.failed.len(),
                    some(tests.failed.iter().collect())
                ));
            }
            if !tests.running.is_empty() {
                parts.push(format!(
                    "{} tests did not finish: {}",
                    tests.running.len(),
                    some(tests.running.iter().map(|(name, _)| name).collect())
                ));
            }
            if tests.unread > 0 {
                parts.push(format!("{} of its test events could not be read as one", tests.unread));
            }
            // The step's own cause names its tests already: what it said is not said twice.
            parts.retain(|part| !summary.contains(part.split(':').next().unwrap_or(part)));
            return Some(match parts.is_empty() {
                true => format!("its newest run there (run {id}) failed: {summary}"),
                false => format!(
                    "its newest run there (run {id}) failed: {summary}: {}",
                    parts.join("; ")
                ),
            });
        }
        // A step that sent no such events: from the whole log where it is here, else from
        // the end of it the record kept, the lines that name what failed and where it
        // stopped.
        let log = record
            .processes
            .first()
            .and_then(|process| fs::read_to_string(process.logs.first()?).ok());
        let kept: Vec<String> = cause.details["log_tail"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|line| line.as_str().map(str::to_owned))
            .collect();
        let lines: Vec<String> = match &log {
            Some(log) => log.lines().map(str::to_owned).collect(),
            None => kept,
        };
        let mut told: Vec<String> = vec![];
        for line in &lines {
            let line = line.trim();
            let names = line.starts_with("FAIL ") || line.contains("panicked at") || line.starts_with("assertion ");
            if names && !told.iter().any(|said| said == line) {
                told.push(line.chars().take(300).collect());
            }
            if told.len() == 6 {
                break;
            }
        }
        return Some(match told.is_empty() {
            true => format!("its newest run there (run {id}) failed: {summary}"),
            false => format!(
                "its newest run there (run {id}) failed: {summary}: {}",
                told.join(" | ")
            ),
        });
    }
    None
}

/// How a requirement says that its pass is there and could not be read: a wait knows such a
/// requirement by it.
const UNREADABLE_PASS: &str = "its pass cannot be read: ";

/// What whoever runs a gate adds to its options.
#[derive(Clone, Copy, Default)]
pub struct Caller<'a> {
    /// The branch the caller pushes the admitted commit to itself, as a take does: the
    /// channel moves only with it. Without one, the target's own `land` says it.
    pub onto: Option<&'a crate::nix::Land>,
    /// The turn the caller has, which every push the gate makes is made in.
    pub turn: Option<&'a crate::nix::Turn>,
    /// Raised, it ends a wait for another machine with an error: nothing is judged or
    /// published. A gate that waits for nobody runs to its end.
    pub stop: Option<&'a AtomicBool>,
}

/// Judge the commit, and publish it where that admits it.
pub fn gate(nix: &dyn Nix, options: &GateOptions) -> Result<GateReport, String> {
    gate_for(nix, options, Caller::default())
}

/// `gate`, with what `caller` adds.
pub fn gate_for(nix: &dyn Nix, options: &GateOptions, caller: Caller) -> Result<GateReport, String> {
    let mut report = judge(nix, options, None, caller)?;
    publish(nix, options, caller, &mut report);
    Ok(report)
}

/// Wait `long` before the next look for what `system` makes, unless told to stop.
fn pause(long: std::time::Duration, system: &str, stop: Option<&AtomicBool>) -> Result<(), String> {
    let until = std::time::Instant::now() + long;
    loop {
        if stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(format!(
                "stopped while it waited for a machine of {system}, before the commit was judged; what was asked of \
                 that machine stands"
            ));
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
    }
}

/// Whether a request that names `named` asks for the check `name`: by its own name, or a
/// member of a family by the family's. One that names none asks for all.
pub(crate) fn names(named: &[String], name: &str) -> bool {
    named.is_empty() || named.iter().any(|asked| runs::is_of(name, asked))
}

/// What a machine's word of its part of a commit is of, in the place of the commit: the
/// commit itself, or a request that named checks, so that what is said of those is not taken
/// for all the target requires. And the checks it named.
fn about(options: &GateOptions, commit: &str, request: Option<&str>) -> Result<(String, Vec<String>), String> {
    let named = match request {
        Some(at) => crate::channel::named_checks(&options.flake, at)?,
        None => vec![],
    };
    Ok(match (request, named.is_empty()) {
        (Some(at), false) => (at.to_owned(), named),
        _ => (commit.to_owned(), named),
    })
}

/// A pass by its record's name, with its outputs.
type PassedAs = (String, Option<provable_judgement::Outputs>);

/// The pass of each required check that is no family, by system and name: what the channel
/// may offer.
type Passed = BTreeMap<(String, String), PassedAs>;

/// What a check consumes, and each check to be keyed with it: a family's members, with the
/// item each is of.
type Units = (BTreeMap<String, Consumed>, Vec<(Spec, Option<Item>)>);

/// The requirement of the check `name` before anything is known of it.
fn unmet(system: &str, name: &str) -> Requirement {
    Requirement {
        kind: "check",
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
    pub target: &'a crate::nix::Target,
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
        let key_inputs = crate::check::key_inputs(spec, system, consumed.clone(), item);
        let key = match key_inputs.key(self.nix.store()) {
            Ok(key) => key,
            Err(error) => {
                requirement.why = Some(format!("it cannot be keyed: {error}"));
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
                    system,
                    local_system: self.local_system,
                    shared_in,
                    unshared: self.unshared,
                };
                (judge_missing(requirement, &missing), None)
            }
            Err(error) => {
                requirement.why = Some(format!("{UNREADABLE_PASS}{error}"));
                (requirement, None)
            }
        }
    }
}

/// The commit a gate is asked of, by its id, whatever name it was given; what it is of the
/// repository; and the flake at it.
type Asked = (String, Option<runs::Subject>, String);

fn asked_of(nix: &dyn Nix, options: &GateOptions) -> Result<Asked, String> {
    let resolved = nix.resolve(&options.flake)?;
    let commit = match (&options.commit, &resolved.head) {
        (Some(commit), _) => commit.clone(),
        (None, Some(head)) => head.clone(),
        (None, None) => {
            return Err(format!(
                "{} is not in a Git repository, so it has no commit to admit",
                options.flake.display()
            ));
        }
    };
    if !resolved.reference.starts_with("git+") {
        return Err(format!(
            "{} is not in a Git repository ({}), so it has no commit to admit",
            options.flake.display(),
            resolved.reference
        ));
    }
    // A snapshot provable made of a working tree or an index is no commit of the history,
    // by whatever name it was given (docs/design.md, A run's subject).
    let subject = nix.subject(&options.flake, &crate::subject::Of::Rev(commit.clone()))?;
    if let Some(snapshot) = subject.as_ref().filter(|subject| !subject.is_commit()) {
        return Err(format!(
            "the gate judges a commit, and this is {}: commit it, then admit",
            snapshot.said()
        ));
    }
    // From here the commit is its id, whatever name it was given: Nix takes no other, and
    // the records and the channel name what was judged, not a branch that moves.
    let commit = subject.as_ref().map_or(commit, |subject| subject.commit.clone());
    let at = at_commit(&resolved.reference, &commit);
    Ok((commit, subject, at))
}

/// The target `options` names, as the flake declares it at `at`, once a record can be named
/// for it.
fn declared_at(nix: &dyn Nix, options: &GateOptions, commit: &str, at: &str) -> Result<crate::nix::Target, String> {
    let mut targets = nix.targets(at)?;
    let Some(target) = targets.remove(&options.target) else {
        return Err(format!(
            "no target named {:?} at {commit}; the flake declares {:?}",
            options.target,
            targets.keys().collect::<Vec<_>>()
        ));
    };
    for (what, text) in [("target", options.target.as_str()), ("commit", commit)] {
        if text.contains('/') || Name::new(text).is_err() {
            return Err(format!("{what} {text:?} cannot name a record"));
        }
    }
    Ok(target)
}

/// How long the gate waits for another system's part: as told, else as the target declares.
/// A gate that publishes nothing makes its own system's part for a gate elsewhere, which is
/// the one that waits: were both to wait, each for the other's passes before sharing its own,
/// neither would have them until one gave up. So it never waits, and never asks.
fn waits(options: &GateOptions, target: &crate::nix::Target) -> Duration {
    match (options.publish, options.wait) {
        (false, _) => Duration::ZERO,
        (true, Some(told)) => told,
        (true, None) => Duration::from_secs(target.wait.unwrap_or(0)),
    }
}

/// Whether the gate may ask another machine for a check: it waits, and `target` requires one
/// of a system that is not `local`.
pub fn may_ask(options: &GateOptions, target: &crate::nix::Target, local: &str) -> bool {
    let mut checks = target.checks.iter();
    !waits(options, target).is_zero() && checks.any(|(system, checks)| system != local && !checks.is_empty())
}

/// What the locks written for `systems` come to. A lock is a requirement like the others, so
/// the decision is of the requirements alone: a lock that could not be written because some
/// build is not held is said by that build.
fn lock_requirements(locks: &[(String, LockOutcome)]) -> impl Iterator<Item = Requirement> {
    locks.iter().filter_map(|(system, lock)| {
        let written = match lock {
            LockOutcome::Written(name) | LockOutcome::Confirmed(name) => Ok(name.to_string()),
            LockOutcome::Conflict(why) => Err(why.clone()),
            LockOutcome::Incomplete | LockOutcome::NotACommit { .. } => return None,
        };
        let written = written.as_ref().map(String::as_str).map_err(String::as_str);
        Some(judge_lock(system, written))
    })
}

type Claimed = Result<crate::claims::Judgement, String>;

/// A gate deciding: everything its admission says but the requirements, and so whether it
/// admits.
struct Deciding<'a> {
    options: &'a GateOptions,
    state: &'a Path,
    commit: &'a str,
    run: &'a str,
    /// The name the admission is recorded by.
    record: &'a Name,
    /// The admission, with no requirement in it yet.
    before: Admission,
}

impl Deciding<'_> {
    fn admission(&self, requirements: Vec<Requirement>) -> Admission {
        Admission {
            at: timestamp(SystemTime::now()),
            admitted: admits(&requirements),
            requirements,
            ..self.before.clone()
        }
    }

    /// What the commit claims, judged from the passes it and its parent stand on.
    fn claims(&self, requirements: &[Requirement]) -> Claimed {
        let given = serde_json::to_value(self.admission(requirements.to_vec())).map_err(|e| e.to_string())?;
        crate::claims::judge_with(
            self.state,
            &self.options.flake,
            &self.options.target,
            self.commit,
            Some((self.record.to_string(), given)),
        )
    }

    /// Decide, and record the admission. Where the target requires something of the commit's
    /// claims (`required`), the gate that publishes judges them first, from the admission as
    /// it would be written, and they are one of its requirements; a gate that only answers
    /// for its system leaves them to that gate. Otherwise they are judged once it is admitted.
    fn decides(
        &self,
        store: &crate::passes::Records,
        mut requirements: Vec<Requirement>,
        required: Option<crate::nix::ClaimsRequired>,
    ) -> Result<(Admission, Option<Claimed>), String> {
        let mut claimed = None;
        if let (Some(required), true, true) = (required, admits(&requirements), self.options.publish) {
            let judgement = self.claims(&requirements);
            let claims = judgement.as_ref().map(|judgement| {
                let judged = judgement.judged.iter();
                judged
                    .map(|claim| (claim.kind.as_str(), claim.said.as_str(), claim.bearing))
                    .collect::<Vec<_>>()
            });
            requirements.push(judge_claims(
                required,
                claims.as_ref().map(Vec::as_slice).map_err(|why| why.as_str()),
            ));
            claimed = Some(judgement);
        }
        let admission = self.admission(requirements);
        provable_records::create(store, self.record, &admission).map_err(|e| format!("{}: {e}", self.record))?;
        if claimed.is_none() && admission.admitted {
            claimed = Some(self.claims(&admission.requirements));
        }
        let claimed = claimed.and_then(|claimed| claimed.and_then(|claims| self.kept(store, claims)).transpose());
        Ok((admission, claimed))
    }

    /// Record what the claims came to beside the admission, when the commit claims anything.
    fn kept(
        &self,
        store: &crate::passes::Records,
        claims: crate::claims::Judgement,
    ) -> Result<Option<crate::claims::Judgement>, String> {
        if claims.judged.is_empty() {
            return Ok(None);
        }
        let name = Name::new(format!("claims/{}/{}.json", self.commit, self.run)).map_err(|e| e.to_string())?;
        provable_records::create(store, &name, &claims).map_err(|e| format!("{name}: {e}"))?;
        Ok(Some(claims))
    }
}

/// A gate that has looked at the passes there are and done nothing yet.
struct Opened<'a> {
    gate: Gate<'a>,
    judging: Judging<'a>,
    /// What the checks came to by those passes.
    checked: (Vec<Requirement>, Passed),
    sharing: Option<&'a Reached>,
    /// The passes: this machine's own, then those shared.
    records: &'a Shared<'a>,
}

/// Open the gate `options` describes on the commit it is asked of, and go on with `then`,
/// which is also given what the commit is of the repository.
fn opened<T>(
    nix: &dyn Nix,
    options: &GateOptions,
    stop: Option<&AtomicBool>,
    then: impl FnOnce(Opened, Option<runs::Subject>) -> Result<T, String>,
) -> Result<T, String> {
    let (commit, subject, at) = asked_of(nix, options)?;
    let target = &declared_at(nix, options, &commit, &at)?;
    let state = provable_observation::sample::state_folder(&options.state)?;
    crate::passes::settle(&state)?;
    let store = crate::passes::Records::new(&state, &options.cache_root);

    let local_system = nix.system()?;
    let builds = Evaluated {
        nix,
        at: &at,
        systems: Default::default(),
    };
    // Where passes are shared, when the target pins keys for them: beside the builds, in the
    // binary cache this run has. A gate that cannot reach it judges from its own passes and
    // says why.
    let sharing: Option<Reached> = (!target.pass_keys.is_empty()).then(|| {
        let declared = builds.of(&local_system).ok().and_then(|builds| builds.binary_cache);
        place_in(options, declared, target)
    });
    let reached = sharing.as_ref().map(Result::as_ref);
    let place = reached.and_then(Result::ok).map(|(place, _)| place);
    let records = Shared::new(&store, place);
    let judging = Judging {
        nix,
        at: &at,
        commit: &commit,
        target,
        local_system: &local_system,
        store: &store,
        records: &records,
        place,
        unshared: reached.and_then(Result::err).map(String::as_str),
    };
    let checked = judging.checks()?;
    let gate = Gate {
        nix,
        options,
        stop,
        target,
        commit: &commit,
        local_system: &local_system,
        state: &state,
        store: &store,
        place,
        builds: &builds,
        wait: waits(options, target),
        began: Instant::now(),
        again: BTreeMap::new(),
        waits: vec![],
        hinted: vec![],
    };
    let opened = Opened {
        gate,
        judging,
        checked,
        sharing: sharing.as_ref(),
        records: &records,
    };
    then(opened, subject)
}

/// Ask now for what the gate would ask for once this machine's own part is done, so that the
/// machines of other systems work while this one does: for each system a check has no pass
/// of yet. The gate finds the request standing. Whether this made one: a request that stood
/// already is not this one's to withdraw.
pub fn ask_ahead(nix: &dyn Nix, options: &GateOptions) -> Result<bool, String> {
    opened(nix, options, None, |Opened { mut gate, checked, .. }, _| {
        let lacked = gate.lacking(&checked.0);
        if lacked.is_empty() {
            return Ok(false);
        }
        let standing = || crate::channel::standing(&options.flake, &options.target, gate.commit, &[]);
        let before = standing();
        let at = gate.ask(&lacked)?;
        eprintln!(
            "provable admit: asked for what {} has no pass of yet ({} at {at})",
            lacked.join(" and "),
            crate::channel::request_reference(&options.target, gate.commit)
        );
        Ok(before != Some(at))
    })
}

/// Judge the commit and record the answer: what `publish` then acts on. With `request`, for a
/// machine that proves for a gate elsewhere, of what the request there asks for: one that
/// names checks is answered for those, and by itself.
pub fn judge(
    nix: &dyn Nix,
    options: &GateOptions,
    request: Option<&str>,
    Caller { stop, .. }: Caller,
) -> Result<GateReport, String> {
    opened(nix, options, stop, |opened, subject| decided(opened, subject, request))
}

/// Wait for what other machines are to prove, decide, and record the answer.
fn decided(opened: Opened, subject: Option<runs::Subject>, request: Option<&str>) -> Result<GateReport, String> {
    let Opened {
        mut gate,
        judging,
        checked,
        sharing,
        records,
    } = opened;
    let (options, target, commit, at) = (gate.options, gate.target, gate.commit, judging.at);
    let (state, store, local_system) = (gate.state, gate.store, gate.local_system);
    let (mut requirements, passed) = gate.passes(&judging, checked)?;
    let built = gate.built()?;
    let (offers, channel) = gate.offers(&passed, &built.entries);
    requirements.extend(offers);
    requirements.extend(built.requirements);
    let run = run_id(SystemTime::now());
    requirements.extend(lock_requirements(&built.locks));
    if target.authorities {
        requirements.push(gate.authorities());
    }
    let record = Name::new(format!("admissions/{}/{commit}/{run}.json", options.target)).map_err(|e| e.to_string())?;
    // What was taken from another machine is kept, so that what those passes saw of their
    // tests can be read here now and later, without asking for them again.
    records.keep()?;
    let deciding = Deciding {
        options,
        state,
        commit,
        run: &run,
        record: &record,
        // Made once the waits are over, so whatever this gate decides, what was refused
        // before it decided is on its record.
        before: gate.undecided(at, &run),
    };
    let (admission, claims) = deciding.decides(store, requirements, target.claims)?;
    let to_publish = (admission.admitted && options.publish).then(|| ToPublish {
        target: target.clone(),
        at: at.to_owned(),
        channel,
        builds: gate.builds.known(local_system),
    });
    // What this gate read from its own folder is shared, whatever it judged: a pass is true
    // of its key, and the machine that gates this commit next may be another.
    let shared = gate.share(sharing, records);
    let answered = gate.answer(sharing, request, &admission);
    // Looked for once the commit is judged, so it can have had no say in that.
    let earlier = subject.as_ref().and_then(|subject| {
        provable_observation::earlier::earlier(state, commit, &subject.tree, local_system, &admission.requirements)
    });
    Ok(GateReport {
        earlier,
        claims,
        unread_claim: crate::claims::unread_of(&options.flake, commit),
        answered,
        recheck_after: target.recheck_after,
        landed: None,
        taken: records.takes(),
        shared,
        trust: next_keys(options, target, &built.keys),
        admission,
        record,
        locks: built.locks,
        channel: None,
        holds: None,
        holds_unrecorded: None,
        no_channel: None,
        to_publish,
        waited: gate.waits,
        hinted: gate.hinted,
    })
}

/// The next step of each list of keys the target pins on its way to post-quantum keys;
/// `built` are those a required build must be signed by.
fn next_keys(options: &GateOptions, target: &crate::nix::Target, built: &[String]) -> Vec<String> {
    let algorithms = |keys: &[String]| -> Vec<String> {
        keys.iter()
            .map(|key| provable_observation::audit::algorithm_of(key))
            .collect()
    };
    let mut next = vec![];
    if target.has_channel() {
        let list = format!("provable.targets.{}.channelKeys", options.target);
        next.extend(migration(Surface::Channel, &algorithms(&target.channel_keys)).next(&list));
    }
    if !built.is_empty() {
        next.extend(migration(Surface::Build, &algorithms(built)).next("provable.binaryCache.publicKeys"));
    }
    next
}

/// The build entries of the flake at a commit: each system's are evaluated once, whoever asks.
struct Evaluated<'a> {
    nix: &'a dyn Nix,
    at: &'a str,
    systems: std::cell::RefCell<BTreeMap<String, Result<crate::nix::Builds, String>>>,
}

impl Evaluated<'_> {
    fn of(&self, system: &str) -> Result<crate::nix::Builds, String> {
        self.systems
            .borrow_mut()
            .entry(system.to_owned())
            .or_insert_with(|| self.nix.builds(self.at, system))
            .clone()
    }

    /// Those of `system`, when anyone asked.
    fn known(&self, system: &str) -> Option<Result<crate::nix::Builds, String>> {
        self.systems.borrow().get(system).cloned()
    }
}

/// Where passes are shared and what writes there, or why that place could not be reached.
type Reached = Result<(Place, Result<Option<provable_trust::Acquired>, String>), String>;

/// A build entry the binary cache holds.
struct Held {
    entry: crate::nix::Entry,
    /// The cache this gate found it in, and what read it.
    cache: String,
    reads: Option<provable_trust::Acquired>,
    /// Where the channel's record says it is fetched from: the address the flake declares
    /// for those who follow (`substituter`), and nothing otherwise. Where this gate read the
    /// cache is this machine's own word for it (its credentials' spelling, a host only it
    /// reaches), and is no part of what is published: a machine that follows says where it
    /// fetches from.
    substituter: String,
}

/// Each declared build entry, by system and name: held, or why it is not.
type Entries = BTreeMap<(String, String), Result<Held, String>>;

/// What the builds a target requires come to.
#[derive(Default)]
struct Built {
    requirements: Vec<Requirement>,
    entries: Entries,
    /// The keys a required build must be signed by.
    keys: Vec<String>,
    locks: Vec<(String, LockOutcome)>,
}

/// What the machines asked have said while a gate waits for their passes, by system.
#[derive(Default)]
struct Heard {
    /// When one said it took the request.
    took: BTreeMap<String, String>,
    /// When one said it has the request and waits for its turn, and for what.
    queued: BTreeMap<String, (String, String)>,
    /// What a machine asked answers ends the wait for its system, whatever it says: its
    /// passes were shared before it answered, so none is still coming (time to explain,
    /// case 58: a gate waited two hours on a machine that had answered in 32 minutes).
    answered: BTreeMap<String, crate::shared::Answer>,
    /// A pass that is shared and cannot be read here is not one that is still coming: it is
    /// there, and waiting longer reads the same thing. How many looks running could not read
    /// one, and why.
    unread: BTreeMap<String, (u32, String)>,
}

impl Heard {
    /// Whether `system` is waited for no more since its pass could not be read three looks
    /// running (time to explain, case 28: a gate waited its whole time on passes it could
    /// not check).
    fn unreadable(&self, system: &str) -> bool {
        self.unread.get(system).is_some_and(|(looks, _)| *looks >= 3)
    }

    /// Hear what each system that `checked` lacks has said since the last look. Each thing
    /// is said once, as it is seen.
    fn listen(&mut self, gate: &Gate, place: &Place, checked: &[Requirement]) {
        let (target, commit) = (&gate.options.target, gate.commit);
        for system in gate.lacking(checked) {
            // The first answer after those read before, and the taking it follows.
            let nth = gate.next_answer(&system);
            if !self.took.contains_key(&system)
                && let Ok(Some(note)) = place.working(target, commit, &system, nth)
            {
                eprintln!(
                    "provable admit: a machine of {system} took the request at {} and is working on it",
                    note.at
                );
                self.took.insert(system.clone(), note.at);
            }
            if !self.took.contains_key(&system)
                && !self.queued.contains_key(&system)
                && let Ok(Some(note)) = place.waiting(target, commit, &system, nth)
            {
                eprintln!(
                    "provable admit: a machine of {system} has the request and waits for its turn, since {} ({})",
                    note.on, note.at
                );
                self.queued.insert(system.clone(), (note.at, note.on));
            }
            if let Ok(answers) = place.answers(target, commit, &system)
                && answers.len() >= nth
                && let Some(answer) = answers.last()
            {
                self.answered.insert(system, answer.clone());
            }
        }
        let cannot: BTreeMap<String, String> = checked
            .iter()
            .filter(|r| !r.met && r.system != gate.local_system)
            .filter_map(|r| {
                let why = r.why.as_deref()?.strip_prefix(UNREADABLE_PASS)?;
                Some((r.system.clone(), why.to_owned()))
            })
            .collect();
        self.unread.retain(|system, _| cannot.contains_key(system));
        for (system, why) in cannot {
            let looked = self.unread.entry(system).or_insert((0, String::new()));
            *looked = (looked.0 + 1, why);
        }
    }

    /// Say in a check's requirement, which is not met, what the machine asked for it said.
    fn explain(&self, requirement: &mut Requirement, local_system: &str) {
        let system = &requirement.system;
        let answer = self.answered.get(system);
        let told = answer.and_then(|answer| {
            answer
                .unmet
                .iter()
                .find(|unmet| unmet.kind == requirement.kind && unmet.name == requirement.name)
        });
        if let Some(unmet) = told {
            requirement.why = Some(format!(
                "the machine of {system} that was asked says it is not met there: {}",
                unmet.why
            ));
            return;
        }
        if system == local_system || self.unread.contains_key(system) {
            return;
        }
        let more = match answer {
            Some(answer) if answer.unmet.is_empty() => under_other_keys(answer),
            Some(_) => return,
            // No answer came: whether a machine ever took the request says which kind of
            // silence it was. A machine whose pass is there and cannot be read here was not
            // silent.
            None => silence(
                system,
                self.took.get(system).map(String::as_str),
                self.queued.get(system),
            ),
        };
        if let Some(why) = &mut requirement.why {
            why.push_str(&format!("; {more}"));
        }
    }

    /// The wait for `system`'s passes, once it is over; `lacking` when some still are.
    fn waited(&self, system: String, lacking: bool, seconds: u64, asked: &Result<String, String>) -> Waited {
        let (answer, unread) = (self.answered.get(&system), self.unread.get(&system));
        Waited {
            other_keys: lacking && unread.is_none() && answer.is_some_and(|answer| answer.unmet.is_empty()),
            held: !lacking,
            taken: self.took.get(&system).cloned(),
            waits: self.queued.get(&system).cloned(),
            said: match (answer, unread) {
                (Some(answer), _) if !answer.unmet.is_empty() => Some(answer.said()),
                (answered, Some((_, why))) if answered.is_some() || self.unreadable(&system) => Some(format!(
                    "a pass it shared cannot be read here, so no longer wait would help: {why}"
                )),
                (Some(answer), None) if lacking => Some(under_other_keys(answer)),
                _ => None,
            },
            system,
            seconds,
            asked: asked.clone(),
            passes: true,
        }
    }
}

/// A gate at work: what it judges, with what, and what it has asked of other machines.
struct Gate<'a> {
    nix: &'a dyn Nix,
    options: &'a GateOptions,
    stop: Option<&'a AtomicBool>,
    target: &'a crate::nix::Target,
    commit: &'a str,
    local_system: &'a str,
    state: &'a Path,
    store: &'a crate::passes::Records,
    /// Where passes are shared, when that can be reached.
    place: Option<&'a Place>,
    builds: &'a Evaluated<'a>,
    /// How long it waits for other machines, in all, and since when: what waiting for
    /// passes used is gone when builds are waited for.
    wait: Duration,
    began: Instant,
    /// Each system whose machine refused the commit in an answer this machine has already
    /// refused it on, with how many answers there are: whoever runs the gate once more has
    /// read that, and asks for another (docs/design.md, Executors). One not read yet is read.
    again: BTreeMap<String, (usize, crate::shared::Answer)>,
    waits: Vec<Waited>,
    hinted: Vec<(String, Result<(), String>)>,
}

impl Gate<'_> {
    /// The systems, but this machine's, that a check in `checked` lacks a pass of.
    fn lacking(&self, checked: &[Requirement]) -> Vec<String> {
        let mut systems: Vec<String> = checked
            .iter()
            .filter(|r| !r.met && r.system != self.local_system)
            .map(|r| r.system.clone())
            .collect();
        systems.dedup();
        systems
    }

    /// Which answer of `system`'s is the first that this gate has not read before.
    fn next_answer(&self, system: &str) -> usize {
        self.again.get(system).map_or(0, |(read, _)| *read) + 1
    }

    fn read_before(&self, system: &str) -> Option<(usize, crate::shared::Answer)> {
        let answers = self.place?.answers(&self.options.target, self.commit, system).ok()?;
        let last = answers.last()?;
        refused_here(self.state, &self.options.target, self.commit, last).then(|| (answers.len(), last.clone()))
    }

    /// Ask the machines of `systems` for their part, and tell them to look now: each would
    /// look by itself within its interval. One that refused the commit before is asked again.
    fn ask(&mut self, systems: &[String]) -> Result<String, String> {
        let mut anew = vec![];
        for system in systems.iter().filter(|system| !self.again.contains_key(*system)) {
            anew.extend(self.read_before(system).map(|read| (system.clone(), read)));
        }
        self.again.extend(anew.iter().cloned());
        let after: Vec<String> = self
            .again
            .iter()
            .map(|(system, (_, refusal))| format!("{system} refused it at {}", refusal.at))
            .collect();
        let asked = signers(self.options, self.target).and_then(|signers| {
            want(
                &self.options.flake,
                &self.options.target,
                self.commit,
                &after,
                &signers.publication(self.target),
            )
        });
        if asked.is_err() {
            // Nobody was asked, so no other answer is coming: the one there is what is read.
            for (system, _) in &anew {
                self.again.remove(system);
            }
            return asked;
        }
        self.hinted.extend(crate::hint::send(&self.options.hints));
        for (system, (_, refusal)) in &anew {
            eprintln!(
                "provable admit: the machine of {system} refused this commit at {}, which this machine has read; asked \
                 again: {}",
                refusal.at,
                refusal.said()
            );
        }
        asked
    }

    /// Say that a wait begins and for what, on standard error: a gate that says nothing for
    /// minutes looks stuck.
    fn say_wait(&self, lacks: &str, asked: &Result<String, String>) {
        let asked = match asked {
            Ok(at) => format!(
                "asked for it ({} at {at})",
                crate::channel::request_reference(&self.options.target, self.commit)
            ),
            Err(why) => format!("no machine was asked ({why})"),
        };
        eprintln!(
            "provable admit: {lacks}; {asked}; waiting up to {}s",
            self.wait.as_secs()
        );
    }

    /// What the checks the target requires come to, once what other machines are to prove
    /// was waited for. A required check of a system this machine is not passes on a machine
    /// of that system, which is asked as for a build (the same signed request) and waited
    /// for, when the gate was told how long: what is waited for is a pass under the key this
    /// evaluation names, shared and signed by a key the target pins.
    fn passes(
        &mut self,
        judging: &Judging,
        (mut checked, mut passed): (Vec<Requirement>, Passed),
    ) -> Result<(Vec<Requirement>, Passed), String> {
        let lacked = self.lacking(&checked);
        let Some(place) = self.place.filter(|_| !self.wait.is_zero() && !lacked.is_empty()) else {
            return Ok((checked, passed));
        };
        let asked = self.ask(&lacked);
        self.say_wait(
            &format!("no pass is shared for a check of {}", lacked.join(", ")),
            &asked,
        );
        let mut heard = Heard::default();
        loop {
            heard.listen(self, place, &checked);
            let waiting_on = self
                .lacking(&checked)
                .iter()
                .any(|system| !heard.answered.contains_key(system) && !heard.unreadable(system));
            if !waiting_on || self.began.elapsed() >= self.wait {
                // An answer is given after that machine's passes are shared: the ones it
                // made are there now, and are read before this gate judges.
                if !heard.answered.is_empty() {
                    (checked, passed) = judging.checks()?;
                }
                break;
            }
            pause(self.options.wait_poll.min(self.wait), &lacked.join(" and "), self.stop)?;
            // Judged again while the wait lasts: what is shared is read anew each time.
            (checked, passed) = judging.checks()?;
        }
        for requirement in checked.iter_mut().filter(|r| !r.met) {
            heard.explain(requirement, self.local_system);
        }
        let still = self.lacking(&checked);
        let seconds = self.began.elapsed().as_secs();
        for system in lacked {
            let lacking = still.contains(&system);
            self.waits.push(heard.waited(system, lacking, seconds, &asked));
        }
        Ok((checked, passed))
    }

    /// Wait for what the binary cache lacks of `needed`, outputs of `system`'s: that machine
    /// is asked (a signed request where the channel is published), when the gate was told
    /// how long to wait. Nothing reaches out to that machine, and what is waited for is the
    /// output paths this evaluation names, so no build of another commit ends the wait. None
    /// when nothing was waited for.
    fn wait_for_builds(
        &mut self,
        system: &str,
        needed: &[String],
        cache: &crate::nix::BinaryCache,
    ) -> Result<Option<Waited>, String> {
        let nix = self.nix;
        let lacks = || {
            nix.cache_missing(&cache.url, needed, cache.reads.as_ref())
                .is_ok_and(|missing| !missing.is_empty())
        };
        if system == self.local_system || self.wait.is_zero() || !lacks() {
            return Ok(None);
        }
        let asked = self.ask(&[system.to_owned()]);
        self.say_wait(&format!("the binary cache lacks a build for {system}"), &asked);
        let began = Instant::now();
        // As for passes: what that machine says is unmet there is not coming. Its answer
        // follows its builds, so they are looked for once more after it.
        let nth = self.next_answer(system);
        let refusal = || {
            let answers = self.place?.answers(&self.options.target, self.commit, system).ok()?;
            let last = answers.last().filter(|_| answers.len() >= nth)?;
            (!last.unmet.is_empty()).then(|| last.said())
        };
        let (mut held, mut said) = (false, None);
        while !held && said.is_none() && self.began.elapsed() < self.wait {
            pause(self.options.wait_poll.min(self.wait), system, self.stop)?;
            said = refusal();
            held = !lacks();
        }
        let waited = Waited {
            other_keys: false,
            system: system.to_owned(),
            seconds: began.elapsed().as_secs(),
            asked,
            held,
            passes: false,
            said: said.filter(|_| !held),
            taken: None,
            waits: None,
        };
        self.waits.push(waited.clone());
        Ok(Some(waited))
    }

    /// Whether the binary cache holds what `entry` makes, wholly there and signed.
    fn is_held(&self, entry: &crate::nix::Entry, cache: &crate::nix::BinaryCache) -> Result<(), String> {
        if entry.drv != entry.drv_without_revision {
            return Err("it reads the flake's revision or time".to_owned());
        }
        let outputs: Vec<String> = entry.outputs.values().cloned().collect();
        let missing = self
            .nix
            .cache_missing(&cache.url, &outputs, cache.reads.as_ref())
            .map_err(|error| format!("the binary cache could not be asked: {error}"))?;
        if !missing.is_empty() {
            // A store that refuses the key answers as one that lacks the path.
            let refuses = cache.reads.as_ref().map(|reads| {
                format!(
                    " (or it did not let this machine read as {}: a store that refuses a key says the same)",
                    reads.used()
                )
            });
            return Err(format!(
                "the binary cache {} lacks {missing:?}; run provable prove --builds{}",
                cache.url,
                refuses.unwrap_or_default()
            ));
        }
        self.nix
            .read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref())
            .map_err(|error| format!("the binary cache's copy does not verify: {error}"))
    }

    /// What the builds the target requires come to, of every system: a required build of
    /// another system is made on a machine of that system, and waited for.
    fn built(&mut self) -> Result<Built, String> {
        let mut built = Built::default();
        for (system, names) in &self.target.builds {
            let builds = self.builds.of(system)?;
            let of = |name: &String| (system.clone(), name.clone());
            let cache = match self.options.cache.apply(builds.binary_cache.clone()) {
                Ok(applied) => applied.cache,
                Err(why) => {
                    let entries = builds.entries.iter();
                    built
                        .entries
                        .extend(entries.map(|entry| (of(&entry.name), Err(why.clone()))));
                    built.requirements.extend(names.iter().map(|name| Requirement {
                        kind: "build",
                        system: system.clone(),
                        name: name.clone(),
                        why: Some(why.clone()),
                        ..Default::default()
                    }));
                    continue;
                }
            };
            for key in &cache.public_keys {
                if !built.keys.contains(key) {
                    built.keys.push(key.clone());
                }
            }
            let needed: Vec<String> = builds
                .entries
                .iter()
                .filter(|entry| names.contains(&entry.name) && entry.drv == entry.drv_without_revision)
                .flat_map(|entry| entry.outputs.values().cloned())
                .collect();
            let waited = self.wait_for_builds(system, &needed, &cache)?;
            let waited_for = |said: String| match &waited {
                Some(waited) => format!("{said}, {}", waited.after()),
                None => said,
            };
            // Every declared entry is looked at, so the lock can be written when all are held.
            let mut held = BTreeMap::new();
            for entry in &builds.entries {
                let status = self.is_held(entry, &cache);
                let declared = builds.binary_cache.as_ref();
                let entry_held = status.clone().map(|()| Held {
                    entry: entry.clone(),
                    cache: cache.url.clone(),
                    reads: cache.reads.clone(),
                    substituter: declared
                        .and_then(|declared| declared.substituter.clone())
                        .unwrap_or_default(),
                });
                built.entries.insert(of(&entry.name), entry_held);
                held.insert(entry.name.clone(), status);
            }
            for name in names {
                // What the cache's answer comes to is the judgement crate's to say; what was
                // waited for to get it is said beside it.
                let status = held.get(name);
                let mut requirement = judge_build(system, name, self.commit, status, &cache.url, &cache.public_keys);
                if status.is_some() {
                    requirement.evidence = requirement.evidence.map(&waited_for);
                    requirement.why = requirement.why.map(&waited_for);
                }
                built.requirements.push(requirement);
            }
            let lock = match held.values().all(Result::is_ok) {
                true => write_lock(
                    self.store,
                    self.commit,
                    system,
                    &builds.source,
                    &cache.url,
                    &builds.entries,
                )?,
                false => LockOutcome::Incomplete,
            };
            built.locks.push((system.clone(), lock));
        }
        Ok(built)
    }

    /// What the target's channel offers, and whether each offer may be made: the outputs of a
    /// check the target requires, as its pass at this commit names them, or a build entry it
    /// requires, as this commit evaluates it; and it is in the store: the channel names exact
    /// bytes. The facts are found here (what is in the store, its hash); whether they make an
    /// offer is judged from them, and the offer is made only of one that is met.
    fn offers(&self, passed: &Passed, entries: &Entries) -> (Vec<Requirement>, Channel) {
        let mut requirements = vec![];
        let mut channel = Channel {
            project: self.target.project.clone(),
            target: self.options.target.clone(),
            commit: self.commit.to_owned(),
            systems: BTreeMap::new(),
            source: None,
        };
        for (system, offers) in &self.target.channel {
            for (name, offered) in offers {
                let unmet = Requirement {
                    kind: "channel",
                    system: system.clone(),
                    name: name.clone(),
                    ..Default::default()
                };
                let (requirement, offer) = match offered {
                    Offered::Check(check) => {
                        self.check_offer(unmet, check, passed.get(&(system.clone(), check.clone())))
                    }
                    Offered::Build { build } => {
                        self.build_offer(unmet, build, entries.get(&(system.clone(), build.clone())))
                    }
                };
                if let (true, Some(offer)) = (requirement.met, offer) {
                    let system = channel.systems.entry(system.clone()).or_default();
                    system.offers.insert(name.clone(), offer);
                }
                requirements.push(requirement);
            }
        }
        (requirements, channel)
    }

    fn check_offer(
        &self,
        unmet: Requirement,
        check: &str,
        pass: Option<&(String, Option<provable_judgement::Outputs>)>,
    ) -> (Requirement, Option<Offer>) {
        let system = unmet.system.clone();
        let outputs = pass.and_then(|(_, outputs)| outputs.as_ref());
        let in_store = outputs.is_some_and(|outputs| Path::new(&outputs.path).exists());
        let hashed = outputs
            .filter(|_| in_store)
            .map(|outputs| self.nix.nar_hash(&outputs.path));
        let required = self.target.checks.get(&system);
        let requirement = judge_check_offer(
            unmet,
            &CheckOffer {
                check,
                system: &system,
                required: required.is_some_and(|names| names.iter().any(|name| name == check)),
                pass: pass.map(|(pass, outputs)| {
                    let path = outputs.as_ref().map(|outputs| outputs.path.as_str());
                    (pass.as_str(), path)
                }),
                in_store,
                hashed: hashed.as_ref(),
            },
        );
        let offer = match (pass, outputs, hashed) {
            (Some((pass, _)), Some(outputs), Some(Ok(nar_hash))) => Some(Offer::Check {
                check: check.to_owned(),
                path: outputs.path.clone(),
                nar_hash,
                pass: pass.clone(),
            }),
            _ => None,
        };
        (requirement, offer)
    }

    fn build_offer(
        &self,
        unmet: Requirement,
        build: &str,
        held: Option<&Result<Held, String>>,
    ) -> (Requirement, Option<Offer>) {
        let system = unmet.system.clone();
        let local = system == self.local_system;
        let out = |held: &'_ Held| held.entry.outputs.get("out").cloned();
        let path = held.and_then(|held| held.as_ref().ok()).and_then(out);
        let required = self.target.builds.get(&system);
        let mut requirement = judge_build_offer(
            unmet,
            &BuildOffer {
                build,
                system: &system,
                commit: self.commit,
                required: required.is_some_and(|names| names.iter().any(|name| name == build)),
                held: held.map(|held| match held {
                    Err(why) => Err(why.as_str()),
                    Ok(held) => Ok(HeldBuild {
                        out: path.as_deref(),
                        cache: held.cache.as_str(),
                        // The channel's flake names the path and fetches nothing. For this
                        // machine's system it must be here; another system's is fetched from
                        // the cache by a machine of that system.
                        local,
                        in_store: path.as_ref().is_some_and(|path| Path::new(path).exists()),
                    }),
                }),
            },
        );
        let (Some(Ok(held)), Some(path), true) = (held, &path, requirement.met) else {
            return (requirement, None);
        };
        // The hash of what the path holds, which what fetches it compares with: this
        // machine's own store has it for its own system, and the cache its record of
        // another's.
        let paths = std::slice::from_ref(path);
        let hashed = match local {
            true => self.nix.nar_hashes(None, paths, None),
            false => self.nix.nar_hashes(Some(&held.cache), paths, held.reads.as_ref()),
        };
        let hashed = hashed.and_then(|hashes| {
            let hash = hashes.get(path).cloned();
            hash.ok_or_else(|| format!("no store said what {path} holds"))
        });
        match hashed {
            Ok(nar_hash) => {
                let offer = Offer::Build {
                    build: build.to_owned(),
                    path: path.clone(),
                    drv: held.entry.drv.clone(),
                    binary_cache: held.substituter.clone(),
                    nar_hash,
                };
                (requirement, Some(offer))
            }
            Err(why) => {
                requirement.met = false;
                requirement.why = Some(format!(
                    "the hash of what {path} holds could not be read, so the channel cannot name it: {why}"
                ));
                (requirement, None)
            }
        }
    }

    /// The commit's declared authorities, where the target requires that its lock stand on
    /// its parent's: no key new or replaced that a key already trusted did not endorse.
    fn authorities(&self) -> Requirement {
        use crate::authorities::{LOCK, Lock};
        let (flake, commit) = (&self.options.flake, self.commit);
        let lock_at = |revision: &str| -> Result<Lock, String> {
            let listed = crate::git::git(flake, &["ls-tree", revision, "--", LOCK])?;
            if listed.trim().is_empty() {
                return Ok(Lock::default());
            }
            let lock = crate::git::given(flake, &[], &["show", &format!("{revision}:{LOCK}")])?;
            Lock::parse(lock.as_bytes()).map_err(|e| format!("{LOCK} at {revision}: {e}"))
        };
        let parent = format!("{commit}^");
        let parent = crate::git::git(flake, &["rev-parse", "--verify", "--quiet", &parent]).ok();
        let judged = lock_at(commit).and_then(|at_commit| {
            let at_parent = match &parent {
                Some(parent) => lock_at(parent)?,
                None => Lock::default(),
            };
            crate::authorities::judge(&at_parent, &at_commit)
        });
        judge_authorities(LOCK, judged)
    }

    /// The admission of this gate's commit before it is decided: what it is of, what it was
    /// judged from and what it waited for.
    fn undecided(&self, at: &str, run: &str) -> Admission {
        Admission {
            refusals: self.refusals(),
            target: self.options.target.clone(),
            commit: self.commit.to_owned(),
            evaluated: at.to_owned(),
            run: run.to_owned(),
            at: String::new(),
            admitted: false,
            requirements: vec![],
            require_confined: self.target.require_confined,
            channel_keys: self.target.has_channel().then(|| self.target.channel_keys.clone()),
            shared: self.place.map(|place| SharedFrom {
                url: place.url.clone(),
                keys: place.keys.clone(),
                read_authority: place.reads.as_ref().map(|reads| reads.authority.clone()),
            }),
            waited: self.waits.iter().map(WaitedFor::from).collect(),
        }
    }

    /// Each time a machine of another system refused the commit in an answer it shared.
    fn refusals(&self) -> Vec<Refusal> {
        let mut refusals = vec![];
        let Some(place) = self.place else {
            return refusals;
        };
        let systems = self.target.checks.keys().chain(self.target.builds.keys());
        let elsewhere: BTreeSet<&String> = systems.filter(|system| *system != self.local_system).collect();
        for system in elsewhere {
            match place.answers(&self.options.target, self.commit, system) {
                Ok(answers) => {
                    let refused = answers.iter().filter(|answer| !answer.unmet.is_empty());
                    refusals.extend(refused.map(|answer| Refusal {
                        system: system.clone(),
                        at: answer.at.clone(),
                        said: answer.said(),
                    }));
                }
                Err(why) => eprintln!(
                    "provable admit: whether a machine of {system} refused this commit is not on this admission's \
                     record: its answers cannot be read: {why}"
                ),
            }
        }
        refusals
    }

    /// Share this machine's own passes that `records` read, where the target names who signs
    /// them; none when it neither pins keys for shared passes nor names one.
    fn share(&self, sharing: Option<&Reached>, records: &Shared) -> Option<Result<Sharing, String>> {
        let (reached, authority) = match (sharing, &self.target.pass_authority) {
            (None, Some(authority)) => {
                return Some(Err(format!(
                    "the target names {authority:?} to sign shared passes (passAuthority) and pins no key for them (passKeys), so no gate would take one"
                )));
            }
            (Some(Err(why)), _) => return Some(Err(why.clone())),
            (None, None) | (Some(Ok(_)), None) => return None,
            (Some(Ok(reached)), Some(authority)) => (reached, authority),
        };
        let (place, writes) = reached;
        let share_own = || {
            let signer = pass_signer(self.options, authority)?;
            let own = records.own();
            let writes = match own.is_empty() {
                true => None,
                false => writes.clone()?,
            };
            let mut sharing = share(self.store, place, writes.as_ref(), &signer, &own)?;
            // And what this machine saw of them when it ran them again.
            sharing.rechecks = crate::shared::share_rechecks(self.store, place, writes.as_ref(), &signer, &own)?;
            Ok(sharing)
        };
        Some(share_own())
    }

    /// A gate that publishes nothing answers for its system, once its passes are shared: the
    /// gate elsewhere that waits on them learns from it that they are there, or that they are
    /// not coming and why. Whether the answer was written; none for a gate that publishes.
    fn answer(
        &self,
        sharing: Option<&Reached>,
        request: Option<&str>,
        admission: &Admission,
    ) -> Option<Result<bool, String>> {
        let (Some(Ok((place, writes))), Some(authority), false) =
            (sharing, &self.target.pass_authority, self.options.publish)
        else {
            return None;
        };
        let answer = || {
            let signer = pass_signer(self.options, authority)?;
            let (about, named) = about(self.options, self.commit, request)?;
            let asked_for = |r: &Requirement| named.is_empty() || r.kind == "check" && names(&named, &r.name);
            let unmet: Vec<crate::shared::Unmet> = admission
                .requirements
                .iter()
                .filter(|r| !r.met && r.system == self.local_system && r.kind != "channel" && asked_for(r))
                .map(|r| crate::shared::Unmet {
                    kind: r.kind.into(),
                    name: r.name.clone(),
                    // Why there is no pass, and for a check, how its newest run here ended:
                    // the gate that asked cannot read this machine's records.
                    why: match (r.kind, failed_here(self.state, &r.name)) {
                        ("check", Some(failed)) => {
                            format!("{failed}. The gate there: {}", r.why.clone().unwrap_or_default())
                        }
                        _ => r.why.clone().unwrap_or_default(),
                    },
                })
                .collect();
            crate::shared::answer(
                place,
                writes.clone()?.as_ref(),
                &signer,
                (&self.options.target, &about, self.local_system),
                admission.at.clone(),
                unmet,
            )
        };
        Some(answer())
    }
}

/// Say that this machine has taken the request for its system's part of a commit of the
/// target, and is working on it: a signed note where its passes are shared, which the gate
/// that asked reads while it waits. It judges nothing and runs nothing. Whether the note was
/// written: not when one is there already, and not for a target that names no one to sign
/// shared passes, which has no gate elsewhere reading them.
pub fn taking(nix: &dyn Nix, options: &GateOptions, request: Option<&str>) -> Result<bool, String> {
    says(nix, options, request, crate::shared::working)
}

/// Say, where [`taking`] does, that this machine has the request and waits for its turn,
/// and what it waits on.
pub fn waiting(nix: &dyn Nix, options: &GateOptions, request: Option<&str>, on: &str) -> Result<bool, String> {
    says(nix, options, request, |place, writes, signer, part, at| {
        crate::shared::waiting(place, writes, signer, part, at, on.to_owned())
    })
}

/// The commit `options` names, by its id; the flake at it; and the target as it declares it.
pub(crate) fn target_at(nix: &dyn Nix, options: &GateOptions) -> Result<(String, String, crate::nix::Target), String> {
    let (commit, _, at) = asked_of(nix, options)?;
    let target = declared_at(nix, options, &commit, &at)?;
    Ok((commit, at, target))
}

/// Where `target`'s passes are shared, as this machine has it, and how it writes there.
pub(crate) fn place_of(nix: &dyn Nix, options: &GateOptions, at: &str, target: &crate::nix::Target) -> Reached {
    let builds = nix.builds(at, &nix.system()?).ok();
    place_in(options, builds.and_then(|builds| builds.binary_cache), target)
}

/// The same, where the binary cache the flake declares is known.
fn place_in(
    options: &GateOptions,
    declared: Option<crate::nix::DeclaredCache>,
    target: &crate::nix::Target,
) -> Reached {
    let applied = options.cache.apply(declared)?;
    let place = Place {
        objects: crate::objects::Objects::of(&applied.cache.url)?,
        url: applied.cache.url.clone(),
        reads: applied.cache.reads.clone(),
        keys: target.pass_keys.clone(),
        project: target.project.clone(),
    };
    Ok((place, applied.cache.writes))
}

/// Have `say` keep a signed note about this machine's part of the commit.
fn says(
    nix: &dyn Nix,
    options: &GateOptions,
    request: Option<&str>,
    say: impl FnOnce(&Place, Option<&provable_trust::Acquired>, &Key, (&str, &str, &str), String) -> Result<bool, String>,
) -> Result<bool, String> {
    let (commit, at, target) = target_at(nix, options)?;
    let (Some(authority), false) = (&target.pass_authority, target.pass_keys.is_empty()) else {
        return Ok(false);
    };
    let system = nix.system()?;
    let (place, writes) = place_of(nix, options, &at, &target)?;
    let writes = writes?;
    let signer = pass_signer(options, authority)?;
    say(
        &place,
        writes.as_ref(),
        &signer,
        (&options.target, &about(options, &commit, request)?.0, &system),
        timestamp(SystemTime::now()),
    )
}

/// The keys a gate signs with, as this machine has them: the authority the target names (a key file, a key its hardware holds, or a sealed key,
/// unsealed until this value goes), and the co-signer the target names.
pub(crate) struct Signers {
    /// The channel's authority; a sealed key stays unsealed for as long as this is.
    held: Option<crate::channel::Held>,
    cosign: Option<Key>,
}

impl Signers {
    pub(crate) fn publication<'a>(&'a self, target: &'a crate::nix::Target) -> Publication<'a> {
        Publication {
            project: target.project.as_deref(),
            remote: target.channel_remote.as_deref(),
            key: self.held.as_ref().and_then(|held| held.key.as_deref()),
            hardware: self.held.as_ref().and_then(|held| held.hardware.as_ref()),
            keys: &target.channel_keys,
            cosign: self.cosign.as_ref(),
            onto: None,
            turn: None,
        }
    }
}

pub(crate) fn signers(options: &GateOptions, target: &crate::nix::Target) -> Result<Signers, String> {
    let routes = &options.cache.routes;
    let held = match &target.channel_authority {
        Some(authority) => Some(crate::channel::Held::of(routes, authority, "the channel's authority")?),
        None => None,
    };
    // The co-signer the target names, as this machine has it: a key its hardware holds.
    let cosigner = target.channel_cosigner.as_ref().map(|name| routes.key(name));
    let cosign = cosigner
        .transpose()
        .map_err(|refusal| format!("the channel's co-signer: {refusal}"))?;
    Ok(Signers { held, cosign })
}

/// The key this machine signs shared passes with: the authority the target names, as a key
/// its hardware holds.
fn pass_signer(options: &GateOptions, authority: &str) -> Result<Key, String> {
    options.cache.routes.key(authority).map_err(|refusal| match refusal {
        // Another machine may be the one meant to share: this one is then as it should be.
        provable_trust::Refusal::NoRoute { .. } => {
            format!("the authority that signs shared passes: {refusal}, unless only another machine is to share them")
        }
        _ => format!("the authority that signs shared passes: {refusal}"),
    })
}

/// Say how a take ended where the repository's channel is published: on its taken ref for
/// the input, signed as its channel is (`crate::channel::publish_taken`). Nothing is said
/// by a repository whose target names no `channelRemote`, which publishes nowhere: none.
pub fn say_taken(
    nix: &dyn Nix,
    options: &GateOptions,
    took: &crate::channel::Took,
) -> Result<Option<crate::channel::TookSaid>, String> {
    // The flake as the take's commit has it, when the gate was given one, and not as the
    // checkout has become.
    let resolved = nix.resolve(&options.flake)?;
    let reference = match &options.commit {
        Some(commit) => at_commit(&resolved.reference, commit),
        None => resolved.reference,
    };
    let targets = nix.targets(&reference)?;
    let Some(target) = targets
        .get(&options.target)
        .filter(|target| target.channel_remote.is_some())
    else {
        return Ok(None);
    };
    let signers = signers(options, target)?;
    crate::channel::publish_taken(&options.flake, took, &signers.publication(target)).map(Some)
}
