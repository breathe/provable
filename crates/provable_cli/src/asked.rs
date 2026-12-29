//! What was typed, read into a [`Request`] and carried out by the command (main.rs).
//! [`USAGE`] lists every command and its options. Each command's options are taken in one
//! function, here or in the file of its group; what they do and how the command exits is its
//! help (help.rs).

mod authority;
mod deploy;
mod machine;
mod root;
mod shell;
mod show;

pub use authority::AuthorityAsked;
pub use deploy::DeployRequest;
pub use machine::{CollectedCache, ServiceAsked, ServiceRequest};
pub use root::{RootAsked, RootRemote};
pub use shell::ShellAsked;
pub use show::{ChangeAsked, ShowAsked};

use crate::admit::AdmitOptions;
use crate::binary_cache::CacheOverride;
use crate::build::BuildOptions;
use crate::cache::{CacheConfig, DEFAULT_SLOT_LIMIT};
use crate::check::Options;
use crate::gate::GateOptions;
use crate::given::Given;
use crate::machine::told;
use crate::run::RunOptions;
use crate::subject::Of;
use provable_observation::observer::Asked;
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
       provable show taken|costs|keys|signal|evidence|attempt|run ...   what the records say, one view at a time
       provable shell [-- COMMAND ...]       the project's own environment
       provable guide docs                   how a repository's documents are kept
every command and its options; most are run by the jobs a machine keeps, and seldom typed:
       provable prove [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--recheck] [--then-recheck] [--observe | --observer PROGRAM | --no-observe] [--jobs N] [--target TARGET | --given VARIABLE=FOLDER ...] [CHECK ...]
       provable prove --due [--flake DIR] [--state DIR] [--cache DIR] [--observe | --observer PROGRAM | --no-observe] [--brief] [--jobs N]
       provable prove --recheck --budget SECONDS [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--observe | --observer PROGRAM | --no-observe] [--brief]
       provable run [--flake DIR] [--state DIR] [--cache DIR] CHECK [-- COMMAND ...]
       provable update [--flake DIR] [--state DIR] [--cache DIR] [CHECK ...]
       provable shell-env [--flake DIR] [--cache DIR] [--format FORMAT] [--within DIR ... | --last] [--deferred] [SHELL]
       provable shell-hook bash|fish|zsh [--cache DIR] DIR ...
       provable shell [--flake DIR] [--cache DIR] [--last] [SHELL] [-- COMMAND ...]
       provable prove --builds [--flake DIR] [--state DIR] [--staged | --rev REV] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [ENTRY ...]
       provable admit --only-judge [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--rev COMMIT] [--no-channel] [--taking | --waits WHY] [--request COMMIT] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] TARGET
       provable take [--flake DIR] [--state DIR] [--cache DIR] [--observe | --observer PROGRAM | --no-observe] [--brief] [--branch BRANCH] [--remote REMOTE] [--channel TARGET] --project PROJECT [--signed-by KEY ...] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] [--jobs N] INPUT TARGET
       provable gate [--flake DIR] [--remote REMOTE] [--branch BRANCH] [--target TARGET] [--wait SECONDS] [--observe | --observer PROGRAM | --no-observe] [--input INPUT --project PROJECT [--channel TARGET] [--signed-by KEY ...]] ...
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
       provable admit [--flake DIR] [--state DIR] [--cache DIR] [--observe | --observer PROGRAM | --no-observe] [--rev REV] [--attempt NAME] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--binary-cache URL] [--public-key KEY ...] [--authority NAME=FILE ...] [--wait SECONDS] [--hint HOST:PORT ...] [--jobs N] [--then-recheck] TARGET
       provable show evidence [--flake DIR] [--state DIR] [--rev COMMIT] [--shared] [--lean FILE] [--json] TARGET
       provable show run [--flake DIR] [--state DIR] [--json] RUN
       provable show attempt [--flake DIR] [--state DIR] [--json] TARGET [NAME]
       provable sample [--machine HOST] [--flake DIR] [--state DIR] [--deployment NAME] [--run RUN] [--kind KIND] [--after N] [--lines N] [--wait SECONDS] CHECK
       provable sample --report [--machine HOST] [--flake DIR] [--state DIR] [--deployment NAME] [--run RUN] CHECK
       provable show signal [--flake DIR] [--state DIR] [--runs N] [--json]
       provable admit --due [--remote REMOTE] [--branch BRANCH] [the options of admit]
       provable deploy want NAME [--repository DIR] --target TARGET --commit COMMIT --path PATH --command PROGRAM [--verify PROGRAM [--verify-detached]] [--verified-authority NAME] [--routes FILE] [--verified-remote REMOTE] [--approved-by KEY ...] [--approve-authority NAME] [--service NAME] [--from STORE] [--cache-authority NAME] [--log FILE] [--timeout SECONDS] [--retry-interval SECONDS]
       provable deploy want NAME --channel URL --project PROJECT --target TARGET --offer OFFER --system SYSTEM [--signed-by KEY ...] --command PROGRAM [the rest as above, but --commit and --path]
       provable deploy run NAME [--force] [--agent] [--observe | --observer PROGRAM | --no-observe]
       provable deploy approve NAME --id ID [--for SECONDS] [--authority NAME] [--routes FILE]
       provable deploy bless NAME --scope SCOPE [--for SECONDS] [--authority NAME] [--routes FILE]
       provable deploy confirm NAME --id ID [--by WHO]
       provable deploy revoke NAME [--by WHO]
       provable deploy undo NAME [--by WHO] [--observe | --observer PROGRAM | --no-observe]
       provable deploy verify NAME [--agent] [--observe | --observer PROGRAM | --no-observe]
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
       provable machine answer NAME --url URL --project PROJECT --target TARGET [--signed-by KEY ...] [--observe | --observer PROGRAM | --no-observe] [--capacity COUNT] [--interval SECONDS] [--state DIR] [--turns DIR]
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
    /// And what its checks are given in place of other checks' outputs.
    Check(Options, Option<String>, bool, crate::inputs::Given),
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
        cache: PathBuf,
        machines: Vec<String>,
        hints: Vec<String>,
        wait: u64,
        json: bool,
    },
    /// The recheck a run starts behind itself: passes tried again, for so long at most.
    Recheck(Options, std::time::Duration),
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

