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

use crate::answer::about;
use crate::binary_cache::CacheOverride;
use crate::build::{LockOutcome, write_lock};
use crate::channel::{Channel, Offer, Published};
use crate::elsewhere::{Elsewhere, Waited};
use crate::judging::{Judging, Passed, names};
use crate::nix::{Nix, at_commit};
use crate::publish::{ToPublish, publish};
use crate::shared::{Reached, Shared, Sharing, place_in, share};
use crate::signing::{pass_signer, signers};
use provable_judgement::declared::Offered;
use provable_judgement::{
    Admission, BuildOffer, CheckOffer, HeldBuild, Requirement, SharedFrom, WaitedFor, admits, judge_authorities,
    judge_build, judge_build_offer, judge_check_offer, judge_claims, judge_lock,
};
use provable_records::Name;
use provable_steps::runs::run_id;
use provable_steps::{runs, timestamp};
use provable_trust::algorithms::{Surface, migration};
use std::collections::BTreeMap;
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

/// What whoever runs a gate adds to its options.
#[derive(Clone, Copy, Default)]
pub struct Caller<'a> {
    /// The branch the caller pushes the admitted commit to itself, as a take does: the
    /// channel moves only with it. Without one, the target's own `land` says it.
    pub onto: Option<&'a provable_judgement::declared::Land>,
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
fn declared_at(
    nix: &dyn Nix,
    options: &GateOptions,
    commit: &str,
    at: &str,
) -> Result<provable_judgement::declared::Target, String> {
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
fn waits(options: &GateOptions, target: &provable_judgement::declared::Target) -> Duration {
    match (options.publish, options.wait) {
        (false, _) => Duration::ZERO,
        (true, Some(told)) => told,
        (true, None) => Duration::from_secs(target.wait.unwrap_or(0)),
    }
}

/// Whether the gate may ask another machine for a check: it waits, and `target` requires one
/// of a system that is not `local`.
pub fn may_ask(options: &GateOptions, target: &provable_judgement::declared::Target, local: &str) -> bool {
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
        let given = self.admission(requirements.to_vec());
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
        required: Option<provable_judgement::ClaimsRequired>,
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
        place_in(&options.cache, declared, target)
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
    let elsewhere = Elsewhere {
        nix,
        options,
        stop,
        target,
        commit: &commit,
        local_system: &local_system,
        state: &state,
        place,
        wait: waits(options, target),
        began: Instant::now(),
        again: BTreeMap::new(),
        waits: vec![],
        hinted: vec![],
    };
    let gate = Gate {
        nix,
        options,
        target,
        commit: &commit,
        local_system: &local_system,
        state: &state,
        store: &store,
        builds: &builds,
        elsewhere,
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
        let lacked = gate.elsewhere.lacking(&checked.0);
        if lacked.is_empty() {
            return Ok(false);
        }
        let standing = || crate::request::standing(&options.flake, &options.target, gate.commit, &[]);
        let before = standing();
        let at = gate.elsewhere.ask(&lacked)?;
        eprintln!(
            "provable admit: asked for what {} has no pass of yet ({} at {at})",
            lacked.join(" and "),
            crate::request::reference(&options.target, gate.commit)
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
    let (mut requirements, passed) = gate.elsewhere.passes(&judging, checked)?;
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
        waited: gate.elsewhere.waits,
        hinted: gate.elsewhere.hinted,
    })
}

/// The next step of each list of keys the target pins on its way to post-quantum keys;
/// `built` are those a required build must be signed by.
fn next_keys(options: &GateOptions, target: &provable_judgement::declared::Target, built: &[String]) -> Vec<String> {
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
    systems: std::cell::RefCell<BTreeMap<String, Result<provable_judgement::declared::Builds, String>>>,
}

impl Evaluated<'_> {
    fn of(&self, system: &str) -> Result<provable_judgement::declared::Builds, String> {
        self.systems
            .borrow_mut()
            .entry(system.to_owned())
            .or_insert_with(|| self.nix.builds(self.at, system))
            .clone()
    }

    /// Those of `system`, when anyone asked.
    fn known(&self, system: &str) -> Option<Result<provable_judgement::declared::Builds, String>> {
        self.systems.borrow().get(system).cloned()
    }
}

