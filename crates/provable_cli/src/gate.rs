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
use crate::channel::{Channel, Offer, Publication, Published, Source, publish, source_reference, source_url, want};
use crate::check::run_id;
use crate::check::{consumed_from_passes, member_spec, members_from_passes, named};
use crate::nix::{CacheOverride, Nix, Offered, at_commit};
use crate::order::order;
use crate::shared::{Place, Shared, Sharing, Signer, share};
use provable_judgement::{
    Admission, BuildOffer, CheckOffer, Found, HeldBuild, Manifest, Missing, Refusal, Requirement, SharedFrom,
    WaitedFor, admits, explain, find_pass, judge_authorities, judge_build, judge_build_offer, judge_check_offer,
    judge_claims, judge_landing, judge_lock, judge_missing, judge_pass, pass_name, since,
};
use provable_records::Name;
use provable_steps::{State, runs, timestamp};
use provable_trust::algorithms::{Surface, migration};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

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
    pub earlier: Option<crate::earlier::Earlier>,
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
        && fs::read_dir(state.join("admissions").join(target).join(commit))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|record| serde_json::from_slice::<serde_json::Value>(&fs::read(record.path()).ok()?).ok())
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
        let said = crate::events::read(&run.events(name)).unwrap_or_default();
        if let Some(tests) = crate::events::tests(&said)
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

pub fn gate(nix: &dyn Nix, options: &GateOptions) -> Result<GateReport, String> {
    gate_of(nix, options, None, Caller::default())
}

/// `gate`, with what `caller` adds.
pub fn gate_for(nix: &dyn Nix, options: &GateOptions, caller: Caller) -> Result<GateReport, String> {
    gate_of(nix, options, None, caller)
}

