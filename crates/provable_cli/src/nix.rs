//! What provable asks of Nix: the current system, a flake's declared checks, the realisation
//! of what a check needs, a development shell's variables, and garbage-collection roots.
//! [`NixCli`] runs the `nix` command; tests supply their own.

use provable_trust::{Acquired, Routes};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// One declared check, evaluated: its command and inputs as store-path strings, and the
/// derivation outputs to realise before it runs (`<drv>^<outputs>`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Spec {
    pub name: String,
    pub command: Vec<String>,
    pub inputs: String,
    #[serde(default)]
    pub realise: Vec<String>,
    /// The development shell the check runs in, if it declares one.
    #[serde(default)]
    pub shell: Option<ShellRef>,
    /// Variables the command is given beside its shell's: what it reads by name, such as a
    /// store path.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Environment variables provable sets to kept folders; with any, the working directory
    /// is the check's kept source tree.
    #[serde(default)]
    pub cache: Vec<String>,
    /// Seconds the command may run before its process group is stopped.
    #[serde(default)]
    pub timeout: Option<u64>,
    /// The slot whose kept tree and folders the check uses: shared by checks that name the
    /// same one, so one can build what another then tests. The check's name when unset.
    #[serde(default)]
    pub cache_slot: Option<String>,
    /// The variable provable sets to an empty folder the command fills: the check's outputs,
    /// added to the store when it passes.
    #[serde(default)]
    pub outputs: Option<String>,
    /// The outputs of other checks the check reads: each variable provable sets to the store
    /// path of the outputs of the check it names. The check runs after those checks.
    #[serde(default)]
    pub consumes: BTreeMap<String, String>,
    /// A family: the one variable provable sets to a copy of one item of the outputs of the
    /// check it names. The check is then one step for each item at the top of those outputs.
    #[serde(default)]
    pub each: BTreeMap<String, String>,
    /// What one member of the family is given and the others are not, by its item's name.
    #[serde(default)]
    pub members: BTreeMap<String, DeclaredMember>,
    /// The variables of `consumes` given as a writable copy in the scratch folder, for a
    /// command that writes beside what it reads.
    #[serde(default)]
    pub copies: Vec<String>,
    /// Checks that must have passed in this run before this one starts. Not part of its
    /// key: what it reads of theirs, it reads through its inputs or `consumes`.
    #[serde(default)]
    pub needs: Vec<String>,
    /// Whether the check runs every time: a stored pass is never reused by `provable
    /// check`, because the check reads something its key does not hold.
    #[serde(default)]
    pub always: bool,
    /// The variable provable sets to an empty folder the command fills with generated
    /// files; the check passes only when each equals the committed file at the same place
    /// in its inputs.
    #[serde(default)]
    pub generates: Option<String>,
    /// Whether the check is a host check: its program may be outside the store, and it is
    /// given the caller's home folder and the system's `PATH`.
    #[serde(default)]
    pub host: bool,
    /// Whether the check declares that it reaches a network. Without it, where provable
    /// confines a check, its network is cut but for the machine's own loopback.
    pub network: bool,
    /// Whether the check declares that it uses the machine's graphics processor (`gpu`).
    /// Without it, where provable confines a check on Linux, the check has no device of
    /// the machine's to render with.
    #[serde(default)]
    pub gpu: bool,
    /// The machine-wide locks the check holds while its command runs, by name.
    #[serde(default)]
    pub exclusive: Vec<String>,
    /// The services of the machine the check holds while its command runs, by name, each
    /// `stopped` (stopped for the check and started after it) or `running` (left running,
    /// and not to be swapped under it).
    #[serde(default)]
    pub borrows: BTreeMap<String, String>,
    /// When the check runs of itself (`on`): none for a check that runs whenever checks
    /// run. Not part of its key: it says when the check runs, not what it reads.
    #[serde(default)]
    pub on: On,
    /// Whether the check has the machine to itself: no other step of provable's, of any run
    /// or repository on this machine, runs its command while this one's does
    /// (`exclusive = true`; `quiet = true` is its older name). Not part of its key: it says
    /// what runs beside it, not what it reads.
    #[serde(default)]
    pub alone: bool,
    /// Whether a host check's command is started by the machine's service manager, apart
    /// from provable's processes (`detached`, launchd on macOS): what a process below
    /// provable is not shown of the machine, it is shown. Not part of its key.
    #[serde(default)]
    pub detached: bool,
    /// Whether the command is predicted to write nothing to its standard error (`silent`):
    /// what it writes there is then counted and recorded, and a pass that wrote any is said
    /// by `provable status` as a notice. Not part of its key: it says what is watched of the
    /// command, not what it reads.
    #[serde(default)]
    pub silent: bool,
    /// The exit code by which the command says it could not observe now (`notNow`): what
    /// it needs of the machine is not so at the moment, such as a display that sleeps. The
    /// step then ends not started, which is no failure and holds no schedule, and it is due
    /// again at the next look. Not part of its key.
    #[serde(default)]
    pub not_now: Option<i32>,
    /// The variable provable sets to a file the command may write one line to, saying what
    /// it found in a few words (`summary`): a measurement's numbers, say. Its first line is
    /// recorded whatever the step's outcome. Not part of its key: it says what was seen,
    /// not what was read.
    #[serde(default)]
    pub summary: Option<String>,
    /// Which of the repository's files are the check's tests (`testFiles`): Git pathspecs
    /// from the repository's root. A fix's test is taken from these into the parent's tree,
    /// to be run against the parent's code. Not part of its key: it runs nothing.
    #[serde(default)]
    pub test_files: Vec<String>,
    /// The variable provable sets, when it runs only some of the check's tests, to a file
    /// naming them one to a line (`selectTests`); unset, the command runs them all. The
    /// tests chosen are part of the key, so such a run never stands for the whole check.
    #[serde(default)]
    pub select_tests: Option<String>,
    /// The tests this run was asked to run of it, set by the run and never by the flake
    /// (`check::Options::select`); empty: all.
    #[serde(skip)]
    pub selected: Vec<String>,
}

/// What a flake declares of one member of a family (`members.<item>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DeclaredMember {
    /// Its variables, beside the family's.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// What to build or fetch for them, when this member runs.
    #[serde(default)]
    pub realise: Vec<String>,
}

/// What starts a check of itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct On {
    /// Seconds after its newest run that it is due again (`provable prove --due`). A check that
    /// has it runs when it is due or when it is named, and not in a run of every check.
    #[serde(default)]
    pub every: Option<u64>,
    /// It runs only when named: never in a run of every check, and never due. For a check
    /// that costs too much to run but when someone asks for its answer.
    #[serde(default)]
    pub named: bool,
}

impl On {
    /// Whether the check is left out of a run of every check: it runs of itself, or only
    /// when named.
    pub fn apart(&self) -> bool {
        self.every.is_some() || self.named
    }
}

/// A development shell: its output path, which keys it, and its derivation, which
/// `nix print-dev-env` reads. The output is never built.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShellRef {
    pub path: String,
    pub drv: String,
}

/// The binary cache in force for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryCache {
    /// A Nix store URL, for example `file:///srv/cache`.
    pub url: String,
    /// The public keys a path pushed there must be signed by, one of them at least.
    pub public_keys: Vec<String>,
    /// The authority that reads the cache, had on this machine, when the flake names one.
    pub reads: Option<Acquired>,
    /// The authority that writes to it, or why this machine has not got it: asked for only
    /// when something is pushed, so a machine that only reads needs no route for it.
    pub writes: Result<Option<Acquired>, String>,
    /// The authority whose key signs what is pushed, or why this machine has not got it:
    /// had by `build` alone, when no signing key was given for the run.
    pub signs: Result<Option<Acquired>, String>,
    /// The build entries, by name, whose outputs are pushed as they are and not compressed
    /// (`provable.binaryCache.uncompressed`).
    pub uncompressed: Vec<String>,
}

/// `url`, a binary cache's, as one that what is pushed to is written to uncompressed: Nix's
/// own setting for such a store. A URL that says how it compresses says so for everything
/// else pushed there: what the flake says does not compress is still pushed as it is.
pub fn uncompressed(url: &str) -> String {
    let (address, settings) = url.split_once('?').unwrap_or((url, ""));
    let mut kept: Vec<&str> = settings
        .split('&')
        .filter(|setting| !setting.is_empty() && !setting.starts_with("compression="))
        .collect();
    kept.push("compression=none");
    format!("{address}?{}", kept.join("&"))
}

