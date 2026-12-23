//! `provable`: the command. It reads what was typed into a `Request` and carries it out
//! with the library. `USAGE` lists every command and its options; what each does and how it
//! exits is its help (`provable_cli::help`).

use provable_cli::admit::{AdmitOptions, Ended, Step, admit, admit_for};
use provable_cli::build::{BuildOptions, LockOutcome, build};
use provable_cli::cache::{CacheConfig, DEFAULT_SLOT_LIMIT};
use provable_cli::channel::Published;
use provable_cli::check::{Options, Report};
use provable_cli::deploy::{self, Deployment, Ran, RunOptions as DeployRunOptions, WaitOptions};
use provable_cli::gate::{GateOptions, gate};
use provable_cli::hook::{self, Format};
use provable_cli::nix::{CacheOverride, Nix, NixCli};
use provable_cli::run::{
    RunOptions, SHELL_VARIABLE, prepare_run, session, shell_env, stale_shell, start, start_session, update,
};
use provable_observation::observer::Asked;
use provable_steps::attempt::Came;
use std::path::PathBuf;

/// The variable naming this machine's binary cache for `build` and `gate`.
const BINARY_CACHE_VARIABLE: &str = "PROVABLE_BINARY_CACHE";
/// The variable naming how this machine has each authority: `NAME=FILE`, comma-separated.
const AUTHORITIES_VARIABLE: &str = "PROVABLE_AUTHORITIES";
/// The variable naming the machines this one tells to look when its gate asks for a build
/// or moves a channel: `host:port`, comma-separated.
const HINTS_VARIABLE: &str = "PROVABLE_HINTS";
/// The exit status of `provable prove` when nothing failed but a check said it could not
/// observe now (`notNow`): sysexits' "try again later".
const NOT_NOW: u8 = 75;
use std::process::ExitCode;

/// What `command` was asked could not be tried or read, and why.
fn fail(command: &str, why: impl std::fmt::Display) -> ExitCode {
    eprintln!("provable {command}: {why}");
    ExitCode::from(2)
}

/// `provable machine service …`.
enum ServiceRequest {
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

/// Whether only what needs attention is said: what did not pass, what is not met, and the
/// judgement. Set once, from the command line.
static BRIEF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn brief() -> bool {
    BRIEF.load(std::sync::atomic::Ordering::Relaxed)
}

/// What `provable show` shows, beside a change and the board: each reads records and is
/// typed only after `show`.
const SHOWN: &[&str] = &["due", "taken", "costs", "keys", "signal", "evidence", "attempt"];

/// The word a machine's upkeep commands are under: `provable machine gc`. No person types them
/// in ordinary use, and under one word the commands a person does type are the ones left
/// at the top.
const JOB: &str = "machine";

/// The commands under [`JOB`], read only after it.
const JOBS: &[&str] = &["answer", "gc", "hint", "service", "turn"];

/// What was typed, with [`JOB`] taken from its front when one of its commands follows it.
/// One typed by its bare name, or after the word `job` that came before, is refused with
/// the words that are read.
fn without_job(mut typed: Vec<String>) -> Result<Vec<String>, String> {
    match typed.first().map(String::as_str) {
        Some(JOB) => {}
        Some(bare) if JOBS.contains(&bare) => {
            return Err(format!(
                "unknown command {bare:?}: it is provable machine {bare}\n{USAGE}"
            ));
        }
        Some("job") => {
            return Err(format!(
                "unknown command \"job\": a machine's upkeep is provable machine {}\n{USAGE}",
                JOBS.join("|")
            ));
        }
        _ => return Ok(typed),
    }
    match typed.get(1).map(String::as_str) {
        Some(command) if JOBS.contains(&command) => {
            typed.remove(0);
            Ok(typed)
        }
        None => Err(USAGE.into()),
        Some(other) => Err(format!(
            "provable machine: {other:?} is not one of {}\n{USAGE}",
            JOBS.join(", ")
        )),
    }
}

const USAGE: &str = "usage, what a person types:
       provable prove [CHECK ...]            prove here what a change made due
       provable admit TARGET                 take a commit through every stage, or say what it waits on
       provable take INPUT TARGET            move the lock file to what an input's channel admitted, through this gate
       provable gate                         one turn of this repository's gate: take, prove what is due, admit what its branch brings
       provable status [DIR ...]            where each repository and this machine stand
       provable show change [COMMIT]         where one change stands, stage by stage, and what holds it
       provable ask TARGET [CHECK ...]       ask other machines for evidence of a commit, and go on
       provable show due TARGET              what a commit still lacks, what of it is asked for, and since when it is put off
       provable show taken|costs|keys|signal|evidence|attempt ...   what the records say, one view at a time
       provable shell [-- COMMAND ...]       the project's own environment
       provable guide docs                   how a repository's documents are kept
every command and its options; most are run by the jobs a machine keeps, and seldom typed:
       provable prove [--flake DIR] [--state DIR] [--cache DIR] [--staged | --rev REV] [--brief] [--cache-budget SIZE] [--cache-slot-limit SIZE] [--recheck] [--then-recheck] [--observe | --observer PROGRAM] [--jobs N] [--target TARGET] [CHECK ...]
       provable prove --due [--flake DIR] [--state DIR] [--cache DIR] [--brief] [--jobs N]
       provable prove --recheck --budget SECONDS [--flake DIR] [--state DIR] [--cache DIR] [--observe | --observer PROGRAM] [--brief]
       provable run [--flake DIR] [--state DIR] [--cache DIR] CHECK [-- COMMAND ...]
       provable update [--flake DIR] [--state DIR] [--cache DIR] [CHECK ...]
       provable shell-env [--flake DIR] [--cache DIR] [--format FORMAT] [--within DIR ...] [--deferred] [SHELL]
       provable shell-hook bash|fish|zsh [--cache DIR] DIR ...
       provable shell [--flake DIR] [--cache DIR] [SHELL] [-- COMMAND ...]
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
       provable deploy verify NAME [--agent]
       provable deploy status NAME
       provable deploy wait NAME [--commit COMMIT] [--verified] [--timeout SECONDS]
       provable authority seal|make-key [--helper PROGRAM] [--algorithm NAME [--presence]] --out FILE
       provable authority with NAME [--routes FILE] -- COMMAND ...
       provable authority audit [--routes FILE] [--flake DIR] [--state DIR] [--check]
       provable authority jwk NAME [--routes FILE]
       provable authority sync --machine NAME [--keys-only] [--flake DIR] [--routes FILE]
       provable authority endorse NAME --by AUTHORITY [--flake DIR] [--routes FILE]
       provable machine hint send HOST:PORT ...
       provable machine hint drain
       provable machine answer NAME --url URL --project PROJECT --target TARGET [--signed-by KEY ...] [--capacity COUNT] [--interval SECONDS] [--state DIR] [--turns DIR]
       provable machine turn NAME [--asked] [--holds NAME ...] [--capacity COUNT] [--interval SECONDS] [--turns DIR] -- COMMAND ...
       provable mark new [--marks DIR] [--planted WORDS]
       provable mark plant [--marks DIR] [--planted WORDS] FILE
       provable mark list [--marks DIR]
       provable mark scan [--marks DIR] FILE ...
       provable machine service restart launchd LABEL --plist FILE [--installed FILE] [--domain DOMAIN] [--running] [--settle SECONDS] [--if-running] [--program PATH] [--within SECONDS] [-- COMMAND ...]
       provable machine service remove launchd LABEL [--installed FILE] [--domain DOMAIN] [--within SECONDS]
       provable machine service stop launchd LABEL [--domain DOMAIN] [--program PATH] [--within SECONDS] [--holding]
       provable machine service return NAME [--holding]
       provable --help [all|COMMAND]";

enum Request {
    /// Make what a route keeps on this machine: seal a secret, or make a hardware key.
    Authority {
        make_key: bool,
        /// For `make-key`: the kind of key, when not the hardware's first kind.
        algorithm: Option<String>,
        /// For `make-key`: a key that signs only once its holder is present, each time.
        presence: bool,
        helper: Option<PathBuf>,
        out: PathBuf,
    },
    /// Make the declared keys this machine holds, and put their public keys in the lock.
    AuthoritySync {
        flake: PathBuf,
        routes: Option<String>,
        machine: String,
        /// Make the keys and leave the lock as it is.
        keys_only: bool,
    },
    /// Endorse a key in the lock with one it trusts.
    AuthorityEndorse {
        flake: PathBuf,
        routes: Option<String>,
        name: String,
        by: String,
    },
    /// Print a hardware key's public half as a JSON Web Key, for a vault's provider.
    AuthorityJwk {
        name: String,
        routes: Option<PathBuf>,
    },
    /// Report what this machine can act as beside what the flake asks for; change nothing.
    AuthorityAudit {
        routes: Option<PathBuf>,
        flake: PathBuf,
        state: Option<PathBuf>,
        /// Fail when a replaceable mechanism is still in use.
        check: bool,
    },
    /// Run a command as an authority of the binary cache's kind, and as nothing else of it.
    AuthorityWith {
        name: String,
        routes: Option<PathBuf>,
        command: Vec<String>,
    },
    /// With a target: only the checks it requires of this machine's system.
    /// And whether a recheck is started behind it once it has reported.
    /// And who watches the run, when it is to be watched.
    Check(Options, Option<String>, bool, Option<Asked>),
    /// Run the checks that run of themselves and are due, then collect the store if due.
    Due(Options),
    /// Admit each target that judges a branch, at the commit the branch names now.
    Landed(provable_cli::landed::Options, AdmitOptions),
    /// Root on a machine, approved by its owner's presence.
    Root(RootAsked),
    /// Answer what a gate elsewhere asked of this machine (`provable machine answer`).
    Answer(provable_cli::answer::Proves),
    /// Collect the store now, unless a run of provable's holds it; and a binary cache, when
    /// one is given and its collection is due.
    Gc {
        cache: PathBuf,
        binary_cache: Option<CollectedCache>,
    },
    /// Where one change stands: `show change`.
    Change {
        flake: PathBuf,
        state: Option<PathBuf>,
        cache: Option<PathBuf>,
        target: Option<String>,
        commit: String,
        /// For `show board`: how many of the newest changes the page shows.
        board: Option<usize>,
        machines: Vec<String>,
        takers: Vec<String>,
        signed_by: Vec<String>,
        wait: u64,
        json: bool,
    },
    /// Where the time of the checks recorded in a state folder goes, or what each run of
    /// one of them cost.
    Costs {
        check: Option<String>,
        state: PathBuf,
        runs: usize,
        json: bool,
    },
    /// How right each check's key has been, from what a state folder recorded.
    Keys {
        state: PathBuf,
        runs: usize,
        json: bool,
    },
    /// The recheck a run starts behind itself: passes tried again, for so long at most.
    Recheck(Options, std::time::Duration, Option<Asked>),
    Build(BuildOptions),
    /// Take the newest admitted commit of an input through this repository's own target.
    Take(provable_cli::take::TakeOptions, AdmitOptions),
    /// Judge a commit; for a machine that proves for a gate elsewhere, of the request given.
    Judge(GateOptions, Option<String>),
    /// Ask other machines for checks of a commit, or withdraw what was asked.
    Ask(GateOptions, Vec<String>, bool),
    /// Where each check a target requires of a commit stands: `show due`.
    Outstanding(GateOptions),
    /// Say only that this machine has taken a request for its part of a commit.
    /// Or, given what it waits on, that it has the request and has not begun.
    /// Last, the request it is, when that names checks.
    Taking(GateOptions, Option<String>, Option<String>),
    /// The records behind a commit, read together; and a file to write the chain to as a
    /// Lean term.
    /// The options, the file Lean is given the chain in, and whether it is said as JSON.
    Evidence(provable_cli::evidence::Options, Option<PathBuf>, bool),
    /// Whether a recheck follows, and what the attempt is called.
    Admit(AdmitOptions, bool, Option<String>),
    Attempt {
        flake: PathBuf,
        state: PathBuf,
        target: String,
        name: Option<String>,
        json: bool,
    },
    Run(RunOptions),
    /// The checks whose generated files to write into the working tree; all when empty.
    Update(RunOptions, Vec<String>),
    ShellEnv {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// The language of the lines; POSIX `export` lines when `None`.
        format: Option<Format>,
        /// The folders whose projects a prompt loads the shell of; not a prompt when empty.
        within: Vec<PathBuf>,
        /// Print one line that loads the shell each time it is evaluated.
        deferred: bool,
    },
    ShellHook {
        shell: provable_cli::hook::Shell,
        within: Vec<PathBuf>,
        cache: PathBuf,
    },
    Shell {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
        /// The command to start; the caller's own shell when empty.
        command: Vec<String>,
    },
    Deploy(DeployRequest),
    /// Read a check's step, while it runs or after, aimed by a selector.
    Sample(provable_cli::sample::Asked),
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
    /// How long the newest runs took to say something, and where that time went.
    Signal {
        state: PathBuf,
        runs: usize,
        json: bool,
    },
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
    /// Print the rules a repository's documents keep.
    GuideDocs,
    /// Tell machines to look.
    HintSend(Vec<String>),
    /// Take the hints waiting on the socket this was started with.
    HintDrain,
    Turn(provable_cli::turn::Asked, Vec<String>),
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
}

/// A service request, and whether whoever asks already holds the service's turn.
struct ServiceAsked {
    request: ServiceRequest,
    holding: bool,
}

#[allow(clippy::large_enum_variant)]
enum DeployRequest {
    Want(Deployment),
    /// As `Want`, with the commit and the path read from a channel when it is asked.
    WantOffered(Deployment, provable_cli::offered::From, Option<String>),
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
}

/// `provable authority seal|make-key [--helper PROGRAM] --out FILE`.
fn parse_authority(mut args: impl Iterator<Item = String>) -> Result<Request, String> {
    let make_key = match args.next().as_deref() {
        Some("seal") => false,
        Some("make-key") => true,
        Some("jwk") => {
            let name = args
                .next()
                .filter(|name| !name.starts_with('-'))
                .ok_or(format!("provable authority jwk needs an authority's name\n{USAGE}"))?;
            let routes = match args.next().as_deref() {
                None => None,
                Some("--routes") => Some(PathBuf::from(args.next().ok_or("--routes needs a file")?)),
                Some(other) => return Err(format!("provable authority jwk: unexpected {other:?}\n{USAGE}")),
            };
            return Ok(Request::AuthorityJwk { name, routes });
        }
        Some(word @ ("sync" | "endorse")) => {
            let word = word.to_owned();
            let (mut flake, mut routes, mut machine, mut by, mut name) = (PathBuf::from("."), None, None, None, None);
            let mut keys_only = false;
            while let Some(arg) = args.next() {
                let mut value = |what: &str| args.next().ok_or(format!("{arg} needs {what}"));
                match arg.as_str() {
                    "--flake" => flake = PathBuf::from(value("a folder")?),
                    "--routes" => routes = Some(value("a file")?),
                    "--machine" if word == "sync" => machine = Some(value("a name")?),
                    "--keys-only" if word == "sync" => keys_only = true,
                    "--by" if word == "endorse" => by = Some(value("an authority")?),
                    other if !other.starts_with('-') && word == "endorse" && name.is_none() => name = Some(arg),
                    other => return Err(format!("provable authority {word}: unexpected {other:?}\n{USAGE}")),
                }
            }
            return Ok(match word.as_str() {
                "sync" => Request::AuthoritySync {
                    flake,
                    routes,
                    keys_only,
                    machine: machine.ok_or(format!("provable authority sync needs --machine NAME\n{USAGE}"))?,
                },
                _ => Request::AuthorityEndorse {
                    flake,
                    routes,
                    name: name.ok_or(format!("provable authority endorse needs an authority's name\n{USAGE}"))?,
                    by: by.ok_or(format!("provable authority endorse needs --by AUTHORITY\n{USAGE}"))?,
                },
            });
        }
        Some("audit") => {
            let (mut routes, mut flake, mut state, mut check) = (None, PathBuf::from("."), None, false);
            while let Some(arg) = args.next() {
                let mut value = |what: &str| args.next().map(PathBuf::from).ok_or(format!("{arg} needs {what}"));
                match arg.as_str() {
                    "--check" => check = true,
                    "--routes" => routes = Some(value("a file")?),
                    "--flake" => flake = value("a folder")?,
                    "--state" => state = Some(value("a folder")?),
                    other => return Err(format!("provable authority audit: unexpected {other:?}\n{USAGE}")),
                }
            }
            return Ok(Request::AuthorityAudit {
                routes,
                flake,
                state,
                check,
            });
        }
        Some("with") => {
            let name = args
                .next()
                .filter(|name| !name.starts_with('-'))
                .ok_or(format!("provable authority with needs an authority's name\n{USAGE}"))?;
            let mut routes = None;
            loop {
                match args.next().as_deref() {
                    Some("--routes") => routes = Some(PathBuf::from(args.next().ok_or("--routes needs a file")?)),
                    Some("--") => break,
                    _ => {
                        return Err(format!(
                            "provable authority with NAME [--routes FILE] -- COMMAND\n{USAGE}"
                        ));
                    }
                }
            }
            let command: Vec<String> = args.collect();
            if command.is_empty() {
                return Err(format!("-- needs a command\n{USAGE}"));
            }
            return Ok(Request::AuthorityWith { name, routes, command });
        }
        _ => {
            return Err(format!(
                "provable authority needs seal, make-key, with, audit, jwk, sync or endorse\n{USAGE}"
            ));
        }
    };
    let (mut helper, mut out, mut algorithm, mut presence) = (None, None, None, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--helper" => helper = Some(PathBuf::from(args.next().ok_or("--helper needs a program")?)),
            "--out" => out = Some(PathBuf::from(args.next().ok_or("--out needs a file")?)),
            "--algorithm" if make_key => algorithm = Some(args.next().ok_or("--algorithm needs a name")?),
            "--presence" if make_key => presence = true,
            other => return Err(format!("provable authority: unexpected {other:?}\n{USAGE}")),
        }
    }
    if presence && algorithm.is_none() {
        return Err(format!(
            "provable authority: --presence is for a key of --algorithm {}, which an approval is signed with\n{USAGE}",
            provable_trust::algorithms::COSIGN
        ));
    }
    Ok(Request::Authority {
        make_key,
        algorithm,
        presence,
        helper,
        out: out.ok_or("provable authority needs --out FILE")?,
    })
}

/// Seal the secret on standard input into `out`, or make a hardware key and keep its handle
/// there, with the machine's helper: the one given, or the one its routes file names. What
/// to write in the routes file for it is printed.
fn authority(
    make_key: bool,
    algorithm: Option<&str>,
    presence: bool,
    helper: Option<PathBuf>,
    out: &std::path::Path,
) -> Result<(), String> {
    use std::io::Read;
    let program = match helper {
        Some(program) => program,
        None => {
            let named = provable_cli::machine::told(AUTHORITIES_VARIABLE).unwrap_or_default();
            let routes = if named.starts_with('/') && !named.contains('=') {
                provable_trust::Routes::read(std::path::Path::new(&named))?
            } else {
                provable_trust::Routes::default()
            };
            routes.helper.ok_or(format!(
                "no helper: give --helper PROGRAM, or name in {AUTHORITIES_VARIABLE} a routes file that has one"
            ))?
        }
    };
    let helper = provable_trust::hardware::Helper { program };
    let out = std::path::absolute(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let form = if make_key {
        let (handle, public) = match (algorithm, presence) {
            (Some(algorithm), true) => helper.make_key_asking(algorithm)?,
            (Some(algorithm), false) => helper.make_key_of(algorithm)?,
            (None, _) => helper.make_key()?,
        };
        provable_trust::hardware::keep(&out, handle.as_bytes())?;
        println!("{public}");
        "hardware"
    } else {
        let mut secret = vec![];
        std::io::stdin()
            .read_to_end(&mut secret)
            .map_err(|e| format!("the secret on standard input: {e}"))?;
        provable_trust::hardware::keep(&out, &helper.seal(&secret)?)?;
        "sealed"
    };
    println!("{}", serde_json::json!({ "form": form, "source": out }));
    Ok(())
}

/// This machine's routes: the file given, or what the variable holds or names.
fn machine_routes(file: Option<PathBuf>) -> Result<provable_trust::Routes, String> {
    let named = match file {
        Some(file) => file.display().to_string(),
        None => provable_cli::machine::told(AUTHORITIES_VARIABLE).unwrap_or_default(),
    };
    if named.starts_with('/') && !named.contains('=') {
        provable_trust::Routes::read(std::path::Path::new(&named))
    } else {
        provable_trust::Routes::parse(&named).map_err(|e| format!("{AUTHORITIES_VARIABLE}: {e}"))
    }
}

/// Run `command` with the authority `name` as its only credentials for an S3-compatible
/// store, had for as long as the command runs; its exit status.
fn authority_with(name: &str, routes: Option<PathBuf>, command: &[String]) -> Result<ExitCode, String> {
    let acquired = machine_routes(routes)?
        .acquire(name)
        .map_err(|refusal| refusal.to_string())?;
    let mut child = std::process::Command::new(&command[0]);
    child.args(&command[1..]);
    provable_trust::deliver(&mut child, Some(&acquired));
    let status = child.status().map_err(|e| format!("{}: {e}", command[0]))?;
    // Held until here: a sealed secret is there for the command and gone after it.
    drop(acquired);
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// What this machine can act as, beside what the flake at `flake` asks for and what the steps
/// recorded under `state` used: printed, and nothing changed.
fn authority_audit(routes: Option<PathBuf>, flake: &std::path::Path, state: Option<PathBuf>) -> Result<usize, String> {
    use provable_cli::audit::{Declared, Use, audit, last_uses};
    use provable_cli::nix::Nix;
    let routes = machine_routes(routes)?;
    let nix = provable_cli::nix::NixCli;
    let reference = nix.resolve(flake)?.reference;
    let mut declared = Declared::default();
    for (name, target) in nix.targets(&reference)? {
        let has_channel = target.has_channel();
        for (authority, by) in [
            (target.channel_authority, "channelAuthority"),
            (target.channel_cosigner, "channelCosigner"),
            (target.pass_authority, "passAuthority"),
        ] {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.targets.{name}.{by}"),
                    algorithm: None,
                });
            }
        }
        let list = format!("provable.targets.{name}.channelKeys");
        // A target that publishes a channel and pins no key for it publishes it unsigned.
        if has_channel && target.channel_keys.is_empty() {
            declared.unpinned.push(list.clone());
        }
        declared
            .keys
            .extend(target.channel_keys.into_iter().map(|key| (list.clone(), key)));
        let list = format!("provable.targets.{name}.passKeys");
        declared
            .keys
            .extend(target.pass_keys.into_iter().map(|key| (list.clone(), key)));
    }
    if let Some(cache) = nix.builds(&reference, &nix.system()?)?.binary_cache {
        let uses = [
            (cache.read_authority, "readAuthority", None),
            (cache.write_authority, "writeAuthority", None),
            (
                cache.sign_authority,
                "signAuthority",
                Some("ed25519 (a Nix signing key)"),
            ),
        ];
        for (authority, by, algorithm) in uses {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.binaryCache.{by}"),
                    algorithm: algorithm.map(str::to_owned),
                });
            }
        }
        let list = "provable.binaryCache.publicKeys".to_owned();
        declared
            .keys
            .extend(cache.public_keys.into_iter().map(|key| (list.clone(), key)));
    }
    let state = state.unwrap_or_else(|| flake.join(".provable"));
    let (mut uses, unread) = last_uses(&state);
    // A channel's signature is on the channel's own commit, not on a step: the newest commit
    // of each channel says whether its authority signed it, and when.
    for (name, target) in nix.targets(&reference)? {
        let Some(authority) = &target.channel_authority else {
            continue;
        };
        let Ok(public) = routes.public_key(authority) else {
            continue;
        };
        let Ok(Some((at, _))) = provable_cli::channel::current(flake, &name) else {
            continue;
        };
        if provable_cli::channel::signed_by(flake, &at, &[public]).unwrap_or(false) {
            let when = provable_cli::git::git(flake, &["log", "-1", "--format=%cI", &at]).unwrap_or_default();
            uses.insert(
                authority.clone(),
                (when, format!("{} at {at}", provable_cli::channel::reference(&name))),
            );
        }
    }
    let variables: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    let report = audit(&routes, &declared, &uses, &variables, &|authority| {
        routes.public_key(authority)
    });
    print!("{report}");
    if let Some(unread) = unread.said() {
        println!("last used, as far as the records could be read: {unread}");
    }
    Ok(report.replaceable.len())
}

