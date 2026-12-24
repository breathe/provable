//! A target's channel: what the newest admitted commit offers, published for others to follow.
//!
//! A target may declare offers, each the outputs of a check it requires or a build entry it
//! requires. When the gate admits a commit, it publishes the commit and the exact store path
//! of each offer to a Git ref of the repository, `refs/provable/channel/<target>`: no branch,
//! so no push or branch listing carries it. The ref's tree is a small flake (`flake.nix`,
//! generated, and `channel.json`, the record). A check's outputs are offered as a
//! fixed-output derivation whose output path is the admitted store path; a build entry's
//! output as that store path itself, by name. Either way following the channel builds and
//! copies nothing: a consumer names the ref as a flake input, and updating the input moves
//! it to the newest admitted commit.
//!
//! The channel moves only forward: to a commit the one it names is an ancestor of. What the
//! channel names now and what it named before are held from garbage collection, and what it
//! lets go is deleted from the store unless something else holds it.

use crate::git::{has, is_after};
use crate::nix::{Land, Nix, Turn};
use crate::project::{self, OfProject};
use crate::roots::{Released, mark_used};
use provable_judgement::{MayLand, MayMove, Move, judge_move};
use provable_records::{Schema, digest, hash};
use provable_trust::algorithms::COSIGN;
use provable_trust::base64::{base64, unbase64};
use provable_trust::hardware::Key;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a channel names: one commit of a target, and what it offers on each system. The
/// same commit gives the same record, so publishing it again changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// The project whose target it is, when its flake declares a name (`crate::project`).
    pub project: Option<String>,
    pub target: String,
    /// The admitted commit.
    pub commit: String,
    pub systems: BTreeMap<String, System>,
    /// The admitted commit's own source and what its flake gives, when the target's channel
    /// gives that too (`channelSource`).
    pub source: Option<Source>,
}

/// The admitted commit's source, pinned by its hash, and what its flake gives: the channel's
/// flake reads each output from it, with the offers laid over its packages. The fingerprints
/// say what a move changes without fetching anything: a consumer that finds the same ones
/// for its system has nothing to move for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Where the commit is fetched from: a Git repository as a flake names one
    /// (`git+https://…`, `git+ssh://…`, `git+file://…`), without a query.
    pub url: String,
    /// The ref there that holds the commit: `refs/provable/source/<target>`.
    #[serde(rename = "ref")]
    pub reference: String,
    /// The hash of the source's archive, as Nix writes it (`sha256-…`).
    pub nar_hash: String,
    /// What stands for every output but the packages: the store path the target says they
    /// are made of (`channelSource.code`), or, without one, the source's hash.
    pub code: String,
    /// The flake's outputs other than `packages`, by name.
    pub outputs: Vec<String>,
    /// `packages.<system>.<name>`: the derivation of each.
    pub packages: BTreeMap<String, BTreeMap<String, String>>,
}

/// The record as it is written: it names its project; a build's offer names the hash of its
/// path's archive, and a binary cache only when the flake declares one for those who
/// follow; the source is there when the target gives one. Version 5 named no project, and
/// version 4 no hash of a build's either.
#[derive(Serialize, Deserialize)]
struct ChannelV6 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    target: String,
    commit: String,
    systems: BTreeMap<String, System>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<Source>,
}

impl Schema for ChannelV6 {
    const SCHEMA: &'static str = "provable.channel.v6";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED, "provable.channel.v4"];
}

impl OfProject for ChannelV6 {
    const UNNAMED: &'static str = "provable.channel.v5";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The record with a source, as it was written when every build's offer named the cache its
/// gate read it at. One without a source was written as `ChannelV2`.
#[derive(Serialize, Deserialize)]
struct ChannelV3 {
    target: String,
    commit: String,
    systems: BTreeMap<String, System>,
    source: Source,
}

impl Schema for ChannelV3 {
    const SCHEMA: &'static str = "provable.channel.v3";
}

/// The record without a source.
#[derive(Serialize, Deserialize)]
struct ChannelV2 {
    target: String,
    commit: String,
    systems: BTreeMap<String, System>,
}

impl Schema for ChannelV2 {
    const SCHEMA: &'static str = "provable.channel.v2";
}

impl Channel {
    /// Whether this record and `other` are the same admission: the same target, commit and
    /// offers, whatever each says of where things are fetched from. The binary cache's URL
    /// and the source's are as the machine that gated spells them, so two machines that
    /// gate one commit write records that differ there and nowhere else.
    pub fn admits_as(&self, other: &Channel) -> bool {
        let plain = |channel: &Channel| {
            let mut channel = channel.clone();
            for system in channel.systems.values_mut() {
                for offer in system.offers.values_mut() {
                    // And what a build's path holds, which follows from the path: a record
                    // written before build offers named it is the same admission.
                    if let Offer::Build {
                        binary_cache, nar_hash, ..
                    } = offer
                    {
                        binary_cache.clear();
                        nar_hash.clear();
                    }
                }
            }
            if let Some(source) = &mut channel.source {
                source.url.clear();
            }
            channel
        };
        plain(self) == plain(other)
    }

    /// The record's bytes, as `channel.json` holds them.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let Channel {
            project,
            target,
            commit,
            systems,
            source,
        } = self.clone();
        project::encode(&ChannelV6 {
            project,
            target,
            commit,
            systems,
            source,
        })
    }

    /// The channel `bytes` record, in any version a channel was published as.
    pub fn decode(bytes: &[u8]) -> Result<Channel, String> {
        let newest = provable_records::decode::<ChannelV6>(bytes).map(|record| Channel {
            project: record.project,
            target: record.target,
            commit: record.commit,
            systems: record.systems,
            source: record.source,
        });
        let sourced = |_| {
            provable_records::decode::<ChannelV3>(bytes).map(|record| Channel {
                project: None,
                target: record.target,
                commit: record.commit,
                systems: record.systems,
                source: Some(record.source),
            })
        };
        let earlier = |_| {
            provable_records::decode::<ChannelV2>(bytes).map(|record| Channel {
                project: None,
                target: record.target,
                commit: record.commit,
                systems: record.systems,
                source: None,
            })
        };
        let first = |_| provable_records::decode::<ChannelV1>(bytes).map(Channel::from);
        // What is said of a record no version reads is what the newest version found.
        newest
            .or_else(|error| sourced(()).or_else(earlier).or_else(first).map_err(|_| error))
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct System {
    /// Each offer by its name.
    pub offers: BTreeMap<String, Offer>,
}

/// One offer: a store path, and what at the admitted commit names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "of", rename_all = "snake_case")]
pub enum Offer {
    /// The outputs of a check, as its pass at the admitted commit names them.
    Check {
        check: String,
        /// The store path, addressed by content.
        path: String,
        /// The hash of the path's archive, as Nix writes it (`sha256-…`): with the path's
        /// name, it is what the path is derived from.
        nar_hash: String,
        /// The pass that names those outputs.
        pass: String,
    },
    /// The output `out` of a build entry, as the flake at the admitted commit evaluates it.
    Build {
        build: String,
        /// The store path, addressed by the derivation.
        path: String,
        /// The derivation whose output it is.
        drv: String,
        /// The binary cache it is fetched from, as the flake declares one for those who
        /// follow (`provable.binaryCache.substituter`); empty, and absent from the record,
        /// when it declares none: a machine that follows then says where it fetches from.
        /// A record before `provable.channel.v4` always names one: where its gate read it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        binary_cache: String,
        /// The hash of the path's archive, as Nix writes it (`sha256-…`): as its gate read
        /// it, from its own store for its own system and back from the binary cache for
        /// another's. What is fetched is compared with it. Empty, and absent from the
        /// record, in a record before `provable.channel.v5`.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        nar_hash: String,
    },
}

impl Offer {
    pub fn path(&self) -> &String {
        match self {
            Offer::Check { path, .. } | Offer::Build { path, .. } => path,
        }
    }

    /// The hash of the path's archive the record names, when it names one.
    pub fn nar_hash(&self) -> Option<&str> {
        match self {
            Offer::Check { nar_hash, .. } | Offer::Build { nar_hash, .. } => {
                Some(nar_hash.as_str()).filter(|hash| !hash.is_empty())
            }
        }
    }
}

/// The record before a channel could offer a build entry: every offer a check's outputs.
#[derive(Deserialize)]
struct ChannelV1 {
    target: String,
    commit: String,
    systems: BTreeMap<String, SystemV1>,
}

#[derive(Deserialize)]
struct SystemV1 {
    offers: BTreeMap<String, OfferV1>,
}

#[derive(Deserialize)]
struct OfferV1 {
    check: String,
    path: String,
    nar_hash: String,
    pass: String,
}

impl Schema for ChannelV1 {
    const SCHEMA: &'static str = "provable.channel.v1";
}

impl From<ChannelV1> for Channel {
    fn from(old: ChannelV1) -> Channel {
        let offer = |(name, offer): (String, OfferV1)| {
            let OfferV1 {
                check,
                path,
                nar_hash,
                pass,
            } = offer;
            let offer = Offer::Check {
                check,
                path,
                nar_hash,
                pass,
            };
            (name, offer)
        };
        let system = |(name, system): (String, SystemV1)| {
            let offers = system.offers.into_iter().map(offer).collect();
            (name, System { offers })
        };
        Channel {
            project: None,
            target: old.target,
            commit: old.commit,
            systems: old.systems.into_iter().map(system).collect(),
            source: None,
        }
    }
}

/// The ref a target's channel is published to.
pub fn reference(target: &str) -> String {
    format!("refs/provable/channel/{target}")
}

/// The ref that holds the commit a target's channel names, where the channel is published:
/// what the channel's flake fetches the admitted source by. No branch, as the channel's is
/// none, so the source is there whether or not the commit's branch was pushed.
pub fn source_reference(target: &str) -> String {
    format!("refs/provable/source/{target}")
}

/// A Git repository's address as a flake names one (`git+https://…`, `git+ssh://…`,
/// `git+file://…`), from what Git calls it: a URL, `user@host:path`, or a folder.
pub fn flake_url(address: &str) -> Result<String, String> {
    let address = address.trim();
    if let Some(rest) = address.strip_prefix("git+") {
        return Ok(format!("git+{rest}"));
    }
    if ["https://", "http://", "ssh://", "file://"]
        .iter()
        .any(|scheme| address.starts_with(scheme))
    {
        return Ok(format!("git+{address}"));
    }
    if address.starts_with('/') {
        return Ok(format!("git+file://{address}"));
    }
    // What Git reads as `ssh://user@host/path`.
    if let Some((host, path)) = address.split_once(':')
        && !host.is_empty()
        && !host.contains('/')
        && !path.is_empty()
    {
        return Ok(format!("git+ssh://{host}/{}", path.trim_start_matches('/')));
    }
    Err(format!(
        "{address:?} is no Git repository's address that a flake can name"
    ))
}

/// Where the source of a channel of the repository holding `flake` is fetched from: the
/// remote the channel is pushed to, by its URL, or, without one, the repository itself on
/// this machine (its main checkout, which every worktree shares).
pub fn source_url(flake: &Path, remote: Option<&str>) -> Result<String, String> {
    let Some(remote) = remote else {
        let common = git(
            flake,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            None,
        )?;
        return flake_url(common.strip_suffix("/.git").unwrap_or(&common));
    };
    // A remote's name, or the address itself.
    match git(flake, &["remote", "get-url", remote], None) {
        Ok(address) => flake_url(&address),
        Err(_) => flake_url(remote),
    }
}

/// What publishing did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Published {
    /// The channel now names the commit: the ref, its new commit, and the one before.
    Moved {
        reference: String,
        at: String,
        before: Option<String>,
        /// The offers the channel no longer holds, deleted from the store or kept by
        /// another root.
        released: Vec<Released>,
        /// The remote the ref was pushed to, when the target names one.
        pushed: Option<String>,
        /// The public key the channel's commit is signed with, when a key was given.
        signed: Option<String>,
        /// The public key the channel is co-signed with, when it is.
        cosigned: Option<String>,
        /// Where the commit's source is fetched from, when the channel gives its outputs.
        source: Option<String>,
    },
    /// The channel already named this commit and these offers.
    Unchanged {
        reference: String,
        at: String,
        /// The remote the ref was pushed to again, when the target names one.
        pushed: Option<String>,
    },
    /// The channel names a commit that the admitted one is not after, so it stays.
    NotAfter { reference: String, names: String },
}

