//! What follows an admission: the target's channel moves to the commit, what it holds is
//! named in the binary cache, and the branch moves with it (docs/design.md, The gate). The
//! gate judges and this acts, and it acts only on what the gate handed it
//! ([`ToPublish`]), which there is of an admitted commit and of no other.

use crate::gate::{Caller, GateOptions, GateReport};
use crate::nix::Nix;
use crate::phases::Phases;
use provable_effect::channel::Published;
use provable_effect::refs::Publication;
use provable_effect::signing::signers;
use provable_judgement::declared::Builds;
use provable_judgement::declared::Target;
use provable_judgement::{MayLand, judge_landing};
use provable_observation::channel::{Channel, Source, source_reference, source_url};
use provable_records::{DirectoryStore, Name};

/// What the gate knows of a commit it admitted that publishing it needs.
#[derive(Debug)]
pub struct ToPublish {
    pub target: Target,
    /// The flake at the commit.
    pub at: String,
    /// What the channel is to name.
    pub channel: Channel,
    /// The declared builds of this system, when the gate evaluated them.
    pub builds: Option<Result<Builds, String>>,
}

/// Publish what `report` admits, when it is there to be published, and say in the report what
/// came of it, and in `phases` how long each part took. Called twice it does nothing the
/// second time.
pub fn publish(nix: &dyn Nix, options: &GateOptions, caller: Caller, report: &mut GateReport, phases: &mut Phases) {
    let Some(to) = report.to_publish.take() else { return };
    let commit = report.admission.commit.clone();
    let may = || judge_landing(&commit, &report.admission.requirements);
    let onto = caller.onto.or(to.target.land.as_ref());

    // An admitted commit moves the target's channel, forward only. A target that declares
    // something of a channel and has none publishes nothing, and that is said: silence there
    // reads as a channel that moved.
    let declared = to.target.of_no_channel();
    report.no_channel = (!declared.is_empty()).then(|| {
        format!(
            "provable.targets.{} names {} and has no channel: it offers nothing (channel.<system>) and does not give its source (channelSource)",
            options.target,
            declared.join(", ")
        )
    });
    let channel = may()
        .filter(|_| to.target.has_channel())
        .map(|may| phases.time("channel", || moved(nix, options, &caller, &to, &report.record, may)));

    // What the channel holds in the binary cache is said there each time it is published,
    // so the cache's collection keeps it (docs/design.md, What the binary cache keeps). A
    // channel that offers no build has nothing there, and needs no cache.
    let nothing_there = || {
        provable_observation::channel::held(&options.flake, &options.target)
            .is_ok_and(|held| held.is_some_and(|(_, paths)| paths.is_empty()))
    };
    if matches!(
        &channel,
        Some(Ok(Published::Moved { .. } | Published::Unchanged { .. }))
    ) && !nothing_there()
    {
        let held = phases.time("holds", || held(nix, options, &to));
        let said = crate::holds::HoldsSaid::of(&options.target, &commit, held);
        // The channel is published by now: a record that cannot be written is said and
        // undoes nothing.
        let name = format!("holds/{}/{commit}/{}.json", options.target, report.admission.run);
        report.holds_unrecorded = Name::new(name)
            .map_err(|e| e.to_string())
            .and_then(|name| {
                provable_records::create(&DirectoryStore::new(&options.state), &name, &said)
                    .map_err(|e| format!("{name}: {e}"))
            })
            .err();
        report.holds = Some(said);
    }
    // Nobody waits any more for what this admission answers. A request left standing asks
    // for what is already answered, so not withdrawing one is said and undoes nothing.
    if let Some(remote) = to.target.channel_remote.as_deref() {
        let withdrawn = || provable_effect::request::withdraw(&options.flake, &options.target, &commit, remote);
        if let Err(why) = phases.time("request", withdrawn) {
            eprintln!("provable admit: {why}");
        }
    }
    // A channel that moved has machines to tell.
    if matches!(&channel, Some(Ok(Published::Moved { .. }))) {
        report
            .hinted
            .extend(phases.time("hints", || crate::hint::send(&options.hints)));
    }

    // The commit lands where whoever asked says, or its target. Where the channel moved, the
    // branch moved with it and this finds it there; a target with no channel lands here.
    report.landed = match (onto, may(), &channel) {
        // Where the channel cannot follow, the branch does not go.
        (Some(land), Some(_), Some(Ok(Published::NotAfter { reference, names }))) => Some(Err(format!(
            "refs/heads/{} of {} is left where it is: {reference} names {names}, which {commit} is not after, so the channel could not follow",
            land.branch, land.remote
        ))),
        (Some(land), Some(may), None | Some(Ok(_))) => {
            let land = || provable_effect::channel::land(&options.flake, may, land, caller.turn);
            Some(phases.time("branch", land))
        }
        _ => None,
    };
    report.channel = channel;
}

/// Move the channel to the commit that `may` land, admitted by `record`.
fn moved(
    nix: &dyn Nix,
    options: &GateOptions,
    caller: &Caller,
    to: &ToPublish,
    record: &Name,
    may: MayLand,
) -> Result<Published, String> {
    let message = format!("{} at {}\n\nAdmitted by {record}.", options.target, may.commit());
    let signers = signers(&options.cache.routes, &to.target)?;
    let publication = Publication {
        onto: caller.onto.or(to.target.land.as_ref()),
        turn: caller.turn,
        ..signers.publication(&to.target)
    };
    // The commit's own outputs, when the channel gives them: named and fingerprinted from one
    // more evaluation of the commit, nothing built.
    let source = |code: &Option<String>| -> Result<Source, String> {
        let url = source_url(&options.flake, publication.remote)?;
        let given = nix.outputs_at(&to.at)?;
        Ok(Source {
            url,
            reference: source_reference(&options.target),
            code: code.clone().unwrap_or_else(|| given.nar_hash.clone()),
            nar_hash: given.nar_hash,
            outputs: given.names,
            packages: given.packages,
        })
    };
    let source = to.target.channel_source.as_ref().map(|declared| source(&declared.code));
    let channel = Channel {
        source: source
            .transpose()
            .map_err(|why| format!("the commit's own outputs (channelSource) could not be named: {why}"))?,
        ..to.channel.clone()
    };
    let cache = &options.cache_root;
    crate::channel::publish(nix, &options.flake, cache, may, &channel, &message, &publication)
}

/// Write what the target's channel holds in the binary cache: the object's name there, and
/// what it says.
fn held(nix: &dyn Nix, options: &GateOptions, to: &ToPublish) -> Result<(String, crate::holds::Holds), String> {
    let builds = match &to.builds {
        Some(builds) => builds.clone(),
        None => nix.system().and_then(|system| nix.builds(&to.at, &system)),
    };
    let applied = options
        .cache
        .apply(builds.ok().and_then(|builds| builds.binary_cache))?;
    let objects = crate::objects::Objects::of(&applied.cache.url)?;
    let writes = applied.cache.writes?;
    let repository = source_url(&options.flake, to.target.channel_remote.as_deref())?;
    crate::holds::write(&options.flake, &repository, &options.target, &objects, writes.as_ref())?
        .map(|(name, holds)| (objects.named(&name), holds))
        .ok_or_else(|| "the target's channel names nothing yet".to_owned())
}