/// A build entry the binary cache holds.
struct Held {
    entry: provable_judgement::declared::Entry,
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

/// A gate at work: what it judges, with what, and what it has asked of other machines.
struct Gate<'a> {
    nix: &'a dyn Nix,
    options: &'a GateOptions,
    target: &'a provable_judgement::declared::Target,
    commit: &'a str,
    local_system: &'a str,
    state: &'a Path,
    store: &'a crate::passes::Records,
    builds: &'a Evaluated<'a>,
    elsewhere: Elsewhere<'a>,
}

impl Gate<'_> {
    /// Whether the binary cache holds what `entry` makes, wholly there and signed.
    fn is_held(
        &self,
        entry: &provable_judgement::declared::Entry,
        cache: &crate::binary_cache::BinaryCache,
    ) -> Result<(), String> {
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
                        kind: "build".into(),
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
            let waited = self.elsewhere.wait_for_builds(system, &needed, &cache)?;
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
                    kind: "channel".into(),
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
        let parent = crate::git::tip(flake, &format!("{commit}^"));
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
            refusals: self.elsewhere.refusals(),
            target: self.options.target.clone(),
            commit: self.commit.to_owned(),
            evaluated: at.to_owned(),
            run: run.to_owned(),
            at: String::new(),
            admitted: false,
            requirements: vec![],
            require_confined: self.target.require_confined,
            channel_keys: self.target.has_channel().then(|| self.target.channel_keys.clone()),
            shared: self.elsewhere.place.map(|place| SharedFrom {
                url: place.url.clone(),
                keys: place.keys.clone(),
                read_authority: place.reads.as_ref().map(|reads| reads.authority.clone()),
            }),
            waited: self.elsewhere.waits.iter().map(WaitedFor::from).collect(),
        }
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
            let signer = pass_signer(&self.options.cache.routes, authority)?;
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
            let signer = pass_signer(&self.options.cache.routes, authority)?;
            let (about, named) = about(self.options, self.commit, request)?;
            let asked_for = |r: &Requirement| named.is_empty() || r.kind == "check" && names(&named, &r.name);
            let unmet: Vec<crate::shared::Unmet> = admission
                .requirements
                .iter()
                .filter(|r| !r.met && r.system == self.local_system && r.kind != "channel" && asked_for(r))
                .map(|r| crate::shared::Unmet {
                    kind: r.kind.clone(),
                    name: r.name.clone(),
                    // Why there is no pass, and for a check, how its newest run here ended:
                    // the gate that asked cannot read this machine's records.
                    why: match (
                        r.kind.as_str(),
                        provable_observation::failed::failed(self.state, &r.name),
                    ) {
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

/// The commit `options` names, by its id; the flake at it; and the target as it declares it.
pub(crate) fn target_at(
    nix: &dyn Nix,
    options: &GateOptions,
) -> Result<(String, String, provable_judgement::declared::Target), String> {
    let (commit, _, at) = asked_of(nix, options)?;
    let target = declared_at(nix, options, &commit, &at)?;
    Ok((commit, at, target))
}

/// Say how a take ended where the repository's channel is published: on its taken ref for
/// the input, signed as its channel is (`crate::taken::publish`). Nothing is said
/// by a repository whose target names no `channelRemote`, which publishes nowhere: none.
pub fn say_taken(
    nix: &dyn Nix,
    options: &GateOptions,
    took: &crate::taken::Took,
) -> Result<Option<crate::taken::TookSaid>, String> {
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
    let signers = signers(&options.cache.routes, target)?;
    crate::taken::publish(&options.flake, took, &signers.publication(target)).map(Some)
}