/// The channel's flake: its packages are the offers. A check's outputs are derived from the
/// hash of their content, so that the derivation's output path is the admitted store path:
/// Nix then finds the path in the store and builds nothing, and a path that is gone fails
/// here, naming it, since building again would make other bytes than those that were
/// admitted. A build entry's output is the admitted store path itself, named so that what
/// uses it depends on it: a set shaped as a package, with no derivation of its own, so the
/// source need not be evaluated again. A path that is gone fails when something is built
/// from it, Nix naming the path.
///
/// A channel with a source (`channel.source`) gives the admitted commit's own flake outputs
/// too: each is read from that commit's flake, fetched from where the record says by the commit
/// and held to the hash of its source, so what is read is what was admitted wherever
/// it is fetched from. The offers lie over its packages: a package the channel offers is
/// the admitted store path, under every name the flake gives that derivation (an offer of
/// `tool` is also `default` when they are one), and one it does not offer is built from
/// the admitted source.
/// The record names every output, so nothing is fetched until one that is not an offer is
/// used. An offered build of a package's name also gives `fromSource`, that package as the
/// admitted source derives it, refused unless its derivation is the one the record names:
/// it evaluates on a machine that has not the path. `sourceFrom URL` gives the same outputs with the source fetched from another place
/// that has the commit (the repository as this machine reaches it).
pub const FLAKE: &str = r#"# Generated by provable: the channel of one target. channel.json is the record.
{
  outputs =
    { self }:
    let
      channel = builtins.fromJSON (builtins.readFile ./channel.json);
      source = channel.source or null;
      offers = builtins.mapAttrs (system: of: builtins.mapAttrs (offer system) of.offers) channel.systems;
      from =
        url:
        let
          # Fetched by the commit, and then held to the hash of the admitted source. (The
          # hash is not put in the address: for an https remote Nix sends an address's
          # other parameters on to the server.)
          fetched = builtins.getFlake "${url}?ref=${source.ref}&rev=${channel.commit}";
          admitted =
            assert
              fetched.sourceInfo.narHash == source.nar_hash
              || throw "provable channel: ${url} gave a source for ${channel.commit} with the hash ${fetched.sourceInfo.narHash}, and ${source.nar_hash} was admitted";
            fetched;
          packages =
            builtins.mapAttrs (
              system: _:
              let
                records = (channel.systems.${system} or { offers = { }; }).offers;
                # The offered build that a derivation is, by the offer's name: a package
                # is its offer under every name the flake gives it (`default` and its own),
                # so a name never decides whether what is used is what was admitted.
                offering =
                  drv:
                  let
                    names = builtins.filter (
                      name: (records.${name}.of or "check") == "build" && records.${name}.drv == drv
                    ) (builtins.attrNames records);
                  in
                  if names == [ ] then null else builtins.head names;
              in
              builtins.mapAttrs (
                name: drv:
                let
                  offer = offering drv;
                in
                if offer == null then
                  admitted.packages.${system}.${name}
                else
                  offers.${system}.${offer} // { fromSource = held system name records.${offer}; }
              ) (source.packages.${system} or { })
              // builtins.mapAttrs (fromSource system) (offers.${system} or { })
            ) (source.packages // offers);
          # The package `name` as the admitted source derives it, refused unless its
          # derivation is the one `record` names.
          held =
            system: name: record:
            let
              package = admitted.packages.${system}.${name};
            in
            assert
              builtins.unsafeDiscardStringContext package.drvPath == record.drv
              || throw "provable channel: the source admitted at ${channel.commit} gives ${name} the derivation ${builtins.unsafeDiscardStringContext package.drvPath} for ${system}, and ${record.drv} was offered";
            package;
          # An offered build is a path that must be in the store of whoever evaluates what
          # names it. `fromSource` is the same output as the admitted source's own
          # derivation, held to the derivation the record names: evaluating it needs the
          # source and no path, so a machine of any system can, and what is built from it
          # takes the path from the store or a cache that has it, or builds it.
          fromSource =
            system: name: offered:
            let
              record = channel.systems.${system}.offers.${name};
            in
            if (record.of or "check") != "build" || !((source.packages.${system} or { }) ? ${name}) then
              offered
            else
              offered // { fromSource = held system name record; };
        in
        builtins.listToAttrs (
          map (name: {
            inherit name;
            value = admitted.${name};
          }) source.outputs
        )
        // {
          inherit channel packages;
        };
      built =
        system: offer:
        let
          package = {
            type = "derivation";
            name = builtins.substring 33 (-1) (baseNameOf offer.path);
            inherit system;
            outPath = builtins.appendContext offer.path { ${offer.path}.path = true; };
            outputs = [ "out" ];
            out = package;
            outputName = "out";
            # The path as text, which names it and asks nothing of whoever evaluates:
            # `outPath` must be in the evaluating machine's store, or in a store it fetches
            # from, and a machine of another system has neither. A configuration that says
            # what a deployment wants says this, and the deployment fetches it.
            offered = offer.path;
          };
        in
        package;
      offer =
        system: name: offer:
        if (offer.of or "check") == "build" then built system offer else checked system name offer;
      checked =
        system: name: offer:
        let
          made = derivation {
            # The store path's own name: with the hash, it gives the same path.
            name = builtins.substring 33 (-1) (baseNameOf offer.path);
            inherit system;
            builder = "/bin/sh";
            args = [
              "-c"
              "echo 'provable channel: ${offer.path}, the outputs of ${offer.check} admitted at ${channel.commit}, is no longer in the Nix store. Run provable prove ${offer.check} at that commit and gate it again.' >&2; exit 1"
            ];
            outputHashMode = "recursive";
            outputHashAlgo = "sha256";
            outputHash = offer.nar_hash;
          };
        in
        assert made.outPath == offer.path || throw "provable channel: ${name} names ${offer.path}, which its hash does not give";
        made // { offered = offer.path; };
    in
    if source == null then
      {
        inherit channel;
        packages = offers;
      }
    else
      from source.url // { sourceFrom = from; };
}
"#;

fn git(repository: &Path, arguments: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    git_given(repository, arguments, stdin, input)
}

/// `git push`, made in `turn` when there is one ([`Turn`]).
fn git_push(repository: &Path, arguments: &[&str], turn: Option<&Turn>) -> Result<String, String> {
    let stdin = match turn {
        Some(Turn(held)) => held.try_clone().map_err(|e| format!("the turn's lock: {e}"))?.into(),
        None => Stdio::null(),
    };
    git_given(repository, &[&["push", "--quiet"], arguments].concat(), stdin, None)
}

fn git_given(repository: &Path, arguments: &[&str], stdin: Stdio, input: Option<&[u8]>) -> Result<String, String> {
    let mut command = crate::git::command();
    command
        .arg("-C")
        .arg(repository)
        .args(arguments)
        // The channel's commits are provable's, whoever runs the gate.
        .env("GIT_AUTHOR_NAME", "provable")
        .env("GIT_AUTHOR_EMAIL", "provable@localhost")
        .env("GIT_COMMITTER_NAME", "provable")
        .env("GIT_COMMITTER_EMAIL", "provable@localhost")
        .stdin(stdin);
    let said = crate::git::finish(&mut command, &arguments.join(" "), input)?;
    Ok(String::from_utf8_lossy(&said).trim().to_owned())
}

/// The channel the ref of `target` names in the repository holding `flake`, with the ref's
/// commit; `None` when it has none yet.
pub fn current(flake: &Path, target: &str) -> Result<Option<(String, Channel)>, String> {
    let reference = reference(target);
    let Ok(at) = git(flake, &["rev-parse", "--verify", "--quiet", &reference], None) else {
        return Ok(None);
    };
    let record = git(flake, &["show", &format!("{at}:channel.json")], None)?;
    // A channel last published by an earlier provable holds the record as it was then.
    let channel = Channel::decode(record.as_bytes()).map_err(|e| format!("{reference} at {at}: {e}"))?;
    Ok(Some((at, channel)))
}

/// What a target's channel says of one commit, read from the repository holding `flake`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The commit the channel's record names: `commit` itself where a move of the channel
    /// named it, else what the channel names now.
    pub names: String,
    /// The channel's own commit that holds that record.
    pub at: String,
    /// Whether that commit is signed by one of `keys`, and co-signed by one when any of them
    /// is a co-signing key.
    pub signed: bool,
    /// Which of `keys` signed it: the signing key, then the co-signing one. One alone may be
    /// here though `signed` is false, where the other was asked for too.
    pub signed_by: Vec<String>,
}

/// The move of `target`'s channel that named `commit`, wherever in the channel's history it
/// is, and whether the keys pinned for the channel signed it; where no move named it, what
/// the channel names now. `None` when the channel has never been published here. With no
/// key pinned nothing is signed by a pinned key.
pub fn named(flake: &Path, target: &str, commit: &str, keys: &[String]) -> Result<Option<Named>, String> {
    match current(flake, target)? {
        Some((tip, now)) => named_in(flake, target, (&tip, now.commit), commit, keys).map(Some),
        None => Ok(None),
    }
}

