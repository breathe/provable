//! `provable take`: a repository takes the newest commit of an input that its publisher's
//! gate admitted, through its own gate.
//!
//! A repository that uses another through a flake input is behind it until someone moves
//! the lock, and nobody learns that a newer commit breaks it until someone does. This
//! does it as soon as the publisher's channel moves: it asks the channel what it admitted,
//! and when the lock names something else, it moves the lock on a commit of its own, in a
//! checkout of its own, and takes that commit through the repository's own target as
//! `provable admit` does. Admitted, the commit is pushed to the branch, and the repository
//! is at the newest proved commit of its input with its own evidence that it works there.
//! Refused, nothing is pushed, and the record says which commit of the input this
//! repository does not pass with, and at what.
//!
//! Either way that is on record ([`provable_steps::take`]), so that the
//! question "which of the repositories that use it is at this commit, and which is held,
//! and why" has an answer that was written down when it was found out. A commit that was
//! refused is not tried again until the channel names another, or the repository's branch
//! moves: one of the two has to change for the answer to.
//!
//! A take is a transaction on the branch (docs/design.md, The model). Its beginning is on
//! the disk before its commit is judged, since the branch moves with that. The commit is
//! admitted, and pushed, by an attempt of its own (`crate::attempt`), named after the take. A
//! take that was cut short is settled by the next take of the input, before anything else:
//! how its attempt to admit ended says how it did.
//! The checkout a person works in is never written to. The work is done in a checkout of
//! this command's, made for the run and removed after it.

use crate::nix::Nix;
use provable_judgement::{Fetched, NotTaken, Offer, differed_said};
use provable_observation::channel::{FILE, gives_nothing_new, names_at};
use provable_observation::differed::{checked, differed};
use provable_steps::admission;
use provable_steps::attempt::{Began, Effect, Ended, Open};
use provable_steps::claims::Span;
use provable_steps::short;
use provable_steps::take::{Came, Found, Made, TakeRecord, Taking, Unmade, admission_of, attempts, takes};
use provable_supervise::git::{Checkout, git, is_after};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone)]
pub struct TakeOptions {
    /// A checkout of the repository that takes: asked for its remote and its objects, and
    /// never written to.
    pub flake: PathBuf,
    pub state: PathBuf,
    /// The flake input to move.
    pub input: String,
    /// The target the commit that moves it is admitted to.
    pub target: String,
    /// The branch the lock is moved on, and the remote it is on.
    pub branch: String,
    pub remote: String,
    /// The publisher's target, whose channel says what it admitted.
    pub channel: String,
    /// The publisher's project, which its channel must name.
    pub project: String,
    /// SSH public keys, one of which must have signed the channel's commit for it to be
    /// taken; none: any commit the ref names is.
    pub signed_by: Vec<String>,
}

/// Runs what a repository says moves with an input: in the checkout, the command's words,
/// and the commit taken.
pub type Also<'a> = dyn FnMut(&Path, &[String], &str) -> Result<(), String> + 'a;

/// What adds to a `Cargo.lock` the crates that those in it use and it does not name.
const ADD_WHAT_CRATES_USE: [&str; 3] = ["cargo", "update", "--workspace"];

/// How a take ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Took {
    /// The publisher has no channel for the target yet.
    NoChannel { url: String, reference: String },
    /// The lock names what the channel admitted.
    Current { commit: String },
    /// The lock names `locked`, an earlier commit that gives the same as `commit`, which the
    /// channel admitted.
    Same { commit: String, locked: String },
    /// The channel admitted `commit`, and what the input names still fetches the commit
    /// the lock has: the publisher's branch lands after its channel moves, and a take that
    /// looks between the two finds this. Nothing is recorded and nothing is held: the next
    /// look tries again.
    NotYet { commit: String, fetches: String },
    /// This commit was tried from this commit of the branch before, and did not get
    /// through: nothing has changed that could change that.
    Held(TakeRecord),
    /// Tried now: admitted and pushed, or not, as the record says.
    Tried(TakeRecord),
}