/// `gate`, for a machine that proves for a gate elsewhere, of what the request at `request`
/// asks for: a request that names checks is answered for those, and by itself.
pub fn gate_request(nix: &dyn Nix, options: &GateOptions, request: &str) -> Result<GateReport, String> {
    gate_of(nix, options, Some(request), Caller::default())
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
    let asks = |asked: &String| {
        name.strip_prefix(asked.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    named.is_empty() || named.iter().any(asks)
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

/// The pass of each required check that is no family, by system and name, with its outputs:
/// what the channel may offer.
type Passed = BTreeMap<(String, String), (String, Option<provable_judgement::Outputs>)>;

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
        let Judging {
            nix,
            target,
            commit,
            store,
            records,
            place,
            ..
        } = *self;
        let mut requirements = vec![];
        let mut passed: Passed = BTreeMap::new();
        for (system, names) in &target.checks {
            let specs = nix.checks_at(self.at, system)?;
            // What each check consumes must be well formed before any key can be known.
            let ordered = order(&specs);
            for name in names {
                let unmet = |name: &str| Requirement {
                    kind: "check",
                    system: system.clone(),
                    name: name.to_owned(),
                    ..Default::default()
                };
                let Some((declared, item)) = named(&specs, name) else {
                    let mut requirement = unmet(name);
                    requirement.why = Some(format!("no check {name:?} is declared for {system} at {commit}"));
                    requirements.push(requirement);
                    continue;
                };
                // A consumer's key holds its producers' outputs, which their passes name, and a
                // family's members are the items of its producer's outputs, which that pass's
                // manifest lists: nothing runs to learn either. A family is required member by
                // member.
                let known = ordered.clone().and_then(|_| {
                    let consumed = consumed_from_passes(records, nix.store(), &specs, system, declared)?;
                    if declared.each.is_empty() {
                        return Ok((consumed, vec![(declared.clone(), None)]));
                    }
                    let members: Vec<_> = members_from_passes(records, nix.store(), &specs, system, declared)?
                        .into_iter()
                        .filter(|member| item.is_none_or(|item| member.item.name == item))
                        .map(|member| (member_spec(declared, &member), Some(member.item)))
                        .collect();
                    if members.is_empty() {
                        return Err(format!("{} has no such item", declared.name));
                    }
                    Ok((consumed, members))
                });
                let (consumed, units) = match known {
                    Ok(known) => known,
                    Err(why) => {
                        let mut requirement = unmet(name);
                        requirement.why = Some(format!("its key cannot be known: {why}"));
                        requirements.push(requirement);
                        continue;
                    }
                };
                for (spec, item) in &units {
                    let mut requirement = unmet(&spec.name);
                    let key_inputs = crate::check::key_inputs(spec, system, consumed.clone(), item.clone());
                    let key = match key_inputs.key(nix.store()) {
                        Ok(key) => key,
                        Err(error) => {
                            requirement.why = Some(format!("it cannot be keyed: {error}"));
                            requirements.push(requirement);
                            continue;
                        }
                    };
                    let found = find_pass(records, &key);
                    // What was seen of the key since its pass: this machine's runs of it
                    // again, and, for a pass taken from another machine, the runs shared
                    // beside it, each signed by a pinned key. A pass made elsewhere is run
                    // again elsewhere, so this machine's own state says nothing of it. Each
                    // run once, in the order they began (a run's id begins with its time).
                    let mut runs: BTreeMap<String, crate::check::Recheck> =
                        crate::check::rechecks(store, &key.to_string())
                            .into_iter()
                            .map(|(_, recheck)| (recheck.run.clone(), recheck))
                            .collect();
                    let here: std::collections::BTreeSet<String> = runs.keys().cloned().collect();
                    let mut unseen = None;
                    if let (Some(_), Some(place)) = (records.taken(&pass_name(&key)), place) {
                        match place.observed(&key.to_string()) {
                            Ok(shared) => {
                                for recheck in shared {
                                    runs.entry(recheck.run.clone()).or_insert(recheck);
                                }
                            }
                            Err(why) => unseen = Some(why),
                        }
                    }
                    let seen = since(runs.into_values().map(|recheck| (recheck.run, recheck.agreed)));
                    match found {
                        // What the pass and the runs since come to is the judgement crate's
                        // to say; finding them was this function's.
                        Ok(Some(pass)) => {
                            requirement = judge_pass(
                                requirement,
                                &Found {
                                    check: &spec.name,
                                    key: &key,
                                    pass: &pass,
                                    since: &seen,
                                    here: &here,
                                    unseen: unseen.as_deref(),
                                    signed_by: records.taken(&pass_name(&key)),
                                    shared_in: place.map(|place| place.url.as_str()),
                                    host: spec.host,
                                    require_confined: target.require_confined,
                                },
                            );
                            if requirement.met && item.is_none() {
                                let named = (pass_name(&key).to_string(), pass.outputs.clone());
                                passed.insert((system.clone(), spec.name.clone()), named);
                            }
                        }
                        Ok(None) => {
                            // The gate builds nothing, so inputs that are a derivation's output may
                            // not be in the store to compare.
                            let explained = Manifest::of(Path::new(&spec.inputs))
                                .map_err(|error| format!("its inputs {} cannot be read: {error}", spec.inputs))
                                .and_then(|manifest| {
                                    explain(store, &key_inputs, &manifest)
                                        .map_err(|error| format!("earlier passes unreadable: {error}"))
                                });
                            requirement = judge_missing(
                                requirement,
                                &Missing {
                                    key: &key,
                                    explained,
                                    system,
                                    local_system: self.local_system,
                                    shared_in: place.map(|place| place.url.as_str()),
                                    unshared: self.unshared,
                                },
                            );
                        }
                        Err(error) => requirement.why = Some(format!("{UNREADABLE_PASS}{error}")),
                    }
                    requirements.push(requirement);
                }
            }
        }
        Ok((requirements, passed))
    }
}

fn gate_of(
    nix: &dyn Nix,
    options: &GateOptions,
    request: Option<&str>,
    Caller { onto, turn, stop }: Caller,
) -> Result<GateReport, String> {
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
    let targets = nix.targets(&at)?;
    let Some(target) = targets.get(&options.target) else {
        let known: Vec<_> = targets.keys().collect();
        return Err(format!(
            "no target named {:?} at {commit}; the flake declares {known:?}",
            options.target
        ));
    };
    let segment = |what: &str, text: &str| {
        if text.contains('/') || Name::new(text).is_err() {
            Err(format!("{what} {text:?} cannot name a record"))
        } else {
            Ok(())
        }
    };
    segment("target", &options.target)?;
    // How long to wait for another system's part: as told, else as the target declares. A
    // gate that publishes nothing makes its own system's part for a gate elsewhere, which
    // is the one that waits: were both to wait, each for the other's passes before sharing
    // its own, neither would have them until one gave up. So it never waits, and never asks.
    let wait = match (options.publish, options.wait) {
        (false, _) => std::time::Duration::ZERO,
        (true, Some(told)) => told,
        (true, None) => std::time::Duration::from_secs(target.wait.unwrap_or(0)),
    };
    segment("commit", &commit)?;

    fs::create_dir_all(&options.state).map_err(|e| format!("{}: {e}", options.state.display()))?;
    let state = options
        .state
        .canonicalize()
        .map_err(|e| format!("{}: {e}", options.state.display()))?;
    let ignore = state.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n").map_err(|e| format!("{}: {e}", ignore.display()))?;
    }
    crate::passes::settle(&state)?;
    let store = crate::passes::Records::new(&state, &options.cache_root);

    let mut requirements = vec![];
    let local_system = nix.system()?;
    // Each system's builds are evaluated once, whoever asks.
    let evaluated: std::cell::RefCell<BTreeMap<String, Result<crate::nix::Builds, String>>> = Default::default();
    let builds_of = |system: &str| -> Result<crate::nix::Builds, String> {
        evaluated
            .borrow_mut()
            .entry(system.to_owned())
            .or_insert_with(|| nix.builds(&at, system))
            .clone()
    };
    // Where passes are shared, when the target pins keys for them: beside the builds, in the
    // binary cache this run has. A gate that cannot reach it judges from its own passes and
    // says why.
    let sharing = (!target.pass_keys.is_empty()).then(|| {
        let declared = builds_of(&local_system).ok().and_then(|builds| builds.binary_cache);
        let applied = options.cache.apply(declared, nix)?;
        let place = Place {
            objects: crate::objects::Objects::of(&applied.cache.url)?,
            url: applied.cache.url.clone(),
            reads: applied.cache.reads.clone(),
            keys: target.pass_keys.clone(),
            project: target.project.clone(),
        };
        Ok::<_, String>((place, applied.cache.writes))
    });
    let place = sharing
        .as_ref()
        .and_then(|sharing| sharing.as_ref().ok())
        .map(|(place, _)| place);
    // The passes: this machine's own, then those shared.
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
        unshared: match &sharing {
            Some(Err(why)) => Some(why.as_str()),
            _ => None,
        },
    };
    // Judged again while a wait for another system's passes lasts: what is shared is read
    // anew each time.
    let judge_checks = || judging.checks();
    let (mut checked, mut passed) = judge_checks()?;

    let mut locks = vec![];
    let mut waits = vec![];
    let mut hinted = vec![];
    // A required check of a system this machine is not passes on a machine of that system,
    // which is asked as for a build (the same signed request) and waited for, when the gate
    // was told how long: what is waited for is a pass under the key this evaluation names,
    // shared and signed by a key the target pins.
    let waits_began = std::time::Instant::now();
    let lacking = |checked: &[Requirement]| -> Vec<String> {
        let mut systems: Vec<String> = checked
            .iter()
            .filter(|r| !r.met && r.system != local_system)
            .map(|r| r.system.clone())
            .collect();
        systems.dedup();
        systems
    };
    let lacked = lacking(&checked);
    // Each system whose machine refused the commit in an answer this machine has already
    // refused it on, with how many answers there are: whoever runs the gate once more has
    // read that, and asks for another (docs/design.md, Executors). One not read yet is read.
    let mut again: BTreeMap<String, (usize, crate::shared::Answer)> = BTreeMap::new();
    let ask = |again: &BTreeMap<String, (usize, crate::shared::Answer)>| {
        let after: Vec<String> = again
            .iter()
            .map(|(system, (_, refusal))| format!("{system} refused it at {}", refusal.at))
            .collect();
        signers(options, target).and_then(|signers| {
            want(
                &options.flake,
                &options.target,
                &commit,
                &after,
                &signers.publication(target),
            )
        })
    };
    let read_before = |system: &String| -> Option<(usize, crate::shared::Answer)> {
        let answers = place?.answers(&options.target, &commit, system).ok()?;
        let last = answers.last()?;
        refused_here(&state, &options.target, &commit, last).then(|| (answers.len(), last.clone()))
    };
    let say_again = |system: &String, refusal: &crate::shared::Answer| {
        eprintln!(
            "provable admit: the machine of {system} refused this commit at {}, which this machine has read; asked \
             again: {}",
            refusal.at,
            refusal.said()
        );
    };
    if !wait.is_zero() && !lacked.is_empty() && place.is_some() {
        for system in &lacked {
            again.extend(read_before(system).map(|read| (system.clone(), read)));
        }
        let asked = ask(&again);
        if asked.is_ok() {
            hinted.extend(crate::hint::send(&options.hints));
            for (system, (_, refusal)) in &again {
                say_again(system, refusal);
            }
        } else {
            // Nobody was asked, so no other answer is coming: the one there is what is read.
            again.clear();
        }
        eprintln!(
            "provable admit: no pass is shared for a check of {}; {}; waiting up to {}s",
            lacked.join(", "),
            match &asked {
                Ok(at) => format!(
                    "asked for it ({} at {at})",
                    crate::channel::request_reference(&options.target, &commit)
                ),
                Err(why) => format!("no machine was asked ({why})"),
            },
            wait.as_secs()
        );
        // What a machine asked answers ends the wait for its system, whatever it says: its
        // passes were shared before it answered, so none is still coming (time to explain,
        // case 58: a gate waited two hours on a machine that had answered in 32 minutes).
        let mut said: BTreeMap<String, crate::shared::Answer> = BTreeMap::new();
        // And a pass that is shared and cannot be read here is not one that is still coming:
        // it is there, and waiting longer reads the same thing. A system whose pass could
        // not be read three looks running is waited for no more (time to explain, case 28:
        // a gate waited its whole time on passes it could not check).
        let mut unread: BTreeMap<String, (u32, String)> = BTreeMap::new();
        let settled_unread = |unread: &BTreeMap<String, (u32, String)>, system: &String| {
            unread.get(system).is_some_and(|(looks, _)| *looks >= 3)
        };
        // When a machine of each system said it took the request: said once, as it is seen.
        let mut took: BTreeMap<String, String> = BTreeMap::new();
        // And when one said it has the request and waits for its turn, and for what.
        let mut queued: BTreeMap<String, (String, String)> = BTreeMap::new();
        loop {
            for system in lacking(&checked) {
                // The first answer after those read before, and the taking it follows.
                let nth = again.get(&system).map_or(0, |(read, _)| *read) + 1;
                if !took.contains_key(&system)
                    && let Some(Ok(Some(note))) =
                        place.map(|place| place.working(&options.target, &commit, &system, nth))
                {
                    eprintln!(
                        "provable admit: a machine of {system} took the request at {} and is working on it",
                        note.at
                    );
                    took.insert(system.clone(), note.at);
                }
                if !took.contains_key(&system)
                    && !queued.contains_key(&system)
                    && let Some(Ok(Some(note))) =
                        place.map(|place| place.waiting(&options.target, &commit, &system, nth))
                {
                    eprintln!(
                        "provable admit: a machine of {system} has the request and waits for its turn, since {} ({})",
                        note.on, note.at
                    );
                    queued.insert(system.clone(), (note.at, note.on));
                }
                if let Some(Ok(answers)) = place.map(|place| place.answers(&options.target, &commit, &system))
                    && answers.len() >= nth
                    && let Some(answer) = answers.last()
                {
                    said.insert(system, answer.clone());
                }
            }
            let cannot: BTreeMap<String, String> = checked
                .iter()
                .filter(|r| !r.met && r.system != local_system)
                .filter_map(|r| {
                    let why = r.why.as_deref()?.strip_prefix(UNREADABLE_PASS)?;
                    Some((r.system.clone(), why.to_owned()))
                })
                .collect();
            unread.retain(|system, _| cannot.contains_key(system));
            for (system, why) in cannot {
                let looked = unread.entry(system).or_insert((0, String::new()));
                *looked = (looked.0 + 1, why);
            }
            let waiting_on = lacking(&checked)
                .into_iter()
                .any(|system| !said.contains_key(&system) && !settled_unread(&unread, &system));
            if !waiting_on || waits_began.elapsed() >= wait {
                // An answer is given after that machine's passes are shared: the ones it
                // made are there now, and are read before this gate judges.
                if !said.is_empty() {
                    (checked, passed) = judge_checks()?;
                }
                break;
            }
            pause(options.wait_poll.min(wait), &lacked.join(" and "), stop)?;
            (checked, passed) = judge_checks()?;
        }
        // Each check that machine says did not pass there says so, in its words.
        for requirement in checked.iter_mut().filter(|r| !r.met) {
            let told = said.get(&requirement.system).and_then(|answer| {
                answer
                    .unmet
                    .iter()
                    .find(|unmet| unmet.kind == requirement.kind && unmet.name == requirement.name)
            });
            if let Some(unmet) = told {
                requirement.why = Some(format!(
                    "the machine of {} that was asked says it is not met there: {}",
                    requirement.system, unmet.why
                ));
            } else if requirement.system != local_system
                && !unread.contains_key(&requirement.system)
                && let Some(why) = &mut requirement.why
            {
                let system = &requirement.system;
                let more = match said.get(system) {
                    Some(answer) if answer.unmet.is_empty() => under_other_keys(answer),
                    Some(_) => continue,
                    // No answer came: whether a machine ever took the request says which
                    // kind of silence it was. A machine whose pass is there and cannot be
                    // read here was not silent.
                    None => silence(system, took.get(system).map(String::as_str), queued.get(system)),
                };
                why.push_str(&format!("; {more}"));
            }
        }
        let still = lacking(&checked);
        for system in lacked {
            waits.push(Waited {
                other_keys: still.contains(&system)
                    && !unread.contains_key(&system)
                    && said.get(&system).is_some_and(|answer| answer.unmet.is_empty()),
                held: !still.contains(&system),
                taken: took.get(&system).cloned(),
                waits: queued.get(&system).cloned(),
                said: match (said.get(&system), unread.get(&system)) {
                    (Some(answer), _) if !answer.unmet.is_empty() => Some(answer.said()),
                    (answered, Some((_, why))) if answered.is_some() || settled_unread(&unread, &system) => Some(
                        format!("a pass it shared cannot be read here, so no longer wait would help: {why}"),
                    ),
                    (Some(answer), None) if still.contains(&system) => Some(under_other_keys(answer)),
                    _ => None,
                },
                system,
                seconds: waits_began.elapsed().as_secs(),
                asked: asked.clone(),
                passes: true,
            });
        }
    }
    requirements.extend(checked);
    let mut build_requirements = vec![];
    // The keys a required build must be signed by, for what is said of their algorithms.
    let mut pinned_for_builds: Vec<String> = vec![];
    // Each declared entry the binary cache holds, with that cache: what the channel may offer.
    // Each build entry held: the entry, the cache this gate found it in, and the address
    // the channel's record gives for it, which is none unless the flake declares one.
    type Held = (crate::nix::Entry, String, String, Option<provable_trust::Acquired>);
    let mut built: BTreeMap<(String, String), Result<Held, String>> = BTreeMap::new();
    for (system, names) in &target.builds {
        let builds = builds_of(system)?;
        let cache = match options.cache.apply(builds.binary_cache.clone(), nix) {
            Ok(applied) => applied.cache,
            Err(why) => {
                for entry in &builds.entries {
                    built.insert((system.clone(), entry.name.clone()), Err(why.clone()));
                }
                for name in names {
                    build_requirements.push(Requirement {
                        kind: "build",
                        system: system.clone(),
                        name: name.clone(),
                        met: false,
                        evidence: None,
                        why: Some(why.clone()),
                        ..Default::default()
                    });
                }
                continue;
            }
        };
        for key in &cache.public_keys {
            if !pinned_for_builds.contains(key) {
                pinned_for_builds.push(key.clone());
            }
        }
        // A required build for a system this machine is not is made on a machine of that
        // system, which is asked (a signed request where the channel is published) and
        // waited for, when the gate was told how long: nothing reaches out to that machine,
        // and what is waited for is the output paths this evaluation names, so no build
        // of another commit ends the wait.
        let mut waiting = None;
        if *system != local_system && !wait.is_zero() {
            let needed: Vec<String> = builds
                .entries
                .iter()
                .filter(|entry| names.contains(&entry.name) && entry.drv == entry.drv_without_revision)
                .flat_map(|entry| entry.outputs.values().cloned())
                .collect();
            let lacks = || {
                nix.cache_missing(&cache.url, &needed, cache.reads.as_ref())
                    .is_ok_and(|missing| !missing.is_empty())
            };
            if lacks() {
                // Asked again here too, when only a build is lacking.
                let anew = match again.contains_key(system) {
                    true => None,
                    false => read_before(system),
                };
                again.extend(anew.clone().map(|read| (system.clone(), read)));
                let asked = ask(&again);
                // Whoever builds is told to look now; it would look by itself within its
                // interval.
                if asked.is_ok() {
                    hinted.extend(crate::hint::send(&options.hints));
                    if let Some((_, refusal)) = &anew {
                        say_again(system, refusal);
                    }
                } else if anew.is_some() {
                    again.remove(system);
                }
                // Said when the wait begins, on standard error: a gate that says nothing for
                // minutes looks stuck.
                eprintln!(
                    "provable admit: the binary cache lacks a build for {system}; {}; waiting up to {}s",
                    match &asked {
                        Ok(at) => format!(
                            "asked for it ({} at {at})",
                            crate::channel::request_reference(&options.target, &commit)
                        ),
                        Err(why) => format!("no machine was asked ({why})"),
                    },
                    wait.as_secs()
                );
                let began = std::time::Instant::now();
                let mut held = false;
                // As for passes: what that machine says is unmet there is not coming. Its
                // answer follows its builds, so they are looked for once more after it.
                let nth = again.get(system).map_or(0, |(read, _)| *read) + 1;
                let refusal = || {
                    let answers = place?.answers(&options.target, &commit, system).ok()?;
                    let last = answers.last().filter(|_| answers.len() >= nth)?;
                    (!last.unmet.is_empty()).then(|| last.said())
                };
                let mut said = None;
                // One wait's length for the whole gate: what waiting for passes used is gone.
                while said.is_none() && waits_began.elapsed() < wait {
                    pause(options.wait_poll.min(wait), system, stop)?;
                    said = refusal();
                    if !lacks() {
                        held = true;
                        break;
                    }
                }
                let said = said.filter(|_| !held);
                let waited = Waited {
                    other_keys: false,
                    system: system.clone(),
                    seconds: began.elapsed().as_secs(),
                    asked,
                    held,
                    passes: false,
                    said,
                    taken: None,
                    waits: None,
                };
                waiting = Some(waited.clone());
                waits.push(waited);
            }
        }
        let waited_for = |said: String| match &waiting {
            Some(waited) => format!(
                "{said}, after waiting {}s for a machine of {} to build it{}",
                waited.seconds,
                waited.system,
                match (&waited.asked, &waited.said) {
                    (Err(why), _) => format!(" (none was asked: {why})"),
                    (Ok(_), Some(unmet)) => format!(", which says it does not meet: {unmet}"),
                    (Ok(_), None) => String::new(),
                }
            ),
            None => said,
        };
        // Every declared entry is looked at, so the lock can be written when all are held.
        let mut held = std::collections::BTreeMap::new();
        for entry in &builds.entries {
            let outputs: Vec<String> = entry.outputs.values().cloned().collect();
            let status = if entry.drv != entry.drv_without_revision {
                Err("it reads the flake's revision or time".to_owned())
            } else {
                match nix.cache_missing(&cache.url, &outputs, cache.reads.as_ref()) {
                    Err(error) => Err(format!("the binary cache could not be asked: {error}")),
                    // A store that refuses the key answers as one that lacks the path.
                    Ok(missing) if !missing.is_empty() => Err(format!(
                        "the binary cache {} lacks {missing:?}; run provable prove --builds{}",
                        cache.url,
                        match &cache.reads {
                            Some(reads) => format!(
                                " (or it did not let this machine read as {}: a store that refuses a key says the same)",
                                reads.used()
                            ),
                            None => String::new(),
                        }
                    )),
                    Ok(_) => nix
                        .read_back(&cache.url, &cache.public_keys, &outputs, cache.reads.as_ref())
                        .map_err(|error| format!("the binary cache's copy does not verify: {error}")),
                }
            };
            // What the record says a consumer fetches it from: the address the flake
            // declares for those who follow (`substituter`), and nothing otherwise. Where
            // this gate read the cache is this machine's own word for it (its credentials'
            // spelling, a host only it reaches), and is no part of what is published: a
            // machine that follows says where it fetches from.
            let read_from = builds
                .binary_cache
                .as_ref()
                .and_then(|declared| declared.substituter.clone())
                .unwrap_or_default();
            let offered = status
                .clone()
                .map(|()| (entry.clone(), cache.url.clone(), read_from, cache.reads.clone()));
            built.insert((system.clone(), entry.name.clone()), offered);
            held.insert(entry.name.clone(), status);
        }
        for name in names {
            // What the cache's answer comes to is the judgement crate's to say; what was
            // waited for to get it is said beside it.
            let declared = held.contains_key(name);
            let mut requirement = judge_build(system, name, &commit, held.get(name), &cache.url, &cache.public_keys);
            if declared {
                requirement.evidence = requirement.evidence.map(&waited_for);
                requirement.why = requirement.why.map(&waited_for);
            }
            build_requirements.push(requirement);
        }
        let lock = if held.values().all(Result::is_ok) {
            write_lock(&store, &commit, system, &builds.source, &cache.url, &builds.entries)?
        } else {
            LockOutcome::Incomplete
        };
        locks.push((system.clone(), lock));
    }

    // Each offer of the channel is the outputs of a check the target requires, as its pass
    // at this commit names them, or a build entry it requires, as this commit evaluates it,
    // and it is in the store: the channel names exact bytes.
    let local = nix.system()?;
    let mut channel = Channel {
        project: target.project.clone(),
        target: options.target.clone(),
        commit: commit.clone(),
        systems: BTreeMap::new(),
        source: None,
    };
    for (system, offers) in &target.channel {
        for (name, offered) in offers {
            let unmet = Requirement {
                kind: "channel",
                system: system.clone(),
                name: name.clone(),
                ..Default::default()
            };
            // The facts are found here (what is in the store, its hash); whether they make
            // an offer is judged from them, and the offer is made only of one that is met.
            let (requirement, offer) = match offered {
                Offered::Check(check) => {
                    let pass = passed.get(&(system.clone(), check.clone()));
                    let outputs = pass.and_then(|(_, outputs)| outputs.as_ref());
                    let in_store = outputs.is_some_and(|outputs| Path::new(&outputs.path).exists());
                    let hashed = outputs.filter(|_| in_store).map(|outputs| nix.nar_hash(&outputs.path));
                    let requirement = judge_check_offer(
                        unmet,
                        &CheckOffer {
                            check,
                            system,
                            required: target.checks.get(system).is_some_and(|names| names.contains(check)),
                            pass: pass.map(|(pass, outputs)| {
                                (pass.as_str(), outputs.as_ref().map(|outputs| outputs.path.as_str()))
                            }),
                            in_store,
                            hashed: hashed.as_ref(),
                        },
                    );
                    let offer = match (pass, outputs, hashed) {
                        (Some((pass, _)), Some(outputs), Some(Ok(nar_hash))) => Some(Offer::Check {
                            check: check.clone(),
                            path: outputs.path.clone(),
                            nar_hash,
                            pass: pass.clone(),
                        }),
                        _ => None,
                    };
                    (requirement, offer)
                }
                Offered::Build { build } => {
                    let held = built.get(&(system.clone(), build.clone()));
                    let requirement = judge_build_offer(
                        unmet,
                        &BuildOffer {
                            build,
                            system,
                            commit: &commit,
                            required: target.builds.get(system).is_some_and(|names| names.contains(build)),
                            held: held.map(|held| match held {
                                Err(why) => Err(why.as_str()),
                                Ok((entry, cache, _, _)) => {
                                    let out = entry.outputs.get("out").map(String::as_str);
                                    Ok(HeldBuild {
                                        out,
                                        cache: cache.as_str(),
                                        // The channel's flake names the path and fetches
                                        // nothing. For this machine's system it must be
                                        // here; another system's is fetched from the cache
                                        // by a machine of that system.
                                        local: *system == local,
                                        in_store: out.is_some_and(|path| Path::new(path).exists()),
                                    })
                                }
                            }),
                        },
                    );
                    let mut requirement = requirement;
                    let offer = match held {
                        Some(Ok((entry, cache, read_from, reads))) if requirement.met => {
                            entry.outputs.get("out").and_then(|path| {
                                // The hash of what the path holds, which what fetches it
                                // compares with: this machine's own store has it for its own
                                // system, and the cache its record of another's.
                                let paths = std::slice::from_ref(path);
                                let hashed = match *system == local {
                                    true => nix.nar_hashes(None, paths, None),
                                    false => nix.nar_hashes(Some(cache), paths, reads.as_ref()),
                                };
                                match hashed.and_then(|hashes| {
                                    hashes
                                        .get(path)
                                        .cloned()
                                        .ok_or_else(|| format!("no store said what {path} holds"))
                                }) {
                                    Ok(nar_hash) => Some(Offer::Build {
                                        build: build.clone(),
                                        path: path.clone(),
                                        drv: entry.drv.clone(),
                                        binary_cache: read_from.clone(),
                                        nar_hash,
                                    }),
                                    Err(why) => {
                                        requirement.met = false;
                                        requirement.why = Some(format!(
                                            "the hash of what {path} holds could not be read, so the channel cannot name it: {why}"
                                        ));
                                        None
                                    }
                                }
                            })
                        }
                        _ => None,
                    };
                    (requirement, offer)
                }
            };
            if let (true, Some(offer)) = (requirement.met, offer) {
                channel
                    .systems
                    .entry(system.clone())
                    .or_default()
                    .offers
                    .insert(name.clone(), offer);
            }
            requirements.push(requirement);
        }
    }
    requirements.extend(build_requirements);

    let run = run_id(SystemTime::now());
    // A lock is a requirement like the others, so the decision is of the requirements alone:
    // a lock that could not be written because some build is not held is said by that build.
    for (system, lock) in &locks {
        let written = match lock {
            LockOutcome::Written(name) | LockOutcome::Confirmed(name) => Ok(name.to_string()),
            LockOutcome::Conflict(why) => Err(why.clone()),
            LockOutcome::Incomplete | LockOutcome::NotACommit { .. } => continue,
        };
        requirements.push(judge_lock(
            system,
            written.as_ref().map(String::as_str).map_err(String::as_str),
        ));
    }
    // The commit's declared authorities, where the target requires that its lock stand on
    // its parent's: no key new or replaced that a key already trusted did not endorse.
    if target.authorities {
        let lock_at = |revision: &str| -> Result<crate::authorities::Lock, String> {
            let path = crate::authorities::LOCK;
            let listed = crate::git::git(&options.flake, &["ls-tree", revision, "--", path])?;
            match listed.trim().is_empty() {
                true => Ok(crate::authorities::Lock::default()),
                false => crate::authorities::Lock::parse(
                    crate::git::given(&options.flake, &[], &["show", &format!("{revision}:{path}")])?.as_bytes(),
                )
                .map_err(|e| format!("{path} at {revision}: {e}")),
            }
        };
        let parent = crate::git::git(
            &options.flake,
            &["rev-parse", "--verify", "--quiet", &format!("{commit}^")],
        )
        .ok();
        let judged = lock_at(&commit).and_then(|at_commit| {
            let at_parent = match &parent {
                Some(parent) => lock_at(parent)?,
                None => crate::authorities::Lock::default(),
            };
            crate::authorities::judge(&at_parent, &at_commit)
        });
        requirements.push(judge_authorities(crate::authorities::LOCK, judged));
    }
    let record = Name::new(format!("admissions/{}/{commit}/{run}.json", options.target)).map_err(|e| e.to_string())?;
    // Read once the waits are over, so whatever this gate decides, what was refused before
    // it decided is on its record.
    let mut refusals = vec![];
    let elsewhere: BTreeSet<&String> = target
        .checks
        .keys()
        .chain(target.builds.keys())
        .filter(|system| **system != local_system)
        .collect();
    for (place, system) in place
        .iter()
        .flat_map(|place| elsewhere.iter().map(move |system| (place, *system)))
    {
        match place.answers(&options.target, &commit, system) {
            Ok(answers) => {
                refusals.extend(
                    answers
                        .iter()
                        .filter(|answer| !answer.unmet.is_empty())
                        .map(|answer| Refusal {
                            system: system.clone(),
                            at: answer.at.clone(),
                            said: answer.said(),
                        }),
                )
            }
            Err(why) => eprintln!(
                "provable admit: whether a machine of {system} refused this commit is not on this admission's \
                 record: its answers cannot be read: {why}"
            ),
        }
    }
    // What was taken from another machine is kept, so that what those passes saw of their
    // tests can be read here now and later, without asking for them again.
    records.keep()?;
    let admission_of = |requirements: Vec<Requirement>| Admission {
        refusals: refusals.clone(),
        target: options.target.clone(),
        commit: commit.clone(),
        evaluated: at.clone(),
        run: run.clone(),
        at: timestamp(SystemTime::now()),
        admitted: admits(&requirements),
        requirements,
        require_confined: target.require_confined,
        channel_keys: target.has_channel().then(|| target.channel_keys.clone()),
        shared: place.map(|place| SharedFrom {
            url: place.url.clone(),
            keys: place.keys.clone(),
            read_authority: place.reads.as_ref().map(|reads| reads.authority.clone()),
        }),
        waited: waits.iter().map(WaitedFor::from).collect(),
    };
    // What the commit claims, judged from the passes it and its parent stand on. Where the
    // target requires something of its claims, the gate that publishes judges them before
    // it decides, from the admission as it would be written, and they are one of its
    // requirements; a gate that only answers for its system leaves them to that gate.
    let judge = |requirements: &[Requirement]| {
        let given = serde_json::to_value(admission_of(requirements.to_vec())).map_err(|e| e.to_string())?;
        crate::claims::judge_with(
            &state,
            &options.flake,
            &options.target,
            &commit,
            Some((record.to_string(), given)),
        )
    };
    let mut judged = None;
    if let (Some(required), true, true) = (target.claims, admits(&requirements), options.publish) {
        let judgement = judge(&requirements);
        let claims = judgement.as_ref().map(|judgement| {
            judgement
                .judged
                .iter()
                .map(|claim| (claim.kind.as_str(), claim.said.as_str(), claim.bearing))
                .collect::<Vec<_>>()
        });
        requirements.push(judge_claims(
            required,
            claims.as_ref().map(Vec::as_slice).map_err(|why| why.as_str()),
        ));
        judged = Some(judgement);
    }
    let admission = admission_of(requirements);
    let admitted = admission.admitted;
    provable_records::create(&store, &record, &admission).map_err(|e| format!("{record}: {e}"))?;
    // Recorded beside the admission when the commit claims anything: judged above, or now
    // that it is admitted.
    let claims = match judged {
        Some(judged) => Some(judged),
        None if admitted => Some(judge(&admission.requirements)),
        None => None,
    }
    .and_then(|judged| {
        judged
            .and_then(|judgement| {
                if judgement.judged.is_empty() {
                    return Ok(None);
                }
                let name = Name::new(format!("claims/{commit}/{run}.json")).map_err(|e| e.to_string())?;
                provable_records::create(&store, &name, &judgement).map_err(|e| format!("{name}: {e}"))?;
                Ok(Some(judgement))
            })
            .transpose()
    });
    // An admitted commit moves the target's channel, forward only.
    // A target that declares something of a channel and has none publishes nothing, and
    // that is said: silence there reads as a channel that moved.
    let declared = target.of_no_channel();
    let no_channel = (admitted && options.publish && !declared.is_empty()).then(|| {
        format!(
            "provable.targets.{} names {} and has no channel: it offers nothing (channel.<system>) and does not give its source (channelSource)",
            options.target,
            declared.join(", ")
        )
    });
    let may_land = || judge_landing(&commit, &admission.requirements).filter(|_| admitted && options.publish);
    let channel = may_land().filter(|_| target.has_channel()).map(|may| {
        let message = format!("{} at {commit}\n\nAdmitted by {record}.", options.target);
        let signers = signers(options, target)?;
        let to = crate::channel::Publication {
            onto: onto.or(target.land.as_ref()),
            turn,
            ..signers.publication(target)
        };
        // The commit's own outputs, when the channel gives them: named and fingerprinted
        // from one more evaluation of the commit, nothing built.
        let source = match &target.channel_source {
            None => Ok(None),
            Some(declared) => source_url(&options.flake, to.remote).and_then(|url| {
                let given = nix.outputs_at(&at_commit(&resolved.reference, &commit))?;
                Ok(Some(Source {
                    url,
                    reference: source_reference(&options.target),
                    code: declared.code.clone().unwrap_or_else(|| given.nar_hash.clone()),
                    nar_hash: given.nar_hash,
                    outputs: given.names,
                    packages: given.packages,
                }))
            }),
        };
        let source =
            source.map_err(|why| format!("the commit's own outputs (channelSource) could not be named: {why}"))?;
        let channel = Channel {
            source,
            ..channel.clone()
        };
        publish(nix, &options.flake, &options.cache_root, may, &channel, &message, &to)
    });
    // What the channel holds in the binary cache is said there each time it is published,
    // so the cache's collection keeps it (docs/design.md, What the binary cache keeps). A
    // channel that offers no build has nothing there, and needs no cache.
    let nothing_there = || {
        crate::channel::held(&options.flake, &options.target)
            .is_ok_and(|held| held.is_some_and(|(_, paths)| paths.is_empty()))
    };
    let holds = match &channel {
        Some(Ok(Published::Moved { .. } | Published::Unchanged { .. })) if !nothing_there() => {
            let wrote = (|| {
                let declared = builds_of(&local_system).ok().and_then(|builds| builds.binary_cache);
                let applied = options.cache.apply(declared, nix)?;
                let objects = crate::objects::Objects::of(&applied.cache.url)?;
                let writes = applied.cache.writes?;
                let repository = source_url(&options.flake, target.channel_remote.as_deref())?;
                crate::holds::write(&options.flake, &repository, &options.target, &objects, writes.as_ref())?
                    .map(|(name, holds)| (objects.named(&name), holds))
                    .ok_or_else(|| "the target's channel names nothing yet".to_owned())
            })();
            Some(crate::holds::HoldsSaid::of(&options.target, &commit, wrote))
        }
        _ => None,
    };
    // The channel is published by now: a record that cannot be written is said and undoes
    // nothing.
    let holds_unrecorded = holds.as_ref().and_then(|said| {
        Name::new(format!("holds/{}/{commit}/{run}.json", options.target))
            .map_err(|e| e.to_string())
            .and_then(|name| provable_records::create(&store, &name, said).map_err(|e| format!("{name}: {e}")))
            .err()
    });
    // Nobody waits any more for what this admission answers. A request left standing asks
    // for what is already answered, so not withdrawing one is said and undoes nothing.
    if admitted
        && options.publish
        && let Some(remote) = target.channel_remote.as_deref()
        && let Err(why) = crate::channel::withdraw(&options.flake, &options.target, &commit, remote)
    {
        eprintln!("provable admit: {why}");
    }
    // A channel that moved has machines to tell.
    if matches!(&channel, Some(Ok(Published::Moved { .. }))) {
        hinted.extend(crate::hint::send(&options.hints));
    }
    let algorithms =
        |keys: &[String]| -> Vec<String> { keys.iter().map(|key| crate::audit::algorithm_of(key)).collect() };
    let mut trust = vec![];
    if target.has_channel() {
        let list = format!("provable.targets.{}.channelKeys", options.target);
        trust.extend(migration(Surface::Channel, &algorithms(&target.channel_keys)).next(&list));
    }
    if !pinned_for_builds.is_empty() {
        trust
            .extend(migration(Surface::Build, &algorithms(&pinned_for_builds)).next("provable.binaryCache.publicKeys"));
    }
    // What this gate read from its own folder is shared, whatever it judged: a pass is true
    // of its key, and the machine that gates this commit next may be another.
    let shared = match (&sharing, &target.pass_authority) {
        (None, Some(authority)) => Some(Err(format!(
            "the target names {authority:?} to sign shared passes (passAuthority) and pins no key for them (passKeys), so no gate would take one"
        ))),
        (None, None) | (Some(Ok(_)), None) => None,
        (Some(Err(why)), _) => Some(Err(why.clone())),
        (Some(Ok((place, writes))), Some(authority)) => Some(pass_signer(options, authority).and_then(|signer| {
            let own = records.own();
            let writes = match (writes, own.is_empty()) {
                (_, true) => None,
                (Ok(writes), _) => writes.clone(),
                (Err(why), _) => return Err(why.clone()),
            };
            let mut sharing = share(&store, place, writes.as_ref(), &signer, &own)?;
            // And what this machine saw of them when it ran them again.
            sharing.rechecks = crate::shared::share_rechecks(&store, place, writes.as_ref(), &signer, &own)?;
            Ok(sharing)
        })),
    };
    // A gate that publishes nothing answers for its system, once its passes are shared: the
    // gate elsewhere that waits on them learns from it that they are there, or that they are
    // not coming and why.
    let answered = match (options.publish, &sharing, &target.pass_authority) {
        (false, Some(Ok((place, writes))), Some(authority)) => {
            Some(pass_signer(options, authority).and_then(|signer| {
                let (about, named) = about(options, &commit, request)?;
                let asked_for = |r: &Requirement| named.is_empty() || r.kind == "check" && names(&named, &r.name);
                let unmet: Vec<crate::shared::Unmet> = admission
                    .requirements
                    .iter()
                    .filter(|r| !r.met && r.system == local_system && r.kind != "channel" && asked_for(r))
                    .map(|r| crate::shared::Unmet {
                        kind: r.kind.into(),
                        name: r.name.clone(),
                        // Why there is no pass, and for a check, how its newest run here
                        // ended: the gate that asked cannot read this machine's records.
                        why: match (r.kind, failed_here(&state, &r.name)) {
                            ("check", Some(failed)) => {
                                format!("{failed}. The gate there: {}", r.why.clone().unwrap_or_default())
                            }
                            _ => r.why.clone().unwrap_or_default(),
                        },
                    })
                    .collect();
                let writes = writes.clone()?;
                crate::shared::answer(
                    place,
                    writes.as_ref(),
                    &signer,
                    (&options.target, &about, &local_system),
                    admission.at.clone(),
                    unmet,
                )
            }))
        }
        _ => None,
    };
    // An admitted commit lands where the target says. Where the channel moved, the branch
    // moved with it and this finds it there; a target with no channel lands here.
    let landed = match (&target.land, may_land(), &channel) {
        // Where the channel cannot follow, the branch does not go.
        (Some(land), Some(_), Some(Ok(Published::NotAfter { reference, names }))) => Some(Err(format!(
            "refs/heads/{} of {} is left where it is: {reference} names {names}, which {commit} is not after, so the channel could not follow",
            land.branch, land.remote
        ))),
        (Some(land), Some(may), None | Some(Ok(_))) => Some(crate::channel::land(&options.flake, may, land, turn)),
        _ => None,
    };
    // Looked for once the commit is judged, so it can have had no say in that.
    let earlier = subject.as_ref().and_then(|subject| {
        crate::earlier::earlier(&state, &commit, &subject.tree, &local_system, &admission.requirements)
    });
    Ok(GateReport {
        earlier,
        claims,
        unread_claim: crate::claims::unread_of(&options.flake, &commit),
        answered,
        recheck_after: target.recheck_after,
        landed,
        taken: records.takes(),
        shared,
        admission,
        record,
        locks,
        channel,
        holds,
        holds_unrecorded,
        no_channel,
        trust,
        waited: waits,
        hinted,
    })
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
    let resolved = nix.resolve(&options.flake)?;
    let commit = options
        .commit
        .clone()
        .or(resolved.head.clone())
        .ok_or_else(|| format!("{} has no commit", options.flake.display()))?;
    let subject = nix.subject(&options.flake, &crate::subject::Of::Rev(commit.clone()))?;
    let commit = subject.map_or(commit, |subject| subject.commit);
    let at = at_commit(&resolved.reference, &commit);
    let target = nix.targets(&at)?.remove(&options.target);
    let target = target.ok_or_else(|| format!("no target named {:?} at {commit}", options.target))?;
    Ok((commit, at, target))
}