/// Whether the channel of `target` has named `commit`, asked of `remote` where it is published
/// there: signed as `keys` pin it, when they do. This checkout's own ref stays where it is.
pub fn has_named(
    flake: &Path,
    target: &str,
    commit: &str,
    remote: Option<&str>,
    keys: &[String],
) -> Result<bool, String> {
    let reference = reference(target);
    let tip = match remote {
        None => git(flake, &["rev-parse", "--verify", "--quiet", &reference], None).unwrap_or_default(),
        Some(remote) => {
            let listed = git(flake, &["ls-remote", remote, &reference], None)?;
            if !listed.is_empty() {
                git(flake, &["fetch", "--quiet", remote, &reference], None)?;
            }
            listed.split_whitespace().next().unwrap_or_default().to_owned()
        }
    };
    if tip.is_empty() {
        return Ok(false);
    }
    let named = named_in(flake, target, (&tip, String::new()), commit, keys)?;
    let found = named.names == commit && (keys.is_empty() || named.signed);
    crate::git::in_whole_history(flake, found)
}

/// [`named`], of the channel as its commit `tip` has it, which names `now`.
fn named_in(
    flake: &Path,
    target: &str,
    (tip, now): (&str, String),
    commit: &str,
    keys: &[String],
) -> Result<Named, String> {
    // A move's message names its commit; its record is what is believed.
    let said = format!("{target} at {commit}");
    let moves = git(
        flake,
        &["log", "--format=%H", "--fixed-strings", "--grep", &said, tip],
        None,
    )?;
    let moved = moves.lines().find(|at| {
        git(flake, &["show", &format!("{at}:channel.json")], None)
            .ok()
            .and_then(|record| Channel::decode(record.as_bytes()).ok())
            .is_some_and(|channel| channel.commit == commit)
    });
    let Some(at) = moved else {
        return Ok(Named {
            names: now,
            at: tip.to_owned(),
            signed: false,
            signed_by: vec![],
        });
    };
    let pinned: Vec<String> = keys.iter().filter(|key| !cosigns(key)).cloned().collect();
    let mut signers = vec![];
    for key in pinned {
        if signed_by(flake, at, std::slice::from_ref(&key))? {
            signers.push(bare(&key));
            break;
        }
    }
    let signed = !signers.is_empty();
    // The second signature, where a pinned key asks for one: by a pinned key, over this
    // commit's record and flake.
    let asks = keys.iter().any(|key| cosigns(key));
    let cosigned = asks && cosigned_by(flake, target, at, keys)?;
    if let Some(held) = cosignature(flake, at).filter(|_| cosigned) {
        signers.push(format!("{} {}", held.algorithm, held.public));
    }
    Ok(Named {
        names: commit.to_owned(),
        at: at.to_owned(),
        signed: signed && (cosigned || !asks),
        signed_by: signers,
    })
}

/// Whether the channel's commit `at` holds a co-signature by one of the co-signing keys
/// among `keys`, over that commit's own record and flake.
fn cosigned_by(flake: &Path, target: &str, at: &str, keys: &[String]) -> Result<bool, String> {
    let Some(held) = cosignature(flake, at) else {
        return Ok(false);
    };
    if !keys
        .iter()
        .any(|key| cosigns(key) && bare(key) == format!("{} {}", held.algorithm, held.public))
    {
        return Ok(false);
    }
    let held_at = |file: &str| bytes_at(flake, at, file);
    let message = cosigned(target, held.moves, &held_at("channel.json")?, &held_at("flake.nix")?);
    crate::shared::verifies(&held.public, &message, &held.signature)
}

/// The file `file` of the commit `at`, byte for byte: a signature is over what the file
/// hashes to, and [`git`] trims what it reads.
fn bytes_at(repository: &Path, at: &str, file: &str) -> Result<Vec<u8>, String> {
    crate::git::bytes(repository, &[], &["show", &format!("{at}:{file}")])
}

/// Why the channel's commit `at` is not signed as `keys` pin it, or `None` when it is: by
/// one of the SSH keys among them when there are any, and co-signed by one of the
/// co-signing keys among them when there are any. With no key, any commit is.
pub fn not_signed(repository: &Path, target: &str, at: &str, keys: &[String]) -> Result<Option<String>, String> {
    let pinned: Vec<String> = keys.iter().filter(|key| !cosigns(key)).cloned().collect();
    if !pinned.is_empty() && !signed_by(repository, at, &pinned)? {
        return Ok(Some("is not signed by a key named for it".into()));
    }
    if keys.iter().any(|key| cosigns(key)) && !cosigned_by(repository, target, at, keys)? {
        return Ok(Some("is not co-signed by a co-signing key named for it".into()));
    }
    Ok(None)
}

/// The commit `revision` names in the repository holding `flake`.
pub fn commit_of(flake: &Path, revision: &str) -> Result<String, String> {
    git(
        flake,
        &["rev-parse", "--verify", &format!("{revision}^{{commit}}")],
        None,
    )
}

/// The root folder of a target's channel in a repository: one for all its checkouts.
pub fn root(cache: &Path, repository: &str, target: &str) -> PathBuf {
    cache
        .join("roots")
        .join(format!("channel-{target}-{}", digest(repository)))
}

/// How a channel is published beyond the repository's own ref.
#[derive(Debug, Clone, Copy, Default)]
pub struct Publication<'a> {
    /// The project that says it, by the name its flake declares: what a request and a take
    /// are said to be of. A channel names its own, and what is verified its channel's.
    pub project: Option<&'a str>,
    /// The Git remote, by name or URL, the ref is pushed to first.
    pub remote: Option<&'a str>,
    /// The SSH secret key that signs the channel's commit.
    pub key: Option<&'a Path>,
    /// Or a key the machine's hardware holds.
    pub hardware: Option<&'a Key>,
    /// The public keys the target says its channel is signed by: with any, the commit is
    /// signed by one of them or not published. A co-signing key among them (`mldsa65 …`)
    /// asks for the second signature too.
    pub keys: &'a [String],
    /// The key that co-signs the channel, which the machine's hardware holds.
    pub cosign: Option<&'a Key>,
    /// The branch the commit lands on, when one is named: the channel moves with it, or
    /// not at all (docs/design.md, The gate).
    pub onto: Option<&'a crate::nix::Land>,
    /// The turn the pushes are made in, when whoever publishes has one.
    pub turn: Option<&'a Turn>,
}

/// The branch `commit` is to land on beside its channel's move: whether it has still to be
/// pushed there, or an error when the branch has moved to where the commit is not on its
/// line, so that a channel naming the commit would be one the branch never reaches.
fn to_land(flake: &Path, land: &crate::nix::Land, commit: &str) -> Result<bool, String> {
    let reference = format!("refs/heads/{}", land.branch);
    let listed = git(flake, &["ls-remote", &land.remote, &reference], None)
        .map_err(|error| format!("{} could not be asked where {reference} is: {error}", land.remote))?;
    let Some(tip) = listed.split_whitespace().next() else {
        return Ok(true);
    };
    if !has(flake, tip) {
        git(flake, &["fetch", "--quiet", &land.remote, &reference], None)
            .map_err(|error| format!("{reference} of {} could not be read: {error}", land.remote))?;
    }
    let after = |old: &str, new: &str| is_after(flake, old, new);
    match (after(tip, commit), after(commit, tip)) {
        (true, already) => Ok(!already),
        // The branch has the commit and has gone on.
        (false, true) => Ok(false),
        (false, false) => Err(format!(
            "{reference} of {} has moved to {tip}, which {commit} is not after: the channel is left where it is, since the branch would never reach what it named",
            land.remote
        )),
    }
}

/// A commit off the line of what it is to move: of its channel, or of the branch it lands on.
/// However it is judged, neither could then name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffLine {
    /// Each ref the commit is off the line of, and the commit it names.
    pub refs: Vec<(String, String)>,
    /// The commits to merge, after which it is on every line: one, where a ref's commit is
    /// already in another's.
    pub merge: Vec<String>,
}

impl OffLine {
    pub fn said(&self) -> String {
        let refs: Vec<String> = self.refs.iter().map(|(at, tip)| format!("{at} is at {tip}")).collect();
        format!(
            "{}, and this commit is on another line: merge {} first",
            refs.join(", "),
            self.merge.join(" and ")
        )
    }
}

/// Whether `commit` is off the line of the channel `target` moves, or of the branch it lands
/// on, as they are now: asked before anything is run for it. Off a line is neither before nor
/// after what the ref names. An older commit is not: it leaves the ref where it is. What
/// cannot be asked, or names a commit that cannot be read here, is not said to be anything;
/// the publishing that follows the judgement asks again and says what is wrong.
pub fn off_line(
    flake: &Path,
    name: &str,
    target: &crate::nix::Target,
    onto: Option<&crate::nix::Land>,
    commit: &str,
) -> Option<OffLine> {
    let has = |commit: &str| has(flake, commit);
    let after = |old: &str, new: &str| is_after(flake, old, new);
    if !has(commit) {
        return None;
    }
    let mut refs: Vec<(String, String)> = vec![];
    let mut look = |at: String, tip: &str, remote: Option<&str>, wanted: &str| {
        if let (false, Some(remote)) = (has(tip), remote) {
            let _ = git(flake, &["fetch", "--quiet", remote, wanted], None);
        }
        if has(tip) && !after(tip, commit) && !after(commit, tip) {
            refs.push((at, tip.to_owned()));
        }
    };
    if let Some(land) = onto {
        let branch = format!("refs/heads/{}", land.branch);
        let listed = git(flake, &["ls-remote", &land.remote, &branch], None).unwrap_or_default();
        if let Some(tip) = listed.split_whitespace().next() {
            look(format!("{branch} of {}", land.remote), tip, Some(&land.remote), &branch);
        }
    }
    if target.has_channel() {
        let remote = target.channel_remote.as_deref();
        let channel = reference(name);
        if let Some(remote) = remote {
            catch_up(flake, remote, &channel, &target.channel_keys);
        }
        if let Ok(Some((_, named))) = current(flake, name) {
            look(channel, &named.commit, remote, &named.commit);
        }
    }
    if refs.is_empty() {
        return None;
    }
    let mut merge: Vec<String> = vec![];
    for (_, tip) in &refs {
        if !merge.iter().any(|kept| after(tip, kept)) {
            merge.retain(|kept| !after(kept, tip));
            merge.push(tip.clone());
        }
    }
    Some(OffLine { refs, merge })
}

/// A channel's second signature, by a post-quantum key: `channel.sig` beside the record. It
/// is over [`cosigned`], so over the record, the generated flake, and how many times the
/// channel has moved. A commit's own signature is by an SSH key, which today is of an
/// algorithm a quantum computer breaks wherever hardware holds it; this one is by a key of
/// an algorithm it does not break, which hardware also holds. What follows a channel that
/// pins both requires both, and takes no record whose count of moves is not past the last
/// it followed: whoever broke the first key cannot make the second signature, and cannot
/// offer again an earlier record that has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cosignature {
    /// The key's algorithm: `mldsa65`.
    pub algorithm: String,
    /// The public key, in base64, as the key's line has it.
    pub public: String,
    /// How many times the channel has moved, this move counted.
    pub moves: u64,
    /// The signature, in base64.
    pub signature: String,
}

