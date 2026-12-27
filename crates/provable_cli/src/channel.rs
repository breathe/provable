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

use crate::nix::{Nix, Turn};
use crate::refs::{Publication, file_at, move_ref, push, push_to, record_at, seen_of, tree_of};
use crate::roots::{Released, mark_used};
use crate::signing::{Cosignature, Cosigner, Pinned, Signer, commit_signed, cosigner_for, signed_by, signer_for};
use crate::verified::{self, Verified};
use provable_judgement::declared::Land;
use provable_judgement::{MayLand, MayMove, Move, judge_move};
use provable_records::project::{self, OfProject};
use provable_records::{Schema, digest, hash};
use provable_supervise::git::{git, has, is_after, tip, tip_at};
use provable_trust::algorithms::COSIGN;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// The record, in the tree of the channel's commit.
pub const FILE: &str = "channel.json";

/// What a channel names: one commit of a target, and what it offers on each system. The
/// same commit gives the same record, so publishing it again changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// The project whose target it is, when its flake declares a name (`provable_records::project`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    /// The admitted commit.
    pub commit: String,
    pub systems: BTreeMap<String, System>,
    /// The admitted commit's own source and what its flake gives, when the target's channel
    /// gives that too (`channelSource`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
}

impl Schema for Channel {
    const SCHEMA: &'static str = "provable.channel.v6";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Channel {
    const UNNAMED: &'static str = "provable.channel.v5";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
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
                    if let Offer::Build { binary_cache, .. } = offer {
                        binary_cache.clear();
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
        project::encode(self)
    }

    /// The channel `bytes` record.
    pub fn decode(bytes: &[u8]) -> Result<Channel, String> {
        provable_records::decode(bytes).map_err(|e| e.to_string())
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
        #[serde(default, skip_serializing_if = "String::is_empty")]
        binary_cache: String,
        /// The hash of the path's archive, as Nix writes it (`sha256-…`): as its gate read
        /// it, from its own store for its own system and back from the binary cache for
        /// another's. What is fetched is compared with it.
        nar_hash: String,
    },
}

impl Offer {
    pub fn path(&self) -> &String {
        match self {
            Offer::Check { path, .. } | Offer::Build { path, .. } => path,
        }
    }

