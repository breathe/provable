//! What was typed, read into a [`Request`] and carried out by the command (main.rs).
//! [`USAGE`] lists every command and its options, and each command's options are taken in one
//! function here; what they do and how the command exits is its help (help.rs).

use crate::admit::AdmitOptions;
use crate::binary_cache::CacheOverride;
use crate::build::BuildOptions;
use crate::cache::{CacheConfig, DEFAULT_SLOT_LIMIT};
use crate::check::Options;
use crate::deploy::{self, Deployment, RunOptions as DeployRunOptions, WaitOptions};
use crate::gate::GateOptions;
use crate::given::Given;
use crate::hook::Format;
use crate::machine::told;
use crate::run::RunOptions;
use crate::subject::Of;
use provable_observation::observer::Asked;
use provable_steps::machine_state;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The variable naming this machine's binary cache.
const BINARY_CACHE_VARIABLE: &str = "PROVABLE_BINARY_CACHE";
/// The variable naming the machines this one tells to look when its gate asks for a build
/// or moves a channel: `host:port`, comma-separated.
const HINTS_VARIABLE: &str = "PROVABLE_HINTS";

pub const USAGE: &str = "usage, what a person types:
       provable prove [CHECK ...]            prove here what a change made due
       provable admit TARGET                 take a commit through every stage, or say what it waits on
       provable take INPUT TARGET            move the lock file to what an input's channel admitted, through this gate
       provable gate                         one turn of this repository's gate: take, prove what is due, admit what its branch brings
       provable status [DIR ...]            where each repository and this machine stand
       provable converge                     what keeps every repository and deployment from the newest admitted commits
       provable show change [COMMIT]         where one change stands, stage by stage, and what holds it
       provable ask TARGET [CHECK ...]       ask other machines for evidence of a commit, and go on
       provable show due TARGET              what a commit still lacks, what of it is asked for, and since when it is put off
       provable show taken|costs|keys|signal|evidence|attempt ...   what the records say, one view at a time
       provable shell [-- COMMAND ...]       the project's own environment
       provable guide docs                   how a repository's documents are kept
every command and its options; most are run by the jobs a machine keeps, and seldom typed:
       provable prove [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--recheck] [--then-recheck] [--observe | --observer PROGRAM] [--jobs N] [--target TARGET | --given VARIABLE=FOLDER ...] [CHECK ...]
       provable prove --due [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--jobs N]
       provable prove --recheck --budget SECONDS [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--observe | --observer PROGRAM] [--brief]
       provable run [--flake DIR] [--state DIR] [--cache DIR] CHECK [-- COMMAND ...]
       provable update [--flake DIR] [--state DIR] [--cache DIR] [CHECK ...]
       provable shell-env [--flake DIR] [--cache DIR] [--format FORMAT] [--within DIR ... | --last] [--deferred] [SHELL]
       provable shell-hook bash|fish|zsh [--cache DIR] DIR ...
       provable shell [--flake DIR] [--cache DIR] [--last] [SHELL] [-- COMMAND ...]
       provable prove --builds [--flake DIR] [--state DIR] [--staged | --rev REV] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [ENTRY ...]
       provable admit --only-judge [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--rev COMMIT] [--no-channel] [--taking | --waits WHY] [--request COMMIT] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] TARGET
       provable take [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--branch BRANCH] [--remote REMOTE] [--channel TARGET] --project PROJECT [--signed-by KEY ...] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] [--jobs N] INPUT TARGET
       provable gate [--flake DIR] [--remote REMOTE] [--branch BRANCH] [--target TARGET] [--wait SECONDS] [--input INPUT --project PROJECT [--channel TARGET] [--signed-by KEY ...]] ...
       provable ask [--withdraw] [--flake DIR] [--rev COMMIT] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--hint HOST:PORT ...] TARGET [CHECK ...]
       provable show due [--flake DIR] [--state DIR] [--rev COMMIT] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] TARGET
       provable show taken [--json] INPUT [DIR ...]
       provable status [--json] [--cache DIR] [DIR ...]
       provable guide docs
       provable show costs [--state DIR] [--runs N] [--json] [CHECK]
       provable show keys [--state DIR] [--runs N] [--json]
       provable converge [--machine HOST ...] [--hint HOST:PORT ...] [--wait SECONDS] [--cache DIR] [--json]
       provable show change [--flake DIR] [--state DIR] [--cache DIR] [--target TARGET] [--machine HOST ...] [--taker REPOSITORY ...] [--signed-by KEY ...] [--wait SECONDS] [--json] [COMMIT]
       provable show board [--flake DIR] [--state DIR] [--cache DIR] [--target TARGET] [--changes N] [--machine HOST ...] [--taker REPOSITORY ...] [--signed-by KEY ...] [--json]
       provable machine gc [--cache DIR] [--binary-cache URL --cache-authority NAME [--routes FILE]]
       provable root serve --config FILE --state DIR [--socket PATH]
       provable root ask [--socket PATH] [--as WHO] -- COMMAND ...
       provable root pending|declared|show ID|status ID|submit [--socket PATH]
       provable root approve HOST ID|grant HOST SCOPE [--for SECONDS] [--holder WHO]|revoke HOST|pending HOST [--authority NAME] [--routes FILE]
       provable admit [--flake DIR] [--state DIR] [--cache DIR] [--rev REV] [--attempt NAME] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] [--jobs N] [--then-recheck] TARGET
       provable show evidence [--flake DIR] [--state DIR] [--rev COMMIT] [--shared] [--lean FILE] [--json] TARGET
       provable show attempt [--flake DIR] [--state DIR] [--json] TARGET [NAME]
       provable sample [--machine HOST] [--flake DIR] [--state DIR] [--deployment NAME] [--run RUN] [--kind KIND] [--after N] [--lines N] [--wait SECONDS] CHECK
       provable sample --report [--machine HOST] [--flake DIR] [--state DIR] [--deployment NAME] [--run RUN] CHECK
       provable show signal [--flake DIR] [--state DIR] [--runs N] [--json]
       provable admit --due [--remote REMOTE] [--branch BRANCH] [the options of admit]
       provable deploy want NAME [--repository DIR] --target TARGET --commit COMMIT --path PATH --command PROGRAM [--verify PROGRAM [--verify-detached]] [--verified-authority NAME] [--routes FILE] [--verified-remote REMOTE] [--approved-by KEY ...] [--approve-authority NAME] [--service NAME] [--from STORE] [--cache-authority NAME] [--log FILE] [--timeout SECONDS] [--retry-interval SECONDS]
       provable deploy want NAME --channel URL --project PROJECT --target TARGET --offer OFFER --system SYSTEM [--signed-by KEY ...] --command PROGRAM [the rest as above, but --commit and --path]
       provable deploy run NAME [--force] [--agent]
       provable deploy approve NAME --id ID [--for SECONDS] [--authority NAME] [--routes FILE]
       provable deploy bless NAME --scope SCOPE [--for SECONDS] [--authority NAME] [--routes FILE]
       provable deploy confirm NAME --id ID [--by WHO]
       provable deploy revoke NAME [--by WHO]
       provable deploy undo NAME [--by WHO]
       provable deploy verify NAME [--agent]
       provable deploy status NAME
       provable deploy wait NAME [--commit COMMIT] [--verified] [--timeout SECONDS]
       provable authority seal [--helper PROGRAM] --out FILE
       provable authority make-key [--helper PROGRAM] [--algorithm NAME [--presence]] --out FILE
       provable authority with NAME [--routes FILE] -- COMMAND ...
       provable authority git NAME [--routes FILE] -- COMMAND ...
       provable authority audit [--routes FILE] [--flake DIR] [--state DIR] [--check]
       provable authority jwk NAME [--routes FILE]
       provable authority sync --machine NAME [--keys-only] [--flake DIR] [--routes FILE]
       provable authority endorse NAME --by AUTHORITY [--flake DIR] [--routes FILE]
       provable machine command stop --run DIR --check NAME [--job LABEL]
       provable machine hint send HOST:PORT ...
       provable machine hint drain
       provable machine answer NAME --url URL --project PROJECT --target TARGET [--signed-by KEY ...] [--capacity COUNT] [--interval SECONDS] [--state DIR] [--turns DIR]
       provable machine turn NAME [--asked] [--holds NAME ...] [--capacity COUNT] [--interval SECONDS] [--turns DIR] -- COMMAND ...
       provable mark new [--marks DIR] [--planted WORDS]
       provable mark plant [--marks DIR] [--planted WORDS] FILE
       provable mark list [--marks DIR]
       provable mark scan [--marks DIR] FILE ...
       provable machine service restart launchd LABEL --plist FILE [--installed FILE] [--domain DOMAIN] [--running] [--settle SECONDS] [--if-running] [--program PATH] [--within SECONDS] [--holding] [-- COMMAND ...]
       provable machine service remove launchd LABEL [--installed FILE] [--domain DOMAIN] [--within SECONDS] [--holding]
       provable machine service stop launchd LABEL [--domain DOMAIN] [--program PATH] [--within SECONDS] [--holding]
       provable machine service return NAME [--holding]
       provable --help [all|COMMAND]";