impl Schema for Cosignature {
    const SCHEMA: &'static str = "provable.cosignature.v1";
}

/// Whether a pinned key is one that co-signs.
fn cosigns(key: &str) -> bool {
    key.split_whitespace().next() == Some(COSIGN)
}

/// What a channel's co-signature is over: the target, the count of moves, and the SHA-256
/// of `channel.json` and of `flake.nix`, each on a line. A consumer makes the same bytes
/// from the commit it was offered.
pub fn cosigned(target: &str, moves: u64, record: &[u8], flake: &[u8]) -> Vec<u8> {
    format!(
        "provable-channel-v1\n{target}\n{moves}\n{}\n{}\n",
        hash(record),
        hash(flake)
    )
    .into_bytes()
}

/// The co-signature the channel's commit `at` holds, if it holds one.
pub fn cosignature(flake: &Path, at: &str) -> Option<Cosignature> {
    let json = git(flake, &["show", &format!("{at}:channel.sig")], None).ok()?;
    provable_records::decode(json.as_bytes()).ok()
}

/// What signs a channel's commit.
enum Signer<'a> {
    /// An SSH secret key in a file.
    Key(PathBuf),
    /// A key the machine's hardware holds.
    Hardware(&'a Key),
}

impl Signer<'_> {
    fn named(&self) -> String {
        match self {
            Signer::Key(key) => key.display().to_string(),
            Signer::Hardware(key) => format!("the hardware key {}", key.handle.display()),
        }
    }
}

/// The commit `unsigned` of `repository`, signed by the hardware key `key`: the same commit
/// with the SSH signature Git expects over it, as a new object. Git signs by handing a key
/// file to `ssh-keygen`; a key that cannot be read is asked for the signature here and the
/// signed commit written as Git writes one.
pub fn sign_commit(repository: &Path, unsigned: &str, key: &Key) -> Result<String, String> {
    // What the signature is over: the commit exactly as it is without one.
    let payload = crate::git::bytes(repository, &[], &["cat-file", "commit", unsigned])?;
    let signature = key.helper.ssh_signature(&key.handle, "git", &payload)?;
    let Some(headers) = payload.windows(2).position(|pair| pair == b"\n\n") else {
        return Err(format!(
            "the commit {unsigned} has no message to put a signature before"
        ));
    };
    // A header's later lines each start with a space.
    let mut signed = payload[..headers].to_vec();
    signed.extend(b"\ngpgsig ");
    signed.extend(signature.trim_end().replace('\n', "\n ").into_bytes());
    signed.extend(&payload[headers..]);
    git(
        repository,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        Some(&signed),
    )
}

/// Do what Git asks of its SSH signing program (`gpg.ssh.program`) as the authority `name`.
///
/// Git runs `PROGRAM -Y sign -n git -f KEY [-U] FILE` and reads the signature from
/// `FILE.sig`. The hardware key signs, so no secret key exists as a file. KEY is the public
/// key that Git's `user.signingKey` names: if it is another key, signing is refused instead
/// of using a key the caller did not choose. Only Git's own namespace is signed.
///
/// Every other operation only verifies, so it goes to `ssh-keygen` unchanged, and its exit
/// status is returned.
pub fn sign_for_git(routes: &provable_trust::Routes, name: &str, asked: &[String]) -> Result<i32, String> {
    let words: Vec<&str> = asked.iter().map(String::as_str).collect();
    let ["-Y", operation, rest @ ..] = &words[..] else {
        return Err("this is what Git runs to sign: it begins with -Y OPERATION".into());
    };
    if *operation != "sign" {
        let status = Command::new("ssh-keygen")
            .args(asked)
            .status()
            .map_err(|e| format!("ssh-keygen: {e}"))?;
        return Ok(status.code().unwrap_or(1));
    }
    let (chosen, file) = match *rest {
        ["-n", "git", "-f", chosen, file] | ["-n", "git", "-f", chosen, "-U", file] => (chosen, file),
        _ => {
            return Err(format!(
                "only a signature Git asks for is made (-Y sign -n git -f KEY FILE), not {}",
                words.join(" ")
            ));
        }
    };
    let read = |file: &str| fs::read(file).map_err(|e| format!("{file}: {e}"));
    let key = routes.key(name).map_err(|refusal| refusal.to_string())?;
    let public = bare(&key.public()?);
    let wanted = bare(&String::from_utf8_lossy(&read(chosen)?));
    if wanted != public {
        return Err(format!(
            "Git's user.signingKey is not {name}'s key: set it to \"key::{public}\""
        ));
    }
    let signature = key.helper.ssh_signature(&key.handle, "git", &read(file)?)?;
    let signed = format!("{file}.sig");
    fs::write(&signed, signature).map_err(|e| format!("{signed}: {e}"))?;
    Ok(0)
}

/// The type and key of an SSH public key line, without its comment.
fn bare(public: &str) -> String {
    public.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// The public key of the SSH secret key in `key`, as `<type> <base64>`.
pub fn public_of(key: &Path) -> Result<String, String> {
    let output = Command::new("ssh-keygen")
        .arg("-y")
        .arg("-f")
        .arg(key)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ssh-keygen: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{} is not an SSH secret key ssh-keygen can read without a passphrase: {}",
            key.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(bare(&String::from_utf8_lossy(&output.stdout)))
}

/// Git's settings to sign and verify with `ssh-keygen`. A person's own settings may name
/// another program, which signs their commits with their key and must not sign a channel.
const BY_SSH_KEYGEN: [&str; 4] = ["-c", "gpg.format=ssh", "-c", "gpg.ssh.program=ssh-keygen"];

/// Whether `commit` in `repository` is signed by one of the SSH public keys `keys`: Git's
/// own check (`git verify-commit`), with those keys as the only allowed signers.
pub fn signed_by(repository: &Path, commit: &str, keys: &[String]) -> Result<bool, String> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let signers = std::env::temp_dir().join(format!("provable-signers-{}-{next}", std::process::id()));
    let lines: String = keys.iter().map(|key| format!("provable {}\n", bare(key))).collect();
    fs::write(&signers, lines).map_err(|e| format!("{}: {e}", signers.display()))?;
    let allowed = format!("gpg.ssh.allowedSignersFile={}", signers.display());
    let verified = git(
        repository,
        &[&BY_SSH_KEYGEN[..], &["-c", &allowed, "verify-commit", commit]].concat(),
        None,
    );
    let _ = fs::remove_file(&signers);
    Ok(verified.is_ok())
}

/// Push the commit that may land where `to` says, never forced: a branch that has moved to
/// something the commit is not after refuses it, and one that has the commit and has gone on is
/// left as it is. Made in `turn`, when there is one. The ref that has it.
pub fn land(flake: &Path, may: MayLand, to: &Land, turn: Option<&Turn>) -> Result<String, String> {
    let (reference, remote) = (format!("refs/heads/{}", to.branch), &to.remote);
    if matches!(to_land(flake, to, may.commit()), Ok(false)) {
        return Ok(format!("{reference} of {remote}"));
    }
    git_push(flake, &[remote, &format!("{}:{reference}", may.commit())], turn)
        .map(|_| format!("{reference} of {remote}"))
        .map_err(|error| format!("{reference} could not be pushed to {remote}: {error}"))
}

/// Move this checkout's `reference` forward to what `remote` names, when that is ahead of
/// it: a channel is published by every machine that gates, and one that publishes on top of
/// what it last saw is refused by a remote another has moved since. Forward only, and, where
/// the target pins keys, only to a commit one of them signed: whoever can write the remote's
/// ref does not thereby move this one. A remote that cannot be asked, or has no such ref,
/// changes nothing; the push that follows says what is wrong with it.
fn catch_up(flake: &Path, remote: &str, reference: &str, keys: &[String]) {
    if git(flake, &["fetch", "--quiet", remote, reference], None).is_err() {
        return;
    }
    let Ok(theirs) = git(flake, &["rev-parse", "--verify", "--quiet", "FETCH_HEAD"], None) else {
        return;
    };
    let ours = git(flake, &["rev-parse", "--verify", "--quiet", reference], None).ok();
    let ahead = match &ours {
        None => true,
        Some(ours) => *ours != theirs && is_after(flake, ours, &theirs),
    };
    let pinned: Vec<String> = keys.iter().filter(|key| !cosigns(key)).cloned().collect();
    if ahead && (pinned.is_empty() || signed_by(flake, &theirs, &pinned).unwrap_or(false)) {
        let _ = git(flake, &["update-ref", reference, &theirs], None);
    }
}

/// Push the channel's commit `at` to `reference` of `remote` (a remote's name or a URL),
/// never forced: a remote whose ref is not an ancestor of `at` refuses it.
fn push(flake: &Path, remote: &str, at: &str, reference: &str, turn: Option<&Turn>) -> Result<(), String> {
    git_push(flake, &[remote, &format!("{at}:{reference}")], turn)
        .map(|_| ())
        .map_err(|error| format!("{reference} could not be pushed to {remote}: {error}"))
}

/// Have `reference` name `at`, only from the commit it was judged at (`from`; none: only when
/// there is no such ref): another that moved it meanwhile wins.
fn move_ref(repository: &Path, reference: &str, at: &str, from: Option<&str>) -> Result<(), String> {
    let none = "0".repeat(40);
    git(repository, &["update-ref", reference, at, from.unwrap_or(&none)], None).map(drop)
}

/// An authority that signs, as a machine has it: a key in a file (one that is kept so, or a
/// sealed one, unsealed for as long as this value is), or a key its hardware holds.
pub struct Held {
    pub key: Option<PathBuf>,
    /// The key, when the hardware holds it.
    pub hardware: Option<Key>,
    _opened: Option<provable_trust::Acquired>,
}

impl Held {
    /// How `routes` have `authority`, which signs `what` (for what a refusal says).
    pub fn of(routes: &provable_trust::Routes, authority: &str, what: &str) -> Result<Held, String> {
        use provable_trust::Form;
        let refused = |refusal| format!("{what}: {refusal}");
        let had = routes.check(authority).map_err(refused)?;
        let (mut key, mut hardware, mut opened) = (None, None, None);
        match had.form {
            Form::File => key = Some(had.source),
            // A sealed key is unsealed for this one use, into a private file that is gone when
            // it is: a key no hardware can hold (an algorithm it has not) is kept this way, and
            // signs as a key file does.
            Form::Sealed | Form::Vault => {
                let acquired = routes.acquire(authority).map_err(refused)?;
                key = Some(acquired.file.clone());
                opened = Some(acquired);
            }
            Form::Hardware => hardware = Some(routes.key(authority).map_err(refused)?),
        }
        Ok(Held {
            key,
            hardware,
            _opened: opened,
        })
    }
}