    /// The hash of the path's archive.
    pub fn nar_hash(&self) -> &str {
        match self {
            Offer::Check { nar_hash, .. } | Offer::Build { nar_hash, .. } => nar_hash,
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
        let common = git(flake, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        return flake_url(common.strip_suffix("/.git").unwrap_or(&common));
    };
    // A remote's name, or the address itself.
    match git(flake, &["remote", "get-url", remote]) {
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

/// The channel the ref of `target` names in the repository holding `flake`, with the ref's
/// commit; `None` when it has none yet.
pub fn current(flake: &Path, target: &str) -> Result<Option<(String, Channel)>, String> {
    let reference = reference(target);
    let Some(at) = tip(flake, &reference) else {
        return Ok(None);
    };
    let channel = record_at(flake, &at, FILE).map_err(|e| format!("{reference}: {e}"))?;
    Ok(Some((at, channel)))
}

/// The project and the commit a channel's record names, which every form of the record has
/// said by these two names. A channel's history holds the forms its moves were written in,
/// and a take may meet a newer one than this provable writes.
#[derive(Deserialize)]
pub struct Names {
    #[serde(default)]
    pub project: Option<String>,
    /// The commit that was admitted.
    pub commit: String,
}

/// What the channel's commit `at` names.
pub fn names_at(repository: &Path, at: &str) -> Result<Names, String> {
    let record = file_at(repository, at, FILE)?;
    serde_json::from_slice(&record).map_err(|e| format!("{FILE} of {at}: {e}"))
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
        None => tip(flake, &reference),
        Some(remote) => tip_at(flake, remote, &reference)?,
    };
    let Some(tip) = tip else {
        return Ok(false);
    };
    if let (false, Some(remote)) = (has(flake, &tip), remote) {
        git(flake, &["fetch", "--quiet", remote, &reference])?;
    }
    let named = named_in(flake, target, (&tip, String::new()), commit, keys)?;
    let found = named.names == commit && (keys.is_empty() || named.signed);
    provable_supervise::git::in_whole_history(flake, found)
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
    let moves = git(flake, &["log", "--format=%H", "--fixed-strings", "--grep", &said, tip])?;
    let mut moved = None;
    for at in moves.lines() {
        if names_at(flake, at)?.commit == commit {
            moved = Some(at);
            break;
        }
    }
    let Some(at) = moved else {
        return Ok(Named {
            names: now,
            at: tip.to_owned(),
            signed: false,
            signed_by: vec![],
        });
    };
    let pinned = Pinned::of(keys);
    let signer = pinned.signer(flake, at)?;
    // The second signature, where a pinned key asks for one: by a pinned key, over this
    // commit's record and flake.
    let cosigner = cosigned_by(flake, target, at, &pinned)?;
    Ok(Named {
        names: commit.to_owned(),
        at: at.to_owned(),
        signed: signer.is_some() && (cosigner.is_some() || pinned.cosign.is_empty()),
        signed_by: signer.into_iter().chain(cosigner.map(|(key, _)| key)).collect(),
    })
}

/// Which of the co-signing keys among `pinned` made the co-signature the channel's commit
/// `at` holds, over that commit's own record and flake, and how many moves it counts; none
/// when none did.
fn cosigned_by(flake: &Path, target: &str, at: &str, pinned: &Pinned) -> Result<Option<(String, u64)>, String> {
    let Some(held) = cosignature(flake, at) else {
        return Ok(None);
    };
    let (record, gives) = (file_at(flake, at, FILE)?, file_at(flake, at, "flake.nix")?);
    let by = pinned.cosigner(&held, &cosigned(target, held.moves, &record, &gives))?;
    Ok(by.map(|key| (key, held.moves)))
}

/// Why the channel's commit `at` is not signed as `keys` pin it, or `None` when it is: by
/// one of the SSH keys among them when there are any, and co-signed by one of the
/// co-signing keys among them when there are any. With no key, any commit is.
pub fn not_signed(repository: &Path, target: &str, at: &str, keys: &[String]) -> Result<Option<String>, String> {
    let pinned = Pinned::of(keys);
    if !pinned.commit.is_empty() && pinned.signer(repository, at)?.is_none() {
        return Ok(Some("is not signed by a key named for it".into()));
    }
    if !pinned.cosign.is_empty() && cosigned_by(repository, target, at, &pinned)?.is_none() {
        return Ok(Some("is not co-signed by a co-signing key named for it".into()));
    }
    Ok(None)
}

/// The commit `revision` names in the repository holding `flake`.
pub fn commit_of(flake: &Path, revision: &str) -> Result<String, String> {
    git(flake, &["rev-parse", "--verify", &format!("{revision}^{{commit}}")])
}

/// The root folder of a target's channel in a repository: one for all its checkouts.
pub fn root(cache: &Path, repository: &str, target: &str) -> PathBuf {
    cache
        .join("roots")
        .join(format!("channel-{target}-{}", digest(repository)))
}

/// The branch `commit` is to land on beside its channel's move: whether it has still to be
/// pushed there, or an error when the branch has moved to where the commit is not on its
/// line, so that a channel naming the commit would be one the branch never reaches.
fn to_land(flake: &Path, land: &provable_judgement::declared::Land, commit: &str) -> Result<bool, String> {
    let reference = format!("refs/heads/{}", land.branch);
    let asked = tip_at(flake, &land.remote, &reference)
        .map_err(|error| format!("{} could not be asked where {reference} is: {error}", land.remote))?;
    let Some(tip) = asked else {
        return Ok(true);
    };
    if !has(flake, &tip) {
        git(flake, &["fetch", "--quiet", &land.remote, &reference])
            .map_err(|error| format!("{reference} of {} could not be read: {error}", land.remote))?;
    }
    let after = |old: &str, new: &str| is_after(flake, old, new);
    match (after(&tip, commit), after(commit, &tip)) {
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
    target: &provable_judgement::declared::Target,
    onto: Option<&provable_judgement::declared::Land>,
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
            let _ = git(flake, &["fetch", "--quiet", remote, wanted]);
        }
        if has(tip) && !after(tip, commit) && !after(commit, tip) {
            refs.push((at, tip.to_owned()));
        }
    };
    if let Some(land) = onto {
        let branch = format!("refs/heads/{}", land.branch);
        if let Ok(Some(tip)) = tip_at(flake, &land.remote, &branch) {
            look(
                format!("{branch} of {}", land.remote),
                &tip,
                Some(&land.remote),
                &branch,
            );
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
    record_at(flake, at, "channel.sig").ok()
}

/// Push the commit that may land where `to` says, never forced: a branch that has moved to
/// something the commit is not after refuses it, and one that has the commit and has gone on is
/// left as it is. Made in `turn`, when there is one. The ref that has it.
pub fn land(flake: &Path, may: MayLand, to: &Land, turn: Option<&Turn>) -> Result<String, String> {
    let (reference, remote) = (format!("refs/heads/{}", to.branch), &to.remote);
    if matches!(to_land(flake, to, may.commit()), Ok(false)) {
        return Ok(format!("{reference} of {remote}"));
    }
    push_to(flake, remote, may.commit(), &reference, turn)?;
    Ok(format!("{reference} of {remote}"))
}

/// Move this checkout's `reference` forward to what `remote` names, when that is ahead of
/// it: a channel is published by every machine that gates, and one that publishes on top of
/// what it last saw is refused by a remote another has moved since. Forward only, and, where
/// the target pins keys, only to a commit one of them signed: whoever can write the remote's
/// ref does not thereby move this one. A remote that cannot be asked, or has no such ref,
/// changes nothing; the push that follows says what is wrong with it.
fn catch_up(flake: &Path, remote: &str, reference: &str, keys: &[String]) {
    if git(flake, &["fetch", "--quiet", remote, reference]).is_err() {
        return;
    }
    let Some(theirs) = tip(flake, "FETCH_HEAD") else {
        return;
    };
    let ours = tip(flake, reference);
    let ahead = match &ours {
        None => true,
        Some(ours) => *ours != theirs && is_after(flake, ours, &theirs),
    };
    let signed = |pinned: Pinned| pinned.commit.is_empty() || matches!(pinned.signer(flake, &theirs), Ok(Some(_)));
    if ahead && signed(Pinned::of(keys)) {
        let _ = git(flake, &["update-ref", reference, &theirs]);
    }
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
    let pinned = Pinned::of(to.keys);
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
            signed: signed_for(flake, at, &pinned, &signing)?
                && (cosigner.is_none() || cosigned_by(flake, &channel.target, at, &pinned)?.is_some()),
        }),
    };
    let may = match (judge_move(may, names), &before) {
        (Move::Moves(may), _) => may,
        (Move::Stands, Some((at, _))) => {
            if let Some(remote) = remote {
                carry(flake, remote, channel, to.turn)?;
                push_to(flake, remote, at, &reference, to.turn)?;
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
    let tree = contents(flake, channel, at_before, cosigner.as_ref(), &pinned)?;
    // Before anything is signed: where the branch is now may already rule the move out.
    let landing = match to.onto {
        Some(land) => to_land(flake, land, &channel.commit)?.then_some(land),
        None => None,
    };
    let parents: Vec<&str> = at_before.into_iter().collect();
    let at = commit_signed(flake, &tree, message, &parents, &signing)?;
    set(flake, may, channel, &at, to, landing)?;

    let repository = git(flake, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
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
fn signed_for(flake: &Path, at: &str, pinned: &Pinned, signing: &Option<(Signer, String)>) -> Result<bool, String> {
    match signing {
        Some(_) if !pinned.commit.is_empty() => Ok(pinned.signer(flake, at)?.is_some()),
        Some((_, public)) => signed_by(flake, at, std::slice::from_ref(public)),
        None => Ok(true),
    }
}

/// The tree a move of the channel commits: its record, the flake that gives it, and the
/// co-signature of both, which counts the channel's moves.
fn contents(
    flake: &Path,
    channel: &Channel,
    before: Option<&str>,
    cosigner: Option<&Cosigner>,
    pinned: &Pinned,
) -> Result<String, String> {
    let record = channel.encode()?;
    let mut files = vec![(FILE, record.as_slice()), ("flake.nix", FLAKE.as_bytes())];
    let Some(cosigner) = cosigner else {
        return tree_of(flake, "", &files);
    };
    // One more than the channel's last move said, or than its commits number when that one was
    // not co-signed: a count nobody vouches for is not counted from.
    let moves = match before {
        None => 1,
        Some(at) => match cosigned_by(flake, &channel.target, at, pinned)? {
            Some((_, moves)) => moves + 1,
            None => {
                let count = git(flake, &["rev-list", "--count", at])?.parse::<u64>();
                count.map_err(|e| format!("git rev-list --count {at}: {e}"))? + 1
            }
        },
    };
    let signature = cosigner.sign(&cosigned(&channel.target, moves, &record, FLAKE.as_bytes()), moves)?;
    files.push(("channel.sig", &signature));
    tree_of(flake, "", &files)
}

/// The admitted commit of a channel that gives its source, pushed where the channel is, on a
/// ref of its own, before the channel names it: what follows the channel can then fetch it.
fn carry(flake: &Path, remote: &str, channel: &Channel, turn: Option<&Turn>) -> Result<(), String> {
    match &channel.source {
        Some(source) => push_to(flake, remote, &channel.commit, &source.reference, turn),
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
        let place = |named: &str| git(flake, &["remote", "get-url", named]).unwrap_or_else(|_| named.to_owned());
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
                push(flake, &arguments, to.turn).map_err(|error| {
                    format!("{reference} and {branch} could not be pushed to {remote} together: {error}")
                })?;
            }
            None => {
                carry(flake, remote, channel, to.turn)?;
                push_to(flake, remote, at, &reference, to.turn)?;
            }
        }
    }
    if channel.source.is_some() {
        git(flake, &["update-ref", &source_reference(&channel.target), commit])?;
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
    if let Some(parent) = tip(flake, &format!("{at}^")) {
        every(&record_at(flake, &parent, FILE)?, &mut paths);
    }
    let verified = git(
        flake,
        &[
            "for-each-ref",
            "--format=%(objectname)",
            &format!("refs/provable/verified/{target}/"),
        ],
    )?;
    for at in verified.lines() {
        let proved: Verified = record_at(flake, at, verified::FILE)?;
        if !of_checks.contains(&proved.path) {
            paths.insert(proved.path);
        }
    }
    Ok(Some((at, paths.into_iter().collect())))
}

/// The ref, in a repository that holds another's channel, of the commit being read.
const READING: &str = "refs/provable/reading";

/// What the channel of `target` published at `url` is now: its commit, brought with its history
/// into `holding`, a repository made when it is not there. None when no such channel is
/// published. A look that finds the channel where it was fetches nothing. Whose the commit is
/// says [`not_signed`].
pub fn bring(holding: &Path, url: &str, target: &str) -> Result<Option<String>, String> {
    let reference = reference(target);
    if !holding.is_dir() {
        fs::create_dir_all(holding).map_err(|e| format!("{}: {e}", holding.display()))?;
        git(holding, &["init", "--quiet", "--bare"])?;
    }
    let Some(at) = tip_at(holding, url, &reference)? else {
        return Ok(None);
    };
    if !has(holding, &at) {
        git(holding, &["fetch", "--quiet", url, &format!("+{reference}:{READING}")])?;
        if tip(holding, READING).as_ref() != Some(&at) {
            return Err(format!("{reference} of {url} moved while it was being read"));
        }
    }
    Ok(Some(at))
}

/// A channel, as whoever takes from it or deploys it follows it.
pub struct Followed<'a> {
    pub url: &'a str,
    pub target: &'a str,
    /// The keys its commits must be signed by, as [`not_signed`] reads them, and the project
    /// its record must name; each with what the follower calls it.
    pub signed_by: (&'a [String], &'a str),
    pub project: (&'a str, &'a str),
    /// What the follower then does not do.
    pub refusal: &'a str,
}

impl Followed<'_> {
    /// The channel's newest commit, brought into `holding`, and what it names: refused unless
    /// it is signed as the follower asks and is the project's. `None` when it has never been
    /// published. Where a co-signing key is pinned its signature is required too, so whoever
    /// breaks the classical key alone moves nothing.
    pub fn read(&self, holding: &Path) -> Result<Option<(String, Names)>, String> {
        let Some(at) = bring(holding, self.url, self.target)? else {
            return Ok(None);
        };
        let refused = |why: String, option: &str| Err(self.refused(&at, &format!("which {why} ({option})")));
        let (keys, option) = self.signed_by;
        if let Some(why) = not_signed(holding, self.target, &at, keys)? {
            return refused(why, option);
        }
        let names = names_at(holding, &at)?;
        let (project, option) = self.project;
        if let Some(why) = provable_records::project::refused(project, names.project.as_deref()) {
            return refused(why, option);
        }
        Ok(Some((at, names)))
    }

    /// That the channel names its commit `at`, and why the follower does not follow it there.
    pub fn refused(&self, at: &str, why: &str) -> String {
        let (reference, url, refusal) = (reference(self.target), self.url, self.refusal);
        format!("{reference} of {url} names {at}, {why}; {refusal}")
    }
}

/// Bring the channels published in the repository at `address` into `repository`, beside its
/// own and never over them, and name each ref brought with the target it is of.
pub fn channels_of(repository: &Path, address: &str) -> Result<Vec<(String, String)>, String> {
    seen_of(repository, address, "channel", "seen_channel")
        .map_err(|error| format!("its channels could not be fetched: {error}"))
}