/// Where `target`'s passes are shared, as this machine has it, and how it writes there.
pub(crate) fn place_of(
    nix: &dyn Nix,
    options: &GateOptions,
    at: &str,
    target: &crate::nix::Target,
) -> Result<(Place, Result<Option<provable_trust::Acquired>, String>), String> {
    let declared = nix
        .builds(at, &nix.system()?)
        .ok()
        .and_then(|builds| builds.binary_cache);
    let applied = options.cache.apply(declared, nix)?;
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
    say: impl FnOnce(&Place, Option<&provable_trust::Acquired>, &Signer, (&str, &str, &str), String) -> Result<bool, String>,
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
    cosign: Option<(PathBuf, PathBuf)>,
}

impl Signers {
    pub(crate) fn publication<'a>(&'a self, target: &'a crate::nix::Target) -> Publication<'a> {
        Publication {
            project: target.project.as_deref(),
            remote: target.channel_remote.as_deref(),
            key: self.held.as_ref().and_then(|held| held.key.as_deref()),
            hardware: self
                .held
                .as_ref()
                .and_then(|held| held.hardware.as_ref())
                .map(|(helper, handle)| (helper.as_path(), handle.as_path())),
            keys: &target.channel_keys,
            cosign: self
                .cosign
                .as_ref()
                .map(|(helper, handle)| (helper.as_path(), handle.as_path())),
            onto: None,
            turn: None,
        }
    }
}