/// `provable deploy …`: its own words and options.
fn parse_deploy(mut args: impl Iterator<Item = String>) -> Result<Request, String> {
    let sub = args.next().ok_or(format!(
        "provable deploy needs want, run, verify, status, wait, approve, bless, confirm or revoke\n{USAGE}"
    ))?;
    // The word this had is no command.
    if let Some(now) = match sub.as_str() {
        "qualify" => Some("verify"),
        _ => None,
    } {
        return Err(format!(
            "unknown provable deploy command {sub:?}: it is provable deploy {now}\n{USAGE}"
        ));
    }
    let name = args
        .next()
        .filter(|n| !n.starts_with('-'))
        .ok_or(format!("provable deploy {sub} needs a deployment name\n{USAGE}"))?;
    let mut value = std::collections::BTreeMap::<String, String>::new();
    let (mut force, mut agent, mut verified, mut verify_detached) = (false, false, false, false);
    let mut approved_by = vec![];
    let mut signed_by = vec![];
    while let Some(arg) = args.next() {
        match (sub.as_str(), arg.as_str()) {
            ("want", "--approved-by") => approved_by.push(args.next().ok_or("--approved-by needs a key")?),
            ("want", "--signed-by") => signed_by.push(args.next().ok_or("--signed-by needs a key")?),
            (
                "want",
                "--repository"
                | "--channel"
                | "--project"
                | "--offer"
                | "--system"
                | "--target"
                | "--commit"
                | "--path"
                | "--command"
                | "--verify"
                | "--log"
                | "--timeout"
                | "--retry-interval"
                | "--verified-authority"
                | "--routes"
                | "--approve-authority"
                | "--service"
                | "--from"
                | "--cache-authority"
                | "--verified-remote",
            )
            | ("approve", "--id" | "--for" | "--authority" | "--routes")
            | ("bless", "--scope" | "--for" | "--authority" | "--routes")
            | ("confirm", "--id" | "--by")
            | ("revoke", "--by")
            | ("wait", "--commit" | "--timeout") => {
                let v = args.next().ok_or(format!("{arg} needs a value"))?;
                value.insert(arg.trim_start_matches('-').to_owned(), v);
            }
            ("run", "--force") => force = true,
            ("want", "--verify-detached") => verify_detached = true,
            ("run" | "verify", "--agent") => agent = true,
            ("wait", "--verified") => verified = true,
            (_, other) => return Err(format!("provable deploy {sub}: unexpected {other:?}\n{USAGE}")),
        }
    }
    // What is wanted is told (`--commit` and `--path`) or read from a channel (`--channel`,
    // with the offer and the system): one or the other.
    let from = match value.remove("channel") {
        None if !signed_by.is_empty()
            || ["project", "offer", "system"]
                .iter()
                .any(|key| value.contains_key(*key)) =>
        {
            return Err(format!(
                "provable deploy want: --signed-by, --project, --offer and --system are for a channel (--channel)\n{USAGE}"
            ));
        }
        None => None,
        Some(_) if value.contains_key("commit") || value.contains_key("path") => {
            return Err(format!(
                "provable deploy want: --channel says what is wanted, so it takes no --commit and no --path\n{USAGE}"
            ));
        }
        Some(url) => {
            let mut need = |key: &str| {
                value
                    .remove(key)
                    .ok_or(format!("provable deploy want --channel needs --{key}"))
            };
            Some(provable_cli::offered::From {
                url,
                project: need("project")?,
                offer: need("offer")?,
                system: need("system")?,
                target: value
                    .get("target")
                    .cloned()
                    .ok_or("provable deploy want needs --target")?,
                signed_by,
            })
        }
    };
    let mut take = |key: &str| value.remove(key).ok_or(format!("provable deploy want needs --{key}"));
    let told = |key: &str, value: Result<String, String>| match &from {
        Some(_) => Ok(String::new()),
        None => value.map_err(|_| format!("provable deploy want needs --{key}, or --channel")),
    };
    let request = match sub.as_str() {
        "want" => {
            let wanted = Deployment {
                repository: take("repository").ok(),
                target: take("target")?,
                commit: told("commit", take("commit"))?,
                path: told("path", take("path"))?,
                command: take("command")?,
                verify: value.remove("verify"),
                verify_detached,
                verified_authority: value.remove("verified-authority"),
                routes: value.remove("routes"),
                verified_remote: value.remove("verified-remote"),
                approved_by,
                approve_authority: value.remove("approve-authority"),
                service: value.remove("service"),
                from: value.remove("from"),
                from_authority: value.remove("cache-authority"),
                nar_hash: None,
                retry_interval: match value.remove("retry-interval") {
                    Some(t) => Some(
                        t.parse()
                            .map_err(|_| format!("--retry-interval {t:?} is not a number of seconds"))?,
                    ),
                    None => None,
                },
                state: deploy::STATE,
                log: value.remove("log"),
                timeout: match value.remove("timeout") {
                    Some(t) => Some(
                        t.parse()
                            .map_err(|_| format!("--timeout {t:?} is not a number of seconds"))?,
                    ),
                    None => None,
                },
                name,
            };
            match from {
                // Where the path is fetched from is this machine's to say (`--from`); with
                // nothing said, the channel's record is asked.
                Some(from) => {
                    let store = wanted.from.clone();
                    DeployRequest::WantOffered(wanted, from, store)
                }
                None => DeployRequest::Want(wanted),
            }
        }
        "run" => DeployRequest::Run(name, DeployRunOptions { agent, force }),
        "verify" => DeployRequest::Verify(name, agent),
        "status" => DeployRequest::Status(name),
        "approve" | "bless" => {
            let blessing = sub == "bless";
            let key = if blessing { "scope" } else { "id" };
            DeployRequest::Authorize {
                covers: value
                    .remove(key)
                    .ok_or(format!("provable deploy {sub} needs --{key}"))?,
                seconds: match value.remove("for") {
                    Some(t) => Some(
                        t.parse()
                            .map_err(|_| format!("--for {t:?} is not a number of seconds"))?,
                    ),
                    None => None,
                },
                authority: value.remove("authority"),
                routes: value.remove("routes"),
                blessing,
                name,
            }
        }
        "confirm" => DeployRequest::Confirm {
            id: value.remove("id").ok_or("provable deploy confirm needs --id")?,
            by: value.remove("by"),
            name,
        },
        "revoke" => DeployRequest::Revoke(name, value.remove("by")),
        "wait" => DeployRequest::Wait(
            name,
            WaitOptions {
                commit: value.remove("commit"),
                verified,
                timeout: std::time::Duration::from_secs(match value.remove("timeout") {
                    Some(t) => t
                        .parse()
                        .map_err(|_| format!("--timeout {t:?} is not a number of seconds"))?,
                    None => 900,
                }),
                poll: std::time::Duration::from_secs(2),
            },
        ),
        other => return Err(format!("unknown provable deploy command {other:?}\n{USAGE}")),
    };
    Ok(Request::Deploy(request))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Request, String> {
    let mut words: Vec<String> = args.collect();
    // `prove` runs what is due, and has two more forms for what a machine does of itself:
    // `--due`, the checks whose time has come, and `--recheck --budget SECONDS`, passes
    // tried again where nothing waits. Each is a kind of run of its own inside, read below
    // by that kind's word, which is no command to type.
    let has = |words: &[String], flag: &str| words.iter().any(|word| word == flag);
    match words.first().map(String::as_str) {
        Some("prove") if has(&words, "--due") => {
            words.retain(|word| word != "--due");
            words[0] = "due".into();
        }
        // A build is a computation as a check is: `--builds` proves the flake's builds, by
        // name or all of them, and shares what it built.
        Some("prove") if has(&words, "--builds") => {
            words.retain(|word| word != "--builds");
            words[0] = "build".into();
        }
        Some("prove") if has(&words, "--budget") => {
            words.retain(|word| word != "--recheck");
            words[0] = "recheck".into();
        }
        // Admitting is a judgement, and `admit` proves first what is due so that there is
        // something to judge. Told to only judge, it runs and builds nothing: the gate.
        Some("admit") if has(&words, "--only-judge") => {
            words.retain(|word| word != "--only-judge");
            words[0] = "judge".into();
        }
        Some(word @ ("due" | "recheck" | "judge" | "build")) => {
            let typed = match word {
                "due" => "prove --due",
                "recheck" => "prove --recheck --budget SECONDS",
                "build" => "prove --builds",
                _ => "admit --only-judge TARGET",
            };
            return Err(format!("unknown command {word:?}: it is provable {typed}\n{USAGE}"));
        }
        Some("gate") => return parse_gate(words.into_iter().skip(1)),
        _ => {}
    }
    parse_as(words.into_iter(), false)
}

/// One turn of a repository's gate (`provable gate`): the takes, what is due, and the
/// admissions of what its branch brings, each by its own command.
struct GateTurn {
    flake: PathBuf,
    remote: String,
    branch: String,
    target: String,
    wait: Option<String>,
    inputs: Vec<GateInput>,
}

/// An input a gate takes.
struct GateInput {
    name: String,
    /// The target of the input's whose channel is read.
    channel: String,
    /// The project that channel must name. Empty until it is read: `--project` follows
    /// `--input`, and a turn with an input that has none is refused.
    project: String,
    /// The keys it must be signed by.
    signed_by: Vec<String>,
}

fn parse_gate(mut args: impl Iterator<Item = String>) -> Result<Request, String> {
    let wrong = |what: &str| format!("provable gate: {what}\n{USAGE}");
    let mut turn = GateTurn {
        flake: PathBuf::from("."),
        remote: "origin".into(),
        branch: "main".into(),
        target: "main".into(),
        wait: None,
        inputs: vec![],
    };
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or_else(|| wrong(&format!("{flag} needs a value")));
        // What follows an input says of that input.
        let no_input = |flag: &str| wrong(&format!("{flag} says of an input, and follows --input"));
        match arg.as_str() {
            "--flake" => turn.flake = PathBuf::from(value("--flake")?),
            "--remote" => turn.remote = value("--remote")?,
            "--branch" => turn.branch = value("--branch")?,
            "--target" => turn.target = value("--target")?,
            "--wait" => turn.wait = Some(value("--wait")?),
            "--input" => turn.inputs.push(GateInput {
                name: value("--input")?,
                channel: "main".into(),
                project: String::new(),
                signed_by: vec![],
            }),
            of @ ("--channel" | "--project" | "--signed-by") => {
                let said = value(of)?;
                let input = turn.inputs.last_mut().ok_or_else(|| no_input(of))?;
                match of {
                    "--channel" => input.channel = said,
                    "--project" => input.project = said,
                    _ => input.signed_by.push(said),
                }
            }
            other => return Err(wrong(&format!("unexpected {other:?}"))),
        }
    }
    if let Some(input) = turn.inputs.iter().find(|input| input.project.is_empty()) {
        return Err(wrong(&format!(
            "--input {} needs --project, the name that input's flake declares (provable.project)",
            input.name
        )));
    }
    Ok(Request::Gate(turn))
}

/// Whether `command` reads or writes the binary cache, so takes the options that say how this
/// machine has it.
fn uses_cache(command: &str) -> bool {
    matches!(command, "build" | "judge" | "admit" | "take" | "ask" | "outstanding")
}

