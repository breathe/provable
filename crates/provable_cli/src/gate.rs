//! `provable gate`: whether a commit meets a target, read from evidence, running and building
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
use crate::check::{consumed_from_passes, member_spec, members_from_passes, named, order};
use crate::nix::{CacheOverride, Nix, Offered, at_commit};
use crate::shared::{Place, Shared, Sharing, Signer, share, short};
use provable_judgement::{Manifest, Reuse, explain, find_pass, pass_name};
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::timestamp;
use provable_trust::algorithms::{Surface, migration};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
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
    /// lacks, once the machines that build it have been asked; none: judge at once.
    pub wait: std::time::Duration,
    /// How long between looks at the cache while waiting.
    pub wait_poll: std::time::Duration,
    /// Whether an admitted commit moves the target's channel. A machine that only makes its
    /// system's part of the evidence judges and shares its passes, and publishes nothing.
    pub publish: bool,
    /// The machines to tell to look (`host:port`), when this gate asks for a build or
    /// moves a channel: see `hint`.
    pub hints: Vec<String>,
}

/// One thing a target requires, and whether the commit meets it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Requirement {
    /// `check`, `build`, `channel` (an offer of the target's channel), or `lock`: that the
    /// commit's lock for a system contradicts none already written.
    pub kind: &'static str,
    pub system: String,
    pub name: String,
    pub met: bool,
    /// What it stands on: a pass, or the binary cache holding the outputs, signed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// Why it is not met.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// For a check met by a pass: the key the pass is under, so the record names the pass
    /// and whoever reads it later can read the pass too (see `evidence`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    /// And the pinned key that signed that pass, when it was taken from another machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_by: Option<String>,
    /// Whether the check is a host check, whose pass says nothing of how it was confined.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub host: bool,
}

/// The gate's answer for one target and commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Admission {
    pub target: String,
    pub commit: String,
    /// The flake reference evaluated.
    pub evaluated: String,
    pub run: String,
    pub at: String,
    pub admitted: bool,
    pub requirements: Vec<Requirement>,
    /// Whether the target takes only passes made under provable's own confinement.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub require_confined: bool,
    /// The keys the target pins for its channel, when it has one: what a move of the channel
    /// to this commit must be signed by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_keys: Option<Vec<String>>,
    /// Where the passes other machines shared were looked for, and the keys one had to be
    /// signed by, when the target pins any: with these, whoever reads the admission later
    /// can read such a pass itself and check its signature (see `evidence`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// What this gate waited for from machines of other systems before it answered: how
    /// long the answer took is part of the answer, and was only printed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waited: Vec<WaitedFor>,
}

/// One wait, as an admission records it: see [`Waited`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct WaitedFor {
    pub system: String,
    /// `passes` or `builds`.
    pub what: String,
    pub seconds: u64,
    /// The commit of the wanted ref that asked, or why nothing was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_asked: Option<String>,
    /// When a machine of that system said it took the request, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
    /// Whether what was waited for was there when the wait ended.
    pub met: bool,
    /// What the machine asked said was unmet there, when the wait ended on that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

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

/// Where shared passes are, and whose are taken, as an admission records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SharedFrom {
    /// The binary cache they are kept beside the builds of, by its URL.
    pub url: String,
    /// The target's `passKeys`.
    pub keys: Vec<String>,
    /// The authority the cache was read as, by name, when it asks for one: a machine that
    /// reads the passes later has it by its own routes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_authority: Option<String>,
}

/// The gate's decision: a commit is admitted when every requirement is met. It reads
/// nothing, so anyone holding an admission record can make it again from the record's own
/// requirements. `proofs/admission.lean` states the same decision (`admits`) and proves
/// what follows from it; a change here is a change there.
pub fn admits(requirements: &[Requirement]) -> bool {
    requirements.iter().all(|requirement| requirement.met)
}

impl Schema for Admission {
    const SCHEMA: &'static str = "provable.admission.v7";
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
    /// that, since waiting longer would get nothing.
    pub said: Option<String>,
    /// When a machine of that system said it took the request, if one did: a request nobody
    /// took is no machine's work, and one that was taken and not answered is a machine
    /// still working, or one that stopped.
    pub taken: Option<String>,
}