pub enum Request {
    /// What this machine acts with: its keys and its secrets.
    Authority(AuthorityAsked),
    /// With a target: only the checks it requires of this machine's system.
    /// And whether a recheck is started behind it once it has reported.
    /// And who watches the run, when it is to be watched.
    /// And what its checks are given in place of other checks' outputs.
    Check(Options, Option<String>, bool, Option<Asked>, crate::inputs::Given),
    /// Run the checks that run of themselves and are due, then collect the store if due.
    Due(Options),
    /// Admit each target that judges a branch, at the commit the branch names now.
    Landed(crate::landed::Options, AdmitOptions),
    /// Root on a machine, approved by its owner's presence.
    Root(RootAsked),
    /// Answer what a gate elsewhere asked of this machine (`provable machine answer`).
    Answer(crate::answer::Proves),
    /// Collect the store now, unless a run of provable's holds it; and a binary cache, when
    /// one is given and its collection is due.
    Gc {
        cache: PathBuf,
        binary_cache: Option<CollectedCache>,
    },
    /// What was recorded, read and printed.
    Show(ShowAsked),
    Converge {
        cache: Option<PathBuf>,
        machines: Vec<String>,
        hints: Vec<String>,
        wait: u64,
        json: bool,
    },
    /// The recheck a run starts behind itself: passes tried again, for so long at most.
    Recheck(Options, std::time::Duration, Option<Asked>),
    Build(BuildOptions),
    /// Take the newest admitted commit of an input through this repository's own target.
    Take(crate::take::TakeOptions, AdmitOptions),
    /// Judge a commit; for a machine that proves for a gate elsewhere, of the request given.
    Judge(GateOptions, Option<String>),
    /// Ask other machines for checks of a commit, or withdraw what was asked.
    Ask(GateOptions, Vec<String>, bool),
    /// Say only that this machine has taken a request for its part of a commit.
    /// Or, given what it waits on, that it has the request and has not begun.
    /// Last, the request it is, when that names checks.
    Taking(GateOptions, Option<String>, Option<String>),
    /// Whether a recheck follows, and what the attempt is called.
    Admit(AdmitOptions, bool, Option<String>),
    Run(RunOptions),
    /// The checks whose generated files to write into the working tree; all when empty.
    Update(RunOptions, Vec<String>),
    /// The development shell, and the lines that load it.
    Shell(ShellAsked),
    Deploy(DeployRequest),
    /// Read a check's step, while it runs or after, aimed by a selector.
    Sample(provable_observation::sample::Asked),
    /// The same, or its report, of a run on another machine, by that machine's provable.
    SampleThere {
        machine: String,
        words: Vec<String>,
    },
    /// How well a check's step was looked at: recall, precision and staleness of its samples.
    SampleReport {
        state: PathBuf,
        check: String,
        run: Option<String>,
    },
    /// Print the rules a repository's documents keep.
    GuideDocs,
    /// Tell machines to look.
    HintSend(Vec<String>),
    /// Take the hints waiting on the socket this was started with.
    HintDrain,
    Turn(crate::turn::Asked, Vec<String>),
    Gate(GateTurn),
    /// Marked data: make a marker, plant one in a file, list them, or scan files for any.
    Mark {
        /// `new`, `plant`, `list` or `scan`.
        what: String,
        marks: PathBuf,
        planted: Option<String>,
        files: Vec<PathBuf>,
    },
    /// Bring a service to what is declared of it, or take one away: see `service`.
    Service(ServiceAsked),
    /// Start a borrowed service once its borrower has gone: see `service::return_when_left`.
    ServiceReturn {
        name: String,
        holding: bool,
    },
    /// Stop a check's command once its provable has gone: see `command::stop_when_left`.
    CommandStop {
        run: PathBuf,
        check: String,
        job: Option<String>,
    },
}

/// `provable authority …`.
pub enum AuthorityAsked {
    /// Make what a route keeps on this machine: seal a secret, or make a hardware key.
    Make {
        make_key: bool,
        /// For `make-key`: the kind of key, when not the hardware's first kind.
        algorithm: Option<String>,
        /// For `make-key`: a key that signs only once its holder is present, each time.
        presence: bool,
        helper: Option<PathBuf>,
        out: PathBuf,
    },
    /// Make the declared keys this machine holds, and put their public keys in the lock.
    Sync {
        flake: PathBuf,
        routes: Option<String>,
        machine: String,
        /// Make the keys and leave the lock as it is.
        keys_only: bool,
    },
    /// Endorse a key in the lock with one it trusts.
    Endorse {
        flake: PathBuf,
        routes: Option<String>,
        name: String,
        by: String,
    },
    /// Print a hardware key's public half as a JSON Web Key, for a vault's provider.
    Jwk { name: String, routes: Option<String> },
    /// Report what this machine can act as beside what the flake asks for; change nothing.
    Audit {
        routes: Option<String>,
        flake: PathBuf,
        state: Option<PathBuf>,
        /// Fail when a replaceable mechanism is still in use.
        check: bool,
    },
    /// Run a command as an authority of the binary cache's kind, and as nothing else of it.
    With {
        name: String,
        routes: Option<String>,
        command: Vec<String>,
    },
    /// Sign what Git asks to have signed, as an authority whose key the hardware holds.
    Git {
        name: String,
        routes: Option<String>,
        asked: Vec<String>,
    },
}

