//! A target's channel, read: what the newest admitted commit offers, and whose word that is.
//!
//! The channel is a commit on a ref, whose tree holds the record (`channel.json`), the flake
//! that gives what it offers, and, where a co-signing key is pinned, the signature of both.

use crate::refs::{file_at, record_at, seen_of};
use crate::signed::{Cosignature, Pinned};
use crate::verified::{self, Verified};
use provable_records::project::{self, OfProject};
use provable_records::{Schema, hash};
use provable_supervise::git::{git, has, tip, tip_at};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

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
    /// gives that too (`channel.source`).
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
    /// are made of (`channel.source.code`), or, without one, the source's hash.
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

    /// Whether whoever uses this channel gets the same from this commit as from `other`'s: the
    /// same paths offered, the same packages, and other outputs made of the same code. Without
    /// a source on both sides that is not known, and the answer is no.
    pub fn gives_as(&self, other: &Channel) -> bool {
        let offered = |channel: &Channel| -> BTreeSet<(String, String, String)> {
            let of = |(system, gives): (&String, &System)| {
                let named = gives.offers.iter();
                let path = |(name, offer): (&String, &Offer)| (system.clone(), name.clone(), offer.path().clone());
                named.map(path).collect::<Vec<_>>()
            };
            channel.systems.iter().flat_map(of).collect()
        };
        let made_of = |source: &Source| (source.code.clone(), source.outputs.clone(), source.packages.clone());
        let (this, that) = (self.source.as_ref().map(made_of), other.source.as_ref().map(made_of));
        this.is_some() && this == that && offered(self) == offered(other)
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

/// Whether two commits of a channel give whoever uses it the same ([`Channel::gives_as`]). A
/// record that is not there, or that this provable cannot read, is no such answer.
pub fn give_the_same(repository: &Path, one: &str, other: &str) -> bool {
    let read = |at: &str| Channel::decode(&file_at(repository, at, FILE).ok()?).ok();
    matches!((read(one), read(other)), (Some(one), Some(other)) if one.gives_as(&other))
}

/// Whether a lock that has `locked`, a commit of the channel of `target` or one it admitted,
/// gives the same as the channel's commit `now`.
pub fn gives_nothing_new(repository: &Path, target: &str, locked: &str, now: &str) -> bool {
    let of_channel = has(repository, locked) && file_at(repository, locked, FILE).is_ok();
    let at = match of_channel {
        true => Some(locked.to_owned()),
        false => move_to(repository, target, now, locked).ok().flatten(),
    };
    at.is_some_and(|at| give_the_same(repository, &at, now))
}

/// The newest move of the channel of `target`, up to its commit `tip`, that named `commit`.
fn move_to(repository: &Path, target: &str, tip: &str, commit: &str) -> Result<Option<String>, String> {
    // A move's message names its commit; its record is what is believed.
    let said = format!("{target} at {commit}");
    let moves = git(
        repository,
        &["log", "--format=%H", "--fixed-strings", "--grep", &said, tip],
    )?;
    for at in moves.lines() {
        if names_at(repository, at)?.commit == commit {
            return Ok(Some(at.to_owned()));
        }
    }
    Ok(None)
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
    let Some(at) = move_to(flake, target, tip, commit)? else {
        return Ok(Named {
            names: now,
            at: tip.to_owned(),
            signed: false,
            signed_by: vec![],
        });
    };
    let pinned = Pinned::of(keys);
    let signer = pinned.signer(flake, &at)?;
    // The second signature, where a pinned key asks for one: by a pinned key, over this
    // commit's record and flake.
    let cosigner = cosigned_by(flake, target, &at, &pinned)?;
    Ok(Named {
        names: commit.to_owned(),
        signed: signer.is_some() && (cosigner.is_some() || pinned.cosign.is_empty()),
        signed_by: signer.into_iter().chain(cosigner.map(|(key, _)| key)).collect(),
        at,
    })
}

/// Which of the co-signing keys among `pinned` made the co-signature the channel's commit
/// `at` holds, over that commit's own record and flake, and how many moves it counts; none
/// when none did.
pub fn cosigned_by(flake: &Path, target: &str, at: &str, pinned: &Pinned) -> Result<Option<(String, u64)>, String> {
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