/// The size of one part of a file pushed in parts: 64 MiB. An object store takes a file in
/// at most ten thousand parts, so Nix's own 5 MiB ends at 48 GiB and makes two thousand
/// requests of a file of ten.
const PART_BYTES: u64 = 64 * 1024 * 1024;

/// `url`, a binary cache's, as one a large file is pushed to in parts. An object store
/// refuses a file over 5 GiB sent as one request, and Nix sends each file as one unless
/// its store is told otherwise (`multipart-upload`, which it applies to files over
/// 100 MiB). Only an `s3://` address has the setting; one that already says is left as it
/// is.
pub fn in_parts(url: &str) -> String {
    if !url.starts_with("s3://") || url.contains("multipart-upload=") {
        return url.to_owned();
    }
    let separator = if url.contains('?') { '&' } else { '?' };
    let size = match url.contains("multipart-chunk-size=") {
        true => String::new(),
        false => format!("&multipart-chunk-size={PART_BYTES}"),
    };
    format!("{url}{separator}multipart-upload=true{size}")
}

/// What a flake declares of its binary cache: `provable.binaryCache`. Either part may be
/// left to the run: a project may declare only who signs, and each machine name its cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DeclaredCache {
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, rename = "publicKeys")]
    pub public_keys: Vec<String>,
    /// Where those who follow a channel read the same cache from, when that is another URL
    /// than the one it is pushed to (an object store written through its own protocol and
    /// read over plain HTTP): what a channel's record names for a build entry it offers.
    #[serde(default)]
    pub substituter: Option<String>,
    /// The authorities (see the design's Trust) that reading the cache and writing to it
    /// need, by name; a machine says how it has each (`--authority`). One alone serves for
    /// both. With neither the cache is reached with no credentials at all.
    #[serde(default, rename = "readAuthority")]
    pub read_authority: Option<String>,
    #[serde(default, rename = "writeAuthority")]
    pub write_authority: Option<String>,
    /// The authority whose key signs what is pushed, by name: a Nix secret key, as this
    /// machine has it (sealed, or in a file). A signing key given for a run stands over it.
    #[serde(default, rename = "signAuthority")]
    pub sign_authority: Option<String>,
    /// The build entries, by name, whose outputs are pushed uncompressed: what does not
    /// compress (a model's weights, an archive already compressed) costs the time to try,
    /// at every push and every fetch, and is no smaller for it.
    #[serde(default)]
    pub uncompressed: Vec<String>,
}

/// A binary cache given for one run, over the one the flake declares: a cache's folder and
/// keys belong to a machine, not to the project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheOverride {
    pub url: Option<String>,
    /// When any are given, these and not the flake's.
    pub public_keys: Vec<String>,
    /// How this machine has the authorities the cache needs.
    pub routes: Routes,
}

/// The cache in force for a run, and the key to sign what it pushes, when the URL names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub cache: BinaryCache,
    /// The authority the flake names for signing, for `build` to have when no key was given.
    pub sign_authority: Option<String>,
}

/// `url` without its `secret-key` parameter, and that key's path. Nix store URLs carry the key
/// a store signs with this way; provable records the URL without it.
pub fn split_cache_url(url: &str) -> (String, Option<PathBuf>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), None);
    };
    let mut key = None;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|parameter| match parameter.strip_prefix("secret-key=") {
            Some(path) => {
                key = Some(PathBuf::from(path));
                false
            }
            None => !parameter.is_empty(),
        })
        .collect();
    let url = if kept.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    (url, key)
}

/// A refusal as provable says it: with how a route is given to this command.
fn said(refusal: provable_trust::Refusal) -> String {
    match &refusal {
        provable_trust::Refusal::NoRoute { authority, .. } => {
            format!("{refusal}; name its key file: --authority {authority}=FILE or PROVABLE_AUTHORITIES")
        }
        _ => refusal.to_string(),
    }
}

impl CacheOverride {
    /// The authority `named`, as this machine has it, for a caller that needs it only now.
    pub fn acquire(&self, named: &str) -> Result<Acquired, String> {
        self.routes.acquire(named).map_err(said)
    }

    /// The cache in force: the flake's `declared`, with what was given put over it. A URL
    /// that names a `secret-key` is refused: a key that signs is had by name.
    pub fn apply(&self, declared: Option<DeclaredCache>, _nix: &dyn Nix) -> Result<Applied, String> {
        let raw = self
            .url
            .clone()
            .or_else(|| declared.as_ref().and_then(|c| c.url.clone()))
            .ok_or("no binary cache: the flake declares no provable.binaryCache.url, and neither --binary-cache nor PROVABLE_BINARY_CACHE gives one")?;
        let (url, secret) = split_cache_url(&raw);
        if let Some(secret) = secret {
            return Err(format!(
                "the binary cache's URL names a secret key ({}): a key that signs is had by name, not given in a URL. Name it in the flake (provable.binaryCache.signAuthority) and say how this machine has it (a route: --authority NAME=FILE for a key in a file, or the machine's routes file for a sealed one)",
                secret.display()
            ));
        }
        // The cache's credentials are authorities had by name, never whatever the caller's
        // environment holds.
        let named = declared.clone().unwrap_or_default();
        let sign_authority = named.sign_authority.clone();
        let uncompressed = named.uncompressed.clone();
        // A folder asks for no credentials: a cache given for the run as one (`file://`) is
        // reached without the authorities the flake names for its shared cache, so a machine
        // that has none of them still builds into a folder of its own.
        let folder = url.starts_with("file://");
        let read = named
            .read_authority
            .clone()
            .or(named.write_authority.clone())
            .filter(|_| !folder);
        let write = named.write_authority.or(named.read_authority).filter(|_| !folder);
        let reads = match read {
            Some(authority) => Some(self.routes.acquire(&authority).map_err(said)?),
            None => None,
        };
        let writes = match write {
            Some(authority) => self.routes.acquire(&authority).map(Some).map_err(said),
            None => Ok(None),
        };
        let public_keys = if self.public_keys.is_empty() {
            declared.map(|c| c.public_keys).unwrap_or_default()
        } else {
            self.public_keys.clone()
        };
        if public_keys.is_empty() {
            return Err(format!(
                "no public key to read {url} back with: give --public-key, or declare provable.binaryCache.publicKeys"
            ));
        }
        Ok(Applied {
            cache: BinaryCache {
                url,
                public_keys,
                reads,
                writes,
                signs: Ok(None),
                uncompressed,
            },
            sign_authority,
        })
    }
}

/// What a build did, from Nix's machine-readable log: each derivation built and the machine
/// that built it (`None`: this one), and each path fetched instead and where from.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct BuildLog {
    pub built: Vec<Built>,
    pub substituted: Vec<Substituted>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Built {
    pub drv: String,
    /// The builder machine Nix sent it to; `None` when this machine built it.
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Substituted {
    pub path: String,
    pub from: String,
}

/// Nix's `--log-format internal-json` on standard error: the builds (activity 105, fields
/// [drv, machine, …]) and substitutions (activity 108, fields [path, store]) it started, and
/// the messages, which are the error when it fails.
pub fn parse_build_log(stderr: &str) -> (BuildLog, Vec<String>) {
    let mut log = BuildLog::default();
    let mut messages = vec![];
    for line in stderr.lines() {
        let (said, message) = build_line(line);
        match said {
            Some(Building::Built(built)) => log.built.push(built),
            Some(Building::Substituted(substituted)) => log.substituted.push(substituted),
            Some(Building::Line(_)) | None => {}
        }
        messages.extend(message);
    }
    (log, messages)
}

/// What Nix says while it builds, as it says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Building {
    /// A line for a reader: what a builder printed, or what Nix itself said of the build.
    Line(String),
    /// It started building a derivation.
    Built(Built),
    /// It started fetching a path instead.
    Substituted(Substituted),
}

