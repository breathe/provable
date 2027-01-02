//! What a flake declares under `provable`, as its evaluation gives it: its checks, its
//! targets, what a session has, and what moves with an input.

use crate::ClaimsRequired;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    /// Seconds the command may run before all it started is stopped.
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
    /// check it names (`"compile"` or `"compile/folder"`). The check is then one step for
    /// each item directly inside that folder (or at the top of those outputs).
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
    /// Whether its pass is reused. One that reads something its key does not hold says no
    /// (`reuse = false`), and `provable prove` then runs it every time.
    pub reuse: bool,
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
    /// (`exclusive = true`). Not part of its key: it says what runs beside it, not what it
    /// reads.
    #[serde(default)]
    pub alone: bool,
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

/// The name each machine has, in its routes, for its own signing key: it signs what the
/// machine says of any project it gates or proves for.
pub const SIGNER: &str = "this-machine";
/// The same for its post-quantum key, which co-signs, and signs the passes it shares.
pub const COSIGNER: &str = "this-machine-pq";

/// What a target requires, by system: `provable.targets.<name>`. An attribute that is none of
/// these is refused: a target that asks for what this provable does not know would
/// otherwise be admitted without it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// The name of the project it is a target of: the flake's `provable.project`, said once
    /// for all its targets. What is signed of the target names it, and what follows the
    /// project names it too and refuses another's (docs/design.md, A machine signs as
    /// itself). `None`: the flake declares none, and what is signed names none.
    #[serde(default)]
    pub project: Option<String>,
    /// The systems the target covers. Each check declared for one of them is required, but
    /// one that runs only when named or at an interval (`on`), and one `except` leaves out.
    #[serde(default)]
    pub systems: Vec<String>,
    /// The checks left out, by system and name, each with the reason: a check that is not
    /// required anyway is refused here.
    #[serde(default)]
    pub except: BTreeMap<String, BTreeMap<String, String>>,
    /// The names of the checks that must have passed, by system: what `systems` and `except`
    /// come to where the flake is evaluated. No flake declares them itself.
    #[serde(default)]
    pub checks: BTreeMap<String, Vec<String>>,
    /// Build entries the binary cache must hold, by system.
    #[serde(default)]
    pub builds: BTreeMap<String, Vec<String>>,
    /// The Git remote, by name or URL, that the target's refs are pushed to: its channel,
    /// what its gate asks other machines for, and the branch an admitted commit lands on.
    #[serde(default)]
    pub remote: Option<String>,
    /// The branch of `remote` an admitted commit is pushed to, in one push with the channel.
    #[serde(default)]
    pub land: Option<String>,
    /// What the target publishes of a commit it admits.
    #[serde(default)]
    pub channel: Option<Channel>,
    /// The post-quantum public keys (`mldsa65 …`) whose shared passes a gate takes for a
    /// check it has no pass of its own for: the machines that may say a check passed. With
    /// any, a gate shares its own, signed by its machine's post-quantum key.
    #[serde(default, rename = "passKeys")]
    pub pass_keys: Vec<String>,
    /// How many seconds a gate waits for what a machine of another system must make, when
    /// it is not told on its command line.
    #[serde(default)]
    pub wait: Option<u64>,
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
    /// replaced endorsed by one the parent's lock trusted (`judge_authorities`).
    #[serde(default, rename = "requireEndorsed")]
    pub require_endorsed: bool,
}

impl Target {
    /// Of the `targets` a flake declares, the one `name` names.
    pub fn named(mut targets: BTreeMap<String, Target>, name: &str) -> Result<Target, String> {
        targets.remove(name).ok_or_else(|| {
            let known: Vec<_> = targets.keys().collect();
            format!("no target named {name:?}; the flake declares {known:?}")
        })
    }

    /// The checks `before`, an earlier admission of the target, was of and the target does
    /// not require any more, each as `<system>/<check>`. A family is one check, whichever
    /// members it had.
    pub fn no_longer(&self, before: &[crate::Requirement]) -> Vec<String> {
        let family = |name: &str| name.split('.').next().unwrap_or(name).to_owned();
        let still: std::collections::BTreeSet<String> = self
            .checks
            .iter()
            .flat_map(|(system, checks)| checks.iter().map(move |check| format!("{system}/{}", family(check))))
            .collect();
        let then: std::collections::BTreeSet<String> = before
            .iter()
            .filter(|requirement| requirement.kind == "check")
            .map(|requirement| format!("{}/{}", requirement.system, family(&requirement.name)))
            .collect();
        then.difference(&still).cloned().collect()
    }