/// The Git source the lock file names for `input`, and the commit it is locked to.
fn locked(lock: &str, input: &str) -> Result<(String, String), String> {
    let lock: serde_json::Value = serde_json::from_str(lock).map_err(|e| format!("flake.lock: {e}"))?;
    let key = lock["nodes"]["root"]["inputs"][input]
        .as_str()
        .ok_or(format!("flake.lock has no input {input:?}"))?;
    let node = &lock["nodes"][key]["locked"];
    match (node["type"].as_str(), node["url"].as_str(), node["rev"].as_str()) {
        (Some("git"), Some(url), Some(rev)) => Ok((url.to_owned(), rev.to_owned())),
        _ => Err(format!(
            "flake.lock does not lock the input {input:?} to a commit of a Git source (git+ssh or git+https), so its \
             channel cannot be asked"
        )),
    }
}

/// The source commit `commit` stands for: itself, or, for a commit of a channel, the commit
/// its record says was admitted. Fetched from `url` into `holding` when it is not there.
fn source_commit(holding: &Path, url: &str, commit: &str) -> Result<String, String> {
    if !provable_supervise::git::has(holding, commit) {
        git(holding, &["fetch", "--quiet", url, commit])?;
    }
    match git(holding, &["show", &format!("{commit}:{FILE}")]) {
        Err(_) => Ok(commit.to_owned()),
        Ok(_) => Ok(names_at(holding, commit)?.commit),
    }
}

/// What moving the lock from `from` to `to` brings, with what each commit claims.
fn span_of(holding: &Path, url: &str, from: &str, to: &str) -> Result<Span, String> {
    let from = source_commit(holding, url, from)?;
    let to = source_commit(holding, url, to)?;
    crate::claims::span(holding, &from, &to)
}

/// Move the crates that `checkout` takes from the repository at `url` to its commit `to`,
/// when what they are built from is different there. When it is not they stay, and what is
/// said of that is returned. `holding` has the repository's commits.
fn crates_moved(checkout: &Path, holding: &Path, url: &str, to: &str) -> Result<Option<String>, String> {
    let lock = fs::read_to_string(checkout.join("Cargo.lock")).map_err(|e| format!("Cargo.lock: {e}"))?;
    let crates = crate::crates::Crates::of(&lock, url)?;
    source_commit(holding, url, &crates.at)?;
    if crates.changed(holding, to)?.is_empty() {
        return Ok(Some(format!(
            "Its crates stay at {}: what they are built from is the same ({}).",
            short(&crates.at),
            crates.names.join(", ")
        )));
    }
    crates.moved(checkout, url, to)?;
    Ok(None)
}

/// Settle the takes of the input that were cut short: record how each ended, by how its
/// attempt to admit did. The caller has the input's turn, so nobody is carrying one out. The
/// newest of them.
fn settle(options: &TakeOptions) -> Result<Option<TakeRecord>, String> {
    let mut settled = None;
    for open in attempts(&options.state, &options.input)
        .map_err(|e| e.to_string())?
        .open()?
    {
        let by = format!("a later take of {}", options.input);
        let admission = admission_of(&open.began);
        let ended = crate::attempt::settled(&options.flake, &options.state, &options.target, &admission, &by)?;
        let (ended, effect) = match ended {
            Some(ended) => (came(&options.state, &open.began, &ended), ended.effect),
            None => (
                (
                    Found::of(Came::Attempt(admission::Came::CutShort)),
                    format!(
                        "it was cut short before it said how it ended, and {} does not have its commit",
                        open.began.work.branch
                    ),
                ),
                Some(Effect::Undone),
            ),
        };
        settled = Some(end(options, open, ended, effect, Some(by))?);
    }
    Ok(settled)
}

/// How the take that `began` ended, and that in words, by what came of the attempt to admit
/// the commit it made.
fn came(state: &Path, began: &Began<Taking>, attempt: &admission::Ended) -> (Found, String) {
    let (run, failed) = checked(state, &attempt.found.runs);
    let mut found = Found {
        admission: Some(admission_of(began)),
        run,
        ..Found::of(Came::of(attempt))
    };
    let (input, at, branch) = (&began.of, short(&began.work.commit), &began.work.branch);
    let said = match (found.came, attempt.found.came) {
        (Came::ADMITTED, admission::Came::Admitted) => {
            format!("{input} is at {at}, admitted and pushed to {branch}")
        }
        (Came::ADMITTED, _) => format!("{input} is at {at} and pushed to {branch}; then: {}", attempt.said),
        (Came::Attempt(admission::Came::ChecksFailed), _) => {
            found.failed = failed;
            let failed = found.failed.join(", ");
            format!("with {input} at {at} these checks do not pass: {failed}")
        }
        _ => format!("with {input} at {at}: {}", attempt.said),
    };
    (found, said)
}

