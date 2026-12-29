//! `provable machine answer`: what a gate elsewhere asked of this machine
//! (docs/design.md, Executors).
//!
//! A gate that needs the checks and builds of a system it is not asks where its channel is
//! published, by a signed request for each commit ([`provable_effect::request::ask`]). Each time the
//! machine looks, this reads which requests stand and takes the first it has not answered:
//! it checks that a key it was given signed it, checks the commit out by itself (nobody
//! pushes to this machine), and there makes the builds, runs the checks the target requires
//! of its system, and judges the commit, which shares its passes and says what became of it.
//! Nothing reaches into the machine, and it builds only what a signer of the channel asked
//! for.
//!
//! The work is in the machine's one schedule ([`crate::turn`]), before what nobody waits
//! for. A request that has to wait is told so, once, where its gate reads it: a machine that
//! is busy is then not taken for one that is away.
//!
//! In its folder it keeps, for each repository: a bare copy of what was asked for
//! (`<name>.git`), the records of what it ran (`<name>.records`), the requests it answered
//! and those it told to wait (`<name>.answered`, `<name>.told`, which name only requests
//! that still stand), what the judgement it shared passes by said (`<name>.judged`), and why
//! it last refused one (`<name>.refused`).

use crate::gate::{GateOptions, target_at};
use crate::nix::{Nix, asked};
use crate::shared::{Place, place_of};
use crate::turn;
use provable_effect::signing::pass_signer;
use provable_judgement::schedule::Wait;
use provable_observation::observer::Asked;
use provable_records::files;
use provable_supervise::git::Checkout;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

/// A repository this machine proves for.
#[derive(Debug, Clone)]
pub struct Proves {
    pub name: String,
    /// Where the requests are published: the repository the target's channel is pushed to.
    pub url: String,
    pub project: String,
    pub target: String,
    /// The keys a request must be signed by.
    pub signed_by: Vec<String>,
    /// The folder it keeps its state in (`~/.local/state/provable-prove`).
    pub state: PathBuf,
    /// The provable that builds, and checks what is not checked by one it builds.
    pub provable: PathBuf,
    /// Who watches the checks it runs.
    pub observer: Option<Asked>,
    /// How its turn is asked for.
    pub turn: turn::Asked,
}

/// What one look came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Came {
    /// Nothing is asked for that has not been answered.
    Nothing,
    /// It is not its turn; and how many requests were told so now.
    Waits { told: usize },
    /// The commit was built, checked and judged.
    Proved(String),
    /// The request is not answered with passes, and why. It is not tried again.
    Refused(String),
    /// It could not be tried now, and why. It is tried at the next look.
    Later(String),
}

/// A request that stands: its own commit, and its ref.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    at: String,
    reference: String,
}

impl Request {
    /// Whether it asks for the checks it names and not for all: its ref is named for the
    /// commit and those. Nobody waits for one, as a gate does for all.
    fn names_checks(&self) -> bool {
        self.reference.rsplit('/').next().is_some_and(|name| name.contains('.'))
    }
}

impl Proves {
    fn file(&self, what: &str) -> PathBuf {
        self.state.join(format!("{}.{what}", self.name))
    }