/// `shown` says the words came after `show`: a view is read only there.
fn parse_as(mut args: impl Iterator<Item = String>, shown: bool) -> Result<Request, String> {
    let first = args.next();
    if let Some(view) = first
        .as_deref()
        .filter(|word| SHOWN.contains(word) && *word != "due" && !shown)
    {
        return Err(format!("unknown command {view:?}: it is provable show {view}\n{USAGE}"));
    }
    let command = match first {
        Some(c) if c == "outstanding" && shown => c,
        Some(c)
            if matches!(
                c.as_str(),
                "ask"
                    | "prove"
                    | "due"
                    | "recheck"
                    | "build"
                    | "judge"
                    | "admit"
                    | "take"
                    | "evidence"
                    | "attempt"
                    | "run"
                    | "update"
                    | "shell-env"
                    | "shell"
                    | "shell-hook"
            ) =>
        {
            c
        }
        // The reports that read a repository's records are views of one command: `show
        // costs` is `costs`, with its options.
        Some(c) if c == "show" => {
            let mut args = args.peekable();
            if matches!(args.peek().map(String::as_str), Some("change" | "board")) {
                // The board is the same reading, for the newest changes, as a page.
                let board = args.next().as_deref() == Some("board");
                let view = if board { "board" } else { "change" };
                let wrong = |what: &str| format!("provable show {view}: {what}\n{USAGE}");
                let (mut flake, mut state, mut cache, mut target) = (PathBuf::from("."), None, None, None);
                let (mut commit, mut machines, mut wait, mut json) = (None, vec![], 0u64, false);
                let (mut takers, mut signed_by) = (vec![], vec![]);
                let mut changes = 10usize;
                while let Some(arg) = args.next() {
                    let mut value = |what: &str| args.next().ok_or_else(|| wrong(&format!("{arg} needs {what}")));
                    match arg.as_str() {
                        "--json" => json = true,
                        "--flake" => flake = PathBuf::from(value("a folder")?),
                        "--state" => state = Some(PathBuf::from(value("a folder")?)),
                        "--cache" => cache = Some(PathBuf::from(value("a folder")?)),
                        "--target" => target = Some(value("a target's name")?),
                        "--machine" => machines.push(value("a machine, as ssh reaches it")?),
                        "--taker" => takers.push(value("a repository: a folder, or an address Git fetches")?),
                        "--signed-by" => signed_by.push(value("an SSH public key")?),
                        "--changes" if board => {
                            let given = value("a number")?;
                            changes =
                                given.parse().ok().filter(|changes| *changes > 0).ok_or_else(|| {
                                    wrong(&format!("--changes takes a number above 0, not {given:?}"))
                                })?;
                        }
                        "--wait" if !board => {
                            let given = value("a number of seconds")?;
                            wait = given
                                .parse()
                                .map_err(|_| wrong(&format!("--wait takes a number of seconds, not {given:?}")))?;
                        }
                        other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
                        other if commit.is_none() => commit = Some(other.to_owned()),
                        other => return Err(wrong(&format!("one commit at a time, and {other:?} is a second"))),
                    }
                }
                return Ok(Request::Change {
                    flake,
                    state,
                    cache,
                    target,
                    commit: commit.unwrap_or_else(|| "HEAD".into()),
                    board: board.then_some(changes),
                    machines,
                    takers,
                    signed_by,
                    wait,
                    json,
                });
            }
            let view = args
                .next()
                .filter(|view| SHOWN.contains(&view.as_str()))
                .ok_or_else(|| {
                    format!(
                        "provable show: it shows one of {}, with that view's options\n{USAGE}",
                        SHOWN.join(", ")
                    )
                })?;
            // `due` alone is a run's name, of `prove --due`.
            let view = if view == "due" { "outstanding".to_owned() } else { view };
            let rest: Vec<String> = std::iter::once(view).chain(args).collect();
            return parse_as(rest.into_iter(), true);
        }
        Some(c) if c == "deploy" => return parse_deploy(args),
        Some(c) if c == "authority" => return parse_authority(args),
        Some(c) if c == "service" => {
            let wrong = |what: &str| format!("provable machine service: {what}\n{USAGE}");
            let action = args.next().unwrap_or_default();
            if action == "return" {
                let name = args
                    .next()
                    .filter(|name| !name.starts_with('-'))
                    .ok_or_else(|| wrong("return takes the name of a service"))?;
                let holding = match args.next().as_deref() {
                    None => false,
                    Some("--holding") => true,
                    Some(other) => return Err(wrong(&format!("unexpected {other:?}"))),
                };
                return Ok(Request::ServiceReturn { name, holding });
            }
            let manager = args.next().unwrap_or_default();
            let name = args
                .next()
                .filter(|name| !name.starts_with('-'))
                .ok_or_else(|| wrong("it takes restart, stop or remove, launchd, and a label; or return and a name"))?;
            let (mut plist, mut installed, mut domain) = (None, None, None);
            let mut program: Option<PathBuf> = None;
            let (mut running, mut if_running) = (false, false);
            let mut holding = false;
            let (mut within, mut settle) = (30u64, 2u64);
            let mut while_stopped: Option<Vec<String>> = None;
            while let Some(arg) = args.next() {
                let mut value = |what: &str| args.next().ok_or_else(|| wrong(&format!("{arg} needs {what}")));
                let seconds = |given: String, option: &str| {
                    given
                        .parse::<u64>()
                        .map_err(|_| wrong(&format!("{option} takes a number of seconds, not {given:?}")))
                };
                match arg.as_str() {
                    "--plist" => plist = Some(PathBuf::from(value("a file")?)),
                    "--installed" => installed = Some(PathBuf::from(value("a file")?)),
                    "--domain" => domain = Some(value("a launchd domain")?),
                    "--program" => program = Some(PathBuf::from(value("the program's place")?)),
                    "--running" => running = true,
                    "--if-running" => if_running = true,
                    "--holding" => holding = true,
                    "--within" => within = seconds(value("a number of seconds")?, "--within")?,
                    "--settle" => settle = seconds(value("a number of seconds")?, "--settle")?,
                    // What follows is the command to run while the agent is stopped.
                    "--" => {
                        let command: Vec<String> = args.by_ref().collect();
                        if command.is_empty() {
                            return Err(wrong("-- needs a command"));
                        }
                        while_stopped = Some(command);
                    }
                    other => return Err(wrong(&format!("unexpected {other:?}"))),
                }
            }
            let within = std::time::Duration::from_secs(within);
            let request = match (action.as_str(), manager.as_str()) {
                ("restart", "launchd") => ServiceRequest::Restart {
                    label: name,
                    plist: plist.ok_or_else(|| wrong("restart launchd needs --plist FILE"))?,
                    installed,
                    domain,
                    running: running.then(|| std::time::Duration::from_secs(settle)),
                    if_running,
                    while_stopped,
                    program,
                    within,
                },
                ("remove", "launchd") => ServiceRequest::Remove {
                    label: name,
                    installed,
                    domain,
                    within,
                },
                ("stop", "launchd") => ServiceRequest::Stop {
                    label: name,
                    domain,
                    program,
                    within,
                },
                _ => {
                    return Err(wrong("it takes restart launchd, stop launchd or remove launchd"));
                }
            };
            return Ok(Request::Service(ServiceAsked { request, holding }));
        }
        Some(c) if c == "signal" => {
            let wrong = |what: &str| format!("provable show signal: {what}\n{USAGE}");
            let (mut flake, mut state, mut runs, mut json) =
                (PathBuf::from("."), None, provable_cli::signal::RUNS, false);
            while let Some(arg) = args.next() {
                let mut value = |what: &str| args.next().ok_or_else(|| wrong(&format!("{arg} needs {what}")));
                match arg.as_str() {
                    "--flake" => flake = PathBuf::from(value("a directory")?),
                    "--state" => state = Some(PathBuf::from(value("a directory")?)),
                    "--runs" => {
                        let given = value("a number of runs")?;
                        runs = given
                            .parse::<usize>()
                            .ok()
                            .filter(|runs| *runs > 0)
                            .ok_or_else(|| wrong(&format!("--runs takes a number above 0, not {given:?}")))?;
                    }
                    "--json" => json = true,
                    other => return Err(wrong(&format!("unexpected {other:?}"))),
                }
            }
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            return Ok(Request::Signal { state, runs, json });
        }
        Some(c) if c == "taken" => {
            let wrong = |what: &str| format!("provable show taken: {what}\n{USAGE}");
            let mut words = vec![];
            let mut json = false;
            for arg in args {
                match arg.as_str() {
                    "--json" => json = true,
                    other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
                    _ => words.push(arg),
                }
            }
            let mut words = words.into_iter();
            let input = words.next().ok_or_else(|| wrong("it needs a flake input"))?;
            let mut folders: Vec<PathBuf> = words.map(PathBuf::from).collect();
            if folders.is_empty() {
                folders.push(PathBuf::from("."));
            }
            return Ok(Request::Taken { input, folders, json });
        }
        Some(c) if c == "root" => return parse_root(args.collect()).map(Request::Root),
        Some(c) if c == "gc" => {
            let wrong = |what: &str| format!("provable machine gc: {what}\n{USAGE}");
            let (mut cache, mut binary_cache, mut authority, mut routes) = (None, None, None, None);
            let mut args = args;
            while let Some(arg) = args.next() {
                let mut value = || args.next().ok_or_else(|| wrong(&format!("{arg} needs a value")));
                match arg.as_str() {
                    "--cache" => cache = Some(PathBuf::from(value()?)),
                    "--binary-cache" => binary_cache = Some(value()?),
                    "--cache-authority" => authority = Some(value()?),
                    "--routes" => routes = Some(value()?),
                    other => return Err(wrong(&format!("unexpected {other:?}"))),
                }
            }
            let cache = cache
                .or_else(provable_cli::cache::CacheConfig::default_root)
                .ok_or_else(|| wrong("no cache folder: neither XDG_CACHE_HOME nor HOME is set; give --cache"))?;
            // A binary cache is collected as an authority that may delete from it.
            let binary_cache = match (binary_cache, authority) {
                (Some(url), authority) => Some(CollectedCache { url, authority, routes }),
                (None, None) if routes.is_none() => None,
                (None, _) => {
                    return Err(wrong(
                        "--cache-authority and --routes are for a binary cache: give --binary-cache",
                    ));
                }
            };
            return Ok(Request::Gc { cache, binary_cache });
        }
        Some(c) if c == "costs" || c == "keys" => {
            let keys = c == "keys";
            let wrong = |what: &str| format!("provable show {c}: {what}\n{USAGE}");
            let (mut state, mut runs, mut json) = (
                PathBuf::from(".provable"),
                if keys {
                    provable_cli::keys::RUNS
                } else {
                    provable_cli::costs::RUNS
                },
                false,
            );
            let mut check = None;
            let mut args = args;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--json" => json = true,
                    "--state" => state = PathBuf::from(args.next().ok_or_else(|| wrong("--state needs a folder"))?),
                    "--runs" => {
                        let given = args.next().ok_or_else(|| wrong("--runs needs a number"))?;
                        runs = given
                            .parse::<usize>()
                            .ok()
                            .filter(|runs| *runs > 0)
                            .ok_or_else(|| wrong(&format!("--runs takes a number above 0, not {given:?}")))?;
                    }
                    other if !keys && check.is_none() && !other.starts_with('-') => check = Some(arg),
                    other => return Err(wrong(&format!("unexpected {other:?}"))),
                }
            }
            return Ok(match keys {
                true => Request::Keys { state, runs, json },
                false => Request::Costs {
                    state,
                    runs,
                    json,
                    check,
                },
            });
        }
        Some(c) if c == "guide" => {
            let words: Vec<String> = args.collect();
            return match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
                ["docs"] => Ok(Request::GuideDocs),
                _ => Err(format!("provable guide: its one subject is docs\n{USAGE}")),
            };
        }
        Some(c) if c == "status" => {
            let wrong = |what: &str| format!("provable status: {what}\n{USAGE}");
            let (mut folders, mut json, mut cache) = (vec![], false, None);
            let mut args = args;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--json" => json = true,
                    "--cache" => {
                        cache = Some(PathBuf::from(
                            args.next().ok_or_else(|| wrong("--cache needs a folder"))?,
                        ))
                    }
                    other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
                    _ => folders.push(PathBuf::from(arg)),
                }
            }
            if folders.is_empty() {
                folders.push(PathBuf::from("."));
            }
            return Ok(Request::Status { folders, cache, json });
        }
        Some(c) if c == "sample" => {
            let wrong = |what: &str| format!("provable sample: {what}\n{USAGE}");
            let given: Vec<String> = args.collect();
            let mut args = given.iter().cloned();
            let (mut flake, mut state, mut run, mut check) = (None, None, None, None);
            let mut machine: Option<String> = None;
            let mut report = false;
            let mut deployment = None;
            let mut selector = provable_cli::sample::Selector {
                kind: None,
                after: 0,
                lines: 20,
                wait: None,
            };
            while let Some(arg) = args.next() {
                let mut value = |what: &str| args.next().ok_or_else(|| wrong(&format!("{arg} needs {what}")));
                let number = |given: String, option: &str| {
                    given
                        .parse::<u64>()
                        .map_err(|_| wrong(&format!("{option} takes a number, not {given:?}")))
                };
                match arg.as_str() {
                    "--flake" => flake = Some(PathBuf::from(value("a directory")?)),
                    "--state" => state = Some(PathBuf::from(value("a directory")?)),
                    "--deployment" => deployment = Some(value("a deployment's name")?),
                    "--machine" => machine = Some(value("a machine, as ssh reaches it")?),
                    "--run" => run = Some(value("a run")?),
                    "--kind" => selector.kind = Some(value("an event kind")?),
                    "--after" => selector.after = number(value("a number of events")?, "--after")? as usize,
                    "--lines" => selector.lines = number(value("a number of lines")?, "--lines")? as usize,
                    "--wait" => selector.wait = Some(number(value("a number of seconds")?, "--wait")?),
                    "--report" => report = true,
                    other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
                    other if check.is_none() => check = Some(other.to_owned()),
                    other => return Err(wrong(&format!("one check, not also {other:?}"))),
                }
            }
            let check = check.ok_or_else(|| wrong("it needs a check, or a deployment's step (deploy or verify)"))?;
            // Another machine's own provable reads the run there: it is given what this one
            // was, but the machine. Its working folder is no checkout, so one is named.
            if let Some(machine) = machine {
                if flake.is_none() && state.is_none() && deployment.is_none() {
                    return Err(wrong(
                        "with --machine, say what to read there: --flake or --state, a folder of that machine's, or --deployment",
                    ));
                }
                let mut words = vec!["sample".to_owned()];
                let mut given = given.into_iter();
                while let Some(word) = given.next() {
                    match word.as_str() {
                        "--machine" => drop(given.next()),
                        _ => words.push(word),
                    }
                }
                return Ok(Request::SampleThere { machine, words });
            }
            let flake = flake.unwrap_or_else(|| PathBuf::from("."));
            // A deployment's attempts are runs kept in its own folder: that is the state
            // folder a sample of it reads, and its step is `deploy` or `verify`.
            let state = match deployment {
                Some(_) if state.is_some() => return Err(wrong("--deployment and --state name two state folders")),
                Some(_) if !matches!(check.as_str(), "deploy" | "verify") => {
                    return Err(wrong(&format!(
                        "a deployment's steps are deploy and verify, not {check:?}"
                    )));
                }
                Some(name) => {
                    let root = deploy::default_root().ok_or_else(|| wrong("HOME is not set"))?;
                    deploy::attempts(&root, &name, selector.wait.is_some() && !report)
                        .map_err(|why| format!("provable sample: {why}"))?
                }
                None => state.unwrap_or_else(|| flake.join(".provable")),
            };
            if report {
                return Ok(Request::SampleReport { state, check, run });
            }
            return Ok(Request::Sample(provable_cli::sample::Asked {
                state,
                check,
                run,
                selector,
            }));
        }
        Some(c) if c == "hint" => {
            let wrong = || format!("provable machine hint send HOST:PORT ..., or provable machine hint drain\n{USAGE}");
            return match args.next().as_deref() {
                Some("send") => {
                    let to: Vec<String> = args.collect();
                    if to.is_empty() || to.iter().any(|address| address.starts_with('-')) {
                        return Err(wrong());
                    }
                    Ok(Request::HintSend(to))
                }
                Some("drain") if args.next().is_none() => Ok(Request::HintDrain),
                _ => Err(wrong()),
            };
        }
        Some(c) if c == "answer" => {
            let wrong = |what: &str| format!("provable machine answer: {what}\n{USAGE}");
            let (mut name, mut url, mut project, mut target) = (None, None, None, None);
            let (mut signed_by, mut capacity, mut interval) = (vec![], 2usize, 60u64);
            let (mut state, mut root) = (None, None);
            let mut args = args;
            while let Some(arg) = args.next() {
                let mut value = || args.next().ok_or_else(|| wrong(&format!("{arg} needs a value")));
                match arg.as_str() {
                    "--url" => url = Some(value()?),
                    "--project" => project = Some(value()?),
                    "--target" => target = Some(value()?),
                    "--signed-by" => signed_by.push(value()?),
                    "--capacity" => {
                        capacity = value()?
                            .parse()
                            .ok()
                            .filter(|count| *count > 0)
                            .ok_or_else(|| wrong("--capacity is a count of at least 1"))?
                    }
                    "--interval" => {
                        interval = value()?
                            .parse()
                            .map_err(|_| wrong("--interval is a number of seconds"))?
                    }
                    "--state" => state = Some(PathBuf::from(value()?)),
                    "--turns" => root = Some(PathBuf::from(value()?)),
                    other if other.starts_with('-') || name.is_some() => {
                        return Err(wrong(&format!("unexpected {other:?}")));
                    }
                    _ => name = Some(arg),
                }
            }
            let needs = |what: &str| wrong(&format!("it needs {what}"));
            let name: String = name.ok_or_else(|| needs("a name"))?;
            if name.contains(['/', '.']) || name.is_empty() {
                return Err(wrong("a name has no / and no ."));
            }
            return Ok(Request::Answer(provable_cli::answer::Proves {
                url: url.ok_or_else(|| needs("--url"))?,
                project: project.ok_or_else(|| needs("--project"))?,
                target: target.ok_or_else(|| needs("--target"))?,
                signed_by,
                state: state
                    .or_else(provable_cli::answer::default_state)
                    .ok_or_else(|| wrong("HOME is not set"))?,
                provable: std::env::current_exe().map_err(|error| wrong(&error.to_string()))?,
                turn: provable_cli::turn::Asked {
                    root: root
                        .or_else(provable_cli::turn::default_root)
                        .ok_or_else(|| wrong("HOME is not set"))?,
                    name: format!("prove-{name}"),
                    asked: true,
                    holds: vec![],
                    capacity,
                    interval,
                    now: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_secs()),
                },
                name,
            }));
        }
        Some(c) if c == "turn" => {
            let wrong = |what: &str| format!("provable machine turn: {what}\n{USAGE}");
            let (mut name, mut asked, mut holds, mut capacity, mut interval, mut root) =
                (None, false, vec![], 2usize, 60u64, None);
            let mut command: Vec<String> = vec![];
            while let Some(arg) = args.next() {
                let mut value = |flag: &str| args.next().ok_or_else(|| wrong(&format!("{flag} needs a value")));
                match arg.as_str() {
                    "--" => {
                        command = args.by_ref().collect();
                        break;
                    }
                    "--asked" => asked = true,
                    "--holds" => holds.push(value("--holds")?),
                    "--capacity" => {
                        capacity = value("--capacity")?
                            .parse()
                            .ok()
                            .filter(|count| *count > 0)
                            .ok_or_else(|| wrong("--capacity is a count of at least 1"))?
                    }
                    "--interval" => {
                        interval = value("--interval")?
                            .parse()
                            .map_err(|_| wrong("--interval is a number of seconds"))?
                    }
                    "--turns" => root = Some(PathBuf::from(value("--turns")?)),
                    other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
                    other if name.is_none() => name = Some(other.to_owned()),
                    other => return Err(wrong(&format!("one job, not also {other:?}"))),
                }
            }
            let name = name.ok_or_else(|| wrong("it needs the job's name"))?;
            if name.contains(['/', '.']) || name.is_empty() {
                return Err(wrong("a job's name has no / and no ."));
            }
            if command.is_empty() {
                return Err(wrong("it needs the job's command after --"));
            }
            let root = root
                .or_else(provable_cli::turn::default_root)
                .ok_or_else(|| wrong("HOME is not set"))?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_secs())
                .unwrap_or(0);
            return Ok(Request::Turn(
                provable_cli::turn::Asked {
                    root,
                    name,
                    asked,
                    holds,
                    capacity,
                    interval,
                    now,
                },
                command,
            ));
        }
        Some(c) if c == "mark" => {
            let wrong = |what: &str| format!("provable mark: {what}\n{USAGE}");
            let what = args
                .next()
                .filter(|what| matches!(what.as_str(), "new" | "plant" | "list" | "scan"))
                .ok_or_else(|| wrong("it takes new, plant, list or scan"))?;
            let (mut marks, mut planted, mut files) = (None, None, vec![]);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--marks" => {
                        marks = Some(PathBuf::from(
                            args.next().ok_or_else(|| wrong("--marks needs a folder"))?,
                        ))
                    }
                    "--planted" => planted = Some(args.next().ok_or_else(|| wrong("--planted needs words"))?),
                    other if other.starts_with('-') => return Err(wrong(&format!("unknown option {other}"))),
                    other => files.push(PathBuf::from(other)),
                }
            }
            match (what.as_str(), files.len()) {
                ("new" | "list", 0) | ("plant", 1) => {}
                ("scan", files) if files > 0 => {}
                ("plant", _) => return Err(wrong("plant takes one file, which it makes")),
                ("scan", _) => return Err(wrong("scan takes the files to look through")),
                _ => return Err(wrong(&format!("{what} takes no file"))),
            }
            if planted.is_some() && !matches!(what.as_str(), "new" | "plant") {
                return Err(wrong("--planted says where a new marker is planted"));
            }
            let marks = marks
                .or_else(provable_cli::marks::default_root)
                .ok_or_else(|| wrong("HOME is not set, and --marks names no folder"))?;
            return Ok(Request::Mark {
                what,
                marks,
                planted,
                files,
            });
        }
        None => return Err(USAGE.into()),
        Some(other) => return Err(format!("unknown command {other:?}\n{USAGE}")),
    };
    // The kind of run this is, for a run's own record of itself.
    provable_cli::sample::made_by(&command);
    let (mut flake, mut state, mut words, mut rest) = (PathBuf::from("."), None, vec![], vec![]);
    let (mut cache_root, mut budget, mut rev) = (None, None, None);
    let mut lean: Option<PathBuf> = None;
    let mut wait = None;
    let mut hints: Vec<String> = vec![];
    let (mut format, mut within, mut deferred) = (None, vec![], false);
    let mut recheck = false;
    let mut jobs = provable_cli::check::default_jobs();
    let mut then_recheck = false;
    let mut observer: Option<Asked> = None;
    // `admit --due`: the targets that judge a branch, at the commit it names.
    let mut landed = false;
    let mut take_branch = "main".to_owned();
    let mut take_remote = "origin".to_owned();
    let mut take_channel = "main".to_owned();
    let mut take_project: Option<String> = None;
    let mut take_signed_by: Vec<String> = vec![];
    let mut recheck_budget = provable_cli::recheck::AT_LEAST;
    let mut of_target: Option<String> = None;
    let mut publish = true;
    // `--staged`: what the run is of is the index, exactly.
    let mut staged = false;
    let mut taking = false;
    let mut waits: Option<String> = None;
    let mut for_request: Option<String> = None;
    let mut withdraws = false;
    let mut shared = false;
    let mut as_json = false;
    let mut attempt = None;
    let mut given_routes: Vec<String> = vec![];
    let mut slot_limit = DEFAULT_SLOT_LIMIT;
    let mut binary_cache = CacheOverride::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--flake" => flake = args.next().ok_or("--flake needs a directory")?.into(),
            "--state"
                if matches!(
                    command.as_str(),
                    "prove"
                        | "due"
                        | "recheck"
                        | "build"
                        | "judge"
                        | "admit"
                        | "take"
                        | "evidence"
                        | "attempt"
                        | "run"
                        | "update"
                        | "outstanding"
                ) =>
            {
                state = Some(PathBuf::from(args.next().ok_or("--state needs a directory")?))
            }
            "--binary-cache" if uses_cache(&command) => {
                binary_cache.url = Some(args.next().ok_or("--binary-cache needs a Nix store URL")?)
            }
            "--public-key" if uses_cache(&command) => binary_cache
                .public_keys
                .push(args.next().ok_or("--public-key needs a key, name:base64")?),
            "--authority" if uses_cache(&command) => {
                given_routes.push(args.next().ok_or("--authority needs NAME=FILE")?)
            }
            "--no-channel" if command == "judge" => publish = false,
            "--taking" if command == "judge" => taking = true,
            "--request" if command == "judge" => {
                for_request = Some(args.next().ok_or("--request needs the request's commit")?)
            }
            "--withdraw" if command == "ask" => withdraws = true,
            "--waits" if command == "judge" => waits = Some(args.next().ok_or("--waits needs what it waits on")?),
            "--rev"
                if matches!(
                    command.as_str(),
                    "prove" | "build" | "recheck" | "admit" | "judge" | "evidence" | "ask" | "outstanding"
                ) =>
            {
                rev = Some(args.next().ok_or("--rev needs a commit")?)
            }
            "--staged" if matches!(command.as_str(), "prove" | "build") => staged = true,
            "--shared" if command == "evidence" => shared = true,
            "--json" if command == "evidence" || command == "attempt" => as_json = true,
            "--attempt" if command == "admit" => {
                attempt = Some(args.next().ok_or("--attempt needs a name for this attempt")?)
            }
            "--lean" if command == "evidence" => lean = Some(PathBuf::from(args.next().ok_or("--lean needs a file")?)),
            "--hint" if matches!(command.as_str(), "judge" | "admit" | "take" | "ask") => {
                hints.push(args.next().ok_or("--hint needs HOST:PORT")?)
            }
            "--wait" if matches!(command.as_str(), "judge" | "admit" | "take") => {
                let seconds = args.next().ok_or("--wait needs a number of seconds")?;
                let seconds: u64 = seconds
                    .parse()
                    .map_err(|_| format!("--wait {seconds:?} is not a number of seconds"))?;
                // None said is as long as the target declares.
                wait = (seconds > 0).then(|| std::time::Duration::from_secs(seconds));
            }
            "--cache"
                if matches!(
                    command.as_str(),
                    "prove"
                        | "due"
                        | "recheck"
                        | "judge"
                        | "admit"
                        | "take"
                        | "run"
                        | "update"
                        | "shell-env"
                        | "shell"
                        | "shell-hook"
                ) =>
            {
                cache_root = Some(PathBuf::from(args.next().ok_or("--cache needs a directory")?))
            }
            "--cache-budget" if command == "prove" || command == "admit" => {
                budget = Some(size(&args.next().ok_or("--cache-budget needs a size")?)?)
            }
            "--cache-slot-limit" if command == "prove" || command == "admit" => {
                slot_limit = size(&args.next().ok_or("--cache-slot-limit needs a size")?)?
            }
            "--format" if command == "shell-env" => {
                let name = args.next().ok_or("--format needs posix or fish")?;
                format = Some(Format::named(&name).ok_or(format!("--format {name:?} is not posix or fish"))?)
            }
            "--within" if command == "shell-env" => {
                within.push(PathBuf::from(args.next().ok_or("--within needs a directory")?))
            }
            "--deferred" if command == "shell-env" => deferred = true,
            "--due" if command == "admit" => landed = true,
            "--branch" if command == "take" || command == "admit" => {
                take_branch = args.next().ok_or("--branch needs a branch")?
            }
            "--remote" if command == "take" || command == "admit" => {
                take_remote = args.next().ok_or("--remote needs a Git remote")?
            }
            "--channel" if command == "take" => take_channel = args.next().ok_or("--channel needs a target")?,
            "--project" if command == "take" => {
                take_project = Some(
                    args.next()
                        .ok_or("--project needs the name the input's flake declares")?,
                )
            }
            "--signed-by" if command == "take" => {
                take_signed_by.push(args.next().ok_or("--signed-by needs an SSH public key")?)
            }
            "--brief"
                if matches!(
                    command.as_str(),
                    "prove" | "due" | "recheck" | "judge" | "admit" | "take"
                ) =>
            {
                BRIEF.store(true, std::sync::atomic::Ordering::Relaxed)
            }
            "--recheck" if command == "prove" => recheck = true,
            "--jobs" if matches!(command.as_str(), "prove" | "due" | "admit" | "take") => {
                let given = args.next().ok_or("--jobs needs a number of steps")?;
                jobs = given
                    .parse::<usize>()
                    .ok()
                    .filter(|jobs| *jobs > 0)
                    .ok_or(format!("--jobs takes a number above 0, not {given:?}"))?;
            }
            "--then-recheck" if command == "prove" || command == "admit" => then_recheck = true,
            "--observe" | "--observer" if command == "prove" || command == "recheck" => {
                let asked = match arg.as_str() {
                    "--observe" if !cfg!(target_os = "linux") => {
                        return Err(format!(
                            "--observe asks the machine's collector, and provable has one for Linux only: --observer PROGRAM names a program that observes here\n{USAGE}"
                        ));
                    }
                    "--observe" => Asked::Collector(provable_observe::SOCKET.into()),
                    _ => Asked::Program(args.next().ok_or("--observer needs a program")?.into()),
                };
                if observer.replace(asked).is_some() {
                    return Err(format!(
                        "--observe and --observer each say who watches the run; give one, once\n{USAGE}"
                    ));
                }
            }
            "--budget" if command == "recheck" => {
                let seconds = args.next().ok_or("--budget needs a number of seconds")?;
                recheck_budget = std::time::Duration::from_secs(
                    seconds
                        .parse()
                        .map_err(|_| format!("--budget takes a number of seconds, not {seconds:?}"))?,
                );
            }
            "--target" if command == "prove" => of_target = Some(args.next().ok_or("--target needs a target")?),
            "--" if command == "run" || command == "shell" => {
                rest = args.by_ref().collect();
                if rest.is_empty() {
                    return Err(format!("-- needs a command\n{USAGE}"));
                }
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag:?}\n{USAGE}")),
            word => words.push(word.to_owned()),
        }
    }
    // A machine's binary cache, when no flag names one: a Nix store URL, which may carry the
    // signing key as `secret-key=FILE`.
    if binary_cache.url.is_none() && uses_cache(&command) {
        binary_cache.url = provable_cli::machine::told(BINARY_CACHE_VARIABLE);
    }
    // How this machine has each authority: the variable's routes, then the flags' over them.
    if uses_cache(&command) {
        let named = provable_cli::machine::told(AUTHORITIES_VARIABLE).unwrap_or_default();
        // The variable holds the routes themselves, or names the file a machine wrote them in.
        binary_cache.routes = if named.starts_with('/') && !named.contains('=') {
            provable_trust::Routes::read(std::path::Path::new(&named))?
        } else {
            provable_trust::Routes::parse(&named).map_err(|e| format!("{AUTHORITIES_VARIABLE}: {e}"))?
        };
        for route in &given_routes {
            binary_cache
                .routes
                .add(route)
                .map_err(|e| format!("--authority: {e}"))?;
        }
    }
    // The machines to tell: the flags', or without any the variable's.
    if hints.is_empty() {
        hints = provable_cli::machine::told(HINTS_VARIABLE)
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|hint| !hint.is_empty())
            .map(str::to_owned)
            .collect();
    }
    let cache = match cache_root.or_else(CacheConfig::default_root) {
        Some(root) => CacheConfig {
            root,
            budget,
            slot_limit,
        },
        None => return Err("no cache folder: set HOME or XDG_CACHE_HOME, or pass --cache".into()),
    };
    // What a run is of (docs/design.md, A run's subject): the working tree unless the index
    // or a commit is named.
    let of = match (staged, &rev) {
        (true, Some(_)) => {
            return Err(format!(
                "--staged and --rev each say what the run is of; give one\n{USAGE}"
            ));
        }
        (true, None) => provable_cli::subject::Of::Staged,
        (false, Some(rev)) => provable_cli::subject::Of::Rev(rev.clone()),
        (false, None) => provable_cli::subject::Of::WorkingTree,
    };
    match command.as_str() {
        "prove" => {
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            Ok(Request::Check(
                Options {
                    flake,
                    state,
                    only: words,
                    cache,
                    interrupted: Default::default(),
                    recheck,
                    jobs,
                    select: Default::default(),
                    of: of.clone(),
                },
                of_target,
                then_recheck,
                observer,
            ))
        }
        "due" => {
            if !words.is_empty() {
                return Err(format!(
                    "provable prove --due takes no check: the flake says when each is due\n{USAGE}"
                ));
            }
            Ok(Request::Due(Options {
                state: state.unwrap_or_else(|| flake.join(".provable")),
                flake,
                only: vec![],
                cache,
                interrupted: Default::default(),
                recheck: false,
                jobs,
                select: Default::default(),
                of: of.clone(),
            }))
        }
        "recheck" => {
            if !words.is_empty() {
                return Err(format!(
                    "provable prove --recheck --budget takes no check: it chooses\n{USAGE}"
                ));
            }
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            Ok(Request::Recheck(
                Options {
                    flake,
                    state,
                    only: vec![],
                    cache,
                    interrupted: Default::default(),
                    recheck: true,
                    jobs: 1,
                    select: Default::default(),
                    of: of.clone(),
                },
                recheck_budget,
                observer,
            ))
        }
        "build" => {
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            Ok(Request::Build(BuildOptions {
                flake,
                state,
                only: words,
                cache: binary_cache,
                roots: Some(cache.root.clone()),
                of: of.clone(),
            }))
        }
        "judge" => match <[String; 1]>::try_from(words) {
            Ok([target]) => {
                let options = GateOptions {
                    state: state.unwrap_or_else(|| flake.join(".provable")),
                    flake,
                    target,
                    commit: rev,
                    cache: binary_cache,
                    cache_root: cache.root,
                    wait,
                    wait_poll: std::time::Duration::from_secs(5),
                    publish,
                    hints,
                };
                match (taking, waits) {
                    (true, Some(_)) => Err(format!("a request is taken or waits, not both\n{USAGE}")),
                    (false, None) if for_request.is_some() && publish => {
                        Err(format!("--request needs --no-channel, --taking or --waits\n{USAGE}"))
                    }
                    (false, None) => Ok(Request::Judge(options, for_request)),
                    (_, waits) => Ok(Request::Taking(options, waits, for_request)),
                }
            }
            Err(_) => Err(format!("provable admit --only-judge takes one target\n{USAGE}")),
        },
        "ask" | "outstanding" => {
            let mut words = words.into_iter();
            let (Some(target), checks) = (words.next(), words.collect::<Vec<_>>()) else {
                return Err(format!("it takes a target\n{USAGE}"));
            };
            let options = GateOptions {
                state: state.unwrap_or_else(|| flake.join(".provable")),
                flake,
                target,
                commit: rev,
                cache: binary_cache,
                cache_root: cache.root,
                wait: None,
                wait_poll: Default::default(),
                publish: false,
                hints,
            };
            match (command.as_str(), checks.is_empty()) {
                ("ask", _) => Ok(Request::Ask(options, checks, withdraws)),
                (_, true) => Ok(Request::Outstanding(options)),
                (_, false) => Err(format!("provable show due takes one target\n{USAGE}")),
            }
        }
        "evidence" => match <[String; 1]>::try_from(words) {
            Ok([target]) => Ok(Request::Evidence(
                provable_cli::evidence::Options {
                    state: state.unwrap_or_else(|| flake.join(".provable")),
                    flake,
                    target,
                    commit: rev,
                    shared,
                },
                lean,
                as_json,
            )),
            Err(_) => Err(format!("provable show evidence takes one target\n{USAGE}")),
        },
        "attempt" => {
            let mut words = words.into_iter();
            match (words.next(), words.next(), words.next()) {
                (Some(target), name, None) => Ok(Request::Attempt {
                    state: state.unwrap_or_else(|| flake.join(".provable")),
                    flake,
                    target,
                    name,
                    json: as_json,
                }),
                _ => Err(format!(
                    "provable show attempt takes a target, and the name of one attempt\n{USAGE}"
                )),
            }
        }
        "admit" if landed && attempt.is_some() => {
            Err(format!("provable admit --due makes no attempt to name\n{USAGE}"))
        }
        "take" => match <[String; 2]>::try_from(words) {
            Ok([input, target]) => {
                let state = state.unwrap_or_else(|| flake.join(".provable"));
                Ok(Request::Take(
                    provable_cli::take::TakeOptions {
                        flake: flake.clone(),
                        state: state.clone(),
                        input,
                        branch: take_branch,
                        remote: take_remote,
                        channel: take_channel,
                        project: take_project.ok_or(format!(
                            "provable take needs --project, the name the input's flake declares (provable.project)\n{USAGE}"
                        ))?,
                        signed_by: take_signed_by,
                    },
                    AdmitOptions {
                        state,
                        flake,
                        target,
                        cache,
                        binary_cache,
                        wait,
                        hints,
                        interrupted: Default::default(),
                        jobs,
                        of: of.clone(),
                    },
                ))
            }
            Err(_) => Err(format!(
                "provable take takes an input and the target the commit that moves it is admitted to\n{USAGE}"
            )),
        },
        "admit" if landed => {
            if !words.is_empty() {
                return Err(format!(
                    "provable admit --due takes no target: the flake says which judge the branch\n{USAGE}"
                ));
            }
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            Ok(Request::Landed(
                provable_cli::landed::Options {
                    flake: flake.clone(),
                    state: state.clone(),
                    remote: take_remote,
                    branch: take_branch,
                    now: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |since| since.as_secs() as i64),
                },
                AdmitOptions {
                    state,
                    flake,
                    target: String::new(),
                    cache,
                    binary_cache,
                    wait,
                    hints,
                    interrupted: Default::default(),
                    jobs,
                    of: of.clone(),
                },
            ))
        }
        "admit" => match <[String; 1]>::try_from(words) {
            Ok([target]) => Ok(Request::Admit(
                AdmitOptions {
                    state: state.unwrap_or_else(|| flake.join(".provable")),
                    flake,
                    target,
                    cache,
                    binary_cache,
                    wait,
                    hints,
                    interrupted: Default::default(),
                    jobs,
                    of: of.clone(),
                },
                then_recheck,
                attempt,
            )),
            Err(_) => Err(format!("provable admit takes one target\n{USAGE}")),
        },
        "run" => match <[String; 1]>::try_from(words) {
            Ok([check]) => Ok(Request::Run(RunOptions {
                state: state.unwrap_or_else(|| flake.join(".provable")),
                flake,
                check,
                command: rest,
                cache,
            })),
            Err(_) => Err(format!("provable run takes one check\n{USAGE}")),
        },
        "update" => Ok(Request::Update(
            RunOptions {
                state: state.unwrap_or_else(|| flake.join(".provable")),
                flake,
                check: String::new(),
                command: vec![],
                cache,
            },
            words,
        )),
        "shell-hook" => {
            if words.len() < 2 {
                return Err(format!(
                    "provable shell-hook takes a shell and the folders whose projects it loads\n{USAGE}"
                ));
            }
            let name = words.remove(0);
            Ok(Request::ShellHook {
                shell: provable_cli::hook::Shell::named(&name)
                    .ok_or(format!("provable shell-hook knows bash, fish and zsh, not {name:?}"))?,
                within: words.into_iter().map(PathBuf::from).collect(),
                cache: cache.root,
            })
        }
        _ if words.len() > 1 => Err(format!("provable {command} takes at most one shell\n{USAGE}")),
        "shell-env" if deferred && (format.is_some() || !within.is_empty()) => Err(format!(
            "--deferred prints one line for a POSIX shell; it takes neither --format nor --within\n{USAGE}"
        )),
        "shell" => Ok(Request::Shell {
            flake,
            attribute: words.pop(),
            cache: cache.root,
            command: rest,
        }),
        _ => Ok(Request::ShellEnv {
            flake,
            attribute: words.pop(),
            cache: cache.root,
            format,
            within,
            deferred,
        }),
    }
}