/// What signs `reference` with what `to` gives, and its public key; none when no key was
/// given and the target pins none. A key the target does not pin does not sign.
fn signer_for<'a>(to: &Publication<'a>, reference: &str) -> Result<Option<(Signer<'a>, String)>, String> {
    // The keys the commit itself may be signed by: every pinned key but the co-signing ones.
    let ssh_keys: Vec<&String> = to.keys.iter().filter(|key| !cosigns(key)).collect();
    let signer = match (to.key, to.hardware) {
        (None, None) if ssh_keys.is_empty() => None,
        (None, None) => {
            return Err(format!(
                "{reference} is signed (the target's channelKeys) and the target names no channelAuthority that this machine has: a key signs a channel by name, through a route"
            ));
        }
        (Some(key), _) => {
            let key = key.canonicalize().map_err(|e| format!("{}: {e}", key.display()))?;
            let public = public_of(&key)?;
            Some((Signer::Key(key), public))
        }
        (None, Some(key)) => {
            let public = bare(&key.public()?);
            Some((Signer::Hardware(key), public))
        }
    };
    if let Some((signer, public)) = &signer
        && !ssh_keys.is_empty()
        && !ssh_keys.iter().any(|listed| bare(listed) == *public)
    {
        return Err(format!(
            "{} ({public}) is not one of the target's channelKeys, so it does not sign {reference}",
            signer.named()
        ));
    }
    Ok(signer)
}

/// A commit of `tree` after `parents`, signed by `signing` when there is one: a key file
/// signs as Git signs with one; a hardware key signs the commit Git made.
fn commit_signed(
    flake: &Path,
    tree: &str,
    message: &str,
    parents: &[&str],
    signing: &Option<(Signer, String)>,
) -> Result<String, String> {
    let signer = match signing {
        Some((Signer::Key(key), _)) => Some(format!("user.signingkey={}", key.display())),
        _ => None,
    };
    let mut commit = vec![];
    if let Some(signer) = &signer {
        commit.extend(BY_SSH_KEYGEN);
        commit.extend(["-c", signer.as_str()]);
    }
    commit.extend(["commit-tree", tree, "-m", message]);
    if signer.is_some() {
        commit.push("-S");
    }
    for parent in parents {
        commit.extend(["-p", parent]);
    }
    let mut at = git(flake, &commit, None)?;
    if let Some((Signer::Hardware(key), _)) = signing {
        at = sign_commit(flake, &at, key)?;
    }
    Ok(at)
}

/// A key that co-signs, and its public key in base64.
struct Cosigner<'a> {
    key: &'a Key,
    public: String,
}

impl Cosigner<'_> {
    /// Its signature of `message`, said with how many `moves` a channel has made.
    fn sign(&self, message: &[u8], moves: u64) -> Result<Cosignature, String> {
        Ok(Cosignature {
            algorithm: COSIGN.into(),
            public: self.public.clone(),
            moves,
            signature: base64(&self.key.sign(message)?),
        })
    }
}

/// The co-signer of what is written to `reference`: none when the target pins no co-signing
/// key, and a refusal when it pins one and none was given, or one it does not pin.
fn cosigner_for<'a>(to: &Publication<'a>, reference: &str) -> Result<Option<Cosigner<'a>>, String> {
    match to.cosign {
        Some(key) => {
            let public = key.public_of(COSIGN)?;
            let line = format!("{COSIGN} {public}");
            if !to.keys.iter().any(|listed| bare(listed) == line) {
                return Err(format!(
                    "the co-signer's key ({line}) is not one of the target's channelKeys, so it does not co-sign {reference}"
                ));
            }
            Ok(Some(Cosigner { key, public }))
        }
        None if to.keys.iter().any(|key| cosigns(key)) => Err(format!(
            "{reference} is co-signed (a {COSIGN} key in the target's channelKeys) and the target names no channelCosigner that this machine has"
        )),
        None => Ok(None),
    }
}

/// What a request's co-signature is over (`wanted.sig`): the request's record, for
/// `target`. Not what a channel's is over, so neither stands for the other.
pub fn request_cosigned(target: &str, record: &[u8]) -> Vec<u8> {
    format!("provable-request-v1\n{target}\n{}\n", hash(record)).into_bytes()
}

/// The commit a request at `at`, on `target`'s wanted ref in `repository`, asks to have
/// proven, when one of `keys` asked: the request's commit is signed by one of its SSH keys,
/// and, where a co-signing key is named, its record is co-signed by that key
/// (`wanted.sig`), as a channel's is; and the record names the request's parent, the
/// commit, and `project`. Why not, otherwise.
pub fn requested(repository: &Path, project: &str, target: &str, at: &str, keys: &[String]) -> Result<String, String> {
    let pinned: Vec<String> = keys.iter().filter(|key| !cosigns(key)).cloned().collect();
    if pinned.is_empty() || !signed_by(repository, at, &pinned)? {
        return Err(format!("{at} is not signed by a key named for it"));
    }
    let (record, wanted) = request_at(repository, at)?;
    if keys.iter().any(|key| cosigns(key)) {
        let held = ["request.sig", "wanted.sig"]
            .iter()
            .find_map(|file| git(repository, &["show", &format!("{at}:{file}")], None).ok())
            .and_then(|json| provable_records::decode::<Cosignature>(json.as_bytes()).ok());
        let cosigned = held.is_some_and(|held| {
            keys.iter()
                .any(|key| cosigns(key) && bare(key) == format!("{} {}", held.algorithm, held.public))
                && crate::shared::verifies(&held.public, &request_cosigned(target, &record), &held.signature)
                    .unwrap_or(false)
        });
        if !cosigned {
            return Err(format!("{at} is not co-signed by a co-signing key named for it"));
        }
    }
    if let Some(why) = project::refused(project, wanted.project.as_deref()) {
        return Err(format!("{at} {why}"));
    }
    let parent = git(repository, &["rev-parse", &format!("{at}^")], None)?;
    if wanted.target != target || wanted.commit != parent {
        return Err(format!(
            "{at} asks for {} of {}, not its parent {parent} of {target}",
            wanted.commit, wanted.target
        ));
    }
    Ok(parent)
}

/// The request at `at`: its record's bytes, and what it asks for.
fn request_at(repository: &Path, at: &str) -> Result<(Vec<u8>, Request), String> {
    let named = git(repository, &["cat-file", "-e", &format!("{at}:request.json")], None).is_ok();
    let file = if named { "request.json" } else { "wanted.json" };
    let record = bytes_at(repository, at, file)?;
    let wrong = |e: provable_records::Error| format!("{at}: its record: {e}");
    let request = match named {
        true => provable_records::decode(&record).map_err(wrong)?,
        false => provable_records::decode::<Wanted>(&record).map_err(wrong)?.into(),
    };
    Ok((record, request))
}

/// The checks the request at `at` names; none: it asks for all the target requires. Whose
/// the request is, [`requested`] says.
pub fn named_checks(repository: &Path, at: &str) -> Result<Vec<String>, String> {
    Ok(request_at(repository, at)?.1.checks)
}

/// Where the request to prove `commit` for `target` stands: a ref of its own, so that of two
/// gates that ask at once neither replaces the other's.
pub fn request_reference(target: &str, commit: &str) -> String {
    format!("refs/provable/requests/{target}/{commit}")
}

/// Where a request for only `checks` of `commit` stands: beside the one for all of it, a ref
/// for each set of checks.
fn checks_reference(target: &str, commit: &str, checks: &[String]) -> String {
    let whole = request_reference(target, commit);
    if checks.is_empty() {
        return whole;
    }
    let set = &hash(checks.join("\n"))[..12];
    format!("{whole}.{set}")
}

/// How long a request stands whose commit was never admitted, nor one after it.
const REQUEST_STANDS_SECONDS: i64 = 7 * 24 * 60 * 60;

/// Withdraw the requests this repository made for `target` that nobody waits for now that
/// `admitted` is: those for it and for each commit before it, and any a week old. One that
/// could not be withdrawn is, at the next admission. How many were.
pub fn withdraw(flake: &Path, target: &str, admitted: &str, remote: &str) -> Result<usize, String> {
    let now = provable_observe::now_ms() / 1000;
    let listed = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(refname) %(committerdate:unix)",
            &format!("refs/provable/requests/{target}/"),
        ],
        None,
    )?;
    let over: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(reference, made)| {
            let name = reference.rsplit('/').next().unwrap_or_default();
            let commit = name.split('.').next().unwrap_or_default();
            made.parse::<i64>()
                .is_ok_and(|made| now - made > REQUEST_STANDS_SECONDS)
                || is_after(flake, commit, admitted)
        })
        .map(|(reference, _)| reference)
        .collect();
    drop_requests(flake, &over, remote)
}

/// A request that stands where a target's channel is published.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// Its own commit.
    pub at: String,
    pub commit: String,
    /// The checks it names; none: all the target requires.
    pub checks: Vec<String>,
    /// When it was made, in seconds since 1970.
    pub made: i64,
}

impl Standing {
    /// What a machine's word of it is kept under, in the place of a commit: the commit, or,
    /// of one that names checks, the request.
    pub fn about(&self) -> &str {
        if self.checks.is_empty() { &self.commit } else { &self.at }
    }

    /// When it was made, for a person.
    pub fn said_when(&self) -> String {
        let made = std::time::Duration::from_secs(self.made.max(0) as u64);
        provable_steps::timestamp(std::time::UNIX_EPOCH + made)
    }
}

/// Every request for `target` that stands at `remote` and one of `keys` made, read into the
/// refs of the same names here.
pub fn requests(
    flake: &Path,
    project: &str,
    target: &str,
    remote: &str,
    keys: &[String],
) -> Result<Vec<Standing>, String> {
    let all = format!("refs/provable/requests/{target}/*");
    let same = format!("+{all}:{all}");
    git(
        flake,
        &["fetch", "--quiet", "--no-tags", "--prune", remote, &same],
        None,
    )
    .map_err(|why| format!("{remote} could not be read: {why}"))?;
    let listed = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(objectname) %(committerdate:unix)",
            &format!("refs/provable/requests/{target}/"),
        ],
        None,
    )?;
    Ok(listed
        .lines()
        .filter_map(|line| {
            let (at, made) = line.split_once(' ')?;
            Some(Standing {
                at: at.to_owned(),
                commit: requested(flake, project, target, at, keys).ok()?,
                checks: named_checks(flake, at).ok()?,
                made: made.parse().ok()?,
            })
        })
        .collect())
}