/// How the newest run of the check `name` in this state folder ended, when it failed: its
/// cause's summary and the lines of its log that name a failure, a few at most. For an
/// answer to a gate elsewhere, which has only this to go on.
fn failed_here(state: &Path, name: &str) -> Option<String> {
    let mut runs: Vec<PathBuf> = fs::read_dir(state.join("runs"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    runs.sort();
    let suffix = format!("_{name}.json");
    for run in runs.into_iter().rev() {
        // A recheck tries passes again and says nothing of a check that has none: the run
        // that says how the check ended is the newest that was not one.
        let rechecks = fs::read(run.join("run.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|said| said["command"] == "recheck");
        if rechecks {
            continue;
        }
        let Some(step) = fs::read_dir(run.join("steps")).ok().and_then(|steps| {
            steps.flatten().map(|entry| entry.path()).find(|step| {
                step.file_name()
                    .is_some_and(|file| file.to_string_lossy().ends_with(&suffix))
            })
        }) else {
            continue;
        };
        let record: serde_json::Value = serde_json::from_slice(&fs::read(step).ok()?).ok()?;
        if record["state"] != "Failed" {
            return None;
        }
        let summary = record["cause"]["summary"].as_str().unwrap_or_default();
        // The tests that failed, where the step said each test's result as an event: read
        // as what they are, and not found by what a log line looks like.
        // Each is read into the type its sender made it from: one of a test event's kinds
        // that does not read as one was sent wrongly, and is counted, never passed over.
        // And a test that started and never ended, where the step was stopped, is named.
        let said = crate::events::read(&crate::events::file(&run, name)).unwrap_or_default();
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
            let run = run.file_name()?.to_string_lossy().into_owned();
            return Some(match parts.is_empty() {
                true => format!("its newest run there (run {run}) failed: {summary}"),
                false => format!(
                    "its newest run there (run {run}) failed: {summary}: {}",
                    parts.join("; ")
                ),
            });
        }
        // A step that sent no such events: from the whole log where it is here, else from
        // the end of it the record kept, the lines that name what failed and where it
        // stopped.
        let log = record["processes"][0]["logs"][0]
            .as_str()
            .and_then(|log| fs::read_to_string(log).ok());
        let kept: Vec<String> = record["cause"]["details"]["log_tail"]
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
        let run = run.file_name()?.to_string_lossy().into_owned();
        return Some(match told.is_empty() {
            true => format!("its newest run there (run {run}) failed: {summary}"),
            false => format!(
                "its newest run there (run {run}) failed: {summary}: {}",
                told.join(" | ")
            ),
        });
    }
    None
}

/// How a requirement says that its pass is there and could not be read: a wait knows such a
/// requirement by it.
const UNREADABLE_PASS: &str = "its pass cannot be read: ";

/// The wait a gate was told on its command line; none when it was told none.
fn wait_told(options: &GateOptions) -> Option<std::time::Duration> {
    (!options.wait.is_zero()).then_some(options.wait)
}

pub fn gate(nix: &dyn Nix, options: &GateOptions) -> Result<GateReport, String> {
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
    let wait = match (options.publish, wait_told(options)) {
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
    let store = DirectoryStore::new(&state);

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
        };
        Ok::<_, String>((place, applied.cache.writes))
    });
    let place = sharing
        .as_ref()
        .and_then(|sharing| sharing.as_ref().ok())
        .map(|(place, _)| place);
    // The passes: this machine's own, then those shared.
    let records = Shared::new(&store, place);
    // The pass of each required check that is no family, with its outputs: what the
    // channel may offer.
    type Passed = BTreeMap<(String, String), (String, Option<provable_judgement::Outputs>)>;
    // Judged again while a wait for another system's passes lasts: what is shared is read
    // anew each time.
    let judge_checks = || -> Result<(Vec<Requirement>, Passed), String> {
        let mut requirements = vec![];
        let mut passed: Passed = BTreeMap::new();
        for (system, names) in &target.checks {
            let specs = nix.checks_at(&at, system)?;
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
                    let consumed = consumed_from_passes(&records, nix.store(), &specs, system, declared)?;
                    if declared.each.is_empty() {
                        return Ok((consumed, vec![(declared.clone(), None)]));
                    }
                    let members: Vec<_> = members_from_passes(&records, nix.store(), &specs, system, declared)?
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
                    let found = find_pass(&records, &key);
                    // What was seen of the key since its pass: this machine's runs of it
                    // again, and, for a pass taken from another machine, the runs shared
                    // beside it, each signed by a pinned key. A pass made elsewhere is run
                    // again elsewhere, so this machine's own state says nothing of it. Each
                    // run once, in the order they began (a run's id begins with its time).
                    let mut runs: BTreeMap<String, crate::check::Recheck> =
                        crate::check::observations(&store, &key.to_string())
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
                    let elsewhere = runs.len() - here.len();
                    let seen = crate::check::summed(runs.into_values());
                    match found {
                        // What another machine saw of a pass taken from it is there and
                        // cannot be read: not passed over, since it may say the pass failed.
                        Ok(Some(_)) if unseen.is_some() => {
                            requirement.why = Some(format!(
                                "its pass was made on another machine, and what was seen of it since cannot be read: {}",
                                unseen.unwrap_or_default()
                            ));
                        }
                        // The newest run under the key decides. A pass whose latest run
                        // failed is no evidence that the check passes: a fresh run would
                        // say the same, so refusing costs one run of that check and no more.
                        Ok(Some(pass)) if seen.newest_failed.is_some() => {
                            let failed = seen.newest_failed.clone().unwrap_or_default();
                            let whose = match here.contains(&failed) {
                                true => String::new(),
                                false => format!(
                                    ", on another machine, which shared it in {}",
                                    place.map(|place| place.url.as_str()).unwrap_or_default()
                                ),
                            };
                            requirement.why = Some(format!(
                                "its newest run under this key failed (run {failed}{whose}), after it passed in run {}: {} of {} \
                                 runs since its pass failed; run provable check {} again, and fix what makes it differ",
                                pass.run, seen.failed, seen.runs, spec.name
                            ));
                        }
                        // A target may take only passes made under provable's own
                        // confinement: a pass says how its run was confined, and one made
                        // inside another sandbox, or where nothing confines, is true of its
                        // key and was held to less.
                        Ok(Some(pass))
                            if target.require_confined
                                && !spec.host
                                && pass.confined.as_deref() != Some("provable") =>
                        {
                            requirement.why = Some(format!(
                                "its pass (run {}) was made where {}, and this target takes only passes made under \
                                 provable's own confinement (requireConfined); run provable check {} where provable \
                                 confines it",
                                pass.run,
                                match pass.confined.as_deref() {
                                    Some("inherited") =>
                                        "a sandbox around provable confined the check, not provable's own",
                                    _ => "nothing confined the check",
                                },
                                spec.name
                            ));
                        }
                        Ok(Some(pass)) => {
                            requirement.met = true;
                            requirement.pass = Some(key.to_string());
                            requirement.signed_by = records.taken(&pass_name(&key));
                            requirement.host = spec.host;
                            if item.is_none() {
                                let named = (pass_name(&key).to_string(), pass.outputs.clone());
                                passed.insert((system.clone(), spec.name.clone()), named);
                            }
                            requirement.evidence = Some(match (records.taken(&pass_name(&key)), place) {
                                (Some(signer), Some(place)) => format!(
                                    "{} (run {}), made on another machine: shared in {}, signed by mldsa65 {}",
                                    pass_name(&key),
                                    pass.run,
                                    place.url,
                                    short(&signer)
                                ),
                                _ => format!("{} (run {})", pass_name(&key), pass.run),
                            });
                            // A debt, said and not a refusal: it has failed under this key,
                            // and passed since.
                            if seen.failed > 0
                                && let Some(evidence) = &mut requirement.evidence
                            {
                                evidence.push_str(&format!(
                                    "; of {} runs under this key since{}, {} failed and the newest passed",
                                    seen.runs,
                                    match elsewhere {
                                        0 => String::new(),
                                        elsewhere => format!(" ({elsewhere} seen on another machine)"),
                                    },
                                    seen.failed
                                ));
                            }
                        }
                        Ok(None) => {
                            // The gate builds nothing, so inputs that are a derivation's output may
                            // not be in the store to compare.
                            let explained = Manifest::of(Path::new(&spec.inputs))
                                .map_err(|error| format!("its inputs {} cannot be read: {error}", spec.inputs))
                                .and_then(|manifest| {
                                    explain(&store, &key_inputs, &manifest)
                                        .map_err(|error| format!("earlier passes unreadable: {error}"))
                                });
                            // A check of another system is compared with nothing here: the
                            // nearest pass this machine has is one of its own system, and
                            // what differs from it says nothing of why none is shared.
                            let explained = match explained {
                                Ok(Reuse::Miss { changed, .. })
                                    if *system != local_system && changed.contains(&"system") =>
                                {
                                    Ok(Reuse::FirstRun)
                                }
                                other => other,
                            };
                            requirement.why = Some(match explained {
                                // A check of another system has its passes made on a machine of that
                                // system: none here does not say it never passed anywhere.
                                Ok(Reuse::FirstRun) if *system != local_system => match (place, &sharing) {
                                    (Some(place), _) => format!(
                                        "no pass here, and none shared in {}: a check of {system} passes on a machine of that system, which shares its passes when it gates",
                                        place.url
                                    ),
                                    (None, Some(Err(why))) => format!(
                                        "no pass here: a check of {system} passes on a machine of that system, and the passes machines share could not be read: {why}"
                                    ),
                                    _ => format!(
                                        "no pass here: a check of {system} passes on a machine of that system, and this gate reads the passes in its own state folder only"
                                    ),
                                },
                                Ok(Reuse::FirstRun) if place.is_some() => format!(
                                    "no pass: it has never passed here, and none is shared in {}",
                                    place.map(|place| place.url.as_str()).unwrap_or_default()
                                ),
                                Ok(Reuse::FirstRun) => "no pass: it has never passed".into(),
                                Ok(reuse) => {
                                    let summary = reuse.summary();
                                    let since = summary.strip_prefix("ran: ").unwrap_or(&summary);
                                    format!("no pass as it is at this commit; since its last pass, {since}")
                                }
                                Err(error) => format!("no pass under its key {key}; {error}"),
                            });
                        }
                        Err(error) => requirement.why = Some(format!("{UNREADABLE_PASS}{error}")),
                    }
                    requirements.push(requirement);
                }
            }
        }

        Ok((requirements, passed))
    };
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
    if !wait.is_zero() && !lacked.is_empty() && place.is_some() {
        let asked = signers(options, target)
            .and_then(|signers| want(&options.flake, &options.target, &commit, &signers.publication(target)));
        if asked.is_ok() {
            hinted.extend(crate::hint::send(&options.hints));
        }
        eprintln!(
            "provable gate: no pass is shared for a check of {}; {}; waiting up to {}s",
            lacked.join(", "),
            match &asked {
                Ok(at) => format!(
                    "asked for it ({} at {at})",
                    crate::channel::wanted_reference(&options.target)
                ),
                Err(why) => format!("no machine was asked ({why})"),
            },
            wait.as_secs()
        );
        // What a machine asked says is unmet there ends the wait for its system: its passes
        // are not coming.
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
        loop {
            for system in lacking(&checked) {
                if !took.contains_key(&system)
                    && let Some(Ok(Some(note))) = place.map(|place| place.working(&options.target, &commit, &system))
                {
                    eprintln!(
                        "provable gate: a machine of {system} took the request at {} and is working on it",
                        note.at
                    );
                    took.insert(system.clone(), note.at);
                }
                if let Some(Ok(Some(answer))) = place.map(|place| place.answered(&options.target, &commit, &system))
                    && !answer.unmet.is_empty()
                {
                    said.insert(system, answer);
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
            std::thread::sleep(options.wait_poll.min(wait));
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
                && !said.contains_key(&requirement.system)
                && let Some(why) = &mut requirement.why
            {
                // No answer came: whether a machine ever took the request says which kind
                // of silence it was.
                why.push_str(&match took.get(&requirement.system) {
                    Some(at) => format!(
                        "; a machine of {} took the request at {at} and had not answered when the wait ended",
                        requirement.system
                    ),
                    None => format!(
                        "; no machine of {} said it took the request: none builds for this repository, or none \
                         was reached",
                        requirement.system
                    ),
                });
            }
        }
        let still = lacking(&checked);
        for system in lacked {
            waits.push(Waited {
                held: !still.contains(&system),
                taken: took.get(&system).cloned(),
                said: said.get(&system).map(crate::shared::Answer::said).or_else(|| {
                    unread
                        .get(&system)
                        .filter(|_| settled_unread(&unread, &system))
                        .map(|(_, why)| {
                            format!("a pass it shared cannot be read here, so no longer wait would help: {why}")
                        })
                }),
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
    type Held = (crate::nix::Entry, String, String);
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
                let asked = signers(options, target)
                    .and_then(|signers| want(&options.flake, &options.target, &commit, &signers.publication(target)));
                // Whoever builds is told to look now; it would look by itself within its
                // interval.
                if asked.is_ok() {
                    hinted.extend(crate::hint::send(&options.hints));
                }
                // Said when the wait begins, on standard error: a gate that says nothing for
                // minutes looks stuck.
                eprintln!(
                    "provable gate: the binary cache lacks a build for {system}; {}; waiting up to {}s",
                    match &asked {
                        Ok(at) => format!(
                            "asked for it ({} at {at})",
                            crate::channel::wanted_reference(&options.target)
                        ),
                        Err(why) => format!("no machine was asked ({why})"),
                    },
                    wait.as_secs()
                );
                let began = std::time::Instant::now();
                let mut held = false;
                // One wait's length for the whole gate: what waiting for passes used is gone.
                while waits_began.elapsed() < wait {
                    std::thread::sleep(options.wait_poll.min(wait));
                    if !lacks() {
                        held = true;
                        break;
                    }
                }
                let waited = Waited {
                    system: system.clone(),
                    seconds: began.elapsed().as_secs(),
                    asked,
                    held,
                    passes: false,
                    said: None,
                    taken: None,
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
                match &waited.asked {
                    Ok(_) => String::new(),
                    Err(why) => format!(" (none was asked: {why})"),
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
                        "the binary cache {} lacks {missing:?}; run provable build{}",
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
            // What the record says a follower fetches it from: the address the flake
            // declares for those who follow (`substituter`), and nothing otherwise. Where
            // this gate read the cache is this machine's own word for it (its credentials'
            // spelling, a host only it reaches), and is no part of what is published: a
            // machine that follows says where it fetches from.
            let read_from = builds
                .binary_cache
                .as_ref()
                .and_then(|declared| declared.substituter.clone())
                .unwrap_or_default();
            let offered = status.clone().map(|()| (entry.clone(), cache.url.clone(), read_from));
            built.insert((system.clone(), entry.name.clone()), offered);
            held.insert(entry.name.clone(), status);
        }
        for name in names {
            let (met, evidence, why) = match held.get(name) {
                None => (
                    false,
                    None,
                    Some(format!("no build entry {name:?} is declared for {system} at {commit}")),
                ),
                Some(Ok(())) => (
                    true,
                    Some(waited_for(format!(
                        "{} holds it, signed by one of {}",
                        cache.url,
                        cache.public_keys.join(", ")
                    ))),
                    None,
                ),
                Some(Err(why)) => (false, None, Some(waited_for(why.clone()))),
            };
            build_requirements.push(Requirement {
                kind: "build",
                system: system.clone(),
                name: name.clone(),
                met,
                evidence,
                why,
                ..Default::default()
            });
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
        target: options.target.clone(),
        commit: commit.clone(),
        systems: BTreeMap::new(),
        source: None,
    };
    for (system, offers) in &target.channel {
        for (name, offered) in offers {
            let offer = match offered {
                Offered::Check(check) => {
                    let required = target.checks.get(system).is_some_and(|names| names.contains(check));
                    match passed.get(&(system.clone(), check.clone())) {
                        _ if !required => Err(format!(
                            "it offers the outputs of {check}, which the target does not require on {system}"
                        )),
                        None => Err(format!("{check}, whose outputs it offers, has no pass at this commit")),
                        Some((_, None)) => Err(format!("{check}, whose outputs it offers, declares no outputs")),
                        Some((pass, Some(outputs))) if !Path::new(&outputs.path).exists() => Err(format!(
                            "{}, the outputs of {check} that {pass} names, is no longer in the store; run provable check {check}",
                            outputs.path
                        )),
                        Some((pass, Some(outputs))) => nix
                            .nar_hash(&outputs.path)
                            .map_err(|error| format!("{} could not be hashed: {error}", outputs.path))
                            .map(|nar_hash| {
                                let evidence = format!("{} ({pass})", outputs.path);
                                let offer = Offer::Check {
                                    check: check.clone(),
                                    path: outputs.path.clone(),
                                    nar_hash,
                                    pass: pass.clone(),
                                };
                                (evidence, offer)
                            }),
                    }
                }
                Offered::Build { build } => {
                    let required = target.builds.get(system).is_some_and(|names| names.contains(build));
                    match built.get(&(system.clone(), build.clone())) {
                        _ if !required => Err(format!(
                            "it offers the build entry {build}, which the target does not require on {system}"
                        )),
                        None => Err(format!("no build entry {build:?} is declared for {system} at {commit}")),
                        Some(Err(why)) => Err(format!("{build}, which it offers, is not held: {why}")),
                        Some(Ok((entry, cache, read_from))) => match entry.outputs.get("out") {
                            None => Err(format!("{build}, which it offers, has no output named out")),
                            // The channel's flake names the path and fetches nothing. For this
                            // machine's system it must be here; another system's is fetched
                            // from the cache by a machine of that system.
                            Some(path) if *system == local && !Path::new(path).exists() => Err(format!(
                                "{path}, the output of {build}, is in {cache} but not in this machine's store; \
                                 copy it here (nix copy --from {cache} {path})"
                            )),
                            Some(path) => {
                                let evidence = format!("{path} ({cache} holds it)");
                                let offer = Offer::Build {
                                    build: build.clone(),
                                    path: path.clone(),
                                    drv: entry.drv.clone(),
                                    binary_cache: read_from.clone(),
                                };
                                Ok((evidence, offer))
                            }
                        },
                    }
                }
            };
            let mut requirement = Requirement {
                kind: "channel",
                system: system.clone(),
                name: name.clone(),
                ..Default::default()
            };
            match offer {
                Err(why) => requirement.why = Some(why),
                Ok((evidence, offer)) => {
                    requirement.met = true;
                    requirement.evidence = Some(evidence);
                    channel
                        .systems
                        .entry(system.clone())
                        .or_default()
                        .offers
                        .insert(name.clone(), offer);
                }
            }
            requirements.push(requirement);
        }
    }
    requirements.extend(build_requirements);

    let run = run_id(SystemTime::now());
    // A lock is a requirement like the others, so the decision is of the requirements alone:
    // a lock that could not be written because some build is not held is said by that build.
    for (system, lock) in &locks {
        let (met, evidence, why) = match lock {
            LockOutcome::Written(name) | LockOutcome::Confirmed(name) => (true, Some(name.to_string()), None),
            LockOutcome::Conflict(why) => (false, None, Some(why.clone())),
            LockOutcome::Incomplete | LockOutcome::NotACommit { .. } => continue,
        };
        requirements.push(Requirement {
            kind: "lock",
            system: system.clone(),
            name: "lock".into(),
            met,
            evidence,
            why,
            ..Default::default()
        });
    }
    // The commit's declared authorities, where the target requires that its lock stand on
    // its parent's: no key new or replaced that a key already trusted did not endorse.
    if target.authorities {
        let lock_at = |revision: &str| -> Result<crate::authorities::Lock, String> {
            let path = crate::authorities::LOCK;
            let listed = crate::red::git(&options.flake, &[], &["ls-tree", revision, "--", path])?;
            match listed.trim().is_empty() {
                true => Ok(crate::authorities::Lock::default()),
                false => crate::authorities::Lock::parse(
                    crate::red::git(&options.flake, &[], &["show", &format!("{revision}:{path}")])?.as_bytes(),
                )
                .map_err(|e| format!("{path} at {revision}: {e}")),
            }
        };
        let parent = crate::red::git(
            &options.flake,
            &[],
            &["rev-parse", "--verify", "--quiet", &format!("{commit}^")],
        )
        .ok()
        .map(|parent| parent.trim().to_owned());
        let judged = lock_at(&commit).and_then(|at_commit| {
            let at_parent = match &parent {
                Some(parent) => lock_at(parent)?,
                None => crate::authorities::Lock::default(),
            };
            crate::authorities::judge(&at_parent, &at_commit)
        });
        let why = match judged {
            Ok(why) => why,
            Err(error) => Some(error),
        };
        requirements.push(Requirement {
            kind: "authorities",
            system: String::new(),
            name: crate::authorities::LOCK.into(),
            met: why.is_none(),
            why,
            ..Default::default()
        });
    }
    let record = Name::new(format!("admissions/{}/{commit}/{run}.json", options.target)).map_err(|e| e.to_string())?;
    let admission_of = |requirements: Vec<Requirement>| Admission {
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
        let unmet = match &judgement {
            Ok(judgement) => judgement
                .verdicts
                .iter()
                .find(|verdict| match required {
                    crate::nix::ClaimsRequired::Uncontradicted => {
                        verdict.bearing == crate::claims::Bearing::NotBorneOut
                    }
                    crate::nix::ClaimsRequired::BorneOut => verdict.bearing != crate::claims::Bearing::BorneOut,
                })
                .map(|verdict| format!("{}: {}", verdict.kind, verdict.said)),
            Err(why) => Some(format!("the claims could not be judged: {why}")),
        };
        let word = match required {
            crate::nix::ClaimsRequired::Uncontradicted => "uncontradicted",
            crate::nix::ClaimsRequired::BorneOut => "borne_out",
        };
        requirements.push(Requirement {
            kind: "claims",
            system: String::new(),
            name: word.into(),
            met: unmet.is_none(),
            why: unmet,
            ..Default::default()
        });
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
                if judgement.verdicts.is_empty() {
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
    let channel = (admitted && target.has_channel() && options.publish).then(|| {
        let message = format!("{} at {commit}\n\nAdmitted by {record}.", options.target);
        let signers = signers(options, target)?;
        let to = signers.publication(target);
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
        publish(nix, &options.flake, &options.cache_root, &channel, &message, &to)
    });
    // A channel that moved has followers to tell.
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
                let unmet: Vec<crate::shared::Unmet> = admission
                    .requirements
                    .iter()
                    .filter(|r| !r.met && r.system == local_system && r.kind != "channel")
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
                    (&options.target, &commit, &local_system),
                    admission.at.clone(),
                    unmet,
                )
            }))
        }
        _ => None,
    };
    // An admitted commit lands where the target says, once its channel names it: the branch
    // follows the channel and never leads it.
    let landed = match (&target.land, admitted && options.publish, &channel) {
        (Some(land), true, None | Some(Ok(_))) => Some(crate::channel::land(
            &options.flake,
            &land.remote,
            &commit,
            &land.branch,
        )),
        _ => None,
    };
    Ok(GateReport {
        claims,
        answered,
        recheck_after: target.recheck_after,
        landed,
        taken: records.takes(),
        shared,
        admission,
        record,
        locks,
        channel,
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
pub fn taking(nix: &dyn Nix, options: &GateOptions) -> Result<bool, String> {
    let resolved = nix.resolve(&options.flake)?;
    let commit = options
        .commit
        .clone()
        .or(resolved.head.clone())
        .ok_or_else(|| format!("{} has no commit to take a request for", options.flake.display()))?;
    let at = at_commit(&resolved.reference, &commit);
    let targets = nix.targets(&at)?;
    let Some(target) = targets.get(&options.target) else {
        return Err(format!("no target named {:?} at {commit}", options.target));
    };
    let (Some(authority), false) = (&target.pass_authority, target.pass_keys.is_empty()) else {
        return Ok(false);
    };
    let system = nix.system()?;
    let declared = nix.builds(&at, &system).ok().and_then(|builds| builds.binary_cache);
    let applied = options.cache.apply(declared, nix)?;
    let place = Place {
        objects: crate::objects::Objects::of(&applied.cache.url)?,
        url: applied.cache.url.clone(),
        reads: applied.cache.reads.clone(),
        keys: target.pass_keys.clone(),
    };
    let writes = applied.cache.writes?;
    let signer = pass_signer(options, authority)?;
    crate::shared::working(
        &place,
        writes.as_ref(),
        &signer,
        (&options.target, &commit, &system),
        timestamp(SystemTime::now()),
    )
}

/// The keys a gate signs with, as this machine has them: the authority the target names (a key file, a key its hardware holds, or a sealed key,
/// unsealed until this value goes), and the co-signer the target names.
struct Signers {
    /// The channel's authority; a sealed key stays unsealed for as long as this is.
    held: Option<crate::channel::Held>,
    cosign: Option<(PathBuf, PathBuf)>,
}

impl Signers {
    fn publication<'a>(&'a self, target: &'a crate::nix::Target) -> Publication<'a> {
        Publication {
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
        }
    }
}

fn signers(options: &GateOptions, target: &crate::nix::Target) -> Result<Signers, String> {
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
        (Err(refusal), _) => Err(format!(
            "the authority that signs shared passes: {refusal}; name the machine's routes with PROVABLE_AUTHORITIES"
        )),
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
    let resolved = nix.resolve(&options.flake)?;
    let targets = nix.targets(&resolved.reference)?;
    let Some(target) = targets
        .get(&options.target)
        .filter(|target| target.channel_remote.is_some())
    else {
        return Ok(None);
    };
    let signers = signers(options, target)?;
    crate::channel::publish_taken(&options.flake, took, &signers.publication(target)).map(Some)
}