/// A size in bytes, with an optional K, M, G or T suffix (powers of 1024).
fn size(text: &str) -> Result<u64, String> {
    let (digits, shift) = match text.char_indices().last() {
        Some((i, 'K')) => (&text[..i], 10),
        Some((i, 'M')) => (&text[..i], 20),
        Some((i, 'G')) => (&text[..i], 30),
        Some((i, 'T')) => (&text[..i], 40),
        _ => (text, 0),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(1 << shift))
        .ok_or(format!(
            "{text:?} is not a size; give bytes, or a number with K, M, G or T"
        ))
}

/// Seconds as a person reads them: `3d 4h`, `5h 12m`, `40m`, `20s`.
fn short_duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

fn print(report: &Report, command: &str, what: &str) {
    let evaluated = report
        .evaluated
        .map(|seconds| format!(", evaluated in {seconds:.1}s"))
        .unwrap_or_default();
    // What the run was of, as it was taken at its start (docs/design.md, A run's subject).
    let of = report
        .subject
        .as_ref()
        .map(|subject| format!(" of {}", subject.said()))
        .unwrap_or_default();
    println!(
        "provable {command}: {} {what}{of} on {}, run {}{evaluated}",
        report.outcomes.len(),
        report.system,
        report.run
    );
    let width = report.outcomes.iter().map(|o| o.name.len()).max().unwrap_or(0);
    for outcome in &report.outcomes {
        let record = &outcome.record;
        // Told to be brief: a check that passed or was reused is counted below, not listed.
        if brief() && record.state.is_success() {
            continue;
        }
        let detail = match (&record.cause, record.output.get("reuse_summary")) {
            (Some(cause), _) => cause.summary.clone(),
            (None, Some(serde_json::Value::String(summary))) => summary.clone(),
            _ => String::new(),
        };
        println!(
            "  {:width$}  {:10} {:>7.1}s  {detail}",
            outcome.name,
            format!("{:?}", record.state),
            outcome.seconds
        );
        // A failed check shows the end of its log, so the reason is on the screen.
        if let Some(serde_json::Value::Array(lines)) = record.cause.as_ref().map(|c| &c.details["log_tail"]) {
            for line in lines.iter().rev().take(5).rev().filter_map(|l| l.as_str()) {
                println!("    | {line}");
            }
            let log = report.run_dir.join(format!("logs/{}.log", outcome.name));
            println!("    all of it: {}", log.display());
        }
    }
    if let [first, rest @ ..] = report.left_out.as_slice() {
        let more = match rest.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        println!("left out, since Git does not track it: {first}{more}");
    }
    if brief() {
        let reused = report
            .outcomes
            .iter()
            .filter(|o| o.record.state == provable_steps::State::Reused)
            .count();
        let passed = report.outcomes.iter().filter(|o| o.record.state.is_success()).count();
        println!(
            "  {passed} passed ({reused} reused), {} did not{}",
            report.outcomes.len() - passed,
            report.ran_for().map(|why| format!("; {why}")).unwrap_or_default()
        );
    }
    // Reuse claims a check with a pass would pass again: how often that was tried, and held.
    if let Some((now, ever)) = &report.rechecked {
        println!(
            "rechecked: {} of this run's checks had a pass and ran again, {} failed under the same key, {} passed and made other outputs; in this state folder so far, {} failed and {} made other outputs of {}",
            now.rechecked,
            now.contradicted,
            now.outputs_differed,
            ever.contradicted,
            ever.outputs_differed,
            ever.rechecked
        );
    }
    // A key that moved only by files its last pass never read: the steps predicted to end
    // as that pass did, and how they ended. Said when this run had one.
    let predicted: Vec<provable_cli::reads::Tally> = report
        .outcomes
        .iter()
        .filter_map(|outcome| provable_cli::reads::of_step(&outcome.record))
        .collect();
    if !predicted.is_empty() {
        let ever = report
            .run_dir
            .parent()
            .and_then(std::path::Path::parent)
            .map(provable_cli::reads::tally)
            .unwrap_or_default();
        println!(
            "keys: {} of this run's checks ran for files their last pass never read ({:.1}s), {} ended otherwise; in this state folder's newest {} runs, {} such ({:.0}s), {} ended otherwise",
            predicted.len(),
            predicted.iter().map(|one| one.seconds).sum::<f64>(),
            predicted.iter().map(|one| one.ended_otherwise).sum::<usize>(),
            provable_cli::reads::TALLY_RUNS,
            ever.predicted,
            ever.seconds,
            ever.ended_otherwise
        );
    }
    // The commit's claims, judged again from what this run measured.
    match &report.claims {
        Some(Ok(judgement)) => {
            for claim in &judgement.judged {
                println!("claims: {}", claim.line());
            }
        }
        Some(Err(why)) => println!("claims: not judged again: {why}"),
        None => {}
    }
    println!("records: {}", report.run_dir.display());
}

/// End a command's output with what did not pass, by name: the end is what is read of a long
/// output, and a last line that says only where the records are reads as success.
fn say_short(report: &Report, command: &str) {
    if let Some(short) = report.short_of() {
        println!("provable {command}: did not pass: {short}");
    }
}

/// Warn, on standard error, when the session's shell is not the flake's current one.
fn warn_if_stale(nix: &dyn Nix) {
    let loaded = std::env::var(SHELL_VARIABLE).ok();
    if let Some(warning) = stale_shell(nix, loaded.as_deref()) {
        eprintln!("provable: warning: {warning}");
    }
}

/// What a build did, said; its exit status.
/// Where the root service listens when nothing says.
const ROOT_SOCKET: &str = "/run/provable/root.sock";

/// `provable root …`.
enum RootAsked {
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
    Here {
        socket: PathBuf,
        asked: provable_cli::root::Asked,
    },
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

enum RootRemote {
    Approve(String),
    Grant {
        scope: String,
        holder: Option<String>,
        seconds: u64,
    },
    Revoke,
    Pending,
}

fn parse_root(args: Vec<String>) -> Result<RootAsked, String> {
    use provable_cli::root::Asked;
    let wrong = |what: &str| format!("provable root: {what}\n{USAGE}");
    let mut words = vec![];
    let (mut socket, mut config, mut state, mut by, mut holder, mut seconds) = (None, None, None, None, None, None);
    let (mut authority, mut routes) = ("root".to_owned(), None);
    let mut command = vec![];
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |what: &str| args.next().ok_or_else(|| wrong(&format!("{arg} needs {what}")));
        match arg.as_str() {
            "--" => {
                command = args.by_ref().collect();
                break;
            }
            "--socket" => socket = Some(PathBuf::from(value("a path")?)),
            "--config" => config = Some(PathBuf::from(value("a file")?)),
            "--state" => state = Some(PathBuf::from(value("a folder")?)),
            "--as" => by = Some(value("a name")?),
            "--holder" => holder = Some(value("a name")?),
            "--for" => {
                seconds = Some(
                    value("seconds")?
                        .parse::<u64>()
                        .map_err(|e| wrong(&format!("--for: {e}")))?,
                )
            }
            "--authority" => authority = value("a name")?,
            "--routes" => routes = Some(value("a file")?),
            other if other.starts_with('-') => return Err(wrong(&format!("unexpected {other:?}"))),
            _ => words.push(arg),
        }
    }
    let socket = socket.unwrap_or_else(|| PathBuf::from(ROOT_SOCKET));
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let remote = |host: &str, what: RootRemote| RootAsked::Remote {
        host: host.to_owned(),
        what,
        authority: authority.clone(),
        routes: routes.clone(),
    };
    Ok(match words[..] {
        ["serve"] => RootAsked::Serve {
            config: config.ok_or_else(|| wrong("serve needs --config FILE"))?,
            state: state.ok_or_else(|| wrong("serve needs --state DIR"))?,
            socket,
        },
        ["ask"] if !command.is_empty() => RootAsked::Ask { socket, by, command },
        ["ask"] => return Err(wrong("ask needs -- COMMAND ...")),
        ["submit"] => RootAsked::Submit { socket },
        ["pending"] => RootAsked::Here {
            socket,
            asked: Asked::Pending,
        },
        ["declared"] => RootAsked::Here {
            socket,
            asked: Asked::Declared,
        },
        ["show", id] => RootAsked::Here {
            socket,
            asked: Asked::Show(id.to_owned()),
        },
        ["status", id] => RootAsked::Here {
            socket,
            asked: Asked::Status(id.to_owned()),
        },
        ["pending", host] => remote(host, RootRemote::Pending),
        ["approve", host, id] => remote(host, RootRemote::Approve(id.to_owned())),
        ["grant", host, scope] => remote(
            host,
            RootRemote::Grant {
                scope: scope.to_owned(),
                holder,
                seconds: seconds.unwrap_or(86_400),
            },
        ),
        ["revoke", host] => remote(host, RootRemote::Revoke),
        _ => {
            return Err(wrong(
                "it needs serve, ask, submit, pending, declared, show, status, approve, grant or revoke",
            ));
        }
    })
}