/// The commits before `commit`, the nearest first, at most `count`.
pub fn before(flake: &Path, commit: &str, count: usize) -> Vec<String> {
    let count = format!("--max-count={count}");
    git(flake, &["rev-list", &count, "--skip=1", commit], None)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// This repository's request for `checks` of `commit`, for all of it when none is named: its
/// own commit, when there is one.
pub fn standing(flake: &Path, target: &str, commit: &str, checks: &[String]) -> Option<String> {
    let reference = checks_reference(target, commit, &in_order(checks));
    git(flake, &["rev-parse", "--verify", "--quiet", &reference], None).ok()
}

/// Withdraw this repository's request for `checks` of `commit` (for all of it when none is
/// named). Whether there was one.
pub fn unask(flake: &Path, target: &str, commit: &str, checks: &[String], remote: &str) -> Result<bool, String> {
    if standing(flake, target, commit, checks).is_none() {
        return Ok(false);
    }
    let reference = checks_reference(target, commit, &in_order(checks));
    drop_requests(flake, &[&reference], remote).map(|_| true)
}

/// Remove the requests at `over`, where they were asked and then here. How many.
fn drop_requests(flake: &Path, over: &[&str], remote: &str) -> Result<usize, String> {
    if over.is_empty() {
        return Ok(0);
    }
    let mut push = vec!["push", "--quiet", remote, "--delete"];
    push.extend(over);
    git(flake, &push, None).map_err(|error| format!("requests could not be withdrawn from {remote}: {error}"))?;
    for reference in over {
        git(flake, &["update-ref", "-d", reference], None)?;
    }
    Ok(over.len())
}

/// What a machine is asked to prove of a commit: `request.json` on a request's ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The project that asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    pub commit: String,
    /// The checks asked for, of those the target requires, in order. None named: all the
    /// target requires, and its builds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
}

impl Schema for Request {
    const SCHEMA: &'static str = "provable.request.v1";
}

impl From<Wanted> for Request {
    fn from(wanted: Wanted) -> Request {
        Request {
            project: wanted.project,
            target: wanted.target,
            commit: wanted.commit,
            checks: vec![],
        }
    }
}

/// Names as a request has them: each once, in order.
fn in_order(checks: &[String]) -> Vec<String> {
    checks.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect()
}

/// A request for all a target requires, as a gate before 2026-12-23 writes it: `wanted.json`.
/// It is read and no longer written.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Wanted {
    #[serde(default)]
    project: Option<String>,
    target: String,
    commit: String,
}

impl Schema for Wanted {
    const SCHEMA: &'static str = "provable.wanted.v2";
}

/// Say, where the channel of `target` is published, that `commit`'s builds are wanted: a
/// commit on [`request_reference`] that holds the record, has `commit` as its parent (so
/// pushing it carries the source), and is signed as the channel's commits are. A machine
/// that builds for a system this one cannot is thereby asked, by whoever may sign the
/// channel and by no one else, to build that commit and no other. It stands until
/// [`withdraw`]. The ref moves here too. Its commit.
///
/// `after` says each refusal the commit is asked again after: such a request is another
/// one, for the same commit, which a machine that answered the one before has not seen.
pub fn want(flake: &Path, target: &str, commit: &str, after: &[String], to: &Publication) -> Result<String, String> {
    ask(flake, target, commit, &[], after, to)
}

/// [`want`], of only `checks` of the commit, on a ref of its own: for all of it when none is
/// named.
pub fn ask(
    flake: &Path,
    target: &str,
    commit: &str,
    checks: &[String],
    after: &[String],
    to: &Publication,
) -> Result<String, String> {
    let checks = in_order(checks);
    let reference = checks_reference(target, commit, &checks);
    let Some(remote) = to.remote else {
        return Err(format!(
            "{reference} has nowhere to be asked: the target names no channelRemote"
        ));
    };
    let Some(project) = to.project else {
        return Err(format!(
            "{reference} is not asked: the flake declares no provable.project, so no builder could tell whose it is"
        ));
    };
    let signing = signer_for(to, &reference)?;
    if signing.is_none() || !to.keys.iter().any(|key| !cosigns(key)) {
        return Err(format!(
            "{reference} is not asked unsigned: the target pins no channelKeys, so nothing would tell a builder who asked"
        ));
    }
    // Co-signed as the channel is, where the target names a co-signing key: a request is a
    // decision too, of what a machine builds.
    let cosigner = cosigner_for(to, &reference)?;
    let what = match checks.as_slice() {
        [] => "builds".to_owned(),
        checks => checks.join(", "),
    };
    let message = match after {
        [] => format!("{target}: {what} wanted for {commit}"),
        after => format!("{target}: {what} wanted for {commit} again: {}", after.join("; ")),
    };
    let says = |at: &str| git(flake, &["log", "-1", "--format=%B", at], None).unwrap_or_default();
    // Asked already: the ref here moves only once a request was pushed, so one that names
    // this commit, asked as a builder requires, is the request standing where the channel is
    // published. A gate that asks again for the same commit (one that waited in vain and
    // looks again) signs nothing and pushes nothing.
    if let Ok(at) = git(flake, &["rev-parse", "--verify", "--quiet", &reference], None)
        && requested(flake, project, target, &at, to.keys).is_ok_and(|asked| asked == commit)
        && named_checks(flake, &at).is_ok_and(|named| named == checks)
        && (after.is_empty() || says(&at).trim() == message)
    {
        return Ok(at);
    }
    let record = provable_records::encode(&Request {
        project: Some(project.to_owned()),
        target: target.to_owned(),
        commit: commit.to_owned(),
        checks,
    })
    .map_err(|e| e.to_string())?;
    let blob = |bytes: &[u8]| git(flake, &["hash-object", "-w", "--stdin"], Some(bytes));
    let mut listed = format!("100644 blob {}\trequest.json\n", blob(&record)?);
    if let Some(cosigner) = &cosigner {
        // A request is no move of the channel.
        let held = cosigner.sign(&request_cosigned(target, &record), 0)?;
        let json = provable_records::encode(&held).map_err(|e| e.to_string())?;
        listed.push_str(&format!("100644 blob {}\twanted.sig\n", blob(&json)?));
    }
    let tree = git(flake, &["mktree"], Some(listed.as_bytes()))?;
    let at = commit_signed(flake, &tree, &message, &[commit], &signing)?;
    // One made after a refusal stands in place of the one refused: this ref is no history.
    git(
        flake,
        &["push", "--quiet", "--force", remote, &format!("{at}:{reference}")],
        None,
    )
    .map_err(|error| format!("{reference} could not be pushed to {remote}: {error}"))?;
    git(flake, &["update-ref", &reference, &at], None)?;
    Ok(at)
}

/// Publish `channel` to its ref in the repository holding `flake`, unless the ref names the
/// same already or a commit that `channel`'s is not after; then hold what the channel names
/// now and named before under `cache`, and delete what it no longer holds. `message` is the
/// commit's.
///
/// With `remote`, the ref is pushed there first, and moves here only once that succeeded:
/// what follows the remote's ref is woken by this one, so this one never names what the
/// remote does not yet have. With a branch to land on (`Publication::onto`), the branch is
/// pushed with it, in one push where they are on one remote: both move or neither. A
/// channel that already names the commit is pushed again, which does nothing when the
/// remote has it.
///
/// With a key, the channel's commit is signed with it, as Git signs a commit with an SSH key:
/// what follows the channel can then require that signature, whoever can write the ref. A
/// channel that names the commit already but is not signed by a key the target pins (or,
/// when it pins none, by this key) is published again, signed. One that is, is left: a
/// second machine that gates the same commit moves nothing, though it would have spelled
/// the cache's or the source's URL another way ([`Channel::admits_as`]).
///
/// `may` is the judgement that the commit `channel` names may land.
pub fn publish(
    nix: &dyn Nix,
    flake: &Path,
    cache: &Path,
    may: MayLand,
    channel: &Channel,
    message: &str,
    to: &Publication,
) -> Result<Published, String> {
    let remote = to.remote;
    let reference = reference(&channel.target);
    if may.commit() != channel.commit {
        return Err(format!(
            "{reference} is not moved to {}: what was judged is that {} may land",
            channel.commit,
            may.commit()
        ));
    }
    let signing = signer_for(to, &reference)?;
    let cosigner = cosigner_for(to, &reference)?;
    // Another machine that gates may have moved the channel where it is published since
    // this checkout last looked: what the remote names is taken first.
    if let Some(remote) = remote {
        catch_up(flake, remote, &reference, to.keys);
    }
    let before = current(flake, &channel.target)?;
    let names = match &before {
        None => None,
        Some((at, named)) => Some(provable_judgement::Named {
            at,
            commit: &named.commit,
            before: is_after(flake, &named.commit, &channel.commit),
            same: named.admits_as(channel),
            signed: signed_for(flake, at, to, &signing)? && cosigned_for(flake, at, to, cosigner.as_ref()),
        }),
    };
    let may = match (judge_move(may, names), &before) {
        (Move::Moves(may), _) => may,
        (Move::Stands, Some((at, _))) => {
            if let Some(remote) = remote {
                carry(flake, remote, channel, to.turn)?;
                push(flake, remote, at, &reference, to.turn)?;
            }
            return Ok(Published::Unchanged {
                reference,
                at: at.clone(),
                pushed: remote.map(str::to_owned),
            });
        }
        (Move::NotAfter, Some((_, named))) => {
            return Ok(Published::NotAfter {
                reference,
                names: named.commit.clone(),
            });
        }
        (Move::Stands | Move::NotAfter, None) => unreachable!("a channel that names nothing is moved"),
    };
    let at_before = before.as_ref().map(|(at, _)| at.as_str());
    let tree = tree_of(flake, channel, at_before, cosigner.as_ref())?;
    // Before anything is signed: where the branch is now may already rule the move out.
    let landing = match to.onto {
        Some(land) => to_land(flake, land, &channel.commit)?.then_some(land),
        None => None,
    };
    let tree = git(flake, &["mktree"], Some(tree.as_bytes()))?;
    let parents: Vec<&str> = at_before.into_iter().collect();
    let at = commit_signed(flake, &tree, message, &parents, &signing)?;
    set(flake, may, channel, &at, to, landing)?;

    let repository = git(
        flake,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        None,
    )?;
    let released = hold(
        nix,
        &root(cache, &repository, &channel.target),
        &nix.system()?,
        channel,
        before.as_ref().map(|(_, named)| named),
    )?;
    Ok(Published::Moved {
        reference,
        at,
        before: before.map(|(at, _)| at),
        released,
        pushed: remote.map(str::to_owned),
        signed: signing.map(|(_, public)| public),
        cosigned: cosigner.map(|cosigner| format!("{COSIGN} {}", cosigner.public)),
        source: channel.source.as_ref().map(|source| source.url.clone()),
    })
}

/// Whether the channel's commit `at` is signed by a key the target pins, whichever
/// machine's: a target may pin the keys of several machines that gate, and what one of them
/// published the others leave.
fn signed_for(flake: &Path, at: &str, to: &Publication, signing: &Option<(Signer, String)>) -> Result<bool, String> {
    let pinned: Vec<String> = to.keys.iter().filter(|key| !cosigns(key)).cloned().collect();
    match signing {
        Some(_) if !pinned.is_empty() => signed_by(flake, at, &pinned),
        Some((_, public)) => signed_by(flake, at, std::slice::from_ref(public)),
        None => Ok(true),
    }
}

