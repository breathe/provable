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
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::timestamp;
use provable_trust::algorithms::{Surface, migration};
use provable_verdict::{Manifest, Reuse, explain, find_pass, pass_name};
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
    /// The SSH secret key that signs the target's channel, when it moves.
    pub channel_key: Option<PathBuf>,
    /// How long to wait for a required build of another system that the binary cache
    /// lacks, once the machines that build it have been asked; none: judge at once.
    pub wait: std::time::Duration,
    /// How long between looks at the cache while waiting.
    pub wait_poll: std::time::Duration,
    /// The machines to tell to look (`host:port`), when this gate asks for a build or
    /// moves a channel: see `hint`.
    pub hints: Vec<String>,
}

/// One thing a target requires, and whether the commit meets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Requirement {
    /// `check`, `build`, or `channel`: an offer of the target's channel.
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
}

impl Schema for Admission {
    const SCHEMA: &'static str = "provable.admission.v2";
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
    /// The next step of each list of pinned keys on its way to post-quantum keys (see
    /// `provable_trust::algorithms`): said at every gate until there is none.
    pub trust: Vec<String>,
    /// Each wait for another system's builds: see [`Waited`].
    pub waited: Vec<Waited>,
    /// Each machine told to look, and whether the hint reached it.
    pub hinted: Vec<(String, Result<(), String>)>,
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
    // The pass of each required check that is no family, with its outputs: what the
    // channel may offer.
    let mut passed: BTreeMap<(String, String), (String, Option<provable_verdict::Outputs>)> = BTreeMap::new();
    for (system, names) in &target.checks {
        let specs = nix.checks_at(&at, system)?;
        // What each check consumes must be well formed before any key can be known.
        let ordered = order(&specs);
        for name in names {
            let unmet = |name: &str| Requirement {
                kind: "check",
                system: system.clone(),
                name: name.to_owned(),
                met: false,
                evidence: None,
                why: None,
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
                let consumed = consumed_from_passes(&store, nix.store(), &specs, system, declared)?;
                if declared.each.is_empty() {
                    return Ok((consumed, vec![(declared.clone(), None)]));
                }
                let members: Vec<_> = members_from_passes(&store, nix.store(), &specs, system, declared)?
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
                match find_pass(&store, &key) {
                    Ok(Some(pass)) => {
                        requirement.met = true;
                        if item.is_none() {
                            let named = (pass_name(&key).to_string(), pass.outputs.clone());
                            passed.insert((system.clone(), spec.name.clone()), named);
                        }
                        requirement.evidence = Some(format!("{} (run {})", pass_name(&key), pass.run));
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
                        requirement.why = Some(match explained {
                            Ok(Reuse::FirstRun) => "no pass: it has never passed".into(),
                            Ok(reuse) => {
                                let summary = reuse.summary();
                                let since = summary.strip_prefix("ran: ").unwrap_or(&summary);
                                format!("no pass as it is at this commit; since its last pass, {since}")
                            }
                            Err(error) => format!("no pass under its key {key}; {error}"),
                        });
                    }
                    Err(error) => requirement.why = Some(format!("its pass cannot be read: {error}")),
                }
                requirements.push(requirement);
            }
        }
    }