    /// The requests a file names, one to a line.
    fn listed(&self, what: &str) -> BTreeSet<String> {
        fs::read_to_string(self.file(what))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Have the file name `request` too, and of the others only those that stand.
    fn list(&self, what: &str, request: &str, standing: &[Request]) -> Result<(), String> {
        let mut kept = self.listed(what);
        kept.retain(|at| standing.iter().any(|request| request.at == *at));
        kept.insert(request.to_owned());
        let text: String = kept.iter().map(|at| format!("{at}\n")).collect();
        self.write(what, &text)
    }

    fn write(&self, what: &str, text: &str) -> Result<(), String> {
        files::replace(&self.file(what), text)
    }

    fn git(&self, arguments: &[&str]) -> Result<String, String> {
        provable_supervise::git::git(&self.file("git"), arguments)
    }

    /// `commit` checked out in the folder `what` of its state.
    fn checkout(&self, what: &str, commit: &str) -> Result<Checkout, String> {
        Checkout::new(&self.file("git"), self.file(what), commit)
    }

    /// The requests that stand where the channel is published.
    fn standing(&self) -> Result<Vec<Request>, String> {
        let requests = format!("refs/provable/requests/{}/*", self.target);
        let output = provable_supervise::git::command()
            .args(["ls-remote", &self.url, &requests])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("git: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "{} could not be asked what it wants proved: {}",
                self.url,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .map(|(at, reference)| Request {
                at: at.to_owned(),
                reference: reference.to_owned(),
            })
            .collect())
    }

    /// Fetch `request` under the name `held`, and say which commit it asks for. The first
    /// error is one that may pass; the second, that it is not to be built.
    fn read(&self, request: &Request, held: &str) -> Result<Result<String, String>, String> {
        if !self.file("git").exists() {
            fs::create_dir_all(self.file("git")).map_err(|error| error.to_string())?;
            self.git(&["init", "--quiet", "--bare"])?;
        }
        let reference = format!("+{}:{held}", request.reference);
        self.git(&["fetch", "--quiet", &self.url, &reference])
            .map_err(|why| format!("{} could not be read, and may stand no more: {why}", request.reference))?;
        if self.git(&["rev-parse", held])? != request.at {
            return Err(format!("{} moved while it was read", request.reference));
        }
        Ok(provable_observation::request::requested(
            &self.file("git"),
            &self.project,
            &self.target,
            &request.at,
            &self.signed_by,
        ))
    }

    /// `provable admit --only-judge` of `commit`, checked out at `checkout`, for `request`.
    fn judges(&self, provable: &Path, checkout: &Checkout, commit: &str, request: &Request) -> Command {
        let mut command = Command::new(provable);
        command
            .args(["admit", "--only-judge", "--flake"])
            .arg(&checkout.folder)
            .arg("--state")
            .arg(self.file("records"))
            .args(["--rev", commit])
            .stdin(Stdio::null());
        if request.names_checks() {
            command.args(["--request", &request.at]);
        }
        command
    }
}

/// How a command ended: its exit status, or 2 where it could not be run or was killed.
fn ended(command: &mut Command) -> i32 {
    match command.status() {
        Ok(status) => status.code().unwrap_or(2),
        Err(error) => {
            eprintln!("{}: {error}", command.get_program().display());
            2
        }
    }
}

/// The provable that checks and judges the commit at `flake`. A repository may be checked by
/// a provable it builds itself (`provable.checkedBy`, a build entry's name): the one just
/// built, at this commit. That is so for provable's own repository, where the gate that
/// asked runs the commit's provable too: a key is computed by the provable that runs the
/// check, and two machines that computed it with different ones would never find each other's
/// passes. Any other is checked by the provable this machine has.
fn checked_by(flake: &Path, else_by: &Path) -> Result<PathBuf, String> {
    let flake = flake.display();
    let entry = match asked(&["eval", "--raw", &format!("{flake}#provable.checkedBy")]) {
        Ok(entry) if !entry.is_empty() => entry,
        _ => return Ok(else_by.to_owned()),
    };
    let system = asked(&["eval", "--impure", "--raw", "--expr", "builtins.currentSystem"])?;
    let built = asked(&[
        "build",
        "--no-link",
        "--print-out-paths",
        &format!("{flake}#provable.builds.{system}.{entry}"),
    ])?;
    Ok(PathBuf::from(built).join("bin/provable"))
}

/// Take the first request that stands and is not answered, in this job's turn. `say` is told
/// what is done as it is.
pub fn answer(proves: &Proves, mut say: impl FnMut(&str)) -> Result<Came, String> {
    fs::create_dir_all(&proves.state).map_err(|error| format!("{}: {error}", proves.state.display()))?;
    let standing = match proves.standing() {
        Ok(standing) => standing,
        Err(why) => return Ok(Came::Later(why)),
    };
    let answered = proves.listed("answered");
    let mut open: Vec<&Request> = standing
        .iter()
        .filter(|request| !answered.contains(&request.at))
        .collect();
    // What a gate waits for goes before what was asked for later use, here and among the
    // machine's jobs.
    open.sort_by_key(|request| request.names_checks());
    let Some((request, _)) = open.split_first() else {
        return Ok(Came::Nothing);
    };
    let turns = turn::Asked {
        asked: !request.names_checks(),
        ..proves.turn.clone()
    };
    // A look that finds something asked for takes its turn, or says that it waits for one.
    let held = match turn::turn(&turns)? {
        Ok(held) => held,
        // An earlier start of this job is at one of them, and tells the others.
        Err(Wait::Resource { held_by, .. }) if held_by == proves.turn.name => {
            say("it is at a request already");
            return Ok(Came::Waits { told: 0 });
        }
        Err(wait) => {
            say(&format!("it waits: {}", turn::said(&turns, &wait)));
            return Ok(Came::Waits {
                told: tell(proves, None, &turns, &mut say)?,
            });
        }
    };
    let came = telling(proves, request, &turns, &mut say, |say| {
        prove(proves, request, &standing, say)
    });
    held.end();
    came
}

/// Do `work`, which is at `request`, and tell every other request that it waits, those made
/// meanwhile too: this machine starts no second look beside one that works, so a gate that
/// asks during it would hear nothing until it is done, and take a busy machine for one away.
fn telling<T, S: FnMut(&str)>(
    proves: &Proves,
    request: &Request,
    turns: &turn::Asked,
    say: &mut S,
    work: impl FnOnce(&mut S) -> T,
) -> T {
    let began = Instant::now();
    let look = || {
        let turns = turn::Asked {
            now: turns.now + began.elapsed().as_secs(),
            ..turns.clone()
        };
        let mut said = vec![];
        if let Err(why) = tell(proves, Some(request), &turns, &mut |what: &str| {
            said.push(what.to_owned())
        }) {
            said.push(why);
        }
        said
    };
    look().iter().for_each(|what| say(what));
    let (done, ended) = mpsc::channel::<()>();
    let every = Duration::from_secs(turns.interval.clamp(1, 60));
    std::thread::scope(|scope| {
        let teller = scope.spawn(move || {
            let mut said = vec![];
            while ended.recv_timeout(every) == Err(mpsc::RecvTimeoutError::Timeout) {
                said.extend(look());
            }
            said
        });
        let came = work(say);
        drop(done);
        // What it could not tell is said once, however often it tried.
        let said: BTreeSet<String> = teller.join().unwrap_or_default().into_iter().collect();
        said.iter().for_each(|what| say(what));
        came
    })
}

/// Tell each request that stands, but the one this machine is `at`, that it waits and on
/// what, once. How many were told now.
fn tell(
    proves: &Proves,
    at: Option<&Request>,
    turns: &turn::Asked,
    say: &mut impl FnMut(&str),
) -> Result<usize, String> {
    let standing = proves.standing()?;
    let answered = proves.listed("answered");
    let mut open: Vec<&Request> = standing
        .iter()
        .filter(|request| !answered.contains(&request.at) && Some(*request) != at)
        .collect();
    open.sort_by_key(|request| request.names_checks());
    let told = proves.listed("told");
    let mut count = 0;
    for (ahead, request) in open.iter().enumerate() {
        if told.contains(&request.at) {
            continue;
        }
        // One nobody may ask is refused in its turn, and one that cannot be read is told at
        // the next look.
        let Ok(Ok(commit)) = proves.read(request, "refs/provable/waits") else {
            continue;
        };
        let on = turn::told(turns, ahead);
        let status = proves.checkout("waits", &commit).map(|checkout| {
            ended(
                proves
                    .judges(&proves.provable, &checkout, &commit, request)
                    .args(["--waits", &on, &proves.target]),
            )
        });
        // Told or not, it is not tried at every look, and never holds up the work.
        let listed = proves.list("told", &request.at, &standing);
        match (status, listed) {
            (Ok(0), Ok(())) => count += 1,
            (Err(why), _) | (_, Err(why)) => {
                say(&format!(
                    "the gate that asked for {commit} was not told that it waits: {why}"
                ));
            }
            (Ok(status), Ok(())) => say(&format!(
                "the gate that asked for {commit} was not told that it waits (exit {status})"
            )),
        }
    }
    Ok(count)
}

/// Build, check and judge what `request` asks for, and say so to the gate that made it.
fn prove(proves: &Proves, request: &Request, standing: &[Request], say: &mut impl FnMut(&str)) -> Result<Came, String> {
    let refuse = |why: String| -> Result<Came, String> {
        proves.write("refused", &format!("{why}\n"))?;
        proves.list("answered", &request.at, standing)?;
        Ok(Came::Refused(why))
    };
    let commit = match proves.read(request, "refs/provable/request") {
        Err(why) => return Ok(Came::Later(why)),
        Ok(Err(why)) => {
            return refuse(format!(
                "{} is not a request this machine answers: {why}",
                request.reference
            ));
        }
        Ok(Ok(commit)) => commit,
    };
    let named = provable_observation::request::named_checks(&proves.file("git"), &request.at)?;
    if named.is_empty() == request.names_checks() {
        return refuse(format!("{} is not where such a request stands", request.reference));
    }
    let checkout = proves.checkout("checkout", &commit)?;
    say(&format!("proving {commit}, which {} asks for", request.reference));
    // First that it is taken: the gate that asked then knows a machine is working on it. Not
    // being able to say so is no reason not to.
    let taking = ended(
        proves
            .judges(&proves.provable, &checkout, &commit, request)
            .args(["--taking", &proves.target]),
    );
    if taking != 0 {
        say("it could not say that it took the request");
    }
    let run = |provable: &Path, words: &[&str]| {
        let mut command = Command::new(provable);
        command
            .arg("prove")
            .args(words)
            .arg("--flake")
            .arg(&checkout.folder)
            .arg("--state")
            .arg(proves.file("records"))
            .stdin(Stdio::null());
        ended(&mut command)
    };
    // A request that names checks asks for those, and for no build.
    let builds = match named.is_empty() {
        true => run(&proves.provable, &["--builds"]),
        false => 0,
    };
    let mut unbuilt = (builds != 0).then(|| format!("its builds ended with {builds}"));
    let mut judge = proves.provable.clone();
    if unbuilt.is_none() {
        match checked_by(&checkout.folder, &proves.provable) {
            Ok(by) => judge = by,
            Err(why) => unbuilt = Some(format!("the provable that checks it could not be built: {why}")),
        }
    }
    if judge != proves.provable {
        say(&format!(
            "checked by the provable this commit builds: {}",
            judge.display()
        ));
    }
    let checks = match unbuilt {
        None => {
            let mut words = vec!["--target", proves.target.as_str()];
            let observer = Asked::words(proves.observer.as_ref());
            words.extend(named.iter().map(String::as_str));
            words.extend(observer.iter().map(String::as_str));
            run(&judge, &words)
        }
        Some(_) => 0,
    };
    // Judged whatever came before, publishing nothing: that shares the passes made here,
    // signed as this machine, and answers the gate that asked, which so learns of what
    // failed here and stops waiting. Not admitted (1) is expected: that gate's own passes
    // may not be shared yet.
    let judged = fs::File::create(proves.file("judged")).map_err(|error| error.to_string())?;
    let beside = judged.try_clone().map_err(|error| error.to_string())?;
    let shares = ended(
        proves
            .judges(&judge, &checkout, &commit, request)
            .args(["--no-channel", &proves.target])
            .stdout(judged)
            .stderr(beside),
    );
    let records = proves.file("records");
    let why = match unbuilt {
        Some(why) => Some(why),
        None if checks != 0 => Some(format!(
            "the checks {} requires of this system ended with {checks}",
            proves.target
        )),
        None if shares > 1 => Some(format!(
            "its passes could not be judged and shared (exit {shares}), as {} says",
            proves.file("judged").display()
        )),
        None => None,
    };
    if let Some(why) = why {
        return refuse(format!(
            "{commit}: {why}. Its records are in {}. It is not tried again until it is asked for again",
            records.display()
        ));
    }
    let _ = fs::remove_file(proves.file("refused"));
    proves.list("answered", &request.at, standing)?;
    Ok(Came::Proved(commit))
}

/// Say that this machine has taken the request for its system's part of a commit of the
/// target, and is working on it: a signed note where its passes are shared, which the gate
/// that asked reads while it waits. It judges nothing and runs nothing. Whether the note was
/// written: not when one is there already, and not for a target that names no one to sign
/// shared passes, which has no gate elsewhere reading them.
pub fn taking(nix: &dyn Nix, options: &GateOptions, request: Option<&str>) -> Result<bool, String> {
    says(nix, options, request, crate::shared::working)
}

/// Say, where [`taking`] does, that this machine has the request and waits for its turn,
/// and what it waits on.
pub fn waiting(nix: &dyn Nix, options: &GateOptions, request: Option<&str>, on: &str) -> Result<bool, String> {
    says(nix, options, request, |place, writes, signer, part, at| {
        crate::shared::waiting(place, writes, signer, part, at, on.to_owned())
    })
}

/// What a machine's word of its part of a commit is of, in the place of the commit: the
/// commit itself, or a request that named checks, so that what is said of those is not taken
/// for all the target requires. And the checks it named.
pub(crate) fn about(
    options: &GateOptions,
    commit: &str,
    request: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let named = match request {
        Some(at) => provable_observation::request::named_checks(&options.flake, at)?,
        None => vec![],
    };
    Ok(match (request, named.is_empty()) {
        (Some(at), false) => (at.to_owned(), named),
        _ => (commit.to_owned(), named),
    })
}

/// Have `say` keep a signed note about this machine's part of the commit.
fn says(
    nix: &dyn Nix,
    options: &GateOptions,
    request: Option<&str>,
    say: impl FnOnce(
        &Place,
        Option<&provable_trust::Acquired>,
        &provable_trust::hardware::Key,
        (&str, &str, &str),
        String,
    ) -> Result<bool, String>,
) -> Result<bool, String> {
    let (commit, at, target) = target_at(nix, options)?;
    let (Some(authority), false) = (&target.pass_authority, target.pass_keys.is_empty()) else {
        return Ok(false);
    };
    let system = nix.system()?;
    let (place, writes) = place_of(nix, &options.cache, &at, &target)?;
    let writes = writes?;
    let signer = pass_signer(&options.cache.routes, authority)?;
    say(
        &place,
        writes.as_ref(),
        &signer,
        (&options.target, &about(options, &commit, request)?.0, &system),
        provable_steps::timestamp(SystemTime::now()),
    )
}