/// One turn of a repository's gate (`provable gate`): the takes, what is due, and the
/// admissions of what its branch brings, each by its own command.
pub struct GateTurn {
    pub flake: PathBuf,
    pub remote: String,
    pub branch: String,
    pub target: String,
    pub wait: Option<u64>,
    /// Who watches the runs its commands make.
    pub observer: Option<Asked>,
    pub inputs: Vec<GateInput>,
}

impl GateTurn {
    /// The words of each command of the turn, in order: a take may move the branch, which
    /// the admissions then judge. All that is said of the whole turn is said to each.
    pub fn commands(&self) -> Vec<Vec<String>> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<String>>();
        let flake = self.flake.display().to_string();
        let begun = |of: &[&str]| {
            let mut command = words(of);
            command.extend(words(&["--brief", "--flake", &flake]));
            command.extend(Asked::words(self.observer.as_ref()));
            command
        };
        let admission = |of: &[&str]| {
            let mut command = begun(of);
            command.extend(words(&["--branch", &self.branch, "--remote", &self.remote]));
            if let Some(wait) = self.wait {
                command.extend(words(&["--wait", &wait.to_string()]));
            }
            command
        };
        let mut commands: Vec<Vec<String>> = self
            .inputs
            .iter()
            .map(|input| {
                let mut take = admission(&["take"]);
                take.extend(words(&["--channel", &input.channel, "--project", &input.project]));
                for key in &input.signed_by {
                    take.extend(words(&["--signed-by", key]));
                }
                take.extend(words(&[&input.name, &self.target]));
                take
            })
            .collect();
        commands.push(begun(&["prove", "--due"]));
        commands.push(admission(&["admit", "--due"]));
        commands
    }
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