    let mut locks = vec![];
    let mut waits = vec![];
    let mut hinted = vec![];
    let local_system = nix.system()?;
    let mut build_requirements = vec![];
    // The keys a required build must be signed by, for what is said of their algorithms.
    let mut pinned_for_builds: Vec<String> = vec![];
    // Each declared entry the binary cache holds, with that cache: what the channel may offer.
    let mut built: BTreeMap<(String, String), Result<(crate::nix::Entry, String), String>> = BTreeMap::new();
    for (system, names) in &target.builds {
        let builds = nix.builds(&at, system)?;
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
        if *system != local_system && !options.wait.is_zero() {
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
                    options.wait.as_secs()
                );
                let began = std::time::Instant::now();
                let mut held = false;
                while began.elapsed() < options.wait {
                    std::thread::sleep(options.wait_poll.min(options.wait));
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
            // What a follower fetches it from: the cache as its readers reach it.
            let read_from = builds
                .binary_cache
                .as_ref()
                .and_then(|declared| declared.substituter.clone())
                .unwrap_or_else(|| cache.url.clone());
            let offered = status.clone().map(|()| (entry.clone(), read_from));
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
                        Some(Ok((entry, cache))) => match entry.outputs.get("out") {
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
                                    binary_cache: cache.clone(),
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
                met: false,
                evidence: None,
                why: None,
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
    let admitted =
        requirements.iter().all(|r| r.met) && !locks.iter().any(|(_, lock)| matches!(lock, LockOutcome::Conflict(_)));
    let admission = Admission {
        target: options.target.clone(),
        commit: commit.clone(),
        evaluated: at,
        run: run.clone(),
        at: timestamp(SystemTime::now()),
        admitted,
        requirements,
    };
    let record = Name::new(format!("admissions/{}/{commit}/{run}.json", options.target)).map_err(|e| e.to_string())?;
    provable_records::create(&store, &record, &admission).map_err(|e| format!("{record}: {e}"))?;
    // An admitted commit moves the target's channel, forward only.
    let channel = (admitted && !target.channel.is_empty()).then(|| {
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
    if !target.channel.is_empty() {
        let list = format!("provable.targets.{}.channelKeys", options.target);
        trust.extend(migration(Surface::Channel, &algorithms(&target.channel_keys)).next(&list));
    }
    if !pinned_for_builds.is_empty() {
        trust
            .extend(migration(Surface::Build, &algorithms(&pinned_for_builds)).next("provable.binaryCache.publicKeys"));
    }
    Ok(GateReport {
        admission,
        record,
        locks,
        channel,
        trust,
        waited: waits,
        hinted,
    })
}

/// The keys a gate signs with, as this machine has them: the key given for this run, or the
/// authority the target names (a key file, a key its hardware holds, or a sealed key,
/// unsealed until this value goes), and the co-signer the target names.
struct Signers {
    key: Option<PathBuf>,
    hardware: Option<(PathBuf, PathBuf)>,
    cosign: Option<(PathBuf, PathBuf)>,
    /// A sealed key, unsealed: its private file is there for as long as this is.
    _opened: Option<provable_trust::Acquired>,
}

impl Signers {
    fn publication<'a>(&'a self, target: &'a crate::nix::Target) -> Publication<'a> {
        Publication {
            remote: target.channel_remote.as_deref(),
            key: self.key.as_deref(),
            hardware: self
                .hardware
                .as_ref()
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
    let had = match (&options.channel_key, &target.channel_authority) {
        (None, Some(authority)) => Some(routes.check(authority).map_err(|refusal| {
            format!("the channel's authority: {refusal}; name the machine's routes with PROVABLE_AUTHORITIES")
        })?),
        _ => None,
    };
    let hardware = match (&had, &routes.helper) {
        (Some(had), Some(helper)) if had.form == Form::Hardware => Some((helper.clone(), had.source.clone())),
        _ => None,
    };
    // A sealed key is unsealed for this one gate, into a private file that is gone when it
    // is: a key no hardware can hold (an algorithm it has not) is kept this way, and signs
    // as a key file does.
    let opened = match &had {
        Some(had) if had.form == Form::Sealed => Some(
            routes
                .acquire(&had.authority)
                .map_err(|refusal| format!("the channel's authority: {refusal}"))?,
        ),
        _ => None,
    };
    let file = match &had {
        Some(had) if had.form == Form::File => Some(had.source.clone()),
        _ => opened.as_ref().map(|opened| opened.file.clone()),
    };
    if let Some(had) = had.as_ref().filter(|_| hardware.is_none() && file.is_none()) {
        return Err(format!(
            "the channel's authority {:?} is {:?} on this machine, which cannot sign a channel{}",
            had.authority,
            had.form,
            if had.form == Form::Hardware {
                ": the routes name no helper"
            } else {
                ""
            }
        ));
    }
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
    Ok(Signers {
        key: options.channel_key.clone().or(file),
        hardware,
        cosign,
        _opened: opened,
    })
}