/// Whether the channel's commit `at` is co-signed by a key the target pins, where it is to be
/// co-signed at all.
fn cosigned_for(flake: &Path, at: &str, to: &Publication, cosigner: Option<&Cosigner>) -> bool {
    cosigner.is_none()
        || cosignature(flake, at).is_some_and(|held| {
            let by = format!("{} {}", held.algorithm, held.public);
            to.keys.iter().any(|listed| bare(listed) == by)
        })
}

/// What a move of the channel commits, as `git mktree` reads it: its record, the flake that
/// gives it, and the co-signature of both, which counts the channel's moves.
fn tree_of(
    flake: &Path,
    channel: &Channel,
    before: Option<&str>,
    cosigner: Option<&Cosigner>,
) -> Result<String, String> {
    let record = channel.encode()?;
    let blob = |name: &str, bytes: &[u8]| {
        let blob = git(flake, &["hash-object", "-w", "--stdin"], Some(bytes));
        blob.map(|blob| format!("100644 blob {blob}\t{name}\n"))
    };
    let tree = blob("channel.json", &record)? + &blob("flake.nix", FLAKE.as_bytes())?;
    let Some(cosigner) = cosigner else {
        return Ok(tree);
    };
    // One more than the channel's last move said, or than its commits number when it was not
    // co-signed before.
    let moves = match before.map(|at| (at, cosignature(flake, at))) {
        None => 1,
        Some((_, Some(held))) => held.moves + 1,
        Some((at, None)) => {
            let count = git(flake, &["rev-list", "--count", at], None)?.parse::<u64>();
            count.map_err(|e| format!("git rev-list --count {at}: {e}"))? + 1
        }
    };
    let held = cosigner.sign(&cosigned(&channel.target, moves, &record, FLAKE.as_bytes()), moves)?;
    let json = provable_records::encode(&held).map_err(|e| e.to_string())?;
    Ok(blob("channel.sig", &json)? + &tree)
}

/// The admitted commit of a channel that gives its source, pushed where the channel is, on a
/// ref of its own, before the channel names it: what follows the channel can then fetch it.
fn carry(flake: &Path, remote: &str, channel: &Channel, turn: Option<&Turn>) -> Result<(), String> {
    match &channel.source {
        Some(source) => push(flake, remote, &channel.commit, &source.reference, turn),
        None => Ok(()),
    }
}

/// Set the refs of `channel` as was judged that they may be: its own to `at`, its new
/// commit, with its source's; on the remote it is published `to` first, and with them the
/// branch it lands on when it has still to be pushed (`land`).
fn set(
    flake: &Path,
    may: MayMove,
    channel: &Channel,
    at: &str,
    to: &Publication,
    land: Option<&Land>,
) -> Result<(), String> {
    let (reference, commit) = (reference(&channel.target), may.commit());
    if let Some(remote) = to.remote {
        let place = |named: &str| git(flake, &["remote", "get-url", named], None).unwrap_or_else(|_| named.to_owned());
        match land.filter(|land| place(&land.remote) == place(remote)) {
            // One push of them all, so a branch that moved since it was asked refuses the
            // channel too, and the ref its source is on.
            Some(land) => {
                let branch = format!("refs/heads/{}", land.branch);
                let mut moves = vec![format!("{at}:{reference}"), format!("{commit}:{branch}")];
                if let Some(source) = &channel.source {
                    moves.push(format!("{commit}:{}", source.reference));
                }
                let mut arguments = vec!["--atomic", remote];
                arguments.extend(moves.iter().map(String::as_str));
                git_push(flake, &arguments, to.turn).map_err(|error| {
                    format!("{reference} and {branch} could not be pushed to {remote} together: {error}")
                })?;
            }
            None => {
                carry(flake, remote, channel, to.turn)?;
                push(flake, remote, at, &reference, to.turn)?;
            }
        }
    }
    if channel.source.is_some() {
        git(flake, &["update-ref", &source_reference(&channel.target), commit], None)?;
    }
    move_ref(flake, &reference, at, may.from())
}

/// Every offer of `channel` for `system`, as `<system>-<offer>` and its store path.
fn offers<'a>(channel: &'a Channel, system: &'a str) -> impl Iterator<Item = (String, &'a String)> {
    let local = channel.systems.iter().filter(move |(named, _)| *named == system);
    local.flat_map(|(system, of)| {
        of.offers
            .iter()
            .map(move |(name, offer)| (format!("{system}-{name}"), offer.path()))
    })
}

/// Make `folder` hold the offers of `now` (`current-<system>-<offer>`) and of `before`
/// (`previous-…`), and nothing else; delete from the store what it held and no longer does.
/// An offer of `before` that the store no longer has is not held. Only offers for `system`,
/// this machine's, are held: another system's are not in this store, and the binary cache
/// that holds them is what a machine of that system fetches them from.
fn hold(
    nix: &dyn Nix,
    folder: &Path,
    system: &str,
    now: &Channel,
    before: Option<&Channel>,
) -> Result<Vec<Released>, String> {
    mark_used(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let links = || -> Result<Vec<PathBuf>, String> {
        let mut links = vec![];
        for entry in fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                links.push(path);
            }
        }
        links.sort();
        Ok(links)
    };
    let held: BTreeSet<PathBuf> = links()?.iter().filter_map(|link| fs::read_link(link).ok()).collect();
    for link in links()? {
        fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
    }
    let mut kept = BTreeSet::new();
    for (name, path) in offers(now, system) {
        nix.add_root(&folder.join(format!("current-{name}")), std::slice::from_ref(path))
            .map_err(|e| format!("the channel's offer {path} could not be held: {e}"))?;
        kept.insert(PathBuf::from(path));
    }
    for (name, path) in before.into_iter().flat_map(|before| offers(before, system)) {
        if Path::new(path).exists()
            && nix
                .add_root(&folder.join(format!("previous-{name}")), std::slice::from_ref(path))
                .is_ok()
        {
            kept.insert(PathBuf::from(path));
        }
    }
    Ok(held
        .difference(&kept)
        .map(|path| crate::roots::release(nix, folder.parent().unwrap_or(folder), path, "channel"))
        .collect())
}

/// What `target`'s channel needs kept in a binary cache (docs/design.md, What the binary
/// cache keeps): every build it names now and named before its last move, on every system,
/// and the newest path each deployment that publishes what it verified proved, as the
/// repository holding `flake` has them. The channel's commit, and the paths in order; none
/// when the target has no channel yet. A check's outputs are left out: they are put in no
/// binary cache, and so there is nothing there to keep.
pub fn held(flake: &Path, target: &str) -> Result<Option<(String, Vec<String>)>, String> {
    let Some((at, now)) = current(flake, target)? else {
        return Ok(None);
    };
    let mut paths = BTreeSet::new();
    let mut of_checks = BTreeSet::new();
    let mut every = |channel: &Channel, paths: &mut BTreeSet<String>| {
        for offer in channel.systems.values().flat_map(|system| system.offers.values()) {
            match offer {
                Offer::Build { path, .. } => paths.insert(path.clone()),
                Offer::Check { path, .. } => of_checks.insert(path.clone()),
            };
        }
    };
    every(&now, &mut paths);
    // Before its last move: the channel's commit's parent, when it has one.
    if let Ok(parent) = git(flake, &["rev-parse", "--verify", "--quiet", &format!("{at}^")], None) {
        let record = git(flake, &["show", &format!("{parent}:channel.json")], None)?;
        let before =
            Channel::decode(record.as_bytes()).map_err(|e| format!("{} at {parent}: {e}", reference(target)))?;
        every(&before, &mut paths);
    }
    let verified = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/provable/verified/{target}/"),
        ],
        None,
    )?;
    for at in verified.lines().filter(|line| !line.is_empty()) {
        let record = git(flake, &["show", &format!("{at}:verification.json")], None)?;
        let proved: Verified =
            provable_records::decode(record.as_bytes()).map_err(|e| format!("a verified ref at {at}: {e}"))?;
        if !of_checks.contains(&proved.path) {
            paths.insert(proved.path);
        }
    }
    Ok(Some((at, paths.into_iter().collect())))
}

/// What a deployment proved: a commit of a target, the path it offered, and the record of
/// the proof. Published beside the channel's own record on the deployment's verified ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The project whose target it is, as the channel that offered the path names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    /// The admitted commit whose offer was proven.
    pub commit: String,
    /// The store path the deployment's verify command proved.
    pub path: String,
    /// The deployment that proved it, and its record of the proof
    /// (`verifications/<record>` in that deployment's folder).
    pub deployment: String,
    pub record: String,
    /// The channel's commit that offered the path.
    pub channel: String,
}

impl Schema for Verified {
    const SCHEMA: &'static str = "provable.verified.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Verified {
    const UNNAMED: &'static str = "provable.verified.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The ref a deployment publishes what it verified to: a channel of its own, for those who
/// follow what was proven there rather than what was admitted.
pub fn verified_reference(target: &str, deployment: &str) -> String {
    format!("refs/provable/verified/{target}/{deployment}")
}

/// What publishing a verification did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifiedRef {
    Moved {
        reference: String,
        at: String,
        pushed: Option<String>,
    },
    /// The ref already named this commit and path, signed by the key.
    Unchanged { reference: String, at: String },
    /// The ref names a commit that the verified one is not after, so it stays.
    NotAfter { reference: String, names: String },
}

/// What a deployment proved, to publish: the target and its admitted commit, the path, the
/// deployment, and its record of the proof.
#[derive(Debug, Clone, Copy)]
pub struct Proved<'a> {
    pub target: &'a str,
    pub commit: &'a str,
    pub path: &'a str,
    pub deployment: &'a str,
    pub record: &'a str,
}

/// How many of a channel's moves back the commit a deployment verified is looked for.
const VERIFIED_SEARCH: usize = 200;