/// One line of Nix's `--log-format internal-json`: what it says of the build, and, when
/// it is one, the message that is the error should the build fail (a warning or an error,
/// or a line that is not of the format).
pub fn build_line(line: &str) -> (Option<Building>, Option<String>) {
    let Some(event) = line
        .strip_prefix("@nix ")
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
    else {
        let said = (!line.trim().is_empty()).then(|| line.to_owned());
        return (said.clone().map(Building::Line), said);
    };
    let field = |i: usize| event["fields"][i].as_str().unwrap_or_default().to_owned();
    match (event["action"].as_str(), event["type"].as_u64()) {
        (Some("start"), Some(105)) => (
            Some(Building::Built(Built {
                drv: field(0),
                machine: Some(field(1)).filter(|m| !m.is_empty()),
            })),
            None,
        ),
        (Some("start"), Some(108)) => (
            Some(Building::Substituted(Substituted {
                path: field(0),
                from: field(1),
            })),
            None,
        ),
        // A builder's own output (101), and that of a hook run after it (104).
        (Some("result"), Some(101 | 104)) => (Some(Building::Line(field(0))), None),
        (Some("msg"), _) => {
            let text = event["msg"].as_str().unwrap_or_default().to_owned();
            match event["level"].as_u64() {
                Some(level) if level <= 1 => (Some(Building::Line(text.clone())), Some(text)),
                // What Nix says to whoever watches: not its chatter.
                Some(level) if level <= 3 => (Some(Building::Line(text)), None),
                _ => (None, None),
            }
        }
        _ => (None, None),
    }
}

/// One declared build entry, `provable.builds.<system>.<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub name: String,
    pub drv: String,
    /// Each output's store path, by output name.
    pub outputs: BTreeMap<String, String>,
    /// The derivation the same entry has when the flake is given another revision and time.
    /// Different from `drv` when the entry reads them.
    #[serde(default)]
    pub drv_without_revision: String,
}

/// What `provable.builds` evaluates to, from one snapshot of the flake's source.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Builds {
    /// The source's store path: the snapshot.
    pub source: String,
    /// The commit, when the snapshot is exactly a commit's tree.
    pub revision: Option<String>,
    /// `<commit>-dirty`, when the snapshot holds changes not yet committed.
    pub dirty_revision: Option<String>,
    pub binary_cache: Option<DeclaredCache>,
    pub entries: Vec<Entry>,
}

/// A flake directory as Nix resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The reference: `git+file:///repo?dir=sub` for a flake in a Git repository.
    pub reference: String,
    /// The commit its repository's HEAD is at, for a Git repository.
    pub head: Option<String>,
    /// Whether the working tree differs from that commit.
    pub dirty: bool,
}

/// What a target requires, by system: `provable.targets.<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Target {
    /// The name of the project it is a target of: the flake's `provable.project`, said once
    /// for all its targets. What is signed of the target names it, and what follows the
    /// project names it too and refuses another's (docs/design.md, A machine signs as
    /// itself). `None`: the flake declares none, and what is signed names none.
    #[serde(default)]
    pub project: Option<String>,
    /// Check names that must have passed, by system.
    #[serde(default)]
    pub checks: BTreeMap<String, Vec<String>>,
    /// Build entries the binary cache must hold, by system.
    #[serde(default)]
    pub builds: BTreeMap<String, Vec<String>>,
    /// What the target's channel offers, by system: each offer's name and what it is.
    #[serde(default)]
    pub channel: BTreeMap<String, BTreeMap<String, Offered>>,
    /// The Git remote, by name or URL, the channel's ref is pushed to when it moves.
    #[serde(default, rename = "channelRemote")]
    pub channel_remote: Option<String>,
    /// The SSH public keys the channel's commits are signed by: with any, the gate signs
    /// with one of them or does not publish.
    #[serde(default, rename = "channelKeys")]
    pub channel_keys: Vec<String>,
    /// The authority that signs the channel, by name; a machine says how it has it.
    #[serde(default, rename = "channelAuthority")]
    pub channel_authority: Option<String>,
    /// The authority that co-signs the channel, by name: a post-quantum key the machine's
    /// hardware holds.
    #[serde(default, rename = "channelCosigner")]
    pub channel_cosigner: Option<String>,
    /// The post-quantum public keys (`mldsa65 …`) whose shared passes a gate takes for a
    /// check it has no pass of its own for: the machines that may say a check passed.
    #[serde(default, rename = "passKeys")]
    pub pass_keys: Vec<String>,
    /// The authority that signs the passes a gate shares, by name: a post-quantum key the
    /// machine's hardware holds.
    #[serde(default, rename = "passAuthority")]
    pub pass_authority: Option<String>,
    /// With it, the channel also gives the commit's own flake outputs, read from its source.
    #[serde(default, rename = "channelSource")]
    pub channel_source: Option<ChannelSource>,
    /// How many seconds a gate waits for what a machine of another system must make, when
    /// it is not told on its command line.
    #[serde(default)]
    pub wait: Option<u64>,
    /// Whether `admit` starts a recheck behind itself once the gate has answered.
    #[serde(default, rename = "recheckAfter")]
    pub recheck_after: bool,
    /// Where an admitted commit lands: the branch of a remote it is pushed to.
    #[serde(default)]
    pub land: Option<Land>,
    /// When the target is admitted of itself, with nobody asking (`provable admit --due`).
    #[serde(default)]
    pub on: Option<OnBranch>,
    /// Whether only passes made under provable's own confinement are taken for the target's
    /// checks, a host check's aside.
    #[serde(default, rename = "requireConfined")]
    pub require_confined: bool,
    /// What the commit's claims must come to for the gate that publishes to admit it.
    #[serde(default)]
    pub claims: Option<ClaimsRequired>,
    /// Whether the commit's `authorities.lock` must stand on its parent's: each key new or
    /// replaced endorsed by one the parent's lock trusted (`crate::authorities::judge`).
    #[serde(default)]
    pub authorities: bool,
}

impl Target {
    /// Whether the target has a channel: it offers something for a system, or gives its
    /// admitted commit's own outputs (`channelSource`), which is a channel by itself.
    pub fn has_channel(&self) -> bool {
        !self.channel.is_empty() || self.channel_source.is_some()
    }

    /// What the target declares of a channel it does not have, each by its attribute's
    /// name: empty for a target that has a channel, or declares nothing of one.
    pub fn of_no_channel(&self) -> Vec<&'static str> {
        if self.has_channel() {
            return vec![];
        }
        [
            ("channelKeys", !self.channel_keys.is_empty()),
            ("channelAuthority", self.channel_authority.is_some()),
            ("channelCosigner", self.channel_cosigner.is_some()),
            ("channelRemote", self.channel_remote.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, declared)| declared.then_some(name))
        .collect()
    }
}

/// `provable.targets.<name>.claims`: what a commit's claims must come to, as the gate that
/// publishes judges them (`crate::claims`), for it to be admitted.
pub use provable_judgement::ClaimsRequired;

/// `provable.targets.<name>.land`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Land {
    /// A Git remote of the gating checkout, by name or URL.
    pub remote: String,
    pub branch: String,
    /// The turn a push to the branch is made in, for one made by a take. The flake says none.
    #[serde(skip)]
    pub turn: Option<Turn>,
}

/// A turn that is held, as its locked file. A push made in it is given the file as its
/// standard input, so the turn lasts until the push has ended, though what began it was
/// killed: whoever has the turn next finds the branch where the push left it.
#[derive(Debug, Clone)]
pub struct Turn(pub std::sync::Arc<std::fs::File>);

impl PartialEq for Turn {
    fn eq(&self, other: &Turn) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Turn {}

/// `provable.targets.<name>.on`: the target judges each commit that lands on a branch.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OnBranch {
    /// The branch, as a machine that runs what is due finds it on the remote it is told.
    pub branch: String,
}

/// `provable.targets.<name>.channelSource`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct ChannelSource {
    /// A store path holding everything the flake's outputs other than its packages are made
    /// of; without it, the whole source.
    #[serde(default)]
    pub code: Option<String>,
}

/// What the flake at one commit gives: its source's hash, the names of its outputs, and the
/// derivation of each package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Outputs {
    /// The hash of the source's archive, as Nix writes it (`sha256-…`).
    pub nar_hash: String,
    /// Every output but `packages`, by name.
    pub names: Vec<String>,
    /// `packages.<system>.<name>`: each one's derivation.
    pub packages: BTreeMap<String, BTreeMap<String, String>>,
}