/// What `provable show` shows: each reads records and is typed only after `show`.
const SHOWN: [&str; 10] = [
    "due", "taken", "costs", "keys", "signal", "evidence", "attempt", "change", "board", "run",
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
        "status" => show::status(given).map(Request::Show),
        "converge" => converge(given),
        "sample" => show::sample(given),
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
        "shell-env" => shell::shell_env(given).map(Request::Shell),
        "shell-hook" => shell::shell_hook(given).map(Request::Shell),
        "guide" => match given.words()?.as_slice() {
            [subject] if subject == "docs" => Ok(Request::GuideDocs),
            _ => Err("provable guide: its one subject is docs".into()),
        },
        "mark" => mark(given),
        "root" => root::root(given).map(Request::Root),
        "deploy" | "authority" | "show" | "machine" => {
            let (word, given) = given.under();
            match first.as_str() {
                "deploy" => deploy::deploy(&word, given).map(Request::Deploy),
                "authority" => authority::authority(&word, given).map(Request::Authority),
                "show" => show::show(&word, given).map(Request::Show),
                _ => machine::machine(&word, given),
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
    let mut routes = crate::deploy::machine_routes(None)?;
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
fn told_to_look() -> Vec<String> {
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

/// Who watches what the command runs, when anyone does.
fn observer(given: &mut Given) -> Result<Option<Asked>, String> {
    let program = given.path("--observer")?.map(Asked::Program);
    let (asked, declined) = (given.flag("--observe"), given.flag("--no-observe"));
    if asked && !cfg!(target_os = "linux") {
        return Err(given.wrong(
            "--observe asks the machine's collector, and provable has one for Linux only: --observer PROGRAM names a program that observes here",
        ));
    }
    who_watches(asked, declined, program, Asked::collector_here()).map_err(|why| given.wrong(why))
}

/// Who watches a run, from what its command line says and the collector the machine has: that
/// collector, unless another program is named or the run is not to be watched. A collector
/// that is asked for by name and is not there is still asked, so that each step says why it
/// was not observed.
pub(crate) fn who_watches(
    asked: bool,
    declined: bool,
    program: Option<Asked>,
    here: Option<Asked>,
) -> Result<Option<Asked>, &'static str> {
    match (asked, declined, program) {
        (false, false, None) => Ok(here),
        (true, false, None) => Ok(Some(Asked::Collector(provable_observe::SOCKET.into()))),
        (false, false, program) => Ok(program),
        (false, true, None) => Ok(None),
        _ => Err("--observe, --observer and --no-observe each say who watches the run; give one"),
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
        observer: observer(given)?,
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
        given.nothing_more()?;
        return Ok(Request::Recheck(options, Duration::from_secs(budget)));
    }
    let mut options = checks(&mut given, true)?;
    options.recheck = recheck;
    options.of = of(&mut given)?;
    options.jobs = jobs(&mut given)?;
    let target = given.text("--target")?;
    let then_recheck = given.flag("--then-recheck");
    let inputs = given.all("--given")?;
    let inputs = crate::inputs::read(&inputs).map_err(|why| given.wrong(format!("--given: {why}")))?;
    if !inputs.is_empty() && target.is_some() {
        return Err(given
            .wrong("a --target requires what the commit names, and a run that is --given something is not of that"));
    }
    options.only = given.words()?;
    Ok(Request::Check(options, target, then_recheck, inputs))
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
        observer: observer(given)?,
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
            remote: given.text_or("--remote", "origin")?,
            branch: given.text_or("--branch", "main")?,
            now: machine::now() as i64,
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
        branch: given.text_or("--branch", "main")?,
        remote: given.text_or("--remote", "origin")?,
        channel: given.text_or("--channel", "main")?,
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
    let (target, checks) = given.one_and_more("a target")?;
    options.target = target;
    Ok(Request::Ask(options, checks, withdraws))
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
            channel: said.text_or("--channel", "main")?,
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
        remote: given.text_or("--remote", "origin")?,
        branch: given.text_or("--branch", "main")?,
        target: given.text_or("--target", "main")?,
        wait: given.seconds("--wait")?,
        observer: observer(&mut given)?,
        inputs,
    };
    given.nothing_more()?;
    Ok(Request::Gate(turn))
}

fn converge(mut given: Given) -> Result<Request, String> {
    let request = Request::Converge {
        cache: cache_root(given.path("--cache")?)?,
        machines: given.all("--machine")?,
        hints: hints(&mut given)?,
        wait: given.seconds("--wait")?.unwrap_or(0),
        json: given.flag("--json"),
    };
    given.nothing_more()?;
    Ok(request)
}

/// What running or updating checks by hand is given.
fn run(given: &mut Given) -> Result<RunOptions, String> {
    let (flake, state) = place(given)?;
    Ok(RunOptions {
        state,
        flake,
        check: String::new(),
        command: vec![],
        cache: cache(given, false)?,
    })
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