/// What a take read before it judged or changed anything.
struct Reading {
    /// The branch's commit at its remote, which what is taken is committed on top of.
    branch_at: String,
    /// Where the input is fetched from, and the commit of it the branch's lock names.
    url: String,
    from: String,
    /// The channel's ref there, and the commit the ref names.
    reference: String,
    channel_commit: String,
    /// The commit the channel says is admitted.
    commit: String,
    /// A repository of this command's that has the channel's commits, and the publisher's.
    holding: PathBuf,
}

/// Read the branch as its remote has it, whatever the checkout holds, and what the
/// publisher's channel names, refusing one that is not signed as `options` asks or is
/// another project's. `folder` is where this command keeps its repositories. The other
/// answer is that the input publishes no such channel.
fn read(options: &TakeOptions, folder: &Path) -> Result<Result<Reading, Took>, String> {
    let flake = &options.flake;
    git(flake, &["fetch", "--quiet", &options.remote, &options.branch])?;
    let branch_at = git(flake, &["rev-parse", "FETCH_HEAD"])?;
    let lock = git(flake, &["show", &format!("{branch_at}:flake.lock")])?;
    let (url, from) = locked(&lock, &options.input)?;

    let reference = provable_observation::channel::reference(&options.channel);
    let holding = folder.join(format!("{}.git", options.input));
    let followed = provable_observation::channel::Followed {
        url: &url,
        target: &options.channel,
        signed_by: (&options.signed_by, "--signed-by"),
        project: (&options.project, "--project"),
        refusal: "not taking it",
    };
    let Some((channel_commit, names)) = followed.read(&holding)? else {
        return Ok(Err(Took::NoChannel { url, reference }));
    };
    let commit = names.commit;
    Ok(Ok(Reading {
        branch_at,
        url,
        from,
        reference,
        channel_commit,
        commit,
        holding,
    }))
}

/// Why no commit was made to take the input with.
enum NotMade {
    /// What the input fetches is not yet what its channel admitted: a look made too early,
    /// from which nothing was learnt about the two commits.
    NotYet,
    /// The take ended here, and why.
    Ended(Unmade, String),
    Failed(String),
}

impl From<String> for NotMade {
    fn from(why: String) -> Self {
        NotMade::Failed(why)
    }
}