/// `provable show …`, and `provable status`.
pub enum ShowAsked {
    /// Where one change stands: `show change`.
    Change(ChangeAsked),
    /// Where the time of the checks recorded in a state folder goes, or what each run of
    /// one of them cost.
    Costs {
        check: Option<String>,
        state: PathBuf,
        runs: usize,
        json: bool,
    },
    /// How right each check's key has been, from what a state folder recorded.
    Keys { state: PathBuf, runs: usize, json: bool },
    /// Where each check a target requires of a commit stands: `show due`.
    Due(GateOptions),
    /// The records behind a commit, read together; and a file to write the chain to as a
    /// Lean term.
    /// The options, the file Lean is given the chain in, and whether it is said as JSON.
    Evidence(crate::evidence::Options, Option<PathBuf>, bool),
    Attempt {
        flake: PathBuf,
        state: PathBuf,
        target: String,
        name: Option<String>,
        json: bool,
    },
    /// How long the newest runs took to say something, and where that time went.
    Signal { state: PathBuf, runs: usize, json: bool },
    /// Where each of some repositories is with the newest commit of an input any took.
    Taken {
        input: String,
        folders: Vec<PathBuf>,
        /// Said as one JSON document, for a program.
        json: bool,
    },
    Status {
        folders: Vec<PathBuf>,
        cache: Option<PathBuf>,
        json: bool,
    },
}

/// `provable shell`, `shell-env` and `shell-hook`.
pub enum ShellAsked {
    Env {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// The language of the lines; POSIX `export` lines when `None`.
        format: Option<Format>,
        /// The folders whose projects a prompt loads the shell of; not a prompt when empty.
        within: Vec<PathBuf>,
        /// Print one line that loads the shell each time it is evaluated.
        deferred: bool,
        /// The shell that last loaded, not the one the flake has now.
        last: bool,
    },
    Hook {
        shell: crate::hook::Shell,
        within: Vec<PathBuf>,
        cache: PathBuf,
    },
    Start {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// As for `Env`.
        last: bool,
        /// The command to start; the caller's own shell when empty.
        command: Vec<String>,
    },
}

/// `show change`, and `show board`.
pub struct ChangeAsked {
    pub flake: PathBuf,
    pub state: PathBuf,
    pub cache: Option<PathBuf>,
    pub target: Option<String>,
    pub commit: String,
    /// For `show board`: how many of the newest changes the page shows.
    pub board: Option<usize>,
    pub machines: Vec<String>,
    pub takers: Vec<String>,
    pub signed_by: Vec<String>,
    /// How many seconds a change that waits is waited for.
    pub wait: u64,
    pub json: bool,
}

/// A service request, and whether whoever asks already holds the service's turn.
pub struct ServiceAsked {
    pub request: ServiceRequest,
    pub holding: bool,
}

#[allow(clippy::large_enum_variant)]
pub enum DeployRequest {
    Want(Deployment),
    /// As `Want`, with the commit and the path read from a channel when it is asked.
    WantOffered(Deployment, crate::offered::From, Option<String>),
    Run(String, DeployRunOptions),
    Verify(String, bool),
    Status(String),
    Wait(String, WaitOptions),
    /// An approval of the held id, or a blessing of a scope: the id or scope, for how long,
    /// and what signs it.
    Authorize {
        name: String,
        blessing: bool,
        covers: String,
        seconds: Option<u64>,
        authority: Option<String>,
        routes: Option<String>,
    },
    Confirm {
        name: String,
        id: String,
        by: Option<String>,
    },
    Revoke(String, Option<String>),
    /// Back to the last path that verified, and who asks.
    Undo(String, Option<String>),
}

/// `provable machine service …`.
pub enum ServiceRequest {
    Restart {
        label: String,
        plist: PathBuf,
        installed: Option<PathBuf>,
        domain: Option<String>,
        /// How long after it starts it must still be running, when it should be.
        running: Option<std::time::Duration>,
        if_running: bool,
        while_stopped: Option<Vec<String>>,
        program: Option<PathBuf>,
        within: std::time::Duration,
    },
    Remove {
        label: String,
        installed: Option<PathBuf>,
        domain: Option<String>,
        within: std::time::Duration,
    },
    /// Stop an agent and leave it stopped.
    Stop {
        label: String,
        domain: Option<String>,
        program: Option<PathBuf>,
        within: std::time::Duration,
    },
}

/// One turn of a repository's gate (`provable gate`): the takes, what is due, and the
/// admissions of what its branch brings, each by its own command.
pub struct GateTurn {
    pub flake: PathBuf,
    pub remote: String,
    pub branch: String,
    pub target: String,
    pub wait: Option<u64>,
    pub inputs: Vec<GateInput>,
}

/// An input a gate takes.
pub struct GateInput {
    pub name: String,
    /// The target of the input's whose channel is read.
    pub channel: String,
    /// The project that channel must name.
    pub project: String,
    /// The keys it must be signed by.
    pub signed_by: Vec<String>,
}

/// `provable root …`.
pub enum RootAsked {
    /// The root service.
    Serve {
        config: PathBuf,
        state: PathBuf,
        socket: PathBuf,
    },
    /// Ask to run a command as root here, and wait for what it comes to.
    Ask {
        socket: PathBuf,
        by: Option<String>,
        command: Vec<String>,
    },
    /// Ask the service here one thing, and print its answer.
    Here { socket: PathBuf, asked: crate::root::Asked },
    /// Pass one message on standard input to the service here (for `ssh HOST`).
    Submit { socket: PathBuf },
    /// From the owner's machine, to the service on `host`, over `ssh`.
    Remote {
        host: String,
        what: RootRemote,
        authority: String,
        routes: Option<String>,
    },
}

pub enum RootRemote {
    Approve(String),
    Grant {
        scope: String,
        holder: Option<String>,
        seconds: u64,
    },
    Revoke,
    Pending,
}

pub struct CollectedCache {
    pub url: String,
    pub authority: Option<String>,
    pub routes: Option<String>,
}

/// What `provable show` shows: each reads records and is typed only after `show`.
const SHOWN: [&str; 9] = [
    "due", "taken", "costs", "keys", "signal", "evidence", "attempt", "change", "board",
];

/// What a machine's upkeep runs, typed only after `machine`: no person types these in
/// ordinary use, and under one word the commands a person does type are the ones left at
/// the top.
const UPKEEP: [&str; 6] = ["answer", "command", "gc", "hint", "service", "turn"];

/// Read what was `typed`, and whether only what needs attention is to be said (`--brief`).
/// A refusal is said without the usage text, which the command says after it.
pub fn read(typed: Vec<String>) -> Result<(Request, bool), String> {
    let mut brief = false;
    let mut typed = typed.into_iter();
    let first = typed.next().unwrap_or_default();
    let mut given = Given::new(&first, typed.collect());
    let request = match first.as_str() {
        "prove" => prove(given, &mut brief),
        "admit" => admit(given, &mut brief),
        "take" => take(given, &mut brief),
        "gate" => gate(given),
        "ask" => ask(given),
        "status" => status(given).map(Request::Show),
        "converge" => converge(given),
        "sample" => sample(given),
        "run" => {
            let command = given.after()?.unwrap_or_default();
            let options = run(&mut given)?;
            let check = given.one("one check")?;
            Ok(Request::Run(RunOptions {
                check,
                command,
                ..options
            }))
        }
        "update" => Ok(Request::Update(run(&mut given)?, given.words()?)),
        "shell" => Ok(Request::Shell(ShellAsked::Start {
            flake: flake(&mut given)?,
            cache: cache_root(given.path("--cache")?)?,
            last: given.flag("--last"),
            command: given.after()?.unwrap_or_default(),
            attribute: given.at_most_one("shell")?,
        })),
        "shell-env" => shell_env(given).map(Request::Shell),
        "shell-hook" => shell_hook(given).map(Request::Shell),
        "guide" => match given.words()?.as_slice() {
            [subject] if subject == "docs" => Ok(Request::GuideDocs),
            _ => Err("provable guide: its one subject is docs".into()),
        },
        "mark" => mark(given),
        "root" => root(given).map(Request::Root),
        "deploy" | "authority" | "show" | "machine" => {
            let (word, given) = given.under();
            match first.as_str() {
                "deploy" => deploy(&word, given).map(Request::Deploy),
                "authority" => authority(&word, given).map(Request::Authority),
                "show" => show(&word, given).map(Request::Show),
                _ => machine(&word, given),
            }
        }
        other => Err(unknown(other)),
    }?;
    Ok((request, brief))
}