/// Pass `asked` to the root service on `host`: `ssh HOST provable root submit`, the message
/// on its standard input.
fn root_remote(host: &str, asked: &provable_cli::root::Asked) -> Result<provable_cli::root::Answer, String> {
    let mut child = std::process::Command::new("ssh")
        .args([host, "provable", "root", "submit"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh {host}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write as _;
        writeln!(stdin, "{}", serde_json::to_string(asked).expect("JSON")).map_err(|e| format!("ssh {host}: {e}"))?;
    }
    let output = child.wait_with_output().map_err(|e| format!("ssh {host}: {e}"))?;
    if !output.status.success() {
        return Err(format!("ssh {host} provable root submit ended with {}", output.status));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("{host}'s root service answered: {e}"))
}

/// Say an answer of the root service's; and the exit code it means.
fn say_root(answer: &provable_cli::root::Answer) -> u8 {
    use provable_cli::root::Answer;
    match answer {
        Answer::Ran(ran) => {
            for line in &ran.tail {
                println!("  {line}");
            }
            match (ran.exit_code, &ran.error) {
                (_, Some(error)) => {
                    eprintln!("provable root: {} could not start: {error}", ran.request.said());
                    1
                }
                (Some(code), None) => {
                    println!(
                        "provable root: `{}` ran as root ({}), exit code {code}; log {}",
                        ran.request.said(),
                        ran.authorized_by,
                        ran.log
                    );
                    u8::try_from(code).unwrap_or(1)
                }
                (None, None) => {
                    println!(
                        "provable root: `{}` ended by a signal; log {}",
                        ran.request.said(),
                        ran.log
                    );
                    1
                }
            }
        }
        Answer::Refused(why) => {
            eprintln!("provable root: refused: {why}");
            1
        }
        other => {
            println!("{}", serde_json::to_string_pretty(other).expect("JSON"));
            0
        }
    }
}

fn run_root(asked: RootAsked) -> ExitCode {
    use provable_cli::root::{Answer, Asked};
    let failed = |why: String| {
        eprintln!("provable root: {why}");
        ExitCode::from(2)
    };
    match asked {
        RootAsked::Serve { config, state, socket } => {
            let config = match provable_cli::root::Config::read(&config) {
                Ok(config) => config,
                Err(why) => return failed(why),
            };
            if let Some(folder) = socket.parent()
                && let Err(error) = std::fs::create_dir_all(folder)
            {
                return failed(format!("{}: {error}", folder.display()));
            }
            let service = std::sync::Arc::new(provable_cli::root::Service::new(config, state));
            match provable_cli::root::serve(service, &socket) {
                Ok(()) => ExitCode::SUCCESS,
                Err(why) => failed(why),
            }
        }
        RootAsked::Ask { socket, by, command } => {
            let machine = match provable_cli::root::ask(&socket, &Asked::Declared) {
                Ok(Answer::Declared(config)) => config.machine,
                Ok(other) => return failed(format!("the service answered {other:?}")),
                Err(why) => return failed(why),
            };
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            let request = match provable_cli::root::Request::new(&machine, &command, &by) {
                Ok(request) => request,
                Err(why) => return failed(why),
            };
            let mut answer = provable_cli::root::ask(&socket, &Asked::Ask(request.clone()));
            let mut said = false;
            while let Ok(Answer::Waiting(id) | Answer::Running(id)) = &answer {
                if !said {
                    eprintln!(
                        "provable root: waiting for approval of `{}` ({id}): from the owner's machine, \
                         provable root approve {machine} {id}",
                        request.said()
                    );
                    said = true;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                answer = provable_cli::root::ask(&socket, &Asked::Status(request.id.clone()));
            }
            match answer {
                Ok(answer) => ExitCode::from(say_root(&answer)),
                Err(why) => failed(why),
            }
        }
        RootAsked::Here { socket, asked } => match provable_cli::root::ask(&socket, &asked) {
            Ok(answer) => ExitCode::from(say_root(&answer)),
            Err(why) => failed(why),
        },
        RootAsked::Submit { socket } => {
            let mut line = String::new();
            if let Err(error) = std::io::stdin().read_line(&mut line) {
                return failed(format!("the message on standard input: {error}"));
            }
            let asked: Asked = match serde_json::from_str(&line) {
                Ok(asked) => asked,
                Err(error) => return failed(format!("the message on standard input: {error}")),
            };
            match provable_cli::root::ask(&socket, &asked) {
                Ok(answer) => {
                    println!("{}", serde_json::to_string(&answer).expect("JSON"));
                    ExitCode::SUCCESS
                }
                Err(why) => failed(why),
            }
        }
        RootAsked::Remote {
            host,
            what,
            authority,
            routes,
        } => {
            // What waits there is left where this machine's status reads it, and a request
            // approved from here is taken out of it.
            let cache = provable_cli::cache::CacheConfig::default_root();
            let approving = match &what {
                RootRemote::Approve(id) => Some(id.clone()),
                _ => None,
            };
            let signed = (|| -> Result<Asked, String> {
                Ok(match what {
                    RootRemote::Pending => Asked::Pending,
                    RootRemote::Approve(id) => match root_remote(&host, &Asked::Show(id))? {
                        Answer::Request(request) => {
                            Asked::Approve(provable_cli::root::approval(&request, &authority, routes.as_deref())?)
                        }
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                    RootRemote::Grant { scope, holder, seconds } => match root_remote(&host, &Asked::Declared)? {
                        Answer::Declared(declared) => Asked::Grant(provable_cli::root::grant(
                            &declared,
                            &scope,
                            holder.as_deref(),
                            seconds,
                            &authority,
                            routes.as_deref(),
                        )?),
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                    RootRemote::Revoke => match root_remote(&host, &Asked::Declared)? {
                        Answer::Declared(declared) => Asked::Revoke(provable_cli::root::revocation(
                            &declared.machine,
                            &authority,
                            routes.as_deref(),
                        )?),
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                })
            })();
            match signed.and_then(|asked| root_remote(&host, &asked)) {
                Ok(answer) => {
                    if let Some(cache) = &cache {
                        let changed = match (&answer, &approving) {
                            (Answer::Pending(requests), _) => {
                                provable_cli::root::publish_pending(cache, &host, requests).unwrap_or_else(|why| {
                                    eprintln!("provable root: what waits on {host} was not left for status: {why}");
                                    false
                                })
                            }
                            (Answer::Ran(_), Some(id)) => provable_cli::root::forget_pending(cache, &host, id),
                            _ => false,
                        };
                        // The machine's published status says it when what waits changed, and
                        // only then: what watches the file is not woken at each look.
                        if changed && let Err(why) = provable_cli::status::publish(cache, cache) {
                            eprintln!("provable root: the machine's status was not published: {why}");
                        }
                    }
                    ExitCode::from(say_root(&answer))
                }
                Err(why) => failed(why),
            }
        }
    }
}

/// A binary cache `provable machine gc` collects: its URL, the authority it is collected as,
/// and the routes file that says how this machine has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CollectedCache {
    url: String,
    authority: Option<String>,
    routes: Option<String>,
}

/// Collect the binary cache `collected` when its collection is due (docs/design.md, What the
/// binary cache keeps), and say what it came to; its exit code: 0 when it collected, or
/// nothing was due, or nothing could be deleted yet; 1 when it failed.
fn collect_binary_cache(cache: &std::path::Path, collected: &CollectedCache) -> u8 {
    use provable_cli::holds;
    let now = std::time::SystemTime::now();
    let url = &collected.url;
    if !holds::due(cache, url, now) {
        println!("provable gc: {url}: no collection due: one ran less than a day ago");
        return 0;
    }
    let with = match &collected.authority {
        None => None,
        Some(name) => match provable_cli::deploy::machine_routes_of(collected.routes.as_deref())
            .and_then(|routes| routes.acquire(name).map_err(|refusal| refusal.to_string()))
        {
            Ok(with) => Some(with),
            Err(why) => {
                eprintln!("provable gc: {url}: not collected: the authority {name}: {why}");
                return 1;
            }
        },
    };
    let collection = provable_cli::objects::Objects::of(url)
        .and_then(|objects| holds::collect(cache, url, &objects, with.as_ref(), now));
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30));
    match collection {
        Ok(c) => {
            let lapsed = c.holds.iter().filter(|held| held.lapsed).count();
            println!(
                "provable gc: {url}: {} holds files ({lapsed} lapsed) hold {} of its {} paths; {} younger than the grace are kept",
                c.holds.len(),
                c.held,
                c.paths,
                c.young
            );
            match (c.deleting, c.collectable) {
                (_, 0) => println!("provable gc: {url}: nothing to delete"),
                (true, n) => println!("provable gc: {url}: deleted {n} paths ({})", gib(c.collectable_bytes)),
                (false, n) => println!(
                    "provable gc: {url}: would delete {n} paths ({}), and deletes nothing until holds files have been seen for {} days{}",
                    gib(c.collectable_bytes),
                    holds::LAPSE.as_secs() / 86_400,
                    match &c.holds_since {
                        Some(since) => format!(" (since {since})"),
                        None => " (none has been seen)".into(),
                    }
                ),
            }
            for error in &c.errors {
                eprintln!("provable gc: {url}: {error}");
            }
            u8::from(!c.errors.is_empty())
        }
        Err(why) => {
            eprintln!("provable gc: {url}: not collected: {why}");
            1
        }
    }
}

/// Say what a look at the store came to (`provable machine gc`, and `provable prove --due` after its
/// checks), as `command`; and its exit code: 0 when it collected or nothing was due,
/// [`NOT_NOW`] when runs held the store, 1 when it failed.
fn say_collection(looked: Result<provable_cli::collect::Looked, String>, command: &str) -> u8 {
    use provable_cli::collect::{Due, Looked};
    let gib = |bytes: Option<u64>| {
        bytes
            .map(|bytes| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30)))
            .unwrap_or_else(|| "?".into())
    };
    match looked {
        Ok(Looked::NotDue { last }) => {
            println!(
                "provable {command}: no garbage collection due: nothing let go since the last, which ended {last}"
            );
            0
        }
        Ok(Looked::NotNow { due, held_by }) => {
            let why = match due {
                Due::First => "none has run here".to_owned(),
                Due::Released { releases, since } => format!("{releases} releases since {since}"),
                Due::Not { .. } => "asked".to_owned(),
            };
            println!(
                "provable {command}: garbage collection due ({why}), not now: runs hold the store ({})",
                held_by.join("; ")
            );
            NOT_NOW
        }
        Ok(Looked::Collected(collection)) => match &collection.error {
            None => {
                println!(
                    "provable {command}: collected the store ({}) in {:.1}s: {}; free {} -> {}",
                    collection.why,
                    collection.seconds,
                    collection.said,
                    gib(collection.free_before),
                    gib(collection.free_after),
                );
                0
            }
            Some(error) => {
                eprintln!("provable {command}: garbage collection failed: {error}");
                1
            }
        },
        Err(error) => {
            eprintln!("provable {command}: the store was not looked at: {error}");
            1
        }
    }
}