impl Reading {
    /// Commit in `checkout`, which is at the branch, the lock moved to what the channel
    /// admitted, with whatever else the repository says moves with this input: one commit
    /// takes the input whole.
    fn commits(
        &self,
        nix: &dyn Nix,
        options: &TakeOptions,
        offer: &Offer,
        checkout: &Path,
        span: Option<&Span>,
        also: &mut Also,
    ) -> Result<Made, NotMade> {
        let (input, url, reference) = (&options.input, &self.url, &self.reference);
        // What moves with the input (`provable.takes`) is read from the branch as it is,
        // before anything is changed.
        let with = nix.takes_with(checkout, input)?;
        nix.update_input(checkout, input)?;
        let now = fs::read_to_string(checkout.join("flake.lock")).map_err(|e| format!("flake.lock: {e}"))?;
        let (_, got) = locked(&now, input)?;
        // The input may still fetch what the lock has: the channel named the commit, and what
        // the input fetches (the publisher's branch, which lands after its channel moves) does
        // not yet. Or it fetches a commit before the admitted one, in the publisher's history
        // or its channel's (a cache of what a ref names, a remote that has not caught up). Both
        // are the same look made too early, and holding the repository for it would hold it
        // until the publisher's channel next moved.
        let before = |later: &str| got != later && is_after(&self.holding, &got, later);
        match offer.judge_fetched(&got, before(&self.commit) || before(&self.channel_commit)) {
            Fetched::Admitted => {}
            Fetched::NotYet => return Err(NotMade::NotYet),
            Fetched::Another => {
                return Err(NotMade::Ended(
                    Unmade::LockNotMoved,
                    format!(
                        "{reference} of {url} says {} is admitted, and the input {input} fetches {got}: what the \
                         input names is not what the channel admitted",
                        self.commit
                    ),
                ));
            }
        }
        let companion = |why: String| NotMade::Ended(Unmade::CompanionFailed, why);
        // The crates that come from the input's repository move only when they changed.
        let stay = match with.crates {
            true => crates_moved(checkout, &self.holding, url, &self.commit).map_err(|why| {
                companion(format!(
                    "the crates the repository says move with {input} could not be moved: {why}"
                ))
            })?,
            false => None,
        };
        // One that moved may use crates that `Cargo.lock` does not name yet. Cargo adds those,
        // and leaves the versions that are locked as they are.
        if with.crates && stay.is_none() {
            also(checkout, &ADD_WHAT_CRATES_USE.map(str::to_owned), &self.commit).map_err(|why| {
                companion(format!(
                    "the crates that move with {input} were moved, and Cargo could not add what they use to \
                     Cargo.lock: {why}"
                ))
            })?;
        }
        // A repository may name the input's commit in more than its lock file (another lock
        // that pins the same source). Its own command moves those, in the same checkout.
        if !with.also.is_empty() {
            also(checkout, &with.also, &self.commit).map_err(|why| {
                companion(format!(
                    "the command the repository says moves with {input} ({}) did not succeed: {why}",
                    with.also.join(" ")
                ))
            })?;
        }
        let mut message = format!(
            "Take {input}'s provable channel to {}\n\nThe commit its gate admitted, which {reference} of {url} names.",
            short(&self.commit)
        );
        if let Some(said) = stay {
            message.push_str(&format!(" {said}"));
        }
        if let Some(span) = span {
            message.push_str(&format!("\n\nIt brings {}:", span.summary()));
            for line in span.said() {
                message.push_str(&format!("\n- {line}"));
            }
        }
        message.push_str("\n\nChange: dependency");
        git(checkout, &["add", "--all"])?;
        git(checkout, &["commit", "--quiet", "-m", &message])?;
        let made = git(checkout, &["rev-parse", "HEAD"])?;
        let moved = git(checkout, &["show", "--name-only", "--format=", &made])?;
        Ok(Made {
            commit: made,
            moved: moved.lines().map(str::to_owned).collect(),
        })
    }
}

/// Record how the take `open` ended: what it `found`, and that in words, beside what that
/// says of the commits it brought.
fn end(
    options: &TakeOptions,
    open: Open<Taking>,
    (mut found, mut said): (Found, String),
    effect: Option<Effect>,
    settled_by: Option<String>,
) -> Result<TakeRecord, String> {
    let began = open.began.clone();
    let work = &began.work;
    // What it brought is said beside how it ended: a check that no longer passes is most of
    // the way explained by what the input's commits claim.
    if let (Some(span), Some(_)) = (&work.span, &work.made) {
        said.push_str(&format!("; it brings {}", span.summary()));
    }
    // And the repository's checks that ended otherwise than at the commit the branch was at,
    // beside the claims that might explain them.
    if let Some(run) = &found.run {
        found.differed = differed(&options.state, run, &work.branch_at);
    }
    if let Some(more) = differed_said(&found.differed, work.span.as_ref()) {
        said.push_str(&format!("; {more}"));
    }
    let ended = Ended {
        effect,
        said,
        ended: provable_steps::timestamp(SystemTime::now()),
        settled_by,
        found,
    };
    open.end(&ended)
        .map_err(|e| format!("how the take {} ended: {e}", began.name))?;
    Ok(TakeRecord { began, ended })
}