/// Why `word` is no command, and what is typed for it when it is part of one.
fn unknown(word: &str) -> String {
    let typed = match word {
        "" => return String::new(),
        "due" => "prove --due".into(),
        "recheck" => "prove --recheck --budget SECONDS".into(),
        "build" => "prove --builds".into(),
        "judge" => "admit --only-judge TARGET".into(),
        "job" => {
            let upkeep = UPKEEP.join("|");
            return format!("unknown command \"job\": a machine's upkeep is provable machine {upkeep}");
        }
        _ if UPKEEP.contains(&word) => format!("machine {word}"),
        _ if SHOWN.contains(&word) => format!("show {word}"),
        _ => return format!("unknown command {word:?}"),
    };
    format!("unknown command {word:?}: it is provable {typed}")
}

/// The flake a command is of: the one in the folder it is typed in, unless another is named.
fn flake(given: &mut Given) -> Result<PathBuf, String> {
    Ok(given.path("--flake")?.unwrap_or_else(|| ".".into()))
}

/// Where the records of `flake` are kept: beside it, unless elsewhere is named.
fn state(given: &mut Given, flake: &Path) -> Result<PathBuf, String> {
    Ok(given.path("--state")?.unwrap_or_else(|| flake.join(".provable")))
}

fn cache_root(named: Option<PathBuf>) -> Result<PathBuf, String> {
    named
        .or_else(CacheConfig::default_root)
        .ok_or("no cache folder: set HOME or XDG_CACHE_HOME, or pass --cache".into())
}

/// The folders kept for the checks, and how much of them, where the command `bounds` that.
fn cache(given: &mut Given, bounds: bool) -> Result<CacheConfig, String> {
    let mut bound = |name: &str| if bounds { given.size(name) } else { Ok(None) };
    Ok(CacheConfig {
        budget: bound("--cache-budget")?,
        slot_limit: bound("--cache-slot-limit")?.unwrap_or(DEFAULT_SLOT_LIMIT),
        root: cache_root(given.path("--cache")?)?,
    })
}

/// How this machine has the binary cache: what is typed, over what the machine is told.
fn binary_cache(given: &mut Given) -> Result<CacheOverride, String> {
    let mut routes = deploy::machine_routes(None)?;
    for route in given.all("--authority")? {
        routes
            .add(&route)
            .map_err(|why| given.wrong(format!("--authority: {why}")))?;
    }
    Ok(CacheOverride {
        url: given.text("--binary-cache")?.or_else(|| told(BINARY_CACHE_VARIABLE)),
        public_keys: given.all("--public-key")?,
        routes,
    })
}

/// The machines to tell to look: those typed, or without any those this machine is told of.
fn hints(given: &mut Given) -> Result<Vec<String>, String> {
    let typed = given.all("--hint")?;
    Ok(if typed.is_empty() { told_to_look() } else { typed })
}

/// The machines this one is told to tell.
pub fn told_to_look() -> Vec<String> {
    told(HINTS_VARIABLE)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|hint| !hint.is_empty())
        .map(str::to_owned)
        .collect()
}

/// How long is waited for another machine: as long as the target declares when none is said,
/// and with 0 none is asked.
fn wait(given: &mut Given) -> Result<Option<Duration>, String> {
    Ok(given.seconds("--wait")?.map(Duration::from_secs))
}

fn jobs(given: &mut Given) -> Result<usize, String> {
    let jobs = given.above_zero("--jobs")?;
    Ok(jobs.unwrap_or_else(crate::check::default_jobs))
}

/// What a run is of (docs/design.md, A run's subject): the working tree unless the index or a
/// commit is named.
fn of(given: &mut Given) -> Result<Of, String> {
    match (given.flag("--staged"), given.text("--rev")?) {
        (true, Some(_)) => Err(given.wrong("--staged and --rev each say what the run is of; give one")),
        (true, None) => Ok(Of::Staged),
        (false, Some(rev)) => Ok(Of::Rev(rev)),
        (false, None) => Ok(Of::WorkingTree),
    }
}

/// Who watches the run, when it is to be watched.
fn observer(given: &mut Given) -> Result<Option<Asked>, String> {
    let program = given.path("--observer")?.map(Asked::Program);
    match (given.flag("--observe"), program) {
        (true, Some(_)) => Err(given.wrong("--observe and --observer each say who watches the run; give one")),
        (true, None) if !cfg!(target_os = "linux") => Err(given.wrong(
            "--observe asks the machine's collector, and provable has one for Linux only: --observer PROGRAM names a program that observes here",
        )),
        (true, None) => Ok(Some(Asked::Collector(provable_observe::SOCKET.into()))),
        (false, program) => Ok(program),
    }
}

/// The flake a command is of, and where its records are kept.
fn place(given: &mut Given) -> Result<(PathBuf, PathBuf), String> {
    let flake = flake(given)?;
    let state = state(given, &flake)?;
    Ok((flake, state))
}

/// What every run of checks is given, one step at a time and of the working tree.
fn checks(given: &mut Given, bounds: bool) -> Result<Options, String> {
    let (flake, state) = place(given)?;
    Ok(Options {
        flake,
        state,
        only: vec![],
        cache: cache(given, bounds)?,
        interrupted: Default::default(),
        recheck: false,
        jobs: 1,
        select: Default::default(),
        of: Of::WorkingTree,
    })
}

/// `prove` runs what is due, and has forms for what a machine does of itself: `--due`, the
/// checks whose time has come, and `--recheck --budget SECONDS`, passes tried again where
/// nothing waits. A build is a computation as a check is: `--builds` proves those.
fn prove(mut given: Given, brief: &mut bool) -> Result<Request, String> {
    if given.flag("--builds") {
        let mut given = given.named("prove --builds");
        let (flake, state) = place(&mut given)?;
        return Ok(Request::Build(BuildOptions {
            flake,
            state,
            cache: binary_cache(&mut given)?,
            roots: Some(cache_root(None)?),
            of: of(&mut given)?,
            only: given.words()?,
        }));
    }
    *brief = given.flag("--brief");
    if given.flag("--due") {
        let mut given = given.named("prove --due");
        let mut options = checks(&mut given, false)?;
        options.jobs = jobs(&mut given)?;
        given.nothing_more()?;
        return Ok(Request::Due(options));
    }
    let recheck = given.flag("--recheck");
    if recheck && let Some(budget) = given.seconds("--budget")? {
        let mut given = given.named("prove --recheck --budget");
        let mut options = checks(&mut given, false)?;
        options.recheck = true;
        options.of = of(&mut given)?;
        let observer = observer(&mut given)?;
        given.nothing_more()?;
        return Ok(Request::Recheck(options, Duration::from_secs(budget), observer));
    }
    let mut options = checks(&mut given, true)?;
    options.recheck = recheck;
    options.of = of(&mut given)?;
    options.jobs = jobs(&mut given)?;
    let observer = observer(&mut given)?;
    let target = given.text("--target")?;
    let then_recheck = given.flag("--then-recheck");
    let inputs = given.all("--given")?;
    let inputs = crate::inputs::read(&inputs).map_err(|why| given.wrong(format!("--given: {why}")))?;
    if !inputs.is_empty() && target.is_some() {
        return Err(given
            .wrong("a --target requires what the commit names, and a run that is --given something is not of that"));
    }
    options.only = given.words()?;
    Ok(Request::Check(options, target, then_recheck, observer, inputs))
}