/// What a flake declares for a session.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Sessions {
    /// Variables that are tool homes: each is given a folder of the session's own.
    #[serde(default)]
    pub homes: Vec<String>,
    /// Variables that name a path under the caller's home folder, each with the path from it.
    #[serde(default, rename = "underHome")]
    pub under_home: BTreeMap<String, String>,
    /// Whether the flake's checks run only under provable's own confinement.
    #[serde(default, rename = "requireConfined")]
    pub require_confined: bool,
    /// Whether every run of the flake's checks starts a recheck behind itself.
    #[serde(default, rename = "recheckAfter")]
    pub recheck_after: bool,
}

/// What a channel's offer is declared as: `"<check>"`, the outputs of a check, or
/// `{ build = "<entry>"; }`, the output `out` of a build entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Offered {
    Check(String),
    Build { build: String },
}

/// `reference` pinned to `commit`.
pub fn at_commit(reference: &str, commit: &str) -> String {
    let separator = if reference.contains('?') { '&' } else { '?' };
    format!("{reference}{separator}rev={commit}")
}

/// What a flake says moves with an input when it is taken (`provable.takes.<input>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct TakesWith {
    /// The command that moves what else names the input's commit: empty when there is none.
    pub also: Vec<String>,
    /// Whether crates come from the input's repository, and move with it when they changed
    /// (`crate::crates`).
    pub crates: bool,
}