/// Take what the channel of `options.input` admitted, when the branch's lock names
/// something else: see the module. `update` moves the input in the lock file of the
/// checkout it is given (Nix's part), and `admit` admits that checkout's commit to the target
/// and pushes it to the branch, as the attempt it is told the name of.
pub fn take(
    nix: &dyn Nix,
    options: &TakeOptions,
    admit: &mut dyn FnMut(&Path, &str) -> Result<admission::Ended, String>,
    also: &mut Also,
) -> Result<Took, String> {
    let folder = options.state.join("take");
    // By its whole path: Git is run in other folders and told of what is in this one, and a
    // path from here (`.provable`, as `--flake .` makes it) would name something else there.
    let folder = fs::create_dir_all(&folder)
        .and_then(|()| folder.canonicalize())
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    // One take of an input at a time in a state folder.
    let turn =
        fs::File::create(folder.join(format!("{}.lock", options.input))).map_err(|e| format!("take lock: {e}"))?;
    turn.lock().map_err(|e| format!("take lock: {e}"))?;
    if let Some(settled) = settle(options)? {
        // One that was taken after all is this take's answer, and so is one that was refused:
        // whoever is told how takes ended has not been told of it. Any other is tried again
        // now, as after any interruption.
        if !settled.ended.found.came.learnt_nothing() {
            return Ok(Took::Tried(settled));
        }
        eprintln!(
            "provable take: the one begun {}: {}",
            settled.began.began, settled.ended.said
        );
    }

    let reading = match read(options, &folder)? {
        Ok(reading) => reading,
        Err(none) => return Ok(none),
    };
    let commit = &reading.commit;
    let tried: Vec<TakeRecord> = takes(&options.state, &options.input)
        .into_iter()
        .filter(|before| &before.began.work.commit == commit)
        .collect();
    let refused = tried
        .iter()
        .rfind(|before| before.began.work.branch == options.branch)
        .filter(|before| before.ended.found.came.holds());
    let offer = Offer {
        commit,
        channel_commit: &reading.channel_commit,
        locked: &reading.from,
        same: gives_nothing_new(
            &reading.holding,
            &options.channel,
            &reading.from,
            &reading.channel_commit,
        ),
        branch_at: &reading.branch_at,
        refused_at: refused.map(|before| before.began.work.branch_at.as_str()),
    };
    match (offer.judge(), refused) {
        (Ok(()), _) => {}
        (Err(NotTaken::Same), _) => {
            return Ok(Took::Same {
                commit: commit.clone(),
                locked: reading.from.clone(),
            });
        }
        (Err(NotTaken::Held), Some(before)) => return Ok(Took::Held(before.clone())),
        (Err(NotTaken::Current | NotTaken::Held), _) => return Ok(Took::Current { commit: commit.clone() }),
    }

    // What the take brings, with what each commit of it claims: read before anything is
    // committed, so the commit that moves the lock can say it.
    let (span, span_unread) = match span_of(&reading.holding, &reading.url, &reading.from, commit) {
        Ok(span) => (Some(span), None),
        Err(why) => (None, Some(why)),
    };
    // A checkout of this command's, at the branch as the remote has it.
    let place = folder.join(format!("{}.checkout", options.input));
    let checkout = Checkout::new(&options.flake, place, &reading.branch_at)?;
    let made = reading.commits(nix, options, &offer, &checkout.folder, span.as_ref(), also);
    let mut taking = Taking {
        commit: commit.clone(),
        channel_commit: reading.channel_commit.clone(),
        from: reading.from.clone(),
        branch: options.branch.clone(),
        branch_at: reading.branch_at.clone(),
        made: None,
        span,
        span_unread,
    };
    let attempts = attempts(&options.state, &options.input).map_err(|e| e.to_string())?;
    let (came, said) = match made {
        Ok(made) => {
            // On the disk before the branch can move, so that one cut short from here on is
            // settled by the next.
            taking.made = Some(made);
            let open = attempts.begin(taking)?;
            let ended = admit(&checkout.folder, &admission_of(&open.began));
            let (came, effect) = match &ended {
                Ok(ended) => (came(&options.state, &open.began, ended), ended.effect),
                // What cannot begin moves nothing.
                Err(why) => ((Found::of(Came::Attempt(admission::Came::Error)), why.clone()), None),
            };
            return end(options, open, came, effect, None).map(Took::Tried);
        }
        Err(NotMade::NotYet) => {
            return Ok(Took::NotYet {
                commit: commit.clone(),
                fetches: reading.from.clone(),
            });
        }
        Err(NotMade::Ended(unmade, said)) => (Came::Unmade(unmade), said),
        Err(NotMade::Failed(why)) => (Came::Attempt(admission::Came::Error), why),
    };
    // An error is tried again, and one that comes back word for word is not written again:
    // the record of the first says it, and none accrues for each look.
    let again = |before: &&TakeRecord| {
        let (found, work) = (&before.ended.found, &before.began.work);
        came.learnt_nothing() && found.came == came && before.ended.said == said && work.branch_at == taking.branch_at
    };
    if let Some(before) = tried.last().filter(again) {
        return Ok(Took::Tried(before.clone()));
    }
    let open = attempts.begin(taking)?;
    end(options, open, (Found::of(came), said), None, None).map(Took::Tried)
}