/// What an admission is given, but its target and the commit.
fn admission(given: &mut Given, bounds: bool) -> Result<AdmitOptions, String> {
    let (flake, state) = place(given)?;
    Ok(AdmitOptions {
        flake,
        state,
        target: String::new(),
        cache: cache(given, bounds)?,
        binary_cache: binary_cache(given)?,
        wait: wait(given)?,
        hints: hints(given)?,
        interrupted: Default::default(),
        jobs: jobs(given)?,
        of: Of::WorkingTree,
    })
}

/// Admitting is a judgement, and `admit` proves first what is due so that there is something
/// to judge. Told to only judge, it runs and builds nothing.
fn admit(mut given: Given, brief: &mut bool) -> Result<Request, String> {
    *brief = given.flag("--brief");
    if given.flag("--only-judge") {
        return judge(given.named("admit --only-judge"));
    }
    if given.flag("--due") {
        let mut given = given.named("admit --due");
        let options = admission(&mut given, true)?;
        let looking = crate::landed::Options {
            flake: options.flake.clone(),
            state: options.state.clone(),
            remote: given.text("--remote")?.unwrap_or_else(|| "origin".into()),
            branch: given.text("--branch")?.unwrap_or_else(|| "main".into()),
            now: now() as i64,
        };
        given.nothing_more()?;
        return Ok(Request::Landed(looking, options));
    }
    let mut options = admission(&mut given, true)?;
    if let Some(rev) = given.text("--rev")? {
        options.of = Of::Rev(rev);
    }
    let then_recheck = given.flag("--then-recheck");
    let attempt = given.text("--attempt")?;
    options.target = given.one("one target")?;
    Ok(Request::Admit(options, then_recheck, attempt))
}

fn take(mut given: Given, brief: &mut bool) -> Result<Request, String> {
    *brief = given.flag("--brief");
    let mut options = admission(&mut given, false)?;
    let mut taking = crate::take::TakeOptions {
        flake: options.flake.clone(),
        state: options.state.clone(),
        input: String::new(),
        target: String::new(),
        branch: given.text("--branch")?.unwrap_or_else(|| "main".into()),
        remote: given.text("--remote")?.unwrap_or_else(|| "origin".into()),
        channel: given.text("--channel")?.unwrap_or_else(|| "main".into()),
        signed_by: given.all("--signed-by")?,
        project: String::new(),
    };
    let project = given.text("--project")?;
    let project = given.need(
        project,
        "--project, the name the input's flake declares (provable.project)",
    );
    [taking.input, taking.target] = given.exactly("an input and the target the commit that moves it is admitted to")?;
    taking.project = project?;
    options.target = taking.target.clone();
    Ok(Request::Take(taking, options))
}

/// What judging a commit is given, but its target: it says nothing to anyone.
fn of_commit(given: &mut Given, flake: PathBuf, state: PathBuf, cache_root: PathBuf) -> Result<GateOptions, String> {
    Ok(GateOptions {
        flake,
        state,
        cache_root,
        target: String::new(),
        commit: given.text("--rev")?,
        cache: binary_cache(given)?,
        wait: None,
        wait_poll: Duration::from_secs(5),
        publish: false,
        hints: vec![],
    })
}

fn judge(mut given: Given) -> Result<Request, String> {
    let (flake, state) = place(&mut given)?;
    let cache_root = cache_root(given.path("--cache")?)?;
    let mut options = of_commit(&mut given, flake, state, cache_root)?;
    options.wait = wait(&mut given)?;
    options.hints = hints(&mut given)?;
    options.publish = !given.flag("--no-channel");
    let request = given.text("--request")?;
    let taking = match (given.flag("--taking"), given.text("--waits")?) {
        (true, Some(_)) => return Err(given.wrong("a request is taken or waits, not both")),
        (false, None) if request.is_some() && options.publish => {
            return Err(given.wrong("--request needs --no-channel, --taking or --waits"));
        }
        (false, None) => None,
        (_, waits) => Some(waits),
    };
    options.target = given.one("one target")?;
    Ok(match taking {
        None => Request::Judge(options, request),
        Some(waits) => Request::Taking(options, waits, request),
    })
}

fn ask(mut given: Given) -> Result<Request, String> {
    let flake = flake(&mut given)?;
    let state = flake.join(".provable");
    let mut options = of_commit(&mut given, flake, state, cache_root(None)?)?;
    options.hints = hints(&mut given)?;
    let withdraws = given.flag("--withdraw");
    let target = given.wrong("it takes a target");
    let mut words = given.words()?.into_iter();
    options.target = words.next().ok_or(target)?;
    Ok(Request::Ask(options, words.collect(), withdraws))
}

fn gate(mut given: Given) -> Result<Request, String> {
    let mut inputs = vec![];
    // What follows an input says of that input.
    for mut said in given.parts("--input") {
        let name = said.text("--input")?.unwrap_or_default();
        let project = said.text("--project")?.ok_or_else(|| {
            said.wrong(format!(
                "--input {name} needs --project, the name that input's flake declares (provable.project)"
            ))
        })?;
        inputs.push(GateInput {
            name,
            project,
            channel: said.text("--channel")?.unwrap_or_else(|| "main".into()),
            signed_by: said.all("--signed-by")?,
        });
        given.take_back(said);
    }
    for option in ["--channel", "--project", "--signed-by"] {
        if given.flag(option) {
            return Err(given.wrong(format!("{option} says of an input, and follows --input")));
        }
    }
    let turn = GateTurn {
        flake: flake(&mut given)?,
        remote: given.text("--remote")?.unwrap_or_else(|| "origin".into()),
        branch: given.text("--branch")?.unwrap_or_else(|| "main".into()),
        target: given.text("--target")?.unwrap_or_else(|| "main".into()),
        wait: given.seconds("--wait")?,
        inputs,
    };
    given.nothing_more()?;
    Ok(Request::Gate(turn))
}

/// The folders a report is of: the one it is typed in when none is.
fn folders(words: impl IntoIterator<Item = String>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = words.into_iter().map(PathBuf::from).collect();
    if folders.is_empty() {
        folders.push(".".into());
    }
    folders
}

fn status(mut given: Given) -> Result<ShowAsked, String> {
    Ok(ShowAsked::Status {
        json: given.flag("--json"),
        cache: given.path("--cache")?,
        folders: folders(given.words()?),
    })
}

fn converge(mut given: Given) -> Result<Request, String> {
    let request = Request::Converge {
        cache: given.path("--cache")?,
        machines: given.all("--machine")?,
        hints: given.all("--hint")?,
        wait: given.seconds("--wait")?.unwrap_or(0),
        json: given.flag("--json"),
    };
    given.nothing_more()?;
    Ok(request)
}