    /// The channel the target publishes: one that offers something or gives the commit's
    /// source. One that names only keys publishes nothing: they sign what the gate asks
    /// other machines for.
    pub fn publishes(&self) -> Option<&Channel> {
        self.channel
            .as_ref()
            .filter(|channel| channel.source.is_some() || channel.offers.values().any(|offers| !offers.is_empty()))
    }

    /// The keys whatever the target says on a ref is signed by: its channel's.
    pub fn keys(&self) -> &[String] {
        self.channel.as_ref().map_or(&[], |channel| &channel.keys)
    }

    /// The authority that signs what the target says on a ref: none where its channel names
    /// no key that signs a commit, and anyone may then have written it.
    pub fn signer(&self) -> Option<&'static str> {
        self.keys().iter().any(|key| !cosigns(key)).then_some(SIGNER)
    }

    /// The authority that co-signs it, where the channel names a post-quantum key.
    pub fn cosigner(&self) -> Option<&'static str> {
        self.keys().iter().any(|key| cosigns(key)).then_some(COSIGNER)
    }

    /// The authority that signs the passes a gate shares, where the target takes any.
    pub fn pass_signer(&self) -> Option<&'static str> {
        (!self.pass_keys.is_empty()).then_some(COSIGNER)
    }

    /// Where an admitted commit lands: the branch of a remote it is pushed to.
    pub fn lands(&self) -> Option<Land> {
        let (remote, branch) = (self.remote.clone()?, self.land.clone()?);
        Some(Land { remote, branch })
    }
}

/// Whether a public key, as a flake writes it, is one that co-signs.
fn cosigns(key: &str) -> bool {
    key.starts_with("mldsa65 ")
}

/// What a target's channel is: `provable.targets.<name>.channel`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// What it offers, by system: each offer's name and what it is.
    #[serde(default)]
    pub offers: BTreeMap<String, BTreeMap<String, Offered>>,
    /// The public keys its commits are signed by: with any, the gate signs with one of them
    /// or does not publish.
    #[serde(default)]
    pub keys: Vec<String>,
    /// With it, the channel also gives the commit's own flake outputs, read from its source.
    #[serde(default)]
    pub source: Option<ChannelSource>,
}

/// A branch of a Git remote that an admitted commit is pushed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Land {
    /// A Git remote of the gating checkout, by name or URL.
    pub remote: String,
    pub branch: String,
}

/// `provable.targets.<name>.on`: the target judges each commit that lands on a branch.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OnBranch {
    /// The branch, as a machine that runs what is due finds it on the remote it is told.
    pub branch: String,
}

/// `provable.targets.<name>.channel.source`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSource {
    /// A store path holding everything the flake's outputs other than its packages are made
    /// of; without it, the whole source.
    #[serde(default)]
    pub code: Option<String>,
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
    #[serde(default, rename = "thenRecheck")]
    pub then_recheck: bool,
}

/// What a channel's offer is declared as: `"<check>"`, the outputs of a check, or
/// `{ build = "<entry>"; }`, the output `out` of a build entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Offered {
    Check(String),
    Build { build: String },
}

/// Why a project is not at the version of something that provable gives every project
/// (`provable.differs.<what>`), and which it uses.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Differs {
    pub version: String,
    pub why: String,
}

/// What a flake says moves with an input when it is taken (`provable.takes.<input>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakesWith {
    /// The command that moves what else names the input's commit: empty when there is none.
    #[serde(default)]
    pub also: Vec<String>,
    /// Whether crates come from the input's repository, and move with it when they changed
    /// (`crates.rs`).
    #[serde(default)]
    pub crates: bool,
}

/// What a flake declares of its binary cache: `provable.binaryCache`. Either part may be
/// left to the run: a project may declare only who signs, and each machine name its cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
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