/// Publish that `deployment` proved `path`, which the channel of `target` offered at
/// `commit`, to the deployment's verified ref in `repository`: the channel's own tree at
/// that commit (so the ref is followed as a channel is) with `verification.json`, in a
/// commit signed with `key`, after the ref's last and the channel's commit. Forward only,
/// pushed to `remote` first when one is given, as a channel is.
pub fn publish_verified(repository: &Path, proved: &Proved, to: &Publication) -> Result<VerifiedRef, String> {
    let remote = to.remote;
    let Proved {
        target,
        commit,
        path,
        deployment,
        record,
    } = *proved;
    let reference = verified_reference(target, deployment);
    // The key is had by name, as a channel's is: a key file, a sealed key, or one the
    // machine's hardware holds.
    let signing = signer_for(to, &reference)?;
    let Some((_, public)) = &signing else {
        return Err(format!(
            "{reference} is published signed, and this deployment has no key to sign it with"
        ));
    };
    let public = public.clone();
    let read = |at: &str| -> Result<Channel, String> {
        let record = git(repository, &["show", &format!("{at}:channel.json")], None)?;
        Channel::decode(record.as_bytes()).map_err(|e| format!("{at}: {e}"))
    };

    // The channel's commit that offered the path at that commit: the newest such.
    let channel = self::reference(target);
    let limit = format!("--max-count={VERIFIED_SEARCH}");
    let moves = git(repository, &["rev-list", &limit, &channel], None)
        .map_err(|error| format!("{channel} cannot be read in {}: {error}", repository.display()))?;
    let mut offered = None;
    for at in moves.lines() {
        let named = read(at)?;
        if named.commit == commit {
            let offers = named.systems.values().flat_map(|system| system.offers.values());
            if offers.into_iter().any(|offer| offer.path() == path) {
                offered = Some((at.to_owned(), named.project.clone()));
                break;
            }
        }
    }
    let Some((offered, project)) = offered else {
        return Err(format!(
            "none of the last {VERIFIED_SEARCH} moves of {channel} offers {path} at {commit}, so it cannot be published as verified"
        ));
    };

    let before = git(repository, &["rev-parse", "--verify", "--quiet", &reference], None).ok();
    if let Some(at) = &before {
        let named = read(at)?;
        let proven = git(repository, &["show", &format!("{at}:verification.json")], None)
            .ok()
            .and_then(|json| provable_records::decode::<Verified>(json.as_bytes()).ok());
        let same = named.commit == commit && proven.is_some_and(|proven| proven.path == path);
        if same && signed_by(repository, at, std::slice::from_ref(&public))? {
            if let Some(remote) = remote {
                push(repository, remote, at, &reference, to.turn)?;
            }
            return Ok(VerifiedRef::Unchanged {
                reference,
                at: at.clone(),
            });
        }
        if named.commit != commit && !is_after(repository, &named.commit, commit) {
            return Ok(VerifiedRef::NotAfter {
                reference,
                names: named.commit,
            });
        }
    }

    let verified = Verified {
        project,
        target: target.to_owned(),
        commit: commit.to_owned(),
        path: path.to_owned(),
        deployment: deployment.to_owned(),
        record: record.to_owned(),
        channel: offered.clone(),
    };
    let json = project::encode(&verified)?;
    let blob = git(repository, &["hash-object", "-w", "--stdin"], Some(&json))?;
    let listed = git(repository, &["ls-tree", &offered], None)?;
    let tree = format!("{listed}\n100644 blob {blob}\tverification.json\n");
    let tree = git(repository, &["mktree"], Some(tree.as_bytes()))?;
    let message = format!("{target} at {commit}, verified by {deployment}\n\nProven by {record}.");
    let parents: Vec<&str> = before.iter().map(String::as_str).chain([offered.as_str()]).collect();
    let at = commit_signed(repository, &tree, &message, &parents, &signing)?;
    if let Some(remote) = remote {
        push(repository, remote, &at, &reference, to.turn)?;
    }
    move_ref(repository, &reference, &at, before.as_deref())?;
    Ok(VerifiedRef::Moved {
        reference,
        at,
        pushed: remote.map(str::to_owned),
    })
}

/// How a take ended, as the repository that took says it where others can read it: the
/// commits and the names of its own checks, and no words of a log or of an error. A take's
/// own record (`takes/`) also holds what was said of it and what the input's commits
/// claim; those are the input's words and a machine's, and are not published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Took {
    /// The project that took, when its flake declares a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub input: String,
    /// The commit the input's gate admitted, the commit of its channel that says so, and
    /// the commit the lock named before.
    pub commit: String,
    pub channel_commit: String,
    pub from: String,
    /// The branch, the commit it was at, and the commit made on it, when one was.
    pub branch: String,
    pub branch_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<String>,
    pub at: String,
    /// How it ended, by the name a take's record has for it (`admitted`, `checks_failed`, …).
    pub ended: String,
    /// The repository's checks that did not pass with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    /// Its checks that ended otherwise with the take than before it: each with its state
    /// before and after.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differed: Vec<(String, String, String)>,
}

impl Schema for Took {
    const SCHEMA: &'static str = "provable.took.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Took {
    const UNNAMED: &'static str = "provable.took.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The ref a repository says its takes of `input` on: one commit for each take, newest
/// last, holding `took.json`.
pub fn taken_reference(input: &str) -> String {
    format!("refs/provable/taken/{input}")
}

/// What saying a take did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TookSaid {
    pub reference: String,
    pub at: String,
    pub pushed: Option<String>,
    pub signed: bool,
}

/// Say `took` on the repository's taken ref for its input: a commit after the ref's last
/// that holds the record, signed as the repository's channel is when it has a key to sign
/// with, and pushed to `to.remote` first when there is one, as a channel is. The same take
/// said twice is said once.
pub fn publish_taken(repository: &Path, took: &Took, to: &Publication) -> Result<TookSaid, String> {
    let took = &Took {
        project: to.project.map(str::to_owned),
        ..took.clone()
    };
    let reference = taken_reference(&took.input);
    let signing = signer_for(to, &reference)?;
    let before = git(repository, &["rev-parse", "--verify", "--quiet", &reference], None)
        .ok()
        .map(|at| at.trim().to_owned());
    if let Some(at) = &before
        && taken_at(repository, at).as_ref() == Some(took)
    {
        if let Some(remote) = to.remote {
            push(repository, remote, at, &reference, to.turn)?;
        }
        return Ok(TookSaid {
            reference,
            at: at.clone(),
            pushed: to.remote.map(str::to_owned),
            signed: signing.is_some(),
        });
    }
    let json = project::encode(took)?;
    let blob = git(repository, &["hash-object", "-w", "--stdin"], Some(&json))?;
    let tree = format!("100644 blob {}\ttook.json\n", blob.trim());
    let tree = git(repository, &["mktree"], Some(tree.as_bytes()))?;
    let message = format!("{} at {}: {}", took.input, took.commit, took.ended);
    let parents: Vec<&str> = before.iter().map(String::as_str).collect();
    let at = commit_signed(repository, tree.trim(), &message, &parents, &signing)?;
    if let Some(remote) = to.remote {
        push(repository, remote, &at, &reference, to.turn)?;
    }
    move_ref(repository, &reference, &at, before.as_deref())?;
    Ok(TookSaid {
        reference,
        at,
        pushed: to.remote.map(str::to_owned),
        signed: signing.is_some(),
    })
}

fn taken_at(repository: &Path, at: &str) -> Option<Took> {
    let json = git(repository, &["show", &format!("{at}:took.json")], None).ok()?;
    provable_records::decode::<Took>(json.as_bytes()).ok()
}

/// How many of a taken ref's newest commits are read.
pub const TAKEN_READ: usize = 100;

/// The takes said on `reference` in `repository`, newest first, each with the commit of
/// the ref that says it: what a signature is checked of ([`signed_by`]).
pub fn taken_commits(repository: &Path, reference: &str) -> Vec<(String, Took)> {
    let limit = format!("--max-count={TAKEN_READ}");
    let commits = git(repository, &["rev-list", &limit, reference, "--"], None).unwrap_or_default();
    let commits: Vec<&str> = commits.lines().collect();
    let asked: String = commits.iter().map(|at| format!("{at}:took.json\n")).collect();
    let mut git = crate::git::command();
    git.arg("-C")
        .arg(repository)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped());
    let Ok(all) = crate::git::finish(&mut git, "cat-file --batch", Some(asked.as_bytes())) else {
        return vec![];
    };
    // Of each, `<object> <type> <bytes>`, the bytes and a line's end; or `<name> missing`.
    let mut rest = all.as_slice();
    commits
        .into_iter()
        .filter_map(|at| {
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            let head = String::from_utf8_lossy(&rest[..end]).into_owned();
            rest = &rest[end + 1..];
            let length: usize = head.rsplit_once(' ')?.1.parse().ok()?;
            let object = rest.get(..length)?;
            rest = rest.get(length + 1..).unwrap_or_default();
            let took = provable_records::decode::<Took>(object).ok()?;
            Some((at.to_owned(), took))
        })
        .collect()
}

/// Bring the taken refs of the repository at `address` (a folder, or a URL Git fetches)
/// into `repository`, under a name made from the address, and name each ref brought with
/// the input it is of. What they say is that repository's word, read as it was fetched.
pub fn taken_of(repository: &Path, address: &str) -> Result<Vec<(String, String)>, String> {
    seen_of(repository, address, "taken", "seen")
        .map_err(|error| format!("its taken refs could not be fetched: {error}"))
}

/// Bring the channels published in the repository at `address` into `repository`, beside its
/// own and never over them, and name each ref brought with the target it is of.
pub fn channels_of(repository: &Path, address: &str) -> Result<Vec<(String, String)>, String> {
    seen_of(repository, address, "channel", "seen_channel")
        .map_err(|error| format!("its channels could not be fetched: {error}"))
}

/// Fetch `refs/provable/<what>/*` of `address` to `refs/provable/<under>/<its digest>/*`.
fn seen_of(repository: &Path, address: &str, what: &str, under: &str) -> Result<Vec<(String, String)>, String> {
    let seen = format!("refs/provable/{under}/{}", digest(address));
    git(
        repository,
        &[
            "fetch",
            "--quiet",
            "--prune",
            address,
            &format!("+refs/provable/{what}/*:{seen}/*"),
        ],
        None,
    )?;
    let listed = git(
        repository,
        &["for-each-ref", "--format=%(refname)", &format!("{seen}/")],
        None,
    )?;
    Ok(listed
        .lines()
        .filter_map(|reference| {
            let input = reference.strip_prefix(&format!("{seen}/"))?;
            Some((input.to_owned(), reference.to_owned()))
        })
        .collect())
}

/// The SSH public key that signed `commit`, as a key line (`ssh-ed25519 AAAA…`), read from
/// the signature the commit carries: a signature names its key. None when the commit is not
/// signed so. That the signature is good is another question ([`signed_by`]).
pub fn signer_of(repository: &Path, commit: &str) -> Option<String> {
    let object = git(repository, &["cat-file", "commit", commit], None).ok()?;
    // The header's first line follows `gpgsig `, and each line after it a space.
    let mut armored = String::new();
    let mut within = false;
    for line in object.lines() {
        if let Some(first) = line.strip_prefix("gpgsig ") {
            within = true;
            armored.push_str(first.trim());
        } else if within && line.starts_with(' ') {
            armored.push_str(line.trim());
        } else if within || line.is_empty() {
            break;
        }
    }
    let body = armored
        .strip_prefix("-----BEGIN SSH SIGNATURE-----")?
        .strip_suffix("-----END SSH SIGNATURE-----")?;
    let bytes = unbase64(body).ok()?;
    // An SSH signature: `SSHSIG`, a version, then the public key as SSH writes a string.
    let rest = bytes.strip_prefix(b"SSHSIG")?.get(4..)?;
    let string = |from: &[u8]| -> Option<Vec<u8>> {
        let length = u32::from_be_bytes(from.get(..4)?.try_into().ok()?) as usize;
        from.get(4..4 + length).map(<[u8]>::to_vec)
    };
    let key = string(rest)?;
    let kind = String::from_utf8(string(&key)?).ok()?;
    Some(format!("{kind} {}", base64(&key)))
}