fn show(view: &str, mut given: Given) -> Result<ShowAsked, String> {
    match view {
        "change" | "board" => {
            let board = view == "board";
            let flake = flake(&mut given)?;
            Ok(ShowAsked::Change(ChangeAsked {
                state: state(&mut given, &flake)?,
                flake,
                cache: given.path("--cache")?,
                target: given.text("--target")?,
                machines: given.all("--machine")?,
                takers: given.all("--taker")?,
                signed_by: given.all("--signed-by")?,
                json: given.flag("--json"),
                // The board is the same reading, for the newest changes, as a page.
                board: match board {
                    true => Some(given.above_zero("--changes")?.unwrap_or(10)),
                    false => None,
                },
                wait: match board {
                    true => 0,
                    false => given.seconds("--wait")?.unwrap_or(0),
                },
                commit: match board {
                    true => given.nothing_more().map(|()| None)?,
                    false => given.at_most_one("commit")?,
                }
                .unwrap_or_else(|| "HEAD".into()),
            }))
        }
        "due" => {
            let (flake, state) = place(&mut given)?;
            let mut options = of_commit(&mut given, flake, state, cache_root(None)?)?;
            options.target = given.one("one target")?;
            Ok(ShowAsked::Due(options))
        }
        "taken" => {
            let json = given.flag("--json");
            let input = given.wrong("it needs a flake input");
            let mut words = given.words()?.into_iter();
            Ok(ShowAsked::Taken {
                input: words.next().ok_or(input)?,
                folders: folders(words),
                json,
            })
        }
        "costs" => Ok(ShowAsked::Costs {
            state: state(&mut given, Path::new(""))?,
            runs: given.above_zero("--runs")?.unwrap_or(provable_observation::costs::RUNS),
            json: given.flag("--json"),
            check: given.at_most_one("check")?,
        }),
        "keys" => {
            let request = ShowAsked::Keys {
                state: state(&mut given, Path::new(""))?,
                runs: given.above_zero("--runs")?.unwrap_or(provable_observation::keys::RUNS),
                json: given.flag("--json"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "signal" => {
            let (_, state) = place(&mut given)?;
            let request = ShowAsked::Signal {
                state,
                runs: given
                    .above_zero("--runs")?
                    .unwrap_or(provable_observation::signal::RUNS),
                json: given.flag("--json"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "evidence" => {
            let (flake, state) = place(&mut given)?;
            let lean = given.path("--lean")?;
            let json = given.flag("--json");
            let mut options = crate::evidence::Options {
                flake,
                state,
                target: String::new(),
                commit: given.text("--rev")?,
                shared: given.flag("--shared"),
            };
            options.target = given.one("one target")?;
            Ok(ShowAsked::Evidence(options, lean, json))
        }
        "attempt" => {
            let (flake, state) = place(&mut given)?;
            let json = given.flag("--json");
            let takes = given.wrong("it takes a target, and the name of one attempt");
            let mut words = given.words()?.into_iter();
            match (words.next(), words.next(), words.next()) {
                (Some(target), name, None) => Ok(ShowAsked::Attempt {
                    flake,
                    state,
                    target,
                    name,
                    json,
                }),
                _ => Err(takes),
            }
        }
        _ => Err(format!("provable show: it shows one of {}", SHOWN.join(", "))),
    }
}

fn sample(mut given: Given) -> Result<Request, String> {
    let machine = given.text("--machine")?;
    let there = given.typed();
    let (flake, state) = (given.path("--flake")?, given.path("--state")?);
    let deployment = given.text("--deployment")?;
    let run = given.text("--run")?;
    let report = given.flag("--report");
    // What of the run is said; its report is of the whole.
    let selector = match report {
        true => None,
        false => Some(provable_observation::sample::Selector {
            kind: given.text("--kind")?,
            after: given.number("--after")?.unwrap_or(0),
            lines: given.number("--lines")?.unwrap_or(20),
            wait: given.seconds("--wait")?,
        }),
    };
    let waits = selector.as_ref().is_some_and(|selector| selector.wait.is_some());
    let wrong = |why: &str| format!("provable sample: {why}");
    let check = given.one("one check, or a deployment's step (deploy or verify)")?;
    // Another machine's own provable reads the run there: it is given what this one was, but
    // the machine. Its working folder is no checkout, so one is named.
    if let Some(machine) = machine {
        if flake.is_none() && state.is_none() && deployment.is_none() {
            return Err(wrong(
                "with --machine, say what to read there: --flake or --state, a folder of that machine's, or --deployment",
            ));
        }
        let words = std::iter::once("sample".to_owned()).chain(there).collect();
        return Ok(Request::SampleThere { machine, words });
    }
    // A deployment's attempts are runs kept in its own folder: that is the state folder a
    // sample of it reads, and its step is `deploy` or `verify`.
    let state = match deployment {
        Some(_) if state.is_some() => return Err(wrong("--deployment and --state name two state folders")),
        Some(_) if !matches!(check.as_str(), "deploy" | "verify") => {
            return Err(wrong(&format!(
                "a deployment's steps are deploy and verify, not {check:?}"
            )));
        }
        Some(name) => {
            let root = deploy::default_root().ok_or_else(|| wrong("HOME is not set"))?;
            deploy::attempts(&root, &name, waits).map_err(|why| wrong(&why))?
        }
        None => state.unwrap_or_else(|| flake.unwrap_or_else(|| ".".into()).join(".provable")),
    };
    Ok(match selector {
        None => Request::SampleReport { state, check, run },
        Some(selector) => Request::Sample(provable_observation::sample::Asked {
            state,
            check,
            run,
            selector,
        }),
    })
}

/// What running or updating checks by hand is given.
fn run(given: &mut Given) -> Result<RunOptions, String> {
    let flake = flake(given)?;
    Ok(RunOptions {
        state: state(given, &flake)?,
        flake,
        check: String::new(),
        command: vec![],
        cache: cache(given, false)?,
    })
}

fn shell_env(mut given: Given) -> Result<ShellAsked, String> {
    let format = match given.text("--format")? {
        None => None,
        Some(name) => {
            let format = Format::named(&name);
            Some(format.ok_or_else(|| given.wrong(format!("--format {name:?} is not posix or fish")))?)
        }
    };
    let within: Vec<PathBuf> = given.all("--within")?.into_iter().map(PathBuf::from).collect();
    let deferred = given.flag("--deferred");
    if deferred && (format.is_some() || !within.is_empty()) {
        return Err(given.wrong("--deferred prints one line for a POSIX shell; it takes neither --format nor --within"));
    }
    let last = given.flag("--last");
    if last && (deferred || !within.is_empty()) {
        return Err(given.wrong(
            "--last is asked for each time it is wanted; it takes neither --deferred nor --within, which load a shell by themselves",
        ));
    }
    Ok(ShellAsked::Env {
        flake: flake(&mut given)?,
        cache: cache_root(given.path("--cache")?)?,
        format,
        within,
        deferred,
        last,
        attribute: given.at_most_one("shell")?,
    })
}

fn shell_hook(mut given: Given) -> Result<ShellAsked, String> {
    let cache = cache_root(given.path("--cache")?)?;
    let takes = given.wrong("it takes bash, fish or zsh, and the folders whose projects it loads");
    let mut words = given.words()?.into_iter();
    let shell = words.next().and_then(|name| crate::hook::Shell::named(&name));
    let within: Vec<PathBuf> = words.map(PathBuf::from).collect();
    match shell {
        Some(shell) if !within.is_empty() => Ok(ShellAsked::Hook { shell, within, cache }),
        _ => Err(takes),
    }
}

fn mark(mut given: Given) -> Result<Request, String> {
    let marks = given
        .path("--marks")?
        .or_else(provable_observation::marks::default_root);
    let planted = given.text("--planted")?;
    let wrong = |why: &str| format!("provable mark: {why}");
    let mut words = given.words()?.into_iter();
    let what = words.next().unwrap_or_default();
    let files: Vec<PathBuf> = words.map(PathBuf::from).collect();
    match (what.as_str(), files.len()) {
        ("new" | "list", 0) | ("plant", 1) => {}
        ("scan", files) if files > 0 => {}
        ("plant", _) => return Err(wrong("plant takes one file, which it makes")),
        ("scan", _) => return Err(wrong("scan takes the files to look through")),
        ("new" | "list", _) => return Err(wrong(&format!("{what} takes no file"))),
        _ => return Err(wrong("it takes new, plant, list or scan")),
    }
    if planted.is_some() && !matches!(what.as_str(), "new" | "plant") {
        return Err(wrong("--planted says where a new marker is planted"));
    }
    Ok(Request::Mark {
        what,
        marks: marks.ok_or_else(|| wrong("HOME is not set, and --marks names no folder"))?,
        planted,
        files,
    })
}

fn machine(command: &str, mut given: Given) -> Result<Request, String> {
    match command {
        "gc" => {
            let cache = cache_root(given.path("--cache")?)?;
            // A binary cache is collected as an authority that may delete from it.
            let binary_cache = match given.text("--binary-cache")? {
                Some(url) => Some(CollectedCache {
                    url,
                    authority: given.text("--cache-authority")?,
                    routes: given.text("--routes")?,
                }),
                None => None,
            };
            given.nothing_more()?;
            Ok(Request::Gc { cache, binary_cache })
        }
        "hint" => {
            let takes = given.wrong("it takes send HOST:PORT ..., or drain");
            let mut words = given.words()?;
            match words.first().map(String::as_str) {
                Some("send") if words.len() > 1 => Ok(Request::HintSend(words.split_off(1))),
                Some("drain") if words.len() == 1 => Ok(Request::HintDrain),
                _ => Err(takes),
            }
        }
        "answer" => {
            let mut turn = turn(&mut given)?;
            let state = given.path("--state")?.or_else(|| machine_state("prove"));
            let mut proves = crate::answer::Proves {
                name: String::new(),
                url: given.needed("--url")?,
                project: given.needed("--project")?,
                target: given.needed("--target")?,
                signed_by: given.all("--signed-by")?,
                state: state.ok_or_else(|| given.wrong("HOME is not set"))?,
                provable: std::env::current_exe().map_err(|error| given.wrong(error))?,
                turn: turn.clone(),
            };
            proves.name = job(given)?;
            turn.name = format!("prove-{}", proves.name);
            turn.asked = true;
            proves.turn = turn;
            Ok(Request::Answer(proves))
        }
        "turn" => {
            let command = given.after()?;
            let command = given.need(command, "the job's command after --")?;
            let mut turn = turn(&mut given)?;
            turn.asked = given.flag("--asked");
            turn.holds = given.all("--holds")?;
            turn.name = job(given)?;
            Ok(Request::Turn(turn, command))
        }
        "command" => {
            let (word, mut given) = given.under();
            if word != "stop" {
                return Err("provable machine command: it takes stop".into());
            }
            let run = given.needed("--run")?.into();
            let check = given.needed("--check")?;
            let job = given.text("--job")?;
            given.nothing_more()?;
            Ok(Request::CommandStop { run, check, job })
        }
        "service" => service(given),
        "" => Err(String::new()),
        other => Err(format!(
            "provable machine: {other:?} is not one of {}",
            UPKEEP.join(", ")
        )),
    }
}

/// Seconds since 1970, by this machine's clock.
fn now() -> u64 {
    provable_observe::now_ms() as u64 / 1000
}

/// The turn a job of this machine's takes, but whose it is.
fn turn(given: &mut Given) -> Result<crate::turn::Asked, String> {
    let root = given.path("--turns")?.or_else(|| machine_state("turns"));
    Ok(crate::turn::Asked {
        root: root.ok_or_else(|| given.wrong("HOME is not set"))?,
        name: String::new(),
        asked: false,
        holds: vec![],
        capacity: given.above_zero("--capacity")?.unwrap_or(2),
        interval: given.seconds("--interval")?.unwrap_or(60),
        now: now(),
    })
}

/// The one word that is left: a job's name, which names files.
fn job(given: Given) -> Result<String, String> {
    let wrong = given.wrong("a name has no / and no .");
    let name = given.one("one name")?;
    match name.is_empty() || name.contains(['/', '.']) {
        true => Err(wrong),
        false => Ok(name),
    }
}

fn service(given: Given) -> Result<Request, String> {
    let (word, mut given) = given.under();
    let holding = given.flag("--holding");
    if word == "return" {
        let name = given.one("the name of a service")?;
        return Ok(Request::ServiceReturn { name, holding });
    }
    let within = Duration::from_secs(given.seconds("--within")?.unwrap_or(30));
    let request = match word.as_str() {
        "restart" => {
            let settle = Duration::from_secs(given.seconds("--settle")?.unwrap_or(2));
            ServiceRequest::Restart {
                plist: given.needed("--plist")?.into(),
                installed: given.path("--installed")?,
                domain: given.text("--domain")?,
                running: given.flag("--running").then_some(settle),
                if_running: given.flag("--if-running"),
                while_stopped: given.after()?,
                program: given.path("--program")?,
                within,
                label: launchd(given)?,
            }
        }
        "remove" => ServiceRequest::Remove {
            installed: given.path("--installed")?,
            domain: given.text("--domain")?,
            within,
            label: launchd(given)?,
        },
        "stop" => ServiceRequest::Stop {
            domain: given.text("--domain")?,
            program: given.path("--program")?,
            within,
            label: launchd(given)?,
        },
        _ => {
            return Err("provable machine service: it takes restart, stop or remove, launchd, and a label; or return and a name".into());
        }
    };
    Ok(Request::Service(ServiceAsked { request, holding }))
}

/// The label of a service of the one manager there is.
fn launchd(given: Given) -> Result<String, String> {
    let takes = given.wrong("it takes launchd, and a label");
    match given.exactly("launchd, and a label")? {
        [manager, label] if manager == "launchd" => Ok(label),
        _ => Err(takes),
    }
}

fn deploy(word: &str, mut given: Given) -> Result<DeployRequest, String> {
    let name = |given: Given| given.one("a deployment's name");
    match word {
        "want" => want(given),
        "run" => {
            let options = DeployRunOptions {
                agent: given.flag("--agent"),
                force: given.flag("--force"),
            };
            Ok(DeployRequest::Run(name(given)?, options))
        }
        "verify" => {
            let agent = given.flag("--agent");
            Ok(DeployRequest::Verify(name(given)?, agent))
        }
        "status" => Ok(DeployRequest::Status(name(given)?)),
        "approve" | "bless" => {
            let blessing = word == "bless";
            Ok(DeployRequest::Authorize {
                blessing,
                covers: given.needed(if blessing { "--scope" } else { "--id" })?,
                seconds: given.seconds("--for")?,
                authority: given.text("--authority")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "confirm" => Ok(DeployRequest::Confirm {
            id: given.needed("--id")?,
            by: given.text("--by")?,
            name: name(given)?,
        }),
        "revoke" => {
            let by = given.text("--by")?;
            Ok(DeployRequest::Revoke(name(given)?, by))
        }
        "undo" => {
            let by = given.text("--by")?;
            Ok(DeployRequest::Undo(name(given)?, by))
        }
        "wait" => {
            let options = WaitOptions {
                commit: given.text("--commit")?,
                verified: given.flag("--verified"),
                timeout: Duration::from_secs(given.seconds("--timeout")?.unwrap_or(900)),
                poll: Duration::from_secs(2),
            };
            Ok(DeployRequest::Wait(name(given)?, options))
        }
        "" => Err("provable deploy needs want, run, verify, status, wait, approve, bless, confirm or revoke".into()),
        // The word this had is no command.
        "qualify" => Err(format!(
            "unknown provable deploy command {word:?}: it is provable deploy verify"
        )),
        _ => Err(format!("unknown provable deploy command {word:?}")),
    }
}

/// What is wanted is told (`--commit` and `--path`) or read from a channel (`--channel`, with
/// the project, the offer and the system): one or the other.
fn want(mut given: Given) -> Result<DeployRequest, String> {
    let target = given.needed("--target")?;
    let (commit, path) = (given.text("--commit")?, given.text("--path")?);
    let from = match given.text("--channel")? {
        None => None,
        Some(_) if commit.is_some() || path.is_some() => {
            return Err(given.wrong("--channel says what is wanted, so it takes no --commit and no --path"));
        }
        Some(url) => Some(crate::offered::From {
            url,
            project: given.needed("--project")?,
            offer: given.needed("--offer")?,
            system: given.needed("--system")?,
            target: target.clone(),
            signed_by: given.all("--signed-by")?,
        }),
    };
    let told = |value: Option<String>, name: &str| match from {
        Some(_) => Ok(String::new()),
        None => given.need(value, &format!("{name}, or --channel")),
    };
    let (commit, path) = (told(commit, "--commit")?, told(path, "--path")?);
    let mut wanted = Deployment {
        name: String::new(),
        repository: given.text("--repository")?,
        target,
        commit,
        path,
        command: given.needed("--command")?,
        verify: given.text("--verify")?,
        verify_detached: given.flag("--verify-detached"),
        verified_authority: given.text("--verified-authority")?,
        routes: given.text("--routes")?,
        verified_remote: given.text("--verified-remote")?,
        approved_by: given.all("--approved-by")?,
        approve_authority: given.text("--approve-authority")?,
        service: given.text("--service")?,
        from: given.text("--from")?,
        from_authority: given.text("--cache-authority")?,
        nar_hash: None,
        retry_interval: given.seconds("--retry-interval")?,
        state: deploy::STATE,
        log: given.text("--log")?,
        timeout: given.seconds("--timeout")?,
    };
    wanted.name = given.one("a deployment's name")?;
    Ok(match from {
        // Where the path is fetched from is this machine's to say (`--from`); with nothing
        // said, the channel's record is asked.
        Some(from) => {
            let store = wanted.from.clone();
            DeployRequest::WantOffered(wanted, from, store)
        }
        None => DeployRequest::Want(wanted),
    })
}

fn authority(word: &str, mut given: Given) -> Result<AuthorityAsked, String> {
    let name = |given: Given| given.one("an authority's name");
    match word {
        "seal" | "make-key" => {
            let make_key = word == "make-key";
            let algorithm = if make_key { given.text("--algorithm")? } else { None };
            let presence = make_key && given.flag("--presence");
            if presence && algorithm.is_none() {
                return Err(given.wrong(format!(
                    "--presence is for a key of --algorithm {}, which an approval is signed with",
                    provable_trust::algorithms::COSIGN
                )));
            }
            let request = AuthorityAsked::Make {
                make_key,
                algorithm,
                presence,
                helper: given.path("--helper")?,
                out: given.needed("--out")?.into(),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "jwk" => Ok(AuthorityAsked::Jwk {
            routes: given.text("--routes")?,
            name: name(given)?,
        }),
        "with" => {
            let command = given.after()?;
            Ok(AuthorityAsked::With {
                command: given.need(command, "a command after --")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "git" => {
            let asked = given.after()?;
            Ok(AuthorityAsked::Git {
                asked: given.need(asked, "what Git asks for after --")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "audit" => {
            let request = AuthorityAsked::Audit {
                routes: given.text("--routes")?,
                flake: flake(&mut given)?,
                state: given.path("--state")?,
                check: given.flag("--check"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "sync" => {
            let request = AuthorityAsked::Sync {
                flake: flake(&mut given)?,
                routes: given.text("--routes")?,
                machine: given.needed("--machine")?,
                keys_only: given.flag("--keys-only"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "endorse" => Ok(AuthorityAsked::Endorse {
            flake: flake(&mut given)?,
            routes: given.text("--routes")?,
            by: given.needed("--by")?,
            name: name(given)?,
        }),
        _ => Err("provable authority needs seal, make-key, with, git, audit, jwk, sync or endorse".into()),
    }
}

/// The socket of the root service.
const ROOT_SOCKET: &str = "/run/provable/root.sock";

fn root(given: Given) -> Result<RootAsked, String> {
    use crate::root::Asked;
    let (word, mut given) = given.under();
    let or_root = |authority: Option<String>| authority.unwrap_or_else(|| "root".into());
    let at = |socket: Option<PathBuf>| socket.unwrap_or_else(|| ROOT_SOCKET.into());
    match word.as_str() {
        // On this machine: the service, and what is asked of it.
        "serve" | "ask" | "submit" | "declared" => {
            let socket = at(given.path("--socket")?);
            let request = match word.as_str() {
                "serve" => RootAsked::Serve {
                    config: given.needed("--config")?.into(),
                    state: given.needed("--state")?.into(),
                    socket,
                },
                "ask" => {
                    let command = given.after()?;
                    RootAsked::Ask {
                        socket,
                        by: given.text("--as")?,
                        command: given.need(command, "-- COMMAND ...")?,
                    }
                }
                "submit" => RootAsked::Submit { socket },
                _ => RootAsked::Here {
                    socket,
                    asked: Asked::Declared,
                },
            };
            given.nothing_more()?;
            Ok(request)
        }
        "show" | "status" => {
            let socket = at(given.path("--socket")?);
            let id = given.one("the ID of what was asked")?;
            let asked = match word == "show" {
                true => Asked::Show(id),
                false => Asked::Status(id),
            };
            Ok(RootAsked::Here { socket, asked })
        }
        // What waits is asked of the service here, or of a host's.
        "pending" => {
            let (socket, authority, routes) = (
                given.path("--socket")?,
                given.text("--authority")?,
                given.text("--routes")?,
            );
            let mixed = given.wrong("--socket is for the service here, --authority and --routes for a HOST's");
            match given.at_most_one("host")? {
                None if authority.is_none() && routes.is_none() => Ok(RootAsked::Here {
                    socket: at(socket),
                    asked: Asked::Pending,
                }),
                Some(host) if socket.is_none() => Ok(RootAsked::Remote {
                    host,
                    what: RootRemote::Pending,
                    authority: or_root(authority),
                    routes,
                }),
                _ => Err(mixed),
            }
        }
        // From the owner's machine, to the service on a host.
        "approve" | "grant" | "revoke" => {
            let authority = or_root(given.text("--authority")?);
            let routes = given.text("--routes")?;
            let (host, what) = match word.as_str() {
                "approve" => {
                    let [host, id] = given.exactly("a HOST, and the ID of what was asked there")?;
                    (host, RootRemote::Approve(id))
                }
                "grant" => {
                    let holder = given.text("--holder")?;
                    let seconds = given.seconds("--for")?.unwrap_or(86_400);
                    let [host, scope] = given.exactly("a HOST, and a SCOPE it declares")?;
                    let grant = RootRemote::Grant { scope, holder, seconds };
                    (host, grant)
                }
                _ => (given.one("a HOST")?, RootRemote::Revoke),
            };
            Ok(RootAsked::Remote {
                host,
                what,
                authority,
                routes,
            })
        }
        _ => Err(
            "provable root: it needs serve, ask, submit, pending, declared, show, status, approve, grant or revoke"
                .into(),
        ),
    }
}