fn say_built(built: &provable_cli::build::BuildReport, state: &std::path::Path) -> ExitCode {
    print(&built.report, "build", "entries");
    match &built.lock {
        LockOutcome::Written(name) => {
            println!("lock: {} (written)", state.join(name.as_str()).display())
        }
        LockOutcome::Confirmed(name) => {
            println!("lock: {} (already there)", state.join(name.as_str()).display())
        }
        LockOutcome::NotACommit { dirty_revision } => println!(
            "lock: none, the source has changes not committed ({})",
            dirty_revision.as_deref().unwrap_or("not a git repository")
        ),
        LockOutcome::Incomplete => println!("lock: none, not every entry was built and read back"),
        LockOutcome::Conflict(why) => println!("lock: refused, {why}"),
    }
    match &built.held {
        Some(Ok(dir)) => println!("held: the lock's outputs, by {}", dir.display()),
        Some(Err(why)) => println!("held: no, the lock's outputs could not be held: {why}"),
        None => {}
    }
    let lock_ok = !matches!(built.lock, LockOutcome::Conflict(_));
    say_short(&built.report, "prove --builds");
    if built.report.all_passed() && lock_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Whether the flake asks that every run of its checks start a recheck behind itself
/// (`provable.recheckAfter`), asked of what the run was of: `subject`, or the folder as it
/// is when it is in no Git repository. Asked once the run has reported, so a flake that
/// cannot be asked is one that does not.
fn flake_rechecks(flake: &std::path::Path, subject: Option<&provable_steps::runs::Subject>) -> bool {
    let reference = match subject {
        Some(subject) => Ok(subject.reference.clone()),
        None => NixCli.resolve(flake).map(|resolved| resolved.reference),
    };
    reference
        .and_then(|reference| NixCli.homes(&reference))
        .map(|declared| declared.recheck_after)
        .unwrap_or(false)
}

/// `options`, for a recheck of what a run was of: the very commit it evaluated, a snapshot's
/// included, so edits since cannot change what is rechecked.
fn of_the_run(options: &Options, subject: Option<&provable_steps::runs::Subject>) -> Options {
    Options {
        of: match subject {
            Some(subject) => provable_cli::subject::Of::Rev(subject.commit.clone()),
            None => options.of.clone(),
        },
        ..options.clone()
    }
}

/// Start a recheck behind a run that took `ran`, and say so: the run does not wait for it.
fn recheck_behind(options: &Options, ran: std::time::Duration) {
    let budget = provable_cli::recheck::budget(ran);
    match provable_cli::recheck::start(options, budget) {
        Ok(process) => println!(
            "recheck: started behind this run (process {process}, up to {}s); it says what it does in {}",
            budget.as_secs(),
            options.state.join("recheck.log").display()
        ),
        Err(why) => eprintln!("provable: {why}"),
    }
}

/// The chain behind a commit, link by link; its exit status.
fn say_evidence(chain: &provable_cli::evidence::Chain) -> ExitCode {
    use provable_cli::evidence::{complete, gaps};
    let start = |key: &str| key.chars().take(12).collect::<String>();
    let whole = complete(chain);
    println!(
        "provable show evidence: {} at {}: {}",
        chain.target,
        chain.commit,
        if whole { "complete" } else { "not complete" }
    );
    println!(
        "  {}: {}{}",
        chain.admission,
        if chain.admitted { "admitted" } else { "refused" },
        if chain.require_confined {
            "; the target takes only passes made under provable's own confinement"
        } else {
            ""
        }
    );
    for requirement in &chain.requirements {
        let stands = match &requirement.pass {
            None => requirement.said.clone().unwrap_or_default(),
            Some(pass) => {
                let again = match (pass.runs, pass.failed) {
                    (0, _) => "never run again".to_owned(),
                    (1, 0) => "ran again once and passed".to_owned(),
                    (runs, 0) => format!("ran again {runs} times and passed each"),
                    (runs, failed) if pass.newest_failed => {
                        format!("ran again {runs} times, {failed} failed, the newest among them")
                    }
                    (runs, failed) => format!("ran again {runs} times, {failed} failed, the newest passed"),
                };
                // Of those, the runs another machine saw, shared signed; and what could
                // not be read of what other machines shared.
                let again = match (pass.elsewhere, &pass.unseen) {
                    (0, None) => again,
                    (elsewhere, None) => format!("{again} ({elsewhere} of them on another machine, shared signed)"),
                    (_, Some(why)) => format!("{again}; what other machines saw of it could not be read: {why}"),
                };
                match (&pass.held, &pass.signed_by) {
                    (Some(_), _) => format!(
                        "pass {} (run {}) {}, {}; {again}",
                        start(&pass.named),
                        pass.run.as_deref().unwrap_or_default(),
                        match (&pass.read_from, &pass.signed_by) {
                            (Some(from), Some(signer)) => format!(
                                "made on another machine, read from {from} and its signature by {} checked here",
                                provable_cli::shared::short(signer)
                            ),
                            _ => "read here".to_owned(),
                        },
                        match pass.confined.as_deref() {
                            Some("provable") => "made under provable's confinement",
                            Some("inherited") => "made inside a sandbox around provable",
                            Some(_) => "made where nothing confined it",
                            None => "a host check's",
                        }
                    ),
                    (None, Some(signer)) => format!(
                        "pass {} not read here: made on another machine, taken signed by {} (--shared reads it and checks that)",
                        start(&pass.named),
                        provable_cli::shared::short(signer)
                    ),
                    (None, None) => format!("pass {} is not among this machine's records", start(&pass.named)),
                }
            }
        };
        println!(
            "  {}: {}; {stands}",
            requirement.name,
            if requirement.met { "met" } else { "not met" }
        );
        // What an observer saw of its command, the newest time it was run again watched:
        // the files outside the step's own folders, the store and the system's, by folder.
        if let Some(observed) = requirement.pass.iter().find_map(|pass| pass.observed.as_ref()) {
            let mut folders: Vec<(&String, &usize)> = observed.outside.iter().collect();
            folders.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let shown: Vec<String> = folders
                .iter()
                .take(6)
                .map(|(folder, opens)| format!("{folder} {opens}"))
                .collect();
            let mut short = vec![];
            if observed.unresolved > 0 {
                short.push(format!("{} of its opens could not be placed", observed.unresolved));
            }
            if observed.lost {
                short.push("events were lost".to_owned());
            }
            if observed.behind {
                short.push("the observer was behind".to_owned());
            }
            println!(
                "      observed by {} {}: {} processes made {} opens, {} of files that are the machine's own{}{}{}",
                observed.observer,
                observed.version,
                observed.processes,
                observed.opens,
                observed.outside.values().sum::<usize>(),
                match shown.is_empty() {
                    true => String::new(),
                    false => format!(
                        " ({}{})",
                        shown.join(", "),
                        if folders.len() > shown.len() { ", …" } else { "" }
                    ),
                },
                match &observed.system {
                    Some(system) => format!(
                        ", {} of the system's{}",
                        system.opens,
                        system
                            .build
                            .as_ref()
                            .map(|build| format!(" (build {build})"))
                            .unwrap_or_default()
                    ),
                    None => String::new(),
                },
                match short.is_empty() {
                    true => String::new(),
                    false => format!("; {}", short.join(", ")),
                }
            );
        }
        // Marked data in what its step left: which marker, where this machine wrote down
        // that it was planted, and where in the step's output it was.
        for seen in requirement
            .pass
            .iter()
            .flat_map(|pass| &pass.marks)
            .flat_map(|marks| &marks.seen)
        {
            let planted = provable_cli::marks::default_root()
                .and_then(|root| provable_cli::marks::planted(&root, &seen.marker))
                .map_or_else(
                    || "planted by nothing this machine wrote down".to_owned(),
                    |planted| format!("planted: {planted}"),
                );
            println!(
                "    marked data: marker {} was in its {}, line {} ({planted})",
                start(&seen.marker),
                seen.within,
                seen.line
            );
        }
    }
    // And of all of them: how much was looked through, so that none seen says something,
    // and how many passes' steps could not be looked at from here.
    let passes: Vec<_> = chain
        .requirements
        .iter()
        .filter_map(|requirement| requirement.pass.as_ref())
        .collect();
    if !passes.is_empty() {
        let scanned: Vec<_> = passes.iter().filter_map(|pass| pass.marks.as_ref()).collect();
        let (bytes, seen): (u64, usize) = scanned.iter().fold((0, 0), |(bytes, seen), marks| {
            (bytes + marks.bytes, seen + marks.seen.len())
        });
        println!(
            "  marked data: {} in what the {} steps scanned left ({bytes} bytes of logs, events and outputs){}",
            match seen {
                0 => "none".to_owned(),
                seen => format!("{seen} seen"),
            },
            scanned.len(),
            match passes.len() - scanned.len() {
                0 => String::new(),
                unscanned =>
                    format!("; {unscanned} passes say nothing of it (not read here, or made before steps were scanned)"),
            }
        );
    }
    if !passes.is_empty() {
        let watched = passes.iter().filter(|pass| pass.observed.is_some()).count();
        println!(
            "  observed: {watched} of the {} passes have a run of them again that an observer watched{}",
            passes.len(),
            if watched == 0 {
                " (prove --recheck --observe)"
            } else {
                ""
            }
        );
    }
    if let Some(channel) = &chain.channel {
        let reference = provable_cli::channel::reference(&chain.target);
        match &channel.at {
            Some(at) if channel.names == chain.commit => println!(
                "  {reference}: named this commit at {at}, {}",
                if channel.signed {
                    // The end of each key: every key of one algorithm begins the same.
                    let ends: Vec<String> = channel
                        .signed_by
                        .iter()
                        .filter_map(|key| key.split_once(' '))
                        .map(|(algorithm, key)| {
                            let end: String = key.chars().skip(key.chars().count().saturating_sub(12)).collect();
                            format!("{algorithm} …{end}")
                        })
                        .collect();
                    format!("signed as the target pins it, by {}", ends.join(" and "))
                } else {
                    "not signed by a key the target pins".to_owned()
                }
            ),
            Some(at) => println!(
                "  {reference}: at {at} it names {}, and no move of it named this commit",
                channel.names
            ),
            None => println!("  {reference}: never published in this repository"),
        }
    }
    for gap in gaps(chain) {
        println!("  does not hold: {gap}");
    }
    if whole { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

/// Ask for `checks`, or withdraw that they were asked for, and say what was done.
fn say_asked(options: &GateOptions, checks: &[String], withdraws: bool) -> ExitCode {
    let target = &options.target;
    let of = match checks {
        [] => "all that other systems are to prove".to_owned(),
        checks => checks.join(", "),
    };
    let done = if withdraws {
        provable_cli::ask::withdraw(&NixCli, options, checks).map(|(commit, was)| match was {
            true => println!("withdrawn: {of}, of {commit} for {target}"),
            false => println!("nothing to withdraw: {of}, of {commit} for {target}, is not asked for here"),
        })
    } else {
        provable_cli::ask::ask(&NixCli, options, checks).map(|asked| {
            for (system, checks) in &asked.of {
                let what = if checks.is_empty() {
                    "its builds".to_owned()
                } else {
                    checks.join(", ")
                };
                println!(
                    "asked: a machine of {system} for {what}, of {} for {target}",
                    asked.commit
                );
            }
            println!("request: {}", asked.at);
            for (machine, told) in provable_cli::hint::send(&options.hints) {
                if let Err(why) = told {
                    println!("hint: {machine} could not be told to look ({why}); it looks by itself on its interval");
                }
            }
            println!("where it stands: provable show due {target} --rev {}", asked.commit);
        })
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("provable ask: {why}");
            ExitCode::from(2)
        }
    }
}

/// The gate's answer, said; its exit status.
fn say_gated(report: &provable_cli::gate::GateReport, state: &std::path::Path) -> ExitCode {
    let admission = &report.admission;
    println!(
        "provable admit: {} at {}: {}",
        admission.target,
        admission.commit,
        if admission.admitted { "admitted" } else { "refused" }
    );
    let width = admission
        .requirements
        .iter()
        .map(|r| r.kind.len() + r.system.len() + r.name.len() + 2)
        .max()
        .unwrap_or(0);
    for requirement in &admission.requirements {
        if brief() && requirement.met {
            continue;
        }
        let name = format!("{} {}/{}", requirement.kind, requirement.system, requirement.name);
        let state = if requirement.met { "met" } else { "not met" };
        let detail = requirement
            .evidence
            .as_deref()
            .or(requirement.why.as_deref())
            .unwrap_or("");
        println!("  {name:width$}  {state:7}  {detail}");
    }
    for (system, lock) in &report.locks {
        if brief() && !matches!(lock, LockOutcome::Conflict(_)) {
            continue;
        }
        match lock {
            LockOutcome::Written(name) => {
                println!("lock {system}: {} (written)", state.join(name.as_str()).display())
            }
            LockOutcome::Confirmed(name) => {
                println!("lock {system}: {} (already there)", state.join(name.as_str()).display())
            }
            LockOutcome::Conflict(why) => println!("lock {system}: refused, {why}"),
            _ => println!("lock {system}: none, not every declared entry is in the binary cache"),
        }
    }
    println!("record: {}", state.join(report.record.as_str()).display());
    if let Some(earlier) = &report.earlier {
        println!("tree: {}", earlier.said(&report.admission.target));
    }
    let to = |pushed: &Option<String>| match pushed {
        Some(remote) => format!(", pushed to {remote}"),
        None => String::new(),
    };
    if let Some(why) = &report.no_channel {
        println!("channel: none published: {why}");
    }
    let published = match &report.channel {
        None => true,
        Some(Ok(Published::Moved {
            reference,
            at,
            pushed,
            signed,
            cosigned,
            source,
            ..
        })) => {
            let signed = match (signed, cosigned) {
                (Some(_), Some(_)) => ", signed and co-signed",
                (Some(_), None) => ", signed",
                (None, Some(_)) => ", co-signed",
                (None, None) => "",
            };
            println!(
                "channel: {reference} now names this commit ({at}){signed}{}",
                to(pushed)
            );
            if let Some(source) = source {
                println!("channel: it gives the commit's own outputs, from its source at {source}");
            }
            true
        }
        Some(Ok(Published::Unchanged { reference, pushed, .. })) => {
            println!("channel: {reference} already names this commit{}", to(pushed));
            true
        }
        Some(Ok(Published::NotAfter { reference, names })) => {
            println!("channel: {reference} stays at {names}, which this commit is not after");
            true
        }
        Some(Err(error)) => {
            println!("channel: not published: {error}");
            false
        }
    };
    // Said when it went well too, however little is asked for: nothing said would read the
    // same as a gate that never tried.
    if let Some(holds) = &report.holds {
        println!("holds: {}", holds.said());
    }
    if let Some(why) = &report.holds_unrecorded {
        println!("holds: not recorded: {why}");
    }
    for (machine, told) in &report.hinted {
        match told {
            Ok(()) => println!("hint: {machine} was told to look"),
            Err(why) => {
                println!("hint: {machine} could not be told to look ({why}); it looks by itself on its interval")
            }
        }
    }
    for waited in &report.waited {
        println!(
            "waited: {}s for a machine of {} to {}: {}{}",
            waited.seconds,
            waited.system,
            if waited.passes {
                "share a pass for each check of that system"
            } else {
                "build what the binary cache lacked"
            },
            match (waited.held, waited.passes) {
                (true, true) => "they are shared now",
                (false, true) => "some are still not shared",
                (true, false) => "it holds it now",
                (false, false) => "it still lacks it",
            },
            match &waited.asked {
                Ok(at) => format!(
                    " (asked by {} at {at})",
                    provable_cli::channel::request_reference(&report.admission.target, &report.admission.commit)
                ),
                Err(why) => format!(" (no machine was asked: {why})"),
            }
        );
        match &waited.said {
            Some(said) if waited.other_keys || said.starts_with("a pass it shared") => {
                println!("waited: it ended there: {said}")
            }
            Some(said) => {
                println!("waited: it ended there, since that machine answered that it does not meet: {said}")
            }
            // No answer, and what was waited for did not come: whether a machine ever took
            // the request says which kind of silence that was.
            None if !waited.held && waited.passes => println!("waited: {}", waited.silence()),
            None => {}
        }
    }
    // An admission on a second answer says what the first was.
    for refusal in admission.refusals.iter().filter(|_| admission.admitted) {
        println!(
            "refused before: the machine of {} refused this commit at {}, and was asked again: {}",
            refusal.system, refusal.at, refusal.said
        );
    }
    match &report.answered {
        None => {}
        Some(Ok(true)) => println!("answer: said what became of this machine's part, for the gate that asked"),
        Some(Ok(false)) => println!("answer: this machine had answered for this commit already"),
        Some(Err(why)) => println!("answer: not given: {why}"),
    }
    if report.taken > 0 {
        println!(
            "passes: {} read here were made on another machine, which shared them signed",
            report.taken
        );
    }
    match &report.shared {
        Some(Ok(shared)) if shared.written + shared.there > 0 => println!(
            "passes: of those this machine made, {} shared now in {} and {} there already{}",
            shared.written,
            shared.url,
            shared.there,
            match shared.rechecks {
                0 => String::new(),
                runs => format!("; and {runs} runs of them again, as this machine saw them end"),
            }
        ),
        Some(Ok(_)) | None => {}
        Some(Err(why)) => println!("passes: not shared: {why}"),
    }
    // Said at every gate, whatever it judged: where the pinned keys are on their way to
    // post-quantum ones, and the next step.
    for next in report.trust.iter().filter(|_| !brief()) {
        println!("trust: {next}");
    }
    // What the commit claims, and what its records and its parent's say of each claim.
    match &report.claims {
        None => {}
        Some(Ok(judgement)) => {
            for claim in &judgement.judged {
                println!("claims: {}", claim.line());
            }
        }
        Some(Err(why)) => println!("claims: not judged: {why}"),
    }
    match &report.unread_claim {
        Ok(None) => {}
        Ok(Some(said)) => println!("claims: warning: {said}"),
        Err(why) => println!("claims: the commit's message could not be read: {why}"),
    }
    // Where the admitted commit landed, when the target says where one does.
    let landed = match &report.landed {
        None => true,
        Some(Ok(reference)) => {
            println!("landed: {reference} names this commit");
            true
        }
        Some(Err(why)) => {
            println!("landed: not landed: {why}");
            false
        }
    };
    if admission.admitted && published && landed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    // What else collects this machine's store is said by its own files, read from here.
    let _ = provable_cli::status::SYSTEM_ROOT.set(PathBuf::from("/"));
    let typed: Vec<String> = std::env::args().skip(1).collect();
    if let Some(help) = provable_cli::help::asked(&typed, USAGE) {
        println!("{help}");
        return ExitCode::SUCCESS;
    }
    let request = match without_job(typed.clone()).and_then(|typed| parse(typed.into_iter())) {
        Ok(request) => request,
        Err(message) => {
            // A refusal ends with the usage text: said as much of it as bears on what was
            // typed.
            match message.strip_suffix(USAGE) {
                Some(said) => eprintln!("{said}{}", provable_cli::help::refused(&typed, USAGE)),
                None => eprintln!("{message}"),
            }
            return ExitCode::from(2);
        }
    };
    match request {
        Request::Deploy(request) => deploy_main(request),
        Request::Signal { state, runs, json } => match provable_cli::signal::runs(&state, runs) {
            Ok((signals, unread)) => {
                let report = provable_cli::signal::json(&state, &signals, &unread);
                match json {
                    true => println!("{}", serde_json::to_string_pretty(&report).expect("JSON")),
                    false => println!("{}", provable_cli::signal::said(&report)),
                }
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("provable show signal: {why}");
                ExitCode::from(2)
            }
        },
        Request::GuideDocs => {
            println!("{}", provable_cli::help::guide_docs());
            ExitCode::SUCCESS
        }
        Request::Status { folders, cache, json } => {
            use provable_cli::status::Level;
            let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_millis() as i64)
                .unwrap_or(0);
            let deploy = provable_cli::deploy::default_root();
            let status = provable_cli::status::status_with(&folders, cache.as_deref(), deploy.as_deref(), now);
            match json {
                true => println!("{}", serde_json::to_string_pretty(&status).expect("JSON")),
                false => provable_cli::status::said(&status)
                    .iter()
                    .for_each(|line| println!("{line}")),
            }
            match status.level {
                Level::Ok => ExitCode::SUCCESS,
                Level::Attention => ExitCode::from(NOT_NOW),
                Level::Failing => ExitCode::from(1),
            }
        }
        Request::Taken { input, folders, json } => {
            use provable_cli::take::Stands;
            let (newest, stands) = provable_cli::take::taken(&input, &folders);
            if json {
                let said = provable_cli::take::taken_json(&input, newest.as_deref(), &stands);
                println!("{}", serde_json::to_string_pretty(&said).expect("JSON"));
            } else {
                match &newest {
                    Some(commit) => {
                        println!("provable show taken: the newest commit of {input} a take here is of is {commit}")
                    }
                    None => println!("provable show taken: no take of {input} is recorded here"),
                }
                for (folder, stands) in &stands {
                    println!("  {}", provable_cli::take::stands_said(folder, stands));
                }
            }
            match stands.iter().all(|(_, stands)| matches!(stands, Stands::At(_))) {
                true => ExitCode::SUCCESS,
                false => ExitCode::from(1),
            }
        }
        Request::SampleReport { state, check, run } => {
            match provable_cli::sample::report(&state, &check, run.as_deref()) {
                Ok(found) => {
                    eprintln!("{}", provable_cli::sample::first_line(&found));
                    println!("{}", serde_json::to_string_pretty(&found).expect("JSON"));
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("provable sample: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Request::SampleThere { machine, words } => {
            use provable_cli::reach::{NOT_REACHED, command};
            let ended = command(&machine, &words)
                .and_then(|mut command| command.status().map_err(|error| format!("ssh {machine}: {error}")));
            match ended.map(|status| status.code()) {
                // What it printed is that machine's answer, and so is how it ended.
                Ok(Some(code)) if code != NOT_REACHED => ExitCode::from(u8::try_from(code).unwrap_or(1)),
                Ok(_) => {
                    eprintln!(
                        "provable sample: {machine} was not reached, or was lost before it answered: this says nothing of the run"
                    );
                    ExitCode::from(NOT_REACHED as u8)
                }
                Err(why) => {
                    eprintln!("provable sample: {machine} could not be asked: {why}");
                    ExitCode::from(NOT_REACHED as u8)
                }
            }
        }
        Request::Sample(asked) => match provable_cli::sample::sample(&asked) {
            Ok(found) => {
                eprintln!("{}", provable_cli::sample::first_line(&found));
                println!("{}", serde_json::to_string_pretty(&found).expect("JSON"));
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("provable sample: {why}");
                ExitCode::FAILURE
            }
        },
        Request::HintSend(to) => {
            let mut reached = true;
            for (machine, told) in provable_cli::hint::send(&to) {
                match told {
                    Ok(()) => println!("{machine} was told to look"),
                    Err(why) => {
                        reached = false;
                        println!("{machine} could not be told to look: {why}");
                    }
                }
            }
            if reached { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        // Nothing on standard output, which may be the turn's file; and whoever would read
        // standard error may be gone, which is no reason to stop.
        Request::ServiceReturn { name, holding } => {
            use std::io::Write as _;
            let mut said = std::io::stderr();
            match provable_effect::service::return_when_left(&name, holding) {
                Ok(None) => ExitCode::SUCCESS,
                Ok(Some(settled)) => {
                    let _ = writeln!(said, "provable machine service: {settled}");
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    let _ = writeln!(said, "provable machine service: {why}");
                    ExitCode::from(1)
                }
            }
        }
        Request::Service(request) => {
            use provable_effect::service::{Agent, Did, Hands, Launchctl, remove, restart, restarting};
            // A person's agents are loaded into their own session, and kept where launchd
            // looks for them.
            let own = |domain: Option<String>| {
                domain.unwrap_or_else(|| format!("gui/{}", rustix::process::getuid().as_raw()))
            };
            let kept = |installed: Option<PathBuf>, label: &str| {
                installed.unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join("Library/LaunchAgents")
                        .join(format!("{label}.plist"))
                })
            };
            let pause = |long: std::time::Duration| std::thread::sleep(long);
            // The command to run while an agent is stopped: its own output is its own.
            let run = |command: &[String]| -> Result<(), String> {
                let status = std::process::Command::new(&command[0])
                    .args(&command[1..])
                    .status()
                    .map_err(|error| format!("{} could not be started: {error}", command[0]))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("{} ended with {status}", command[0]))
                }
            };
            let process = |pid: Option<u32>| pid.map_or("no process".to_owned(), |pid| format!("process {pid}"));
            let end = |process: u32| {
                if let Some(process) = i32::try_from(process).ok().and_then(rustix::process::Pid::from_raw) {
                    let _ = rustix::process::kill_process(process, rustix::process::Signal::TERM);
                }
            };
            let hands = Hands {
                pause: &pause,
                run: &run,
                running: &provable_effect::service::running_as,
                end: &end,
            };
            // One restart of a label at a time, unless whoever calls already holds its turn
            // (a check that borrowed the service, which stops and starts it through here).
            let ServiceAsked { request, holding } = request;
            let name = match &request {
                ServiceRequest::Restart { label, .. }
                | ServiceRequest::Remove { label, .. }
                | ServiceRequest::Stop { label, .. } => label.clone(),
            };
            let _turn = match provable_effect::service::turn(&name, holding, "provable machine service") {
                Ok(turn) => turn,
                Err(why) => {
                    eprintln!("provable machine service: {why}");
                    return ExitCode::from(2);
                }
            };
            let outcome = match request {
                ServiceRequest::Restart {
                    label,
                    plist,
                    installed,
                    domain,
                    running,
                    if_running,
                    while_stopped,
                    program,
                    within,
                } => {
                    let agent = Agent {
                        installed: kept(installed, &label),
                        domain: own(domain),
                        label: label.clone(),
                        plist,
                        running,
                        if_running,
                        while_stopped,
                        program,
                        within,
                    };
                    let change = || restart(&Launchctl, &agent, &hands);
                    let done = match holding {
                        true => change(),
                        false => match restarting(&label, "provable machine service", change) {
                            Ok(done) => done,
                            Err(why) => {
                                eprintln!("provable machine service: {why}");
                                return ExitCode::from(2);
                            }
                        },
                    };
                    done.map(|did| {
                        let took: Vec<String> = did
                            .took
                            .iter()
                            .map(|(stage, long)| format!("{} {:.1}s", stage.said(), long.as_secs_f64()))
                            .collect();
                        match did.did {
                            Did::Left => format!("{label}: left as it is: loaded, unchanged and not running"),
                            done => format!(
                                "{label}: {}{}; it ran as {}, and now runs as {} ({})",
                                match done {
                                    Did::Replaced if did.was_loaded => "unloaded, replaced, loaded again",
                                    Did::Replaced => "installed and loaded",
                                    Did::Restarted => "restarted in place",
                                    _ => "found unloaded, loaded",
                                },
                                match did.outside.as_slice() {
                                    [] => String::new(),
                                    outside =>
                                        format!(", after ending process {outside:?}, which ran it outside its agent"),
                                },
                                process(did.before),
                                process(did.now),
                                took.join(", ")
                            ),
                        }
                    })
                }
                ServiceRequest::Stop {
                    label,
                    domain,
                    program,
                    within,
                } => {
                    provable_effect::service::stop(&Launchctl, &own(domain), &label, program.as_deref(), within, &hands)
                        .map(|outside| match outside.as_slice() {
                            [] => format!("{label}: stopped"),
                            outside => {
                                format!(
                                    "{label}: stopped, and process {outside:?}, which ran it outside its agent, ended"
                                )
                            }
                        })
                }
                ServiceRequest::Remove {
                    label,
                    installed,
                    domain,
                    within,
                } => remove(
                    &Launchctl,
                    &own(domain),
                    &label,
                    &kept(installed, &label),
                    within,
                    &pause,
                )
                .map(|there| match there {
                    true => format!("{label}: unloaded, and its property list removed"),
                    false => format!(
                        "{label}: nothing to take away: launchd did not have it, and no property list was there"
                    ),
                }),
            };
            match outcome {
                Ok(said) => {
                    println!("provable machine service: {said}");
                    ExitCode::SUCCESS
                }
                Err(failed) => {
                    eprintln!(
                        "provable machine service: it failed to {}: {}",
                        failed.stage.said(),
                        failed.why
                    );
                    ExitCode::from(1)
                }
            }
        }
        Request::Mark {
            what,
            marks,
            planted,
            files,
        } => {
            use provable_cli::marks;
            let short = |marker: &str| marker.chars().take(12).collect::<String>();
            let done = match what.as_str() {
                // The marker is printed once, here, for whoever plants it; what is kept is
                // its hash and where they said it went.
                "new" => marks::new().and_then(|marker| {
                    let said = planted.as_deref().unwrap_or("not said");
                    let written = marks::register(&marks, &marker, said, None)?;
                    println!("{marker}");
                    eprintln!(
                        "provable mark: marker {} written down as planted: {said}",
                        short(&written.marker)
                    );
                    Ok(0)
                }),
                "plant" => marks::plant(&marks, &files[0], planted.as_deref()).map(|written| {
                    println!(
                        "provable mark: marker {} planted: {}",
                        short(&written.marker),
                        written.planted
                    );
                    0
                }),
                "list" => {
                    let registered = marks::registered(&marks);
                    for marker in &registered {
                        println!(
                            "{} planted {}: {}{}",
                            short(&marker.marker),
                            marker.at,
                            marker.planted,
                            match marks::in_place(marker) {
                                Some(true) => "; in place",
                                Some(false) => "; no longer in its file",
                                None => "",
                            }
                        );
                    }
                    if registered.is_empty() {
                        println!("provable mark: none written down in {}", marks.display());
                    }
                    Ok(0)
                }
                _ if files.iter().any(|file| !file.is_file()) => Err(format!(
                    "{} is not a file",
                    files.iter().find(|file| !file.is_file()).expect("one is not").display()
                )),
                _ => {
                    // Each file by its own path; what is seen is said with where this
                    // machine wrote down that it was planted, when it did.
                    let named: Vec<(String, &PathBuf)> =
                        files.iter().map(|file| (file.display().to_string(), file)).collect();
                    let asked: Vec<(&str, &std::path::Path)> = named
                        .iter()
                        .map(|(name, file)| (name.as_str(), file.as_path()))
                        .collect();
                    let scanned = marks::scan(&asked);
                    let seen: Vec<serde_json::Value> = scanned
                        .seen
                        .iter()
                        .map(|seen| {
                            let mut said = serde_json::to_value(seen).unwrap_or_default();
                            said["planted"] = marks::planted(&marks, &seen.marker).into();
                            said
                        })
                        .collect();
                    println!(
                        "{}",
                        serde_json::json!({ "scanned": scanned.scanned, "bytes": scanned.bytes, "seen": seen, "unread": scanned.unread })
                    );
                    match (scanned.unread.is_empty(), scanned.seen.is_empty()) {
                        (false, _) => Ok(2),
                        (true, false) => Ok(1),
                        (true, true) => Ok(0),
                    }
                }
            };
            match done {
                Ok(status) => ExitCode::from(status),
                Err(why) => {
                    eprintln!("provable mark: {why}");
                    ExitCode::from(2)
                }
            }
        }
        // One turn of the repository's gate, each part by its own command and in this
        // order: a take may move the branch, which the admissions then judge. A part that
        // could not be done does not stop the rest: each says what it found, and the turn
        // ends as the worst of them did.
        Request::Gate(turn) => {
            let provable = match std::env::current_exe() {
                Ok(provable) => provable,
                Err(error) => {
                    eprintln!("provable gate: where this program is could not be told: {error}");
                    return ExitCode::from(2);
                }
            };
            let flake = turn.flake.display().to_string();
            let mut parts: Vec<Vec<String>> = vec![];
            for input in &turn.inputs {
                let mut part: Vec<String> = ["take", "--brief", "--flake", &flake]
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect();
                part.extend(["--branch".into(), turn.branch.clone()]);
                part.extend(["--remote".into(), turn.remote.clone()]);
                part.extend(["--channel".into(), input.channel.clone()]);
                part.extend(["--project".into(), input.project.clone()]);
                if let Some(wait) = &turn.wait {
                    part.extend(["--wait".into(), wait.clone()]);
                }
                for key in &input.signed_by {
                    part.extend(["--signed-by".into(), key.clone()]);
                }
                part.extend([input.name.clone(), turn.target.clone()]);
                parts.push(part);
            }
            parts.push(
                ["prove", "--due", "--brief", "--flake", &flake]
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect(),
            );
            let mut admit: Vec<String> = ["admit", "--due", "--brief", "--flake", &flake]
                .iter()
                .map(|word| (*word).to_owned())
                .collect();
            admit.extend(["--remote".into(), turn.remote.clone()]);
            admit.extend(["--branch".into(), turn.branch.clone()]);
            if let Some(wait) = &turn.wait {
                admit.extend(["--wait".into(), wait.clone()]);
            }
            parts.push(admit);
            let mut worst = 0u8;
            for part in &parts {
                // 0: done, or nothing to do. 1: held or not admitted, which its records
                // say. Anything else: it could not be tried, which is said here.
                let ended = match std::process::Command::new(&provable).args(part).status() {
                    Ok(status) => status.code().map_or(2, |code| code.clamp(0, 255) as u8),
                    Err(error) => {
                        eprintln!("provable gate: {}: {error}", provable.display());
                        2
                    }
                };
                if ended > 1 {
                    // A take is named by its input, which is the word before its target.
                    let named = match part[0].as_str() {
                        "take" => format!("take {}", part[part.len() - 2]),
                        _ => part[..2].join(" "),
                    };
                    eprintln!("provable gate: provable {named} could not be done (exit {ended})");
                }
                worst = worst.max(ended.min(2));
            }
            ExitCode::from(worst)
        }
        Request::Answer(proves) => {
            use provable_cli::answer::Came;
            let say = |what: &str| {
                let now = provable_steps::timestamp(std::time::SystemTime::now());
                println!("{now} provable machine answer {}: {what}", proves.name);
            };
            // What a request came to is said to the gate that made it, and here: it is no
            // failure of this job.
            match provable_cli::answer::answer(&proves, say) {
                Ok(Came::Nothing | Came::Waits { .. }) => ExitCode::SUCCESS,
                Ok(Came::Proved(commit)) => {
                    say(&format!("proved {commit}"));
                    ExitCode::SUCCESS
                }
                Ok(Came::Refused(why)) => {
                    say(&why);
                    ExitCode::SUCCESS
                }
                Ok(Came::Later(why)) => {
                    say(&format!("{why}; next time"));
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("provable machine answer: {why}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Turn(asked, command) => match provable_cli::turn::turn_soon(
            &asked,
            |asked, wait| {
                eprintln!(
                    "provable machine turn: {} waits: {}",
                    asked.name,
                    provable_cli::turn::said(asked, wait)
                );
            },
            |seconds| {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs())
            },
        ) {
            Err(why) => {
                eprintln!("provable machine turn: {why}");
                ExitCode::from(2)
            }
            // Not its turn, as was said: it asks again at its next interval.
            Ok(Err(_)) => ExitCode::from(75),
            Ok(Ok(turn)) => {
                let status = std::process::Command::new(&command[0]).args(&command[1..]).status();
                turn.end();
                match status {
                    Ok(status) => ExitCode::from(status.code().map_or(1, |code| code.clamp(0, 255) as u8)),
                    Err(error) => {
                        eprintln!("provable machine turn: {}: {error}", command[0]);
                        ExitCode::from(2)
                    }
                }
            }
        },
        Request::HintDrain => {
            match provable_cli::hint::drain_standard_input() {
                0 => {}
                1 => println!("provable machine hint: told to look"),
                hints => println!("provable machine hint: told to look, {hints} times"),
            }
            ExitCode::SUCCESS
        }
        Request::AuthorityWith { name, routes, command } => match authority_with(&name, routes, &command) {
            Ok(code) => code,
            Err(message) => {
                eprintln!("provable authority: {message}");
                ExitCode::from(2)
            }
        },
        Request::AuthoritySync {
            flake,
            routes,
            machine,
            keys_only,
        } => {
            let synced = (|| {
                let reference = NixCli.resolve(&flake)?.reference;
                let declared = provable_cli::authorities::declared(&NixCli, &reference)?;
                let routes = provable_cli::deploy::machine_routes_of(routes.as_deref())?;
                match keys_only {
                    true => provable_cli::authorities::make_keys(&flake, &declared, &machine, &routes),
                    false => provable_cli::authorities::sync(&flake, &declared, &machine, &routes),
                }
            })();
            match synced {
                Ok(synced) => {
                    for one in &synced {
                        println!(
                            "provable authority sync: {} {}: {}",
                            one.authority, one.what, one.public
                        );
                    }
                    match synced.iter().any(|one| one.what == "differs") {
                        true => ExitCode::from(1),
                        false => ExitCode::SUCCESS,
                    }
                }
                Err(why) => {
                    eprintln!("provable authority sync: {why}");
                    ExitCode::from(2)
                }
            }
        }
        Request::AuthorityEndorse {
            flake,
            routes,
            name,
            by,
        } => match provable_cli::authorities::endorse(&flake, &name, &by, routes.as_deref()) {
            Ok(()) => {
                println!(
                    "provable authority endorse: {name} endorsed by {by} in {}",
                    flake.join(provable_cli::authorities::LOCK).display()
                );
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("provable authority endorse: {why}");
                ExitCode::from(2)
            }
        },
        Request::AuthorityJwk { name, routes } => {
            let key = machine_routes(routes)
                .and_then(|routes| routes.public_key(&name))
                .and_then(|public| provable_trust::vault::jwk(&public));
            match key {
                Ok(key) => {
                    println!("{}", serde_json::json!({ "keys": [key] }));
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable authority jwk: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::AuthorityAudit {
            routes,
            flake,
            state,
            check,
        } => match authority_audit(routes, &flake, state) {
            Ok(replaceable) if check && replaceable > 0 => ExitCode::from(1),
            Ok(_) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("provable authority audit: {message}");
                ExitCode::from(2)
            }
        },
        Request::Authority {
            make_key,
            algorithm,
            presence,
            helper,
            out,
        } => match authority(make_key, algorithm.as_deref(), presence, helper, &out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("provable authority: {message}");
                ExitCode::from(2)
            }
        },
        Request::Check(mut options, of_target, then_recheck, observer) => {
            warn_if_stale(&NixCli);
            let began = std::time::Instant::now();
            // A target's checks: the ones it requires of this machine's system, as `admit` runs,
            // as the run's subject declares them: taken once here, and the run is of it.
            let mut offered: Option<Vec<String>> = None;
            if let Some(target) = &of_target {
                let reference = match provable_cli::subject::take(&options.flake, &options.of) {
                    Ok(Some(subject)) => {
                        let reference = subject.reference.clone();
                        options.of = provable_cli::subject::Of::Taken(Box::new(subject));
                        Ok(reference)
                    }
                    Ok(None) => NixCli.resolve(&options.flake).map(|resolved| resolved.reference),
                    Err(why) => Err(why),
                };
                match reference.and_then(|reference| provable_cli::admit::required_checks(&NixCli, &reference, target))
                {
                    Ok(required) if required.checks.is_empty() => {
                        println!(
                            "provable prove: the target {target} requires no check of {}",
                            required.system
                        );
                        return ExitCode::SUCCESS;
                    }
                    Ok(mut required) => {
                        if !options.only.is_empty() {
                            required.checks.retain(|check| options.only.contains(check));
                        }
                        if required.checks.is_empty() {
                            println!(
                                "provable prove: the target {target} requires none of {} of {}",
                                options.only.join(", "),
                                required.system
                            );
                            return ExitCode::SUCCESS;
                        }
                        options.only = required.checks;
                        offered = Some(required.offered);
                    }
                    Err(message) => {
                        eprintln!("provable prove: {message}");
                        return ExitCode::from(2);
                    }
                }
            }
            // From here an interrupt stops the running check's processes and ends the run
            // with records, rather than ending provable where it stands.
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable prove: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            let ran = match &offered {
                Some(offered) => provable_cli::check::check_required(&NixCli, &options, offered, observer.as_ref()),
                None => provable_cli::check::check_observed(&NixCli, &options, observer.as_ref()),
            };
            match ran {
                Ok(report) => {
                    print(&report, "prove", "checks");
                    // Asked for here, or by the flake for every run; a run that was itself
                    // a recheck has done it.
                    if !report.interrupted
                        && !options.recheck
                        && (then_recheck || flake_rechecks(&options.flake, report.subject.as_ref()))
                    {
                        recheck_behind(&of_the_run(&options, report.subject.as_ref()), began.elapsed());
                    }
                    say_short(&report, "prove");
                    if report.interrupted {
                        ExitCode::from(130)
                    } else if report.all_passed() {
                        ExitCode::SUCCESS
                    } else if report.only_not_now() {
                        // Nothing failed, and not everything was observed.
                        ExitCode::from(NOT_NOW)
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(message) => {
                    eprintln!("provable prove: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Due(mut options) => {
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable prove --due: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            // The checks that are due, then a reading on a parent's code for a claim short of
            // them there, then the store's collection, as the scheduler runs them.
            let provable_cli::due::Looked {
                checks: looked,
                readings,
                collection,
            } = provable_cli::due::look(&NixCli, &options);
            for run in readings {
                let parent = &run.parent[..run.parent.len().min(12)];
                match &run.ran {
                    Ok(report) => println!(
                        "provable prove --due: {} on the parent's code ({parent}) for a claim's readings: {}",
                        run.check,
                        report
                            .outcomes
                            .iter()
                            .map(|o| format!("{} {:?}", o.name, o.record.state))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    Err(error) => {
                        eprintln!(
                            "provable prove --due: {} could not run on the parent's code ({parent}): {error}",
                            run.check
                        )
                    }
                }
            }
            // What the collection came to fails nothing of the checks'.
            if let Some(collection) = collection {
                let _ = say_collection(collection, "prove --due");
            }
            // Each look publishes the machine's status, so what depends on the time (a
            // scheduled check overdue) is said as the time passes, by the machine's own clock.
            if matches!(looked, Ok(provable_cli::due::Due::Nothing(_))) {
                provable_cli::check::publish_status(&options.cache.root, &options.state);
            }
            match looked {
                Ok(provable_cli::due::Due::Nothing(scheduled)) => {
                    let said: Vec<String> = scheduled
                        .iter()
                        .map(|(name, until)| format!("{name} in {}", short_duration(*until)))
                        .collect();
                    match said.is_empty() {
                        true => println!("provable prove --due: no check runs of itself (`on.every`)"),
                        false => println!("provable prove --due: nothing is due; next: {}", said.join(", ")),
                    }
                    ExitCode::SUCCESS
                }
                Ok(provable_cli::due::Due::Ran(report)) => {
                    print(&report, "due", "checks");
                    say_short(&report, "prove --due");
                    if report.interrupted {
                        ExitCode::from(130)
                    } else if report.all_passed() || report.only_not_now() {
                        // What could not observe now is due again at the next look, which
                        // is what `due` is for: no failure.
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(message) => {
                    eprintln!("provable prove --due: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Root(asked) => run_root(asked),
        Request::Gc { cache, binary_cache } => {
            let store = say_collection(provable_cli::collect::look(&NixCli, &cache, true), "gc");
            let collected = binary_cache.map_or(0, |binary_cache| collect_binary_cache(&cache, &binary_cache));
            ExitCode::from(store.max(collected))
        }
        Request::Change {
            flake,
            state,
            cache,
            target,
            commit,
            board,
            machines,
            takers,
            signed_by,
            wait,
            json,
        } => {
            use provable_cli::change::{Asked, State, change, said};
            let fail = |what: String| {
                eprintln!("provable show change: {what}");
                ExitCode::from(2)
            };
            let named = format!("{commit}^{{commit}}");
            let Ok(whole) = provable_cli::git::git(&flake, &["rev-parse", "--verify", "--quiet", &named]) else {
                return fail(format!("{commit:?} names no commit of {}", flake.display()));
            };
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            let mut channels = provable_cli::change::published(&flake);
            // The target, when not said: the one judged here or published by a remote.
            let target = match target {
                Some(target) => target,
                None => {
                    let judged = std::fs::read_dir(state.join("admissions"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|entry| entry.file_name().into_string().ok());
                    let published = channels
                        .iter()
                        .filter_map(|published| published.channels.as_ref().ok())
                        .flatten()
                        .map(|(target, _)| target.clone());
                    let mut targets: std::collections::BTreeSet<String> = judged.chain(published).collect();
                    match targets.len() {
                        0 | 1 => targets.pop_first().unwrap_or_else(|| "main".into()),
                        _ => {
                            return fail(format!(
                                "this repository's targets are {}: say which with --target",
                                targets.into_iter().collect::<Vec<_>>().join(", ")
                            ));
                        }
                    }
                }
            };
            let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
            let deploy = provable_cli::deploy::default_root();
            // Who takes this repository, and by which keys, as the machine's file says: a
            // file that cannot be read is said and names none.
            let remotes: Vec<String> =
                provable_cli::git::git(&flake, &["config", "--get-regexp", r"^remote\..*\.url$"])
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| line.split_whitespace().nth(1).map(str::to_owned))
                    .collect();
            let declared = provable_cli::machine::file()
                .and_then(|file| {
                    provable_cli::machine::read(&file)
                        .map_err(|why| eprintln!("provable: {why}"))
                        .ok()
                })
                .map(|machine| machine.takers_of(&flake, &remotes))
                .unwrap_or_default();
            // Another machine's word for what it deploys and takes: its own status.
            let ask = |machine: &String| provable_cli::reach::status(machine);
            // The board: the newest changes, each read as one is, with every machine asked
            // once for all of them; as a page, or as the documents it is drawn from.
            if let Some(count) = board {
                let said_by: Vec<(String, Result<serde_json::Value, String>)> =
                    machines.iter().map(|machine| (machine.clone(), ask(machine))).collect();
                let fetched = provable_cli::brought::Fetched::default();
                let changes: Vec<provable_cli::change::Change> = provable_cli::change::recent(&flake, count)
                    .iter()
                    .map(|commit| {
                        change(&Asked {
                            repository: &flake,
                            state: &state,
                            target: &target,
                            commit,
                            cache: cache.as_deref(),
                            deploy: deploy.as_deref(),
                            machines: &said_by,
                            takers: &takers,
                            signed_by: &signed_by,
                            declared: &declared,
                            channels: &channels,
                            fetched: &fetched,
                        })
                    })
                    .collect();
                let of = flake
                    .canonicalize()
                    .ok()
                    .and_then(|folder| folder.file_name().map(|name| name.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| flake.display().to_string());
                let out = match json {
                    true => serde_json::to_string_pretty(&changes).expect("plain data"),
                    false => provable_cli::change::board(
                        &changes,
                        &format!("{of}, target {target}"),
                        &provable_steps::timestamp(std::time::SystemTime::now()),
                    ),
                };
                // A reader that has read enough closes the pipe, which is no failure.
                let _ = std::io::Write::write_all(&mut std::io::stdout().lock(), format!("{out}\n").as_bytes());
                return ExitCode::SUCCESS;
            }
            let began = std::time::Instant::now();
            let mut before: Option<provable_cli::change::Change> = None;
            let found = loop {
                let said_by: Vec<(String, Result<serde_json::Value, String>)> =
                    machines.iter().map(|machine| (machine.clone(), ask(machine))).collect();
                let found = change(&Asked {
                    repository: &flake,
                    state: &state,
                    target: &target,
                    commit: &whole,
                    cache: cache.as_deref(),
                    deploy: deploy.as_deref(),
                    machines: &said_by,
                    takers: &takers,
                    signed_by: &signed_by,
                    declared: &declared,
                    channels: &channels,
                    fetched: &Default::default(),
                });
                // A change that waits may yet move, and one that could not be looked at may
                // yet be; one that is done or held will not.
                if !found.stands.unsettled() || began.elapsed().as_secs() >= wait {
                    break found;
                }
                // What the wait sees, on standard error as it sees it: all of it at first,
                // then what changed.
                let news = match &before {
                    None => said(&found),
                    Some(before) => provable_cli::change::moved(before, &found),
                };
                if !news.is_empty() {
                    eprintln!("at {}:", provable_steps::timestamp(std::time::SystemTime::now()));
                    news.iter().for_each(|line| eprintln!("{line}"));
                }
                before = Some(found);
                std::thread::sleep(std::time::Duration::from_secs(5));
                channels = provable_cli::change::published(&flake);
            };
            match json {
                true => println!("{}", serde_json::to_string_pretty(&found).expect("plain data")),
                false => said(&found).iter().for_each(|line| println!("{line}")),
            }
            match found.stands {
                State::Done => ExitCode::SUCCESS,
                _ => ExitCode::from(1),
            }
        }
        request @ (Request::Costs { .. } | Request::Keys { .. }) => {
            let lines = match request {
                Request::Costs {
                    state,
                    runs,
                    json,
                    check: Some(check),
                } => {
                    let costs = provable_cli::costs::of_check(&state, runs, &check);
                    match json {
                        true => vec![serde_json::to_string_pretty(&costs).expect("plain data")],
                        false => provable_cli::costs::check_said(&costs, &state),
                    }
                }
                Request::Costs { state, runs, json, .. } => {
                    let costs = provable_cli::costs::costs(&state, runs);
                    match json {
                        true => vec![serde_json::to_string_pretty(&costs).expect("plain data")],
                        false => provable_cli::costs::said(&costs, &state),
                    }
                }
                Request::Keys { state, runs, json } => {
                    let keys = provable_cli::keys::keys(&state, runs);
                    match json {
                        true => vec![serde_json::to_string_pretty(&keys).expect("plain data")],
                        false => provable_cli::keys::said(&keys, &state),
                    }
                }
                _ => unreachable!("matched above"),
            };
            // A reader that has read enough (`| head`) closes the pipe: that ends the
            // saying, and is no failure.
            let mut out = std::io::stdout().lock();
            for line in lines {
                if std::io::Write::write_all(&mut out, format!("{line}\n").as_bytes()).is_err() {
                    break;
                }
            }
            ExitCode::SUCCESS
        }
        Request::Build(options) => match build(&NixCli, &options) {
            Ok(built) => say_built(&built, &options.state),
            Err(message) => {
                eprintln!("provable prove --builds: {message}");
                ExitCode::from(2)
            }
        },
        Request::Evidence(options, lean, json) => match provable_cli::evidence::gather(&options) {
            Ok(chain) => {
                if let Some(file) = &lean
                    && let Err(error) = std::fs::write(file, provable_cli::evidence::lean(&chain))
                {
                    eprintln!("provable show evidence: {}: {error}", file.display());
                    return ExitCode::from(2);
                }
                if json {
                    let said = provable_cli::evidence::json(&chain);
                    println!("{}", serde_json::to_string_pretty(&said).expect("JSON"));
                    return match provable_cli::evidence::complete(&chain) {
                        true => ExitCode::SUCCESS,
                        false => ExitCode::from(1),
                    };
                }
                say_evidence(&chain)
            }
            Err(message) => {
                eprintln!("provable show evidence: {message}");
                ExitCode::from(2)
            }
        },
        Request::Ask(options, checks, withdraws) => say_asked(&options, &checks, withdraws),
        Request::Outstanding(options) => match provable_cli::outstanding::outstanding(&NixCli, &options) {
            Ok(outstanding) => {
                use provable_cli::outstanding::{passed, said};
                for line in said(&options.target, &outstanding) {
                    println!("{line}");
                }
                ExitCode::from(passed(&outstanding).map_or(2, |passed| u8::from(!passed)))
            }
            Err(message) => {
                eprintln!("provable show due: {message}");
                ExitCode::from(2)
            }
        },
        Request::Taking(options, waits, request) => {
            let request = request.as_deref();
            let (told, what) = match &waits {
                None => (
                    provable_cli::gate::taking(&NixCli, &options, request),
                    "took the request",
                ),
                Some(on) => (
                    provable_cli::gate::waiting(&NixCli, &options, request, on),
                    "has the request and waits for its turn",
                ),
            };
            match told {
                Ok(true) => {
                    println!("provable admit: said that this machine {what}, for the gate that asked");
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    println!(
                        "provable admit: nothing to say: it was said already, or the target names no one to sign it"
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable admit: it could not be said that this machine {what}: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Judge(options, request) => match match &request {
            None => gate(&NixCli, &options),
            Some(request) => provable_cli::gate::gate_request(&NixCli, &options, request),
        } {
            Ok(report) => say_gated(&report, &options.state),
            Err(message) => {
                eprintln!("provable admit: {message}");
                ExitCode::from(2)
            }
        },
        Request::Recheck(mut options, budget, observer) => {
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable prove --recheck: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            match provable_cli::recheck::run(&NixCli, &options, budget, observer.as_ref(), &mut |report| {
                print(report, "prove", "checks")
            }) {
                Ok(done) if done.another => {
                    println!("provable prove --recheck: another recheck of this checkout is running");
                    ExitCode::SUCCESS
                }
                Ok(done) => {
                    println!(
                        "provable prove --recheck: {} passes ran again in up to {}s, {} failed under the same key, {} passed and made other outputs; runs: {}",
                        done.tally.rechecked,
                        budget.as_secs(),
                        done.tally.contradicted,
                        done.tally.outputs_differed,
                        done.runs.join(" ")
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable prove --recheck: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Take(taking, mut options) => {
            warn_if_stale(&NixCli);
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable take: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            let state = options.state.clone();
            // The commit that moves the lock is admitted as `provable admit` admits one, in
            // the checkout made for it, with this repository's records.
            let mut admit_there = |checkout: &std::path::Path, turn: &provable_cli::nix::Turn| {
                let there = AdmitOptions {
                    flake: checkout.into(),
                    state: options.state.clone(),
                    target: options.target.clone(),
                    cache: options.cache.clone(),
                    binary_cache: options.binary_cache.clone(),
                    wait: options.wait,
                    hints: options.hints.clone(),
                    interrupted: options.interrupted.clone(),
                    jobs: options.jobs,
                    of: Default::default(),
                };
                let mut run = None;
                let mut failed = vec![];
                let mut unpublished = None;
                let mut unmet = None;
                let mut may_land = None;
                let mut said = |step: Step| match step {
                    Step::OffLine { off, .. } => unpublished = Some(off.said()),
                    Step::Checked(report) => {
                        run = Some(report.run.clone());
                        failed = report
                            .outcomes
                            .iter()
                            .filter(|outcome| !outcome.record.state.is_success())
                            .map(|outcome| outcome.name.clone())
                            .collect();
                        print(report, "prove", "checks")
                    }
                    Step::Built(built) => {
                        let _ = say_built(built, &state);
                    }
                    Step::Gated(report) => {
                        unpublished = report.unpublished();
                        unmet = report.unmet();
                        let judged = &report.admission;
                        may_land = provable_judgement::judge_landing(&judged.commit, &judged.requirements);
                        let _ = say_gated(report, &state);
                    }
                };
                // The take pushes the commit to its branch, so the channel moves with that.
                let onto = provable_cli::nix::Land {
                    remote: taking.remote.clone(),
                    branch: taking.branch.clone(),
                };
                // The take has records of its own, and its own turn.
                let mut begin = |_: &_, _: Option<&_>, _: &_| Ok(Some(turn.clone()));
                let ended = admit_for(&NixCli, &there, Some(&onto), &mut begin, &mut said)?;
                Ok(provable_cli::take::Taken {
                    ended,
                    may_land,
                    run,
                    failed,
                    unpublished,
                    unmet,
                })
            };
            use provable_cli::take::Took;
            // What the repository says moves with the input runs in its development shell,
            // in the take's checkout, told the commit taken.
            let mut also = |checkout: &std::path::Path, words: &[String], commit: &str| -> Result<(), String> {
                let provable = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
                let output = std::process::Command::new(provable)
                    .args(["shell", "--flake"])
                    .arg(checkout)
                    .arg("--")
                    // `{commit}` in a word is the commit taken.
                    .args(words.iter().map(|word| word.replace("{commit}", commit)))
                    .current_dir(checkout)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| format!("{}: {e}", words.join(" ")))?;
                match output.status.success() {
                    true => Ok(()),
                    false => {
                        let said = String::from_utf8_lossy(&output.stderr);
                        let last: Vec<&str> = said.lines().rev().take(8).collect();
                        Err(format!(
                            "{}: {}",
                            output.status,
                            last.into_iter().rev().collect::<Vec<_>>().join(" | ")
                        ))
                    }
                }
            };
            let took = provable_cli::take::take(&NixCli, &taking, &mut admit_there, &mut also);
            // The machine's status says how the take ended, and what it brought.
            provable_cli::check::publish_status(&options.cache.root, &taking.state);
            match took {
                Ok(Took::NoChannel { url, reference }) => {
                    println!(
                        "provable take: {url} has no {reference} yet; nothing to take for {}",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::NotYet { commit, fetches }) => {
                    println!(
                        "provable take: the channel of {} admitted {commit}, and the input still fetches {fetches}: \
                         what it names has not moved yet; nothing taken, and it is looked at again",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::Current { commit }) => {
                    println!(
                        "provable take: {} is at {commit}, the commit its channel admitted; nothing to take",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::Held(before)) => {
                    println!(
                        "provable take: {} is held at {}: {} was tried at {} from this commit of {} ({}) and ended {}: {}. \
                         It is tried again when the channel names another commit or {} moves",
                        taking.input,
                        before.from,
                        before.commit,
                        before.at,
                        before.branch,
                        before.branch_at,
                        before.ended.name(),
                        before.said,
                        before.branch
                    );
                    ExitCode::from(1)
                }
                Ok(Took::Tried(record)) => {
                    println!("provable take: {}: {}", record.ended.name(), record.said);
                    // What it brought, one commit that claims something to a line.
                    for line in record.span.iter().flat_map(|span| span.said()) {
                        println!("  {line}");
                    }
                    if let Some(why) = &record.span_unread {
                        println!("  what it brings could not be read: {why}");
                    }
                    // The input's repository, where one here admitted the commit, is told.
                    for told in
                        provable_cli::take::tell_input(&options.cache.root, &taking.flake, &taking.channel, &record)
                    {
                        println!("  told: {}", told.display());
                    }
                    // And said where the repository's channel is published, for whoever
                    // can read the repository: how it ended, in commits and check names.
                    let said = provable_cli::gate::say_taken(
                        &NixCli,
                        &GateOptions {
                            flake: taking.flake.clone(),
                            state: taking.state.clone(),
                            target: options.target.clone(),
                            commit: None,
                            cache: options.binary_cache.clone(),
                            cache_root: options.cache.root.clone(),
                            wait: Default::default(),
                            wait_poll: Default::default(),
                            publish: false,
                            hints: vec![],
                        },
                        &record.took(),
                    );
                    match said {
                        Ok(Some(said)) => println!(
                            "  said: {} ({}){}{}",
                            said.reference,
                            said.at,
                            if said.signed { ", signed" } else { "" },
                            said.pushed
                                .map(|remote| format!(", pushed to {remote}"))
                                .unwrap_or_default()
                        ),
                        Ok(None) => {}
                        // What the take did stands; that it was not said is said.
                        Err(why) => println!("  not said where its channel is published: {why}"),
                    }
                    match record.ended {
                        provable_cli::take::TakeEnded::Admitted { .. } => ExitCode::SUCCESS,
                        _ => ExitCode::from(1),
                    }
                }
                Err(message) => {
                    eprintln!("provable take: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Landed(looking, mut options) => {
            use provable_cli::landed::{Asks, Looked};
            warn_if_stale(&NixCli);
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable admit --due: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            let system = NixCli.system().unwrap_or_default();
            let state = options.state.clone();
            // Each target is admitted as `provable admit` admits one, in the checkout made
            // for the look, with this repository's records.
            let mut admit_there = |checkout: &std::path::Path, target: &str, asks: Asks| {
                let there = AdmitOptions {
                    flake: checkout.into(),
                    target: target.to_owned(),
                    state: options.state.clone(),
                    cache: options.cache.clone(),
                    binary_cache: options.binary_cache.clone(),
                    wait: match asks {
                        Asks::Others => options.wait,
                        Asks::Nobody => Some(std::time::Duration::ZERO),
                    },
                    hints: options.hints.clone(),
                    interrupted: options.interrupted.clone(),
                    jobs: options.jobs,
                    of: Default::default(),
                };
                // Whether what the gate found wanting is all another system's to make, and
                // was waited for and did not come: a machine of that system may yet make it,
                // with no new commit. What no machine could make (a build that reads the
                // flake's revision), or one answered that it could not, is not waited for,
                // and asking again would end the same.
                // Where nobody was asked or waited for now, it may come all the same.
                let mut elsewhere = false;
                let mut said = |step: Step| match step {
                    Step::OffLine { off, .. } => eprintln!("provable admit --due: {target}: {}", off.said()),
                    Step::Checked(report) => print(report, "prove", "checks"),
                    Step::Built(built) => {
                        let _ = say_built(built, &state);
                    }
                    Step::Gated(report) => {
                        let unmet: Vec<_> = report.admission.requirements.iter().filter(|r| !r.met).collect();
                        let may_come = |on: &str| {
                            asks == Asks::Nobody
                                || report.waited.iter().any(|wait| {
                                    wait.system == on && !wait.held && (wait.said.is_none() || wait.other_keys)
                                })
                        };
                        elsewhere =
                            !unmet.is_empty() && unmet.iter().all(|r| r.system != system && may_come(&r.system));
                        let _ = say_gated(report, &state);
                    }
                };
                let ended = admit(&NixCli, &there, &mut said)?;
                let again = match ended {
                    // Off its line until the branch or the channel moves, which a new look sees.
                    Ended::OffLine => false,
                    Ended::Admitted | Ended::Builds | Ended::Checks => false,
                    Ended::NotPublished | Ended::Interrupted => true,
                    Ended::Refused => elsewhere,
                };
                Ok(provable_cli::landed::Judged { ended, again })
            };
            let looked = provable_cli::landed::look(&NixCli, &looking, &mut admit_there);
            provable_cli::check::publish_status(&options.cache.root, &options.state);
            let branch = format!("{} of {}", looking.branch, looking.remote);
            match looked {
                Ok(Looked::Settled { commit }) => {
                    if !brief() {
                        println!(
                            "provable admit --due: {branch} names {commit}, which every target that judges it has judged"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::Waiting { commit, seconds }) => {
                    if !brief() {
                        println!(
                            "provable admit --due: {branch} names {commit}; what is not admitted there yet is asked again in {seconds}s"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::NoTarget { commit }) => {
                    if !brief() {
                        println!("provable admit --due: no target of {commit} judges {branch} (on.branch)");
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::Admitted {
                    commit,
                    targets,
                    earlier,
                }) => {
                    // One still waiting there is no failure of this look: it is the newer
                    // commit that is asked for.
                    for (commit, target, judged) in &earlier {
                        let came = match judged {
                            Ok(judged) if judged.ended == Ended::Admitted => {
                                "admitted, on what was asked for before the branch moved on"
                            }
                            Ok(judged) if judged.again => "what was asked for is not there yet",
                            Ok(_) => "not admitted; its record says why",
                            Err(why) => why,
                        };
                        println!("provable admit --due: {target} at {commit} ({branch}, earlier): {came}");
                    }
                    let mut all = true;
                    for (target, judged) in &targets {
                        let came = match judged {
                            Ok(judged) if judged.ended == Ended::Admitted => "admitted".to_owned(),
                            Ok(judged) if judged.ended == Ended::OffLine => {
                                "not judged: it could not land, as said above".to_owned()
                            }
                            Ok(judged) if judged.again => "not admitted yet; asked again at the next look".to_owned(),
                            Ok(_) => "not admitted; its record says why".to_owned(),
                            Err(why) => format!("could not be judged: {why}"),
                        };
                        all = all && matches!(judged, Ok(judged) if judged.ended == Ended::Admitted);
                        println!("provable admit --due: {target} at {commit} ({branch}): {came}");
                    }
                    if all { ExitCode::SUCCESS } else { ExitCode::from(1) }
                }
                Err(message) => {
                    eprintln!("provable admit --due: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Admit(mut options, then_recheck, attempt) => {
            warn_if_stale(&NixCli);
            let began = std::time::Instant::now();
            // What is admitted, taken once, first: its checks, builds and judgement, and the
            // recheck behind it, are all of this commit (docs/design.md, A run's subject).
            let asked = match &options.of {
                provable_cli::subject::Of::Rev(rev) => rev.clone(),
                _ => "HEAD".to_owned(),
            };
            let subject = match provable_cli::subject::take(&options.flake, &provable_cli::subject::Of::Rev(asked)) {
                Ok(Some(subject)) => subject,
                Ok(None) => {
                    eprintln!(
                        "provable admit: {} is not in a Git repository, so it has no commit to admit",
                        options.flake.display()
                    );
                    return ExitCode::from(2);
                }
                Err(why) => {
                    eprintln!("provable admit: {why}");
                    return ExitCode::from(2);
                }
            };
            // Said first as well as by the gate: until it lands, the message can be amended.
            if let Ok(Some(said)) = provable_cli::claims::unread_of(&options.flake, &subject.commit) {
                println!("claims: warning: {said}");
            }
            options.of = provable_cli::subject::Of::Rev(subject.commit.clone());
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable admit: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            let state = options.state.clone();
            // The target may ask for the recheck itself (`recheckAfter`).
            let asked = std::cell::Cell::new(then_recheck);
            // What the gate spent waiting for another machine is none of this run's work: the
            // recheck's time is a share of the work.
            let waited = std::cell::Cell::new(0u64);
            let mut said = |step: Step| match step {
                // The last line says it.
                Step::OffLine { ends: true, .. } => {}
                Step::OffLine { off, ends: false } => eprintln!(
                    "provable admit: warning: {}, or the channel stays where it is",
                    off.said()
                ),
                Step::Checked(report) => print(report, "prove", "checks"),
                Step::Built(built) => {
                    let _ = say_built(built, &state);
                }
                Step::Gated(report) => {
                    asked.set(asked.get() || report.recheck_after);
                    waited.set(report.waited.iter().map(|wait| wait.seconds).max().unwrap_or(0));
                    let _ = say_gated(report, &state);
                }
            };
            let ended = provable_cli::attempt::admit(&NixCli, &options, attempt.as_deref(), &mut said);
            // The machine's status says what the gate decided, after the checks' run said
            // what they found.
            provable_cli::check::publish_status(&options.cache.root, &options.state);
            if ended
                .as_ref()
                .is_ok_and(|ended| !matches!(ended.came, Came::OffLine | Came::Interrupted | Came::Error))
                && (asked.get() || flake_rechecks(&options.flake, Some(&subject)))
            {
                let checked = Options {
                    flake: options.flake.clone(),
                    state: options.state.clone(),
                    only: vec![],
                    cache: options.cache.clone(),
                    interrupted: Default::default(),
                    recheck: false,
                    jobs: 1,
                    select: Default::default(),
                    of: provable_cli::subject::Of::Rev(subject.commit.clone()),
                };
                let worked = began
                    .elapsed()
                    .saturating_sub(std::time::Duration::from_secs(waited.get()));
                recheck_behind(&checked, worked);
            }
            match ended {
                Ok(ended) => match ended.came {
                    Came::Admitted => ExitCode::SUCCESS,
                    Came::Interrupted => ExitCode::from(130),
                    Came::Error => fail("admit", ended.said),
                    _ => {
                        println!("provable admit: {}", ended.said);
                        ExitCode::from(1)
                    }
                },
                Err(message) => fail("admit", message),
            }
        }
        Request::Attempt {
            flake,
            state,
            target,
            name,
            json,
        } => match provable_cli::attempt::show(&flake, &state, &target, name.as_deref()) {
            Ok(Some(shown)) => {
                match json {
                    true => println!(
                        "{}",
                        String::from_utf8_lossy(&provable_records::encode(&shown).expect("JSON"))
                    ),
                    false => println!("provable show attempt: {}", shown.said()),
                }
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("provable show attempt: no such attempt on {target} is recorded here");
                ExitCode::from(1)
            }
            Err(why) => fail("show attempt", why),
        },
        Request::Run(options) => {
            warn_if_stale(&NixCli);
            let prepared = match prepare_run(&NixCli, &options) {
                Ok(prepared) => prepared,
                Err(message) => {
                    eprintln!("provable run: {message}");
                    return ExitCode::from(2);
                }
            };
            eprintln!(
                "provable run: {} in {} (scratch {}, kept until its next run)",
                options.check,
                prepared.directory.display(),
                prepared.scratch.display()
            );
            match start(&prepared) {
                Ok(status) => {
                    eprintln!(
                        "provable run: {status}; scratch kept until its next run at {}",
                        prepared.scratch.display()
                    );
                    // A signal has no exit code; 128 + its number is what a shell reports.
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(error) => {
                    eprintln!("provable run: {} could not be started: {error}", prepared.program);
                    ExitCode::from(2)
                }
            }
        }
        Request::Update(options, only) => {
            warn_if_stale(&NixCli);
            match update(&NixCli, &options, &only) {
                Ok(updated) => {
                    for check in &updated {
                        for (path, written) in &check.files {
                            let what = if *written { "written" } else { "already up to date" };
                            println!("provable update: {}: {path} {what}", check.check);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable update: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::ShellEnv {
            flake: _,
            attribute,
            cache,
            format,
            within,
            deferred: _,
        } if !within.is_empty() => {
            say_command_used(&cache);
            // A prompt: where the session is decides the project, and a shell that cannot be
            // loaded is said, never a reason for the prompt to fail.
            let here = match std::env::current_dir() {
                Ok(here) => here,
                Err(error) => {
                    eprintln!("provable shell-env: the current directory: {error}");
                    return ExitCode::from(2);
                }
            };
            let prompt = hook::prompt(
                &NixCli,
                &here,
                &within,
                attribute.as_deref(),
                &cache,
                format.unwrap_or(Format::Posix),
                &|name| std::env::var(name).ok(),
            );
            if let Some(said) = prompt.said {
                eprintln!("{said}");
            }
            print!("{}", prompt.evaluate);
            ExitCode::SUCCESS
        }
        Request::ShellEnv {
            flake,
            attribute,
            cache,
            format,
            within: _,
            deferred,
        } => {
            let lines = if deferred {
                std::env::current_exe()
                    .map_err(|error| format!("provable's own path: {error}"))
                    .and_then(|provable| hook::deferred(&NixCli, &provable, &flake, attribute.as_deref(), &cache))
            } else {
                say_command_used(&cache);
                match format {
                    None => shell_env(&NixCli, &flake, attribute.as_deref(), &cache),
                    Some(format) => session(&NixCli, &flake, attribute.as_deref(), &cache)
                        .map(|session| hook::exports(&session, format, |name| std::env::var(name).ok())),
                }
            };
            match lines {
                Ok(lines) => {
                    print!("{lines}");
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable shell-env: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::ShellHook { shell, within, cache } => {
            let script = std::env::current_exe()
                .map_err(|error| format!("provable's own path: {error}"))
                .and_then(|provable| {
                    let mut folders = vec![];
                    for dir in &within {
                        folders.push(dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?);
                    }
                    let attribute = provable_cli::run::default_shell(&NixCli.system()?);
                    hook::hold_command(&NixCli, &provable, &cache)?;
                    Ok(hook::script(shell, &provable, &folders, &attribute, &cache))
                });
            match script {
                Ok(script) => {
                    print!("{script}");
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("provable shell-hook: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Shell {
            flake,
            attribute,
            cache,
            mut command,
        } => {
            let session = match session(&NixCli, &flake, attribute.as_deref(), &cache) {
                Ok(session) => session,
                Err(message) => {
                    eprintln!("provable shell: {message}");
                    return ExitCode::from(2);
                }
            };
            if command.is_empty() {
                // The caller's own interactive shell, as the system names it.
                command.push(
                    std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("/bin/sh".into()),
                );
            }
            match start_session(&session, &command) {
                Ok(status) => {
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(error) => {
                    eprintln!("provable shell: {} could not be started: {error}", command[0]);
                    ExitCode::from(2)
                }
            }
        }
    }
}

/// Mark this `provable` used by the session that called it. A mark that cannot be made is
/// said and stops nothing: the command still gets its shell.
fn say_command_used(cache: &std::path::Path) {
    let marked = std::env::current_exe()
        .map_err(|error| format!("provable's own path: {error}"))
        .and_then(|provable| hook::command_used(&NixCli, &provable, cache));
    if let Err(error) = marked {
        eprintln!("provable shell-env: this provable could not be marked used: {error}");
    }
}

/// Call the deployment's verify command, say what it answered, and return whether the deployed
/// path is verified. `asked`: say also why nothing was verified. The agent's output is its log:
/// there only what changed.
/// The deployment's log, when what a run says goes there as well as to standard output: a
/// run by hand, or by a configuration's activation, of a deployment that has a log. The
/// agent's own standard output is that log already.
static DEPLOY_LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Say `text` of a deployment: to standard output, and to its log when this run is not the
/// agent's, so that the log holds every deployment whoever ran it.
fn said(text: &str) {
    use std::io::Write as _;
    print!("{text}");
    if let Some(log) = DEPLOY_LOG.get()
        && let Ok(mut file) = std::fs::File::options().create(true).append(true).open(log)
    {
        let _ = file.write_all(text.as_bytes());
    }
}

/// Run the deployment `name`: the agent once its next attempt is due, a run by hand at
/// once, with what it says going to the deployment's log as well.
fn run_when_due(root: &std::path::Path, name: &str, options: &DeployRunOptions) -> Result<Ran, String> {
    if options.agent {
        // The agent paces its own retries.
        deploy::await_retry(root, name, std::time::Duration::from_secs(2))?;
    } else if let Ok(status) = deploy::status(root, name)
        && let Some(log) = status.wanted.and_then(|wanted| wanted.log)
    {
        let _ = DEPLOY_LOG.set(PathBuf::from(log));
    }
    deploy::run(root, name, options)
}

fn verify_and_say(root: &std::path::Path, name: &str, agent: bool, asked: bool) -> Result<bool, String> {
    match deploy::verify(root, name, agent)? {
        deploy::Verified::Nothing(why) => {
            if asked && !agent {
                println!("provable deploy {name}: not verified: {why}");
            }
            Ok(false)
        }
        deploy::Verified::Attempted {
            outcome,
            exit,
            record,
            output,
            published,
        } => {
            use provable_cli::channel::VerifiedRef;
            let now = || provable_steps::timestamp(std::time::SystemTime::now());
            match &published {
                Some(Ok(VerifiedRef::Moved { reference, at, pushed })) => {
                    let pushed = pushed.as_ref().map(|r| format!(", pushed to {r}")).unwrap_or_default();
                    said(&format!(
                        "{} provable deploy {name}: verified: {reference} now names it ({at}), signed{pushed}\n",
                        now()
                    ));
                }
                Some(Ok(VerifiedRef::NotAfter { reference, names })) if !agent || record.is_some() => said(&format!(
                    "{} provable deploy {name}: verified: {reference} stays at {names}, which this commit is not after\n",
                    now()
                )),
                Some(Err(why)) => said(&format!(
                    "{} provable deploy {name}: verified, but not published: {why}\n",
                    now()
                )),
                _ => {}
            }
            if !agent || record.is_some() {
                said(&output);
                let code = exit.map_or("a signal".into(), |e| e.to_string());
                let record = record.map(|r| format!("; record {r}")).unwrap_or_default();
                said(&format!(
                    "{} provable deploy {name}: verify: {outcome:?} (exit {code}){record}\n",
                    provable_steps::timestamp(std::time::SystemTime::now())
                ));
            }
            Ok(outcome == deploy::Proof::Verified)
        }
    }
}

fn deploy_main(request: DeployRequest) -> ExitCode {
    let Some(root) = deploy::default_root() else {
        eprintln!("provable deploy: HOME is not set");
        return ExitCode::from(2);
    };
    let fail = |message: String| {
        eprintln!("provable deploy: {message}");
        ExitCode::from(2)
    };
    let now = || provable_steps::timestamp(std::time::SystemTime::now());
    // What a channel offers is read first, and is then wanted as if it had been told.
    let request = match request {
        DeployRequest::WantOffered(mut wanted, from, store) => {
            let read = deploy::folder_of(&root, &wanted.name).and_then(|dir| provable_cli::offered::read(&dir, &from));
            let said = match &read {
                Ok(_) => None,
                Err(why) => Some(why.as_str()),
            };
            if let Err(message) = deploy::refused(&root, &wanted.name, said) {
                return fail(message);
            }
            match read {
                Err(why) => {
                    eprintln!("{} provable deploy {}: {why}", now(), wanted.name);
                    return ExitCode::from(1);
                }
                Ok(None) => {
                    println!(
                        "{} provable deploy {}: no {} in {} yet",
                        now(),
                        wanted.name,
                        provable_cli::channel::reference(&from.target),
                        from.url
                    );
                    return ExitCode::SUCCESS;
                }
                Ok(Some(offered)) => {
                    wanted.commit = offered.commit;
                    wanted.path = offered.path;
                    wanted.nar_hash = offered.nar_hash;
                    wanted.from = store.or(offered.binary_cache);
                    DeployRequest::Want(wanted)
                }
            }
        }
        told => told,
    };
    match request {
        DeployRequest::WantOffered(..) => unreachable!("read above"),
        DeployRequest::Want(wanted) => match deploy::want(&root, &wanted) {
            Ok(true) => {
                println!(
                    "{} provable deploy {}: wants {} ({}); pending",
                    now(),
                    wanted.name,
                    wanted.path,
                    wanted.commit
                );
                ExitCode::SUCCESS
            }
            Ok(false) => ExitCode::SUCCESS,
            Err(message) => fail(message),
        },
        DeployRequest::Run(name, options) => match run_when_due(&root, &name, &options) {
            Ok(Ran::NothingWanted) => {
                if !options.agent {
                    println!("provable deploy {name}: nothing wanted yet");
                }
                ExitCode::SUCCESS
            }
            Ok(Ran::AlreadyDeployed) => {
                if !options.agent {
                    println!("provable deploy {name}: already deployed");
                }
                // Deployed is `run`'s answer; what the verify command says is told and recorded.
                match verify_and_say(&root, &name, options.agent, false) {
                    Ok(_) => ExitCode::SUCCESS,
                    Err(message) => fail(message),
                }
            }
            Ok(Ran::Held(held, not)) => {
                if !options.agent {
                    println!("provable deploy {name}: {}", deploy::said_held(&name, &held, &not));
                }
                ExitCode::SUCCESS
            }
            Ok(Ran::Attempted {
                outcome,
                exit,
                record,
                output,
                held,
                authorized,
            }) => {
                // The agent's output is its log: there only what changed, never every retry.
                if !options.agent || record.is_some() {
                    said(&output);
                    let code = exit.map_or("a signal".into(), |e| e.to_string());
                    let record = record.map(|r| format!("; record {r}")).unwrap_or_default();
                    let by = authorized
                        .map(|by| match by.confirmed_by {
                            Some(who) => format!(
                                "; acting on the blessing {} by {}, confirmed by {who}",
                                by.token, by.key
                            ),
                            None => format!("; acting on the approval {} by {}", by.token, by.key),
                        })
                        .unwrap_or_default();
                    said(&format!(
                        "{} provable deploy {name}: {outcome:?} (exit {code}){record}{by}\n",
                        now()
                    ));
                    if let Some(hold) = held {
                        said(&format!(
                            "{} provable deploy {name}: held, waiting for approval of {}: {}{}. To approve: provable deploy approve {name} --id {}\n",
                            now(),
                            hold.id,
                            hold.summary,
                            match (&hold.scope, hold.within_scope) {
                                (Some(scope), true) => format!(" (within the scope {scope})"),
                                (Some(scope), false) => format!(" (outside the scope {scope})"),
                                (None, _) => String::new(),
                            },
                            hold.id
                        ));
                    }
                }
                if outcome == deploy::Outcome::Deployed
                    && let Err(message) = verify_and_say(&root, &name, options.agent, false)
                {
                    return fail(message);
                }
                match outcome {
                    _ if options.agent => ExitCode::SUCCESS,
                    deploy::Outcome::Deployed => ExitCode::SUCCESS,
                    _ => ExitCode::from(1),
                }
            }
            Err(message) => fail(message),
        },
        DeployRequest::Verify(name, agent) => match verify_and_say(&root, &name, agent, true) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) if agent => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(message) => fail(message),
        },
        DeployRequest::Authorize {
            name,
            blessing,
            covers,
            seconds,
            authority,
            routes,
        } => {
            let signing = provable_cli::hold::Signing {
                authority: authority.as_deref(),
                routes: routes.as_deref(),
            };
            let made = if blessing {
                deploy::bless(&root, &name, &covers, seconds, &signing).map(|(file, until)| {
                    format!(
                        "blessed whatever its command says is within the scope {covers}, once confirmed, until {until}; approvals/{file}"
                    )
                })
            } else {
                deploy::approve(&root, &name, &covers, seconds, &signing).map(|(file, until, held)| {
                    format!(
                        "approved {covers} ({}) until {until}; approvals/{file}",
                        held.hold.summary
                    )
                })
            };
            match made {
                Ok(said) => {
                    println!("{} provable deploy {name}: {said}", now());
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Confirm { name, id, by } => {
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            match deploy::confirm(&root, &name, &id, &by) {
                Ok((file, held)) => {
                    println!(
                        "{} provable deploy {name}: {by} confirmed {id} ({}); confirmations/{file}",
                        now(),
                        held.hold.summary
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Revoke(name, by) => {
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            match deploy::revoke(&root, &name, &by) {
                Ok(live) => {
                    println!(
                        "{} provable deploy {name}: revoked: {live} approval(s) or blessing(s) were in force, and none is now",
                        now()
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Status(name) => match deploy::status(&root, &name) {
            Ok(status) => {
                println!("{}", serde_json::to_string(&status).unwrap_or_default());
                if status.done {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(message) => fail(message),
        },
        DeployRequest::Wait(name, options) => match deploy::wait(&root, &name, &options) {
            Ok(Ok(status)) => {
                // The wanted commit is the one waited for; the path may have been put into
                // place for an earlier commit that offered the same path.
                match (&status.wanted, &status.deployed) {
                    (Some(w), Some(d)) if w.commit == d.commit => {
                        println!("provable deploy {name}: deployed {}: wanted by {}", d.path, w.commit);
                    }
                    (Some(w), Some(d)) => println!(
                        "provable deploy {name}: deployed {}: wanted by {}, put into place for {}, which offered the same path",
                        d.path, w.commit, d.commit
                    ),
                    _ => unreachable!("done means wanted and deployed"),
                }
                if let Some(q) = status.verification.filter(|_| status.verified) {
                    println!("provable deploy {name}: verified; see verifications/{}", q.record);
                }
                ExitCode::SUCCESS
            }
            Ok(Err(why)) => {
                eprintln!("provable deploy {name}: {why}");
                ExitCode::from(1)
            }
            Err(message) => fail(message),
        },
    }
}