/// What provable asks of Nix. Shared by the steps of a run, which may run at once.
pub trait Nix: Sync {
    /// The store directory, for example `/nix/store`.
    fn store(&self) -> &str;
    fn system(&self) -> Result<String, String>;
    /// The version of the system this machine runs, when it says: not of Nix, and asked here
    /// because a test gives a machine by giving this.
    fn system_version(&self) -> Option<String> {
        provable_supervise::system_version()
    }
    /// The checks `flake` declares for `system`, sorted by name.
    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String>;
    /// Build or substitute `installables`.
    fn realise(&self, installables: &[String]) -> Result<(), String>;
    /// The shell at `attribute` of `flake`.
    fn shell(&self, flake: &Path, attribute: &str) -> Result<ShellRef, String>;
    /// What `nix print-dev-env --json` prints for `shell`, building what it needs. With
    /// `profile`, that environment is also made the profile's newest generation, which holds
    /// it from garbage collection.
    fn dev_env(&self, shell: &ShellRef, profile: Option<&Path>) -> Result<String, String>;
    /// Make `link` a garbage-collection root for `paths` (store paths, or `<drv>^<outputs>`,
    /// built if missing). With several, the links are `link`, `link-1`, `link-2`, ….
    fn add_root(&self, link: &Path, paths: &[String]) -> Result<(), String>;
    /// Copy the folder `folder` into the store under `name`, addressed by its content: the
    /// same name and bytes give the same store path, which is returned. Nothing holds it.
    fn add_to_store(&self, name: &str, folder: &Path) -> Result<String, String>;
    /// Delete the store path `path` now. `true` when the store no longer has it, `false`
    /// when Nix kept it because a root or another path still needs it.
    fn delete(&self, path: &str) -> Result<bool, String>;
    /// The hash of the store path `path`'s archive, as Nix writes it (`sha256-…`).
    fn nar_hash(&self, path: &str) -> Result<String, String>;
    /// The hash of each of `paths`' archives as a store records it (`sha256-…`): this
    /// machine's (`url` none), which checked it when the path came in, or the binary cache
    /// at `url`, read as `with`. A path the store lacks is not in the answer.
    fn nar_hashes(
        &self,
        url: Option<&str>,
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<BTreeMap<String, String>, String>;
    /// What the flake at `reference` declares for a session: `provable.homes` and
    /// `provable.underHome`.
    fn homes(&self, reference: &str) -> Result<Sessions, String>;
    /// The flake directory as Nix resolves it, and its repository's HEAD.
    fn resolve(&self, flake: &Path) -> Result<Resolved, String>;
    /// The checks the flake at `reference` declares for `system`, sorted by name.
    fn checks_at(&self, reference: &str, system: &str) -> Result<Vec<Spec>, String>;
    /// The subject `of` names for the flake in `flake`, taken now (docs/design.md, A run's
    /// subject): a commit Git makes or names. None for a folder in no Git repository.
    fn subject(&self, flake: &Path, of: &crate::subject::Of) -> Result<Option<provable_steps::runs::Subject>, String> {
        crate::subject::take(flake, of)
    }
    /// The checks a run's subject declares for `system`: its pinned reference, evaluated
    /// (docs/design.md, A run's subject).
    fn checks_of(&self, subject: &provable_steps::runs::Subject, system: &str) -> Result<Vec<Spec>, String> {
        self.checks_at(&subject.reference, system)
    }
    /// The targets the flake at `reference` declares.
    fn targets(&self, reference: &str) -> Result<BTreeMap<String, Target>, String>;
    /// What the flake at `reference` gives: see [`Outputs`]. Nothing is built.
    fn outputs_at(&self, reference: &str) -> Result<Outputs, String>;
    /// The build entries the flake at `reference` declares for `system`, evaluated twice
    /// from one snapshot of its source: with its own revision and time, and with another.
    fn builds(&self, reference: &str, system: &str) -> Result<Builds, String>;
    /// Build `installables`, held by links starting at `link` while they are used. What
    /// Nix says while it builds is given to `said` as it says it.
    fn build(&self, installables: &[String], link: &Path, said: &mut dyn FnMut(Building)) -> Result<BuildLog, String>;
    /// Fetch what building `installables` would fetch from a source: each derivation Nix
    /// would build for them whose output is named by its content (a download), realised
    /// now. Their derivations. A build is then left with what computes; none when this Nix
    /// does not say.
    fn fetch_first(&self, _installables: &[String]) -> Result<Vec<String>, String> {
        Ok(vec![])
    }
    /// Which of `paths` the binary cache at `url` does not hold.
    fn cache_missing(&self, url: &str, paths: &[String], with: Option<&Acquired>) -> Result<Vec<String>, String>;
    /// Copy `paths` and their closures to the binary cache at `url`, signing what it writes
    /// with the secret key in `key`.
    fn push(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String>;
    /// Read `paths` back from the binary cache at `url`: every path of their closures is
    /// there, signed by one of `public_keys`.
    fn read_back(
        &self,
        url: &str,
        public_keys: &[String],
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<(), String>;
    /// Add the signature of the secret key in `key` to `paths` and their closures as the
    /// binary cache at `url` holds them: a path that was there before a push, from another
    /// writer, is not written again by it and so has not that signature.
    fn sign(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String>;
    /// The public key of the secret key in `secret`, as `name:base64`.
    fn public_key(&self, secret: &Path) -> Result<String, String>;
    /// Move `input` in the lock file of the flake in the folder `flake` to what its source
    /// names now, fetched now and not from what Nix remembers of it. The one place provable
    /// writes a lock file: for `provable take`, in a checkout of its own.
    fn update_input(&self, flake: &Path, input: &str) -> Result<(), String>;
    /// What the flake in the folder `flake` says moves with `input` when the input is taken
    /// (`provable.takes.<input>`).
    fn takes_with(&self, flake: &Path, input: &str) -> Result<TakesWith, String>;
    /// The newest registration in the store, and every path registered after `after`
    /// (none when `after` is none), as the store itself numbers them.
    fn registered(&self, _after: Option<u64>) -> Result<Registrations, String> {
        Err("this Nix does not say what its store registered".into())
    }
    /// Delete every path of the store that no root holds (`nix store gc`).
    fn collect_garbage(&self) -> Result<Garbage, String> {
        Err("this Nix does not collect garbage".into())
    }
    /// The authorities the flake at `reference` declares (`provable.authorities`).
    fn authorities(&self, _reference: &str) -> Result<BTreeMap<String, crate::authorities::Declared>, String> {
        Err("this Nix does not read declared authorities".into())
    }
}

/// What a garbage collection of the store did, as Nix said it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Garbage {
    /// The store paths it deleted, in the order it named them.
    pub deleted: Vec<String>,
    /// Its last line: how many paths it deleted and what that freed (`3 store paths
    /// deleted, 1.2 MiB freed`).
    pub said: String,
}

/// What `nix store gc` said, read: each `deleting '<path>'` line names a path it deleted
/// (not one under `<store>/trash`, nor the links folder's entries), and its last line says
/// the total.
pub fn garbage(store: &str, said: &str) -> Garbage {
    let prefix = format!("{store}/");
    let deleted = said
        .lines()
        .filter_map(|line| line.trim().strip_prefix("deleting '")?.strip_suffix('\''))
        .filter(|path| {
            path.strip_prefix(&prefix)
                .is_some_and(|name| !name.is_empty() && !name.contains('/') && !name.starts_with('.'))
        })
        .map(str::to_owned)
        .collect();
    let said = said
        .lines()
        .rev()
        .find(|line| line.contains("store paths deleted"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    Garbage { deleted, said }
}

/// A path Nix's store registered, as the store's database has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    /// Its row: the store numbers registrations in the order they are made.
    pub id: u64,
    pub path: String,
    pub nar_size: u64,
    /// Built on this machine (Nix's `ultimate`), not fetched or copied in.
    pub built_here: bool,
    /// The names of the keys whose signatures it carries (`cache.example-1` of
    /// `cache.example-1:<signature>`).
    pub signers: Vec<String>,
}

/// The store's newest registration, and the paths registered after the one asked about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Registrations {
    pub newest: u64,
    pub after: Vec<Registered>,
    /// How many paths the store holds, and their bytes, as of the same read: what a phase
    /// removed is what the store held before, and gained, and does not hold after.
    pub held: Held,
}

/// How many paths a store holds and their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Held {
    pub paths: u64,
    pub bytes: u64,
}

/// The version of Nix's store database whose layout [`registered_in`] reads: the number
/// in `<state>/db/schema`. Another is not read, and the step says so.
pub const STORE_SCHEMA: &str = "10";

/// What [`Registrations`] the store database under Nix's state folder `state` (usually
/// `/nix/var/nix`) holds. The database is Nix's, readable by any user and read here
/// without writing: one read, of a table its rows are added to in order. A store whose
/// daemon is writing is waited for, up to two seconds.
pub fn registered_in(state: &Path, after: Option<u64>) -> Result<Registrations, String> {
    let schema = state.join("db/schema");
    let version = std::fs::read_to_string(&schema).map_err(|e| format!("{}: {e}", schema.display()))?;
    if version.trim() != STORE_SCHEMA {
        return Err(format!(
            "{} says version {}, and only version {STORE_SCHEMA} is read",
            schema.display(),
            version.trim()
        ));
    }
    let file = state.join("db/db.sqlite");
    let failed = |e: rusqlite::Error| format!("{}: {e}", file.display());
    let mut db = rusqlite::Connection::open_with_flags(
        &file,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed)?;
    db.busy_timeout(std::time::Duration::from_secs(2)).map_err(failed)?;
    // One read, so the newest and the rows after agree.
    let read = db.transaction().map_err(failed)?;
    let newest: Option<i64> = read
        .query_row("SELECT max(id) FROM ValidPaths", [], |row| row.get(0))
        .map_err(failed)?;
    let newest = newest.unwrap_or(0) as u64;
    let held = read
        .query_row(
            "SELECT count(*), coalesce(sum(narSize), 0) FROM ValidPaths",
            [],
            |row| {
                Ok(Held {
                    paths: row.get::<_, i64>(0)? as u64,
                    bytes: row.get::<_, i64>(1)? as u64,
                })
            },
        )
        .map_err(failed)?;
    let mut found = vec![];
    if let Some(after) = after {
        let mut rows = read
            .prepare("SELECT id, path, narSize, ultimate, sigs FROM ValidPaths WHERE id > ?1 AND id <= ?2 ORDER BY id")
            .map_err(failed)?;
        let mapped = rows
            .query_map([after as i64, newest as i64], |row| {
                let sigs: Option<String> = row.get(4)?;
                Ok(Registered {
                    id: row.get::<_, i64>(0)? as u64,
                    path: row.get(1)?,
                    nar_size: row.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
                    built_here: row.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                    signers: sigs
                        .unwrap_or_default()
                        .split_whitespace()
                        .filter_map(|sig| sig.split_once(':').map(|(name, _)| name.to_owned()))
                        .collect(),
                })
            })
            .map_err(failed)?;
        for registered in mapped {
            found.push(registered.map_err(failed)?);
        }
    }
    Ok(Registrations {
        newest,
        after: found,
        held,
    })
}

/// What a phase added to the store, as a step record says it (`output.store`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Added {
    pub paths: usize,
    pub bytes: u64,
    /// By where each came from: `built_here`, the name of the first key that signed it, or
    /// `unsigned`.
    pub from: BTreeMap<String, Count>,
    /// The largest, at most [`ADDED_LARGEST`], largest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub largest: Vec<AddedPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Count {
    pub paths: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedPath {
    pub path: String,
    pub bytes: u64,
    pub from: String,
}

/// How many of the largest paths a phase added are named.
pub const ADDED_LARGEST: usize = 20;

impl Added {
    pub fn of(registered: &[Registered]) -> Added {
        let mut added = Added::default();
        let mut named = vec![];
        for path in registered {
            let from = match (path.built_here, path.signers.first()) {
                (true, _) => "built_here".to_owned(),
                (false, Some(signer)) => signer.clone(),
                (false, None) => "unsigned".to_owned(),
            };
            added.paths += 1;
            added.bytes += path.nar_size;
            let count = added.from.entry(from.clone()).or_default();
            count.paths += 1;
            count.bytes += path.nar_size;
            named.push(AddedPath {
                path: path.path.clone(),
                bytes: path.nar_size,
                from,
            });
        }
        named.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
        named.truncate(ADDED_LARGEST);
        added.largest = named;
        added
    }
}

/// Applied to a flake: what [`Outputs`] holds. A package is named with its derivation, which
/// is evaluated and not built; one that does not evaluate for a system (a package that
/// system does not have) is left out, so the channel does not give it.
const OUTPUTS: &str = r#"
flake:
let
  derived = package:
    let tried = builtins.tryEval (
      if (package.type or null) == "derivation"
      then builtins.unsafeDiscardStringContext package.drvPath
      else null);
    in if tried.success then tried.value else null;
  kept = builtins.mapAttrs (system: of:
    let all = builtins.mapAttrs (name: derived) of; in
    builtins.removeAttrs all (builtins.filter (name: all.${name} == null) (builtins.attrNames all)));
in {
  nar_hash = flake.sourceInfo.narHash;
  names = builtins.filter (name: name != "packages") (builtins.attrNames flake.outputs);
  packages = kept (flake.outputs.packages or { });
}
"#;

/// The `nix` command on the PATH.
pub struct NixCli;

/// Turns `provable.checks.<system>` into specs. Each command word and the inputs are
/// interpolated, so a path is copied to the store and a derivation becomes its output path;
/// their string context names what must be realised; the context is then dropped so the
/// result is plain JSON. A shell is taken by its paths alone, so nothing builds it.
const APPLY: &str = r#"
checks:
let
  wanted = words:
    let context = builtins.getContext (builtins.concatStringsSep " " words); in
    builtins.concatMap (path:
      let c = context.${path}; in
      if c ? allOutputs then [ "${path}^*" ]
      else if c ? outputs then [ "${path}^${builtins.concatStringsSep "," c.outputs}" ]
      else [ ]) (builtins.attrNames context);
  variables = declared: builtins.mapAttrs (_: value: "${value}") declared;
  plain = builtins.mapAttrs (_: builtins.unsafeDiscardStringContext);
in builtins.attrValues (builtins.mapAttrs (name: check:
  let
    command = map (word: "${word}") check.command;
    inputs = "${check.inputs}";
    env = variables (check.env or { });
  in {
    inherit name;
    realise = wanted (command ++ [ inputs ] ++ builtins.attrValues env);
    command = map builtins.unsafeDiscardStringContext command;
    inputs = builtins.unsafeDiscardStringContext inputs;
    env = plain env;
    members = builtins.mapAttrs (_: member:
      let own = variables (member.env or { }); in
      { env = plain own; realise = wanted (builtins.attrValues own); }) (check.members or { });
    shell = if check ? shell && check.shell != null then {
      path = builtins.unsafeDiscardStringContext check.shell.outPath;
      drv = builtins.unsafeDiscardStringContext check.shell.drvPath;
    } else null;
    cache = check.cache or [ ];
    timeout = check.timeout or null;
    cache_slot = check.cacheSlot or null;
    outputs = check.outputs or null;
    consumes = check.consumes or { };
    each = check.each or { };
    copies = check.copies or [ ];
    needs = check.needs or [ ];
    always = check.always or false;
    generates = check.generates or null;
    host = check.host or false;
    network = check.network or false;
    gpu = check.gpu or false;
    exclusive = if (check.exclusive or [ ]) == true then [ ] else check.exclusive or [ ];
    borrows = check.borrows or { };
    on = check.on or { };
    alone = (check.exclusive or [ ]) == true || (check.quiet or false);
    detached = check.detached or false;
    silent = check.silent or false;
    not_now = check.notNow or null;
    summary = check.summary or null;
    test_files = check.testFiles or [ ];
    select_tests = check.selectTests or null;
  }) checks)
"#;

/// Applied to a flake reference and a system: the binary cache and each build entry's
/// derivation and outputs. Run on the snapshot twice: given its own revision and time, and
/// given another.
const BUILDS: &str = r#"
ref: system:
let
  f = builtins.getFlake ref;
  plain = builtins.unsafeDiscardStringContext;
  entry = name: drv: {
    inherit name;
    drv = plain drv.drvPath;
    outputs = builtins.listToAttrs (map (o: { name = o; value = plain drv.${o}.outPath; })
      (drv.outputs or [ "out" ]));
  };
in {
  source = plain f.sourceInfo.outPath;
  revision = f.rev or null;
  dirty_revision = f.dirtyRev or null;
  binary_cache = f.provable.binaryCache or null;
  entries = builtins.attrValues (builtins.mapAttrs entry ((f.provable or { }).builds.${system} or { }));
}
"#;

/// The revision, count and time given to the second evaluation: no real commit has them.
const OTHER_REVISION: &str = "lastModified=1&rev=0000000000000000000000000000000000000001&revCount=1";

const SHELL_PATHS: &str = r#"
shell: {
  path = builtins.unsafeDiscardStringContext shell.outPath;
  drv = builtins.unsafeDiscardStringContext shell.drvPath;
}
"#;

/// The derivations `nix build --dry-run` says will be built: the lines under its "will be
/// built" heading, each a derivation's path, up to the next heading.
pub fn planned_builds(said: &str) -> Vec<String> {
    let mut listing = false;
    let mut planned = vec![];
    for line in said.lines() {
        let path = line.trim();
        if line.starts_with(char::is_whitespace) && path.starts_with('/') {
            if listing && path.ends_with(".drv") {
                planned.push(path.to_owned());
            }
            continue;
        }
        listing = path.contains("will be built");
    }
    planned
}

fn run(command: &mut Command) -> Result<String, String> {
    let shown = format!("{command:?}");
    let output = command.output().map_err(|e| format!("{shown}: {e}"))?;
    if output.status.success() {
        String::from_utf8(output.stdout).map_err(|e| format!("{shown}: {e}"))
    } else {
        Err(format!(
            "{shown} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// `text` as a Nix string literal. A JSON string is one, once `${` is escaped; control
/// characters, which JSON writes as `\u` escapes Nix does not read, are refused.
fn nix_string(text: &str) -> String {
    assert!(!text.chars().any(char::is_control), "{text:?} has a control character");
    serde_json::to_string(text).expect("a string").replace("${", "\\${")
}

/// `nix`, with no credentials but its own: what the caller's environment holds for an object
/// store does not reach it.
fn nix() -> Command {
    nix_with(None)
}

/// `nix`, with one authority's credentials and no others.
fn nix_with(acquired: Option<&Acquired>) -> Command {
    let mut command = Command::new("nix");
    command.args(["--extra-experimental-features", "nix-command flakes"]);
    provable_trust::deliver(&mut command, acquired);
    command
}

/// Whether what `nix path-info` said on failing means the store lacks a path it was asked
/// for. A folder answers `null` for such a path and succeeds; an object store fails with
/// this, which is also all it says when it refuses the key.
pub(crate) fn says_absent(error: &str) -> bool {
    error
        .lines()
        .any(|line| line.starts_with("error: path '") && line.trim_end().ends_with("' is not valid"))
}

/// `nix` for a call that asks a binary cache or pushes to it. The cache answers, each time:
/// Nix otherwise remembers on this machine which paths a remote cache holds or lacks, by the
/// cache's name, and would say a path is held that the cache has lost (or skip a push to a
/// cache that was emptied) without asking it. A folder's cache is never remembered.
fn nix_to_cache(acquired: Option<&Acquired>) -> Command {
    let mut command = nix_with(acquired);
    command.args(["--option", "narinfo-cache-positive-ttl", "0"]);
    command.args(["--option", "narinfo-cache-negative-ttl", "0"]);
    command
}

/// The flag that keeps Nix from writing or changing a flake's lock: provable never writes a
/// project's `flake.lock`, and a missing or incomplete one is an error, not locked by
/// whoever happened to run provable. Only this flag: with `--no-write-lock-file` as well,
/// Nix (2.35) locks the missing inputs in memory, fetching a branch's newest revision, and
/// only warns.
const LOCKED: [&str; 1] = ["--no-update-lock-file"];

/// What Nix says when a flake's lock is missing inputs or out of date.
const NEEDS_LOCK: &str = "requires lock file changes";

/// [`run`] on a command that evaluates `flake`, naming what to do when its lock is not
/// complete.
fn run_locked(command: &mut Command, flake: &str) -> Result<String, String> {
    run(command.args(LOCKED)).map_err(|error| {
        if error.contains(NEEDS_LOCK) {
            format!(
                "{flake}: its flake.lock is missing or does not lock every input, and provable does not \
                 write it; run `nix flake lock` and commit flake.lock ({error})"
            )
        } else {
            error
        }
    })
}

impl Nix for NixCli {
    fn registered(&self, after: Option<u64>) -> Result<Registrations, String> {
        // Where Nix keeps its state, as Nix itself is told it.
        let state = std::env::var_os("NIX_STATE_DIR").map_or_else(|| PathBuf::from("/nix/var/nix"), PathBuf::from);
        registered_in(&state, after)
    }

    fn takes_with(&self, flake: &Path, input: &str) -> Result<TakesWith, String> {
        let reference = self.resolve(flake)?.reference;
        let expression = format!(
            "(((builtins.getFlake {}).provable or {{ }}).takes or {{ }}).{} or {{ }}",
            nix_string(&reference),
            nix_string(input)
        );
        let json = run_locked(
            nix().args([
                "eval",
                "--json",
                "--impure",
                "--option",
                "flake-registry",
                "",
                "--expr",
                &format!(
                    "let takes = {expression}; in {{ also = takes.also or [ ]; crates = takes.crates or false; }}"
                ),
            ]),
            &flake.display().to_string(),
        )?;
        serde_json::from_str(&json).map_err(|e| {
            format!(
                "provable.takes.{input} of {} is not `also`, a list of words, and `crates`, true or false: {e}",
                flake.display()
            )
        })
    }

    fn update_input(&self, flake: &Path, input: &str) -> Result<(), String> {
        run(nix()
            .args(["flake", "update", "--refresh", input, "--flake"])
            .arg(flake))
        .map(drop)
    }

    fn store(&self) -> &str {
        "/nix/store"
    }

    fn system(&self) -> Result<String, String> {
        // A process runs on one system: asked of Nix once.
        static SYSTEM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if let Some(system) = SYSTEM.get() {
            return Ok(system.clone());
        }
        let system = run(nix().args(["eval", "--raw", "--impure", "--expr", "builtins.currentSystem"]))?
            .trim()
            .to_owned();
        Ok(SYSTEM.get_or_init(|| system).clone())
    }

    fn checks(&self, flake: &Path, system: &str) -> Result<Vec<Spec>, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        // A tree with nothing changed is its commit: evaluated as that, which is the
        // evaluation a gate of the commit makes, so one process makes it once
        // ([`Nix::checks_at`]).
        if let Ok(Resolved {
            reference,
            head: Some(head),
            dirty: false,
        }) = self.resolve(&flake)
        {
            return self.checks_at(&at_commit(&reference, &head), system);
        }
        let attribute = format!("{}#provable.checks.{system}", flake.display());
        let json = run_locked(
            nix().args(["eval", "--json", &attribute, "--apply", APPLY]),
            &flake.display().to_string(),
        )?;
        let mut specs: Vec<Spec> =
            serde_json::from_str(&json).map_err(|e| format!("the checks {attribute} evaluated to: {e}"))?;
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(specs)
    }

    fn realise(&self, installables: &[String]) -> Result<(), String> {
        if installables.is_empty() {
            return Ok(());
        }
        run(nix().args(["build", "--no-link"]).args(installables)).map(|_| ())
    }

    fn shell(&self, flake: &Path, attribute: &str) -> Result<ShellRef, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        let installable = format!("{}#{attribute}", flake.display());
        let json = run_locked(
            nix().args(["eval", "--json", &installable, "--apply", SHELL_PATHS]),
            &flake.display().to_string(),
        )?;
        serde_json::from_str(&json).map_err(|e| format!("the shell {installable} evaluated to: {e}"))
    }

    fn dev_env(&self, shell: &ShellRef, profile: Option<&Path>) -> Result<String, String> {
        let mut command = nix();
        command.args(["print-dev-env", "--json"]);
        if let Some(profile) = profile {
            command.arg("--profile").arg(profile);
        }
        run(command.arg(format!("{}^*", shell.drv)))
    }

    fn add_root(&self, link: &Path, paths: &[String]) -> Result<(), String> {
        run(nix().args(["build", "--out-link"]).arg(link).args(paths)).map(|_| ())
    }

    fn add_to_store(&self, name: &str, folder: &Path) -> Result<String, String> {
        let path = run(nix().args(["store", "add", "--name", name]).arg(folder))?;
        Ok(path.trim().to_owned())
    }

    fn delete(&self, path: &str) -> Result<bool, String> {
        match run(nix().args(["store", "delete", path])) {
            Ok(_) => Ok(true),
            Err(error) if error.contains("Cannot delete path") => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn nar_hash(&self, path: &str) -> Result<String, String> {
        Ok(run(nix().args(["hash", "path", "--sri", path]))?.trim().to_owned())
    }

    fn nar_hashes(
        &self,
        url: Option<&str>,
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<BTreeMap<String, String>, String> {
        if paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut command = match url {
            Some(_) => nix_to_cache(with),
            None => nix(),
        };
        command.args([
            "path-info",
            "--json",
            "--json-format",
            "1",
            "--option",
            "substitute",
            "false",
        ]);
        if let Some(url) = url {
            command.args(["--store", url]);
        }
        let json = run(command.args(paths))?;
        let found: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(&json).map_err(|e| format!("path-info: {e}"))?;
        Ok(found
            .into_iter()
            .filter_map(|(path, info)| Some((path, info.get("narHash")?.as_str()?.to_owned())))
            .collect())
    }

    fn collect_garbage(&self) -> Result<Garbage, String> {
        let mut command = nix();
        command.args(["store", "gc"]).stdin(std::process::Stdio::null());
        let shown = format!("{command:?}");
        let output = command.output().map_err(|e| format!("{shown}: {e}"))?;
        // What it deleted is said on standard error, line by line, and the total last.
        let said = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        match output.status.success() {
            true => Ok(garbage(self.store(), &said)),
            false => Err(format!("{shown} exited with {}: {}", output.status, said.trim())),
        }
    }

    fn homes(&self, reference: &str) -> Result<Sessions, String> {
        // By getFlake, as for targets: `<flake>#provable` would find a package named provable.
        let expression = format!(
            "let declared = (builtins.getFlake {}).provable or {{ }}; in {{ homes = declared.homes or [ ]; underHome = declared.underHome or {{ }}; requireConfined = declared.requireConfined or false; recheckAfter = declared.recheckAfter or false; }}",
            nix_string(reference)
        );
        let json = run_locked(
            nix().args([
                "eval",
                "--json",
                "--impure",
                "--option",
                "flake-registry",
                "",
                "--expr",
                &expression,
            ]),
            reference,
        )?;
        serde_json::from_str(&json).map_err(|e| format!("the homes of {reference} evaluated to: {e}"))
    }

    fn resolve(&self, flake: &Path) -> Result<Resolved, String> {
        let flake = flake.canonicalize().map_err(|e| format!("{}: {e}", flake.display()))?;
        // The reference Nix resolves the directory to: git+file, with `dir` for a flake in a
        // subfolder, so only tracked files are read and the revision is known.
        let metadata = run_locked(
            nix().args(["flake", "metadata", "--json"]).arg(&flake),
            &flake.display().to_string(),
        )?;
        let metadata: serde_json::Value =
            serde_json::from_str(&metadata).map_err(|e| format!("the metadata of {}: {e}", flake.display()))?;
        let reference = metadata["resolvedUrl"]
            .as_str()
            .ok_or(format!("the metadata of {} has no resolvedUrl", flake.display()))?
            .to_owned();
        // Nix gives `revision` for a clean tree and `dirtyRevision` (`<commit>-dirty`) otherwise.
        let clean = metadata["revision"].as_str().map(str::to_owned);
        let dirty = clean.is_none() && metadata["dirtyRevision"].is_string();
        let head = clean.or_else(|| {
            metadata["dirtyRevision"]
                .as_str()
                .map(|r| r.trim_end_matches("-dirty").to_owned())
        });
        Ok(Resolved { reference, head, dirty })
    }

    fn checks_at(&self, reference: &str, system: &str) -> Result<Vec<Spec>, String> {
        // A reference pinned to a commit names one tree, and its checks are a function of
        // that tree and the system: within one process they are evaluated once. An `admit`
        // asks for them for its checks, for each gate and for red, and each evaluation of a
        // flake costs seconds. Not kept beyond the process: an evaluation also copies the
        // flake's sources into the store and writes its derivations, which a later process
        // cannot assume are still there. An error is not kept.
        static EVALUATED: std::sync::Mutex<BTreeMap<(String, String), Vec<Spec>>> =
            std::sync::Mutex::new(BTreeMap::new());
        let pinned = reference.contains("?rev=") || reference.contains("&rev=");
        let key = (reference.to_owned(), system.to_owned());
        if pinned
            && let Some(specs) = EVALUATED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&key)
        {
            return Ok(specs.clone());
        }
        let attribute = format!("{reference}#provable.checks.{system}");
        let json = run_locked(
            nix()
                .args(["eval", "--json", "--option", "flake-registry", ""])
                .args([&attribute, "--apply", APPLY]),
            reference,
        )?;
        let mut specs: Vec<Spec> =
            serde_json::from_str(&json).map_err(|e| format!("the checks {attribute} evaluated to: {e}"))?;
        specs.sort_by(|a, b| a.name.cmp(&b.name));
        if pinned {
            EVALUATED
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, specs.clone());
        }
        Ok(specs)
    }

    fn authorities(&self, reference: &str) -> Result<BTreeMap<String, crate::authorities::Declared>, String> {
        let expression = format!(
            "((builtins.getFlake {}).provable or {{ }}).authorities or {{ }}",
            nix_string(reference)
        );
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        serde_json::from_str(&json).map_err(|e| format!("the authorities of {reference} evaluated to: {e}"))
    }

    fn targets(&self, reference: &str) -> Result<BTreeMap<String, Target>, String> {
        // The attribute itself, by getFlake: `<flake>#provable` would find a package named
        // provable first. Each target is given the project's name, which the flake says once.
        let expression = format!(
            "let provable = (builtins.getFlake {}).provable or {{ }}; in \
             builtins.mapAttrs (_: target: target // {{ project = provable.project or null; }}) (provable.targets or {{ }})",
            nix_string(reference)
        );
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        let targets: BTreeMap<String, Target> =
            serde_json::from_str(&json).map_err(|e| format!("the targets of {reference} evaluated to: {e}"))?;
        match targets
            .values()
            .find_map(|target| crate::project::misnamed(target.project.as_deref()?))
        {
            Some(why) => Err(format!("{reference}: {why}")),
            None => Ok(targets),
        }
    }

    fn outputs_at(&self, reference: &str) -> Result<Outputs, String> {
        let expression = format!("({OUTPUTS}) (builtins.getFlake {})", nix_string(reference));
        let json = run(nix().args([
            "eval",
            "--json",
            "--impure",
            "--option",
            "flake-registry",
            "",
            "--expr",
            &expression,
        ]))?;
        serde_json::from_str(&json).map_err(|e| format!("the outputs of {reference} evaluated to: {e}"))
    }

    fn builds(&self, reference: &str, system: &str) -> Result<Builds, String> {
        // The snapshot: the source copied to the store once, with its revision. Nix may read
        // a Git source in place without copying it, and both evaluations read this copy.
        let prefetched = run(nix()
            .args(["flake", "prefetch", "--json", "--option", "flake-registry", ""])
            .arg(reference))?;
        let prefetched: serde_json::Value =
            serde_json::from_str(&prefetched).map_err(|e| format!("prefetching {reference}: {e}"))?;
        let source = prefetched["storePath"]
            .as_str()
            .ok_or(format!("prefetching {reference} gave no storePath"))?
            .to_owned();
        let locked = &prefetched["locked"];
        let text = |field: &str| locked[field].as_str().map(str::to_owned);
        let dir = reference
            .split_once('?')
            .and_then(|(_, query)| query.split('&').find_map(|p| p.strip_prefix("dir=")))
            .map(|dir| format!("dir={dir}"));
        // The snapshot as the source's own revision and time describe it.
        let own: Vec<String> = dir
            .iter()
            .cloned()
            .chain(locked["lastModified"].as_u64().map(|t| format!("lastModified={t}")))
            .chain(text("rev").map(|r| format!("rev={r}")))
            .chain(locked["revCount"].as_u64().map(|n| format!("revCount={n}")))
            .collect();
        let other: Vec<String> = dir.into_iter().chain([OTHER_REVISION.to_owned()]).collect();
        let evaluate = |query: &[String]| -> Result<Builds, String> {
            let reference = format!("path:{source}?{}", query.join("&"));
            let expression = format!("({BUILDS}) {} {}", nix_string(&reference), nix_string(system));
            let json = run(nix().args(["eval", "--json", "--impure", "--expr", &expression]))?;
            serde_json::from_str(&json).map_err(|e| format!("the builds of {reference} evaluated to: {e}"))
        };
        let mut builds = evaluate(&own)?;
        builds.source = source.clone();
        builds.revision = text("rev");
        builds.dirty_revision = text("dirtyRev");
        // A separate process: within one, Nix gives the second flake the first one's
        // revision information.
        let other = evaluate(&other)?;
        for entry in &mut builds.entries {
            entry.drv_without_revision = other
                .entries
                .iter()
                .find(|e| e.name == entry.name)
                .map(|e| e.drv.clone())
                .unwrap_or_default();
        }
        Ok(builds)
    }

    fn fetch_first(&self, installables: &[String]) -> Result<Vec<String>, String> {
        // What Nix would build, as it says before it builds anything.
        let mut planned = nix();
        planned.args(["build", "--dry-run"]).args(installables);
        let shown = format!("{planned:?}");
        let output = planned
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{shown}: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{shown} exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let to_build = planned_builds(&String::from_utf8_lossy(&output.stderr));
        if to_build.is_empty() {
            return Ok(vec![]);
        }
        // Of those, the ones whose output is named by its content: Nix says an output's
        // `hash` for exactly those.
        let shown = run(nix().args(["derivation", "show"]).args(&to_build))?;
        let shown: serde_json::Value = serde_json::from_str(&shown).map_err(|e| format!("nix derivation show: {e}"))?;
        let derivations = shown.get("derivations").unwrap_or(&shown);
        let fetches: Vec<String> = to_build
            .into_iter()
            .filter(|drv| {
                let name = drv.rsplit('/').next().unwrap_or(drv);
                derivations
                    .as_object()
                    .into_iter()
                    .flatten()
                    .find(|(key, _)| key.as_str() == drv || key.as_str() == name)
                    .and_then(|(_, derivation)| derivation["outputs"].as_object())
                    .is_some_and(|outputs| outputs.values().any(|output| output.get("hash").is_some()))
            })
            .collect();
        if fetches.is_empty() {
            return Ok(vec![]);
        }
        let outputs: Vec<String> = fetches.iter().map(|drv| format!("{drv}^*")).collect();
        run(nix().args(["build", "--no-link"]).args(&outputs))?;
        Ok(fetches)
    }

    fn build(&self, installables: &[String], link: &Path, said: &mut dyn FnMut(Building)) -> Result<BuildLog, String> {
        use std::io::BufRead as _;
        let mut command = nix();
        command
            .args(["build", "--log-format", "internal-json", "--out-link"])
            .arg(link)
            .args(installables)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let shown = format!("{command:?}");
        let mut child = command.spawn().map_err(|e| format!("{shown}: {e}"))?;
        // Read as it is said, so that what is built and what a builder prints are known
        // while the build runs, not when it ends.
        let (mut log, mut messages) = (BuildLog::default(), vec![]);
        let mut lines = std::io::BufReader::new(child.stderr.take().expect("standard error is piped"));
        let mut line = vec![];
        while lines.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
            let (told, message) = build_line(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
            match &told {
                Some(Building::Built(built)) => log.built.push(built.clone()),
                Some(Building::Substituted(substituted)) => log.substituted.push(substituted.clone()),
                Some(Building::Line(_)) | None => {}
            }
            if let Some(told) = told {
                said(told);
            }
            messages.extend(message);
            line.clear();
        }
        let status = child.wait().map_err(|e| format!("{shown}: {e}"))?;
        if status.success() {
            Ok(log)
        } else {
            Err(format!("{shown} exited with {status}: {}", messages.join("\n")))
        }
    }

    fn cache_missing(&self, url: &str, paths: &[String], with: Option<&Acquired>) -> Result<Vec<String>, String> {
        if paths.is_empty() {
            return Ok(vec![]);
        }
        // Substitution off: asking the cache must never fetch from another.
        let ask = |paths: &[String]| {
            run(nix_to_cache(with)
                .args([
                    "path-info",
                    "--json",
                    "--json-format",
                    "1",
                    "--option",
                    "substitute",
                    "false",
                ])
                .args(["--store", url])
                .args(paths))
        };
        let lacking = |json: &str| -> Result<Vec<String>, String> {
            let found: BTreeMap<String, serde_json::Value> =
                serde_json::from_str(json).map_err(|e| format!("{url}: path-info: {e}"))?;
            Ok(paths
                .iter()
                .filter(|p| found.get(*p).is_none_or(|v| v.is_null()))
                .cloned()
                .collect())
        };
        match ask(paths) {
            Ok(json) => lacking(&json),
            // Some stores answer for a path they lack by failing the whole question: each
            // path is then asked alone, and one that fails that way is lacking.
            Err(error) if says_absent(&error) => {
                let mut missing = vec![];
                for path in paths {
                    match ask(std::slice::from_ref(path)) {
                        Ok(json) => {
                            let found: BTreeMap<String, serde_json::Value> =
                                serde_json::from_str(&json).map_err(|e| format!("{url}: path-info: {e}"))?;
                            if found.get(path).is_none_or(|v| v.is_null()) {
                                missing.push(path.clone());
                            }
                        }
                        Err(error) if says_absent(&error) => missing.push(path.clone()),
                        Err(error) => return Err(error),
                    }
                }
                Ok(missing)
            }
            Err(error) => Err(error),
        }
    }

    fn push(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String> {
        let key = key.canonicalize().map_err(|e| format!("{}: {e}", key.display()))?;
        let separator = if url.contains('?') { '&' } else { '?' };
        let to = format!("{url}{separator}secret-key={}", key.display());
        run(nix_to_cache(with).args(["copy", "--to", &to]).args(paths)).map(|_| ())
    }

    fn sign(&self, url: &str, key: &Path, paths: &[String], with: Option<&Acquired>) -> Result<(), String> {
        run(nix_to_cache(with)
            .args(["store", "sign", "--recursive", "--store", url, "--key-file"])
            .arg(key)
            .args(paths))
        .map(|_| ())
    }

    fn public_key(&self, secret: &Path) -> Result<String, String> {
        let file = std::fs::File::open(secret).map_err(|e| format!("{}: {e}", secret.display()))?;
        let public = run(nix().args(["key", "convert-secret-to-public"]).stdin(file))?;
        Ok(public.trim().to_owned())
    }

    fn read_back(
        &self,
        url: &str,
        public_keys: &[String],
        paths: &[String],
        with: Option<&Acquired>,
    ) -> Result<(), String> {
        run(nix_to_cache(with)
            .args(["store", "verify", "--recursive", "--no-contents", "--sigs-needed", "1"])
            .args(["--option", "substitute", "false", "--store", url])
            .args(["--trusted-public-keys", &public_keys.join(" ")])
            .args(paths))
        .map(|_| ())
    }
}