pub(crate) fn signers(options: &GateOptions, target: &crate::nix::Target) -> Result<Signers, String> {
    use provable_trust::Form;
    let routes = &options.cache.routes;
    let held = match &target.channel_authority {
        Some(authority) => Some(crate::channel::Held::of(routes, authority, "the channel's authority")?),
        None => None,
    };
    // The co-signer the target names, as this machine has it: a key its hardware holds.
    let cosign = match &target.channel_cosigner {
        None => None,
        Some(name) => match (routes.check(name), &routes.helper) {
            (Ok(had), Some(helper)) if had.form == Form::Hardware => Some((helper.clone(), had.source)),
            (Ok(had), _) => {
                return Err(format!(
                    "the channel's co-signer {name:?} is {:?} on this machine: only a key the hardware holds co-signs, through the routes' helper",
                    had.form
                ));
            }
            (Err(refusal), _) => {
                return Err(format!(
                    "the channel's co-signer: {refusal}; name the machine's routes with PROVABLE_AUTHORITIES"
                ));
            }
        },
    };
    Ok(Signers { held, cosign })
}

/// The key this machine signs shared passes with: the authority the target names, as a key
/// its hardware holds.
fn pass_signer(options: &GateOptions, authority: &str) -> Result<Signer, String> {
    use provable_trust::Form;
    let routes = &options.cache.routes;
    match (routes.check(authority), &routes.helper) {
        (Ok(had), Some(helper)) if had.form == Form::Hardware => Ok(Signer {
            helper: provable_trust::hardware::Helper {
                program: helper.clone(),
            },
            handle: had.source,
        }),
        (Ok(had), _) => Err(format!(
            "the authority that signs shared passes, {authority:?}, is {:?} on this machine: only a key the hardware holds signs one, through the routes' helper",
            had.form
        )),
        // Another machine may be the one meant to share: this one is then as it should be.
        (Err(refusal @ provable_trust::Refusal::NoRoute { .. }), _) => Err(format!(
            "{refusal}, which signs them. That is as it should be where only another machine shares passes; if this \
             one is to, name its routes with PROVABLE_AUTHORITIES"
        )),
        (Err(refusal), _) => Err(format!("the authority that signs shared passes: {refusal}")),
    }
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
