//! What a gate waits for from machines of other systems: that they are asked, what they have
//! said, and how long it waits.
//!
//! A required check or build of a system this machine is not is made on a machine of that
//! system. It is asked by a signed request where the channel is published
//! ([`provable_effect::request`]), answers where passes are shared ([`crate::shared`]), and nothing here
//! reaches into it.

use crate::gate::GateOptions;
use crate::judging::{Judging, Passed, UNREADABLE_PASS};
use crate::nix::Nix;
use crate::shared::{NOT_PINNED, Place};
use provable_effect::request::ask;
use provable_effect::signing::signers;
use provable_judgement::{Reason, Refusal, Requirement, WaitedFor};
use provable_observation::admissions;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

/// A wait for the builds of a system this machine is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waited {
    pub system: String,
    pub seconds: u64,
    /// The request that asked for them (its commit on the wanted ref), or why none was made.
    pub asked: Result<String, String>,
    /// Whether the cache held them all when the wait ended.
    pub held: bool,
    /// Whether the wait was for that system's passes, shared, and not for its builds.
    pub passes: bool,
    /// What the machine asked said was unmet there, when it answered so: the wait ended on
    /// that, since waiting longer would get nothing. Or what else ended it early.
    pub said: Option<String>,
    /// Whether it ended since that machine answered that nothing is unmet there, and no pass
    /// was found: another release of provable here or there may find one.
    pub other_keys: bool,
    /// When a machine of that system said it took the request, if one did: a request nobody
    /// took is no machine's work, and one that was taken and not answered is a machine
    /// still working, or one that stopped.
    pub taken: Option<String>,
    /// When a machine of that system said it has the request and waits for its turn, and
    /// for what, if one did.
    pub waits: Option<(String, String)>,
}

/// A wait as an admission records it (the record and the decision are
/// `provable_judgement`'s; finding what a requirement stands on is this module's).
impl From<&Waited> for WaitedFor {
    fn from(waited: &Waited) -> WaitedFor {
        WaitedFor {
            system: waited.system.clone(),
            what: if waited.passes { "passes" } else { "builds" }.into(),
            seconds: waited.seconds,
            asked: waited.asked.clone().ok(),
            not_asked: waited.asked.clone().err(),
            taken: waited.taken.clone(),
            met: waited.held,
            said: waited.said.clone(),
        }
    }
}

impl Waited {
    /// Which kind of silence it was, when no answer came.
    pub fn silence(&self) -> String {
        silence(&self.system, self.taken.as_deref(), self.waits.as_ref())
    }

    /// What a build that was waited for says of the wait.
    pub fn after(&self) -> String {
        let answered = match (&self.asked, &self.said) {
            (Err(why), _) => format!(" (none was asked: {why})"),
            (Ok(_), Some(unmet)) => format!(", which says it does not meet: {unmet}"),
            (Ok(_), None) => String::new(),
        };
        format!(
            "after waiting {}s for a machine of {} to build it{answered}",
            self.seconds, self.system
        )
    }
}

/// What is known of a machine of `system` that gave no answer: that it is at work, that it
/// is busy, or nothing.
fn silence(system: &str, taken: Option<&str>, waits: Option<&(String, String)>) -> String {
    match (taken, waits) {
        (Some(at), _) => {
            format!("a machine of {system} took the request at {at} and had not answered when the wait ended")
        }
        (None, Some((at, on))) => format!(
            "a machine of {system} has the request and had not started on it when the wait ended: at {at} it said it waits, since {on}"
        ),
        (None, None) => format!(
            "no machine of {system} said it has the request: none builds for this repository, or none was reached"
        ),
    }
}

/// What it means that the machine asked met everything and no pass of it was found: its
/// passes were shared before it answered, so they are there, under other keys.
fn under_other_keys(answer: &crate::shared::Answer) -> String {
    format!(
        "the machine of {} answered at {} that nothing is unmet there, so no pass is still coming, and what it made is \
         under a key this gate does not compute: a check's key holds how the provable that runs it runs a check, so \
         look first at whether both machines have one release of provable",
        answer.system, answer.at
    )
}

/// Whether this machine already refused `commit` on this very answer: an earlier admission
/// here ended a wait on what the answer says, and lists it by its time (two refusals can
/// say the same words).
fn refused_here(state: &Path, target: &str, commit: &str, answer: &crate::shared::Answer) -> bool {
    let said = Some(answer.said());
    !answer.unmet.is_empty()
        && admissions::of(state, target, commit).iter().any(|(_, admission)| {
            let mut waited = admission.waited.iter();
            let mut refusals = admission.refusals.iter();
            waited.any(|waited| waited.system == answer.system && waited.said == said)
                && refusals.any(|refusal| refusal.system == answer.system && refusal.at == answer.at)
        })
}

/// How often a gate that waits asks whether its commit could still be published: it is asked
/// of a remote, and the wait it may end is of minutes.
const STILL: Duration = Duration::from_secs(30);

/// Wait `long` before the next look for what `system` makes, unless told to stop.
fn pause(long: std::time::Duration, system: &str, stop: Option<&AtomicBool>) -> Result<(), String> {
    let until = std::time::Instant::now() + long;
    loop {
        if stop.is_some_and(|stop| stop.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(format!(
                "stopped while it waited for a machine of {system}, before the commit was judged; what was asked of \
                 that machine stands"
            ));
        }
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
    }
}

/// What the machines asked have said while a gate waits for their passes, by system.
#[derive(Default)]
struct Heard {
    /// When one said it took the request.
    took: BTreeMap<String, String>,
    /// When one said it has the request and waits for its turn, and for what.
    queued: BTreeMap<String, (String, String)>,
    /// What a machine asked answers ends the wait for its system, whatever it says: its
    /// passes were shared before it answered, so none is still coming (time to explain,
    /// case 58: a gate waited two hours on a machine that had answered in 32 minutes).
    answered: BTreeMap<String, crate::shared::Answer>,
    /// A pass that is shared and cannot be read here is not one that is still coming: it is
    /// there, and waiting longer reads the same thing. How many looks running could not read
    /// one, and why. A look at a pass that a key not pinned signed is not counted: the
    /// machine at work writes its own over it when it shares (time to explain, case 67: a
    /// gate gave up on a machine that answered within the minute).
    unread: BTreeMap<String, (u32, String)>,
}

impl Heard {
    /// Whether `system` is waited for no more since its pass could not be read three looks
    /// running (time to explain, case 28: a gate waited its whole time on passes it could
    /// not check).
    fn unreadable(&self, system: &str) -> bool {
        self.unread.get(system).is_some_and(|(looks, _)| *looks >= 3)
    }

    /// Hear what each system that `checked` lacks has said since the last look. Each thing
    /// is said once, as it is seen.
    fn listen(&mut self, gate: &Elsewhere, place: &Place, checked: &[Requirement]) {
        let (target, commit) = (&gate.options.target, gate.commit);
        for system in gate.lacking(checked) {
            // The first answer after those read before, and the taking it follows.
            let nth = gate.next_answer(&system);
            if !self.took.contains_key(&system)
                && let Ok(Some(note)) = place.working(target, commit, &system, nth)
            {
                eprintln!(
                    "provable admit: a machine of {system} took the request at {} and is working on it",
                    note.at
                );
                self.took.insert(system.clone(), note.at);
            }
            if !self.took.contains_key(&system)
                && !self.queued.contains_key(&system)
                && let Ok(Some(note)) = place.waiting(target, commit, &system, nth)
            {
                eprintln!(
                    "provable admit: a machine of {system} has the request and waits for its turn, since {} ({})",
                    note.on, note.at
                );
                self.queued.insert(system.clone(), (note.at, note.on));
            }
            if let Ok(answers) = place.answers(target, commit, &system)
                && answers.len() >= nth
                && let Some(answer) = answers.last()
            {
                self.answered.insert(system, answer.clone());
            }
        }
        self.look(gate.local_system, checked);
    }

    /// Note which passes in `checked` are shared and cannot be read. Of a system's, one that
    /// no wait would change is the one kept.
    fn look(&mut self, local_system: &str, checked: &[Requirement]) {
        let mut cannot: Vec<(String, String)> = checked
            .iter()
            .filter(|r| !r.met && r.system != local_system)
            .filter_map(|r| {
                let why = r.why.as_deref()?.strip_prefix(UNREADABLE_PASS)?;
                Some((r.system.clone(), why.to_owned()))
            })
            .collect();
        cannot.sort_by_key(|(_, why)| !why.ends_with(NOT_PINNED));
        let cannot: BTreeMap<String, String> = cannot.into_iter().collect();
        self.unread.retain(|system, _| cannot.contains_key(system));
        for (system, why) in cannot {
            let looked = self.unread.entry(system).or_insert((0, String::new()));
            *looked = (looked.0 + u32::from(!why.ends_with(NOT_PINNED)), why);
        }
    }

    /// Say in a check's requirement, which is not met, what the machine asked for it said;
    /// `asked` is whether one could be asked.
    fn explain(&self, requirement: &mut Requirement, local_system: &str, asked: bool) {
        let system = &requirement.system;
        let answer = self.answered.get(system);
        let told = answer.and_then(|answer| answer.unmet_of(&requirement.kind, &requirement.name));
        if let Some(unmet) = told {
            requirement.why = Some(format!(
                "the machine of {system} that was asked says it is not met there: {}",
                unmet.why
            ));
            requirement.reason = unmet.reason;
            return;
        }
        // A machine whose pass could not be read was not silent, unless what is there is
        // from before it was asked.
        if system == local_system || (self.unread.contains_key(system) && (answer.is_some() || self.unreadable(system)))
        {
            return;
        }
        // One that is blocked here is so whatever was said of it. A machine may have an
        // earlier request though this gate could make none.
        let asked = asked || self.took.contains_key(system) || self.queued.contains_key(system);
        if requirement.reason == Some(Reason::NotRun) && (answer.is_some() || asked) {
            requirement.reason = Some(match answer {
                Some(_) => Reason::NotShared,
                None => Reason::NoAnswer,
            });
        }
        let more = match answer {
            Some(answer) if answer.unmet.is_empty() => under_other_keys(answer),
            Some(_) => return,
            // No answer came: whether a machine ever took the request says which kind of
            // silence it was. A machine whose pass is there and cannot be read here was not
            // silent.
            None => silence(
                system,
                self.took.get(system).map(String::as_str),
                self.queued.get(system),
            ),
        };
        if let Some(why) = &mut requirement.why {
            why.push_str(&format!("; {more}"));
        }
    }

    /// The wait for `system`'s passes, once it is over; `lacking` when some still are.
    fn waited(&self, system: String, lacking: bool, seconds: u64, asked: &Result<String, String>) -> Waited {
        let (answer, unread) = (self.answered.get(&system), self.unread.get(&system));
        Waited {
            other_keys: lacking && unread.is_none() && answer.is_some_and(|answer| answer.unmet.is_empty()),
            held: !lacking,
            taken: self.took.get(&system).cloned(),
            waits: self.queued.get(&system).cloned(),
            said: match (answer, unread) {
                (Some(answer), _) if !answer.unmet.is_empty() => Some(answer.said()),
                (answered, Some((_, why))) if answered.is_some() || self.unreadable(&system) => Some(format!(
                    "a pass it shared cannot be read here, so no longer wait would help: {why}"
                )),
                (Some(answer), None) if lacking => Some(under_other_keys(answer)),
                _ => None,
            },
            system,
            seconds,
            asked: asked.clone(),
            passes: true,
        }
    }
}

/// A gate's dealings with machines of other systems, over one commit.
pub(crate) struct Elsewhere<'a> {
    pub nix: &'a dyn Nix,
    pub options: &'a GateOptions,
    pub stop: Option<&'a AtomicBool>,
    /// See [`crate::gate::Caller`]; and when that was last asked.
    pub overtaken: Option<&'a (dyn Fn() -> bool + Sync)>,
    pub asked_at: Option<Instant>,
    pub target: &'a provable_judgement::declared::Target,
    pub commit: &'a str,
    pub local_system: &'a str,
    pub state: &'a Path,
    /// Where passes are shared, when that can be reached.
    pub place: Option<&'a Place>,
    /// How long it waits, in all, and since when: what waiting for passes used is gone when
    /// builds are waited for.
    pub wait: Duration,
    pub began: Instant,
    /// Each system whose machine refused the commit in an answer this machine has already
    /// refused it on, with how many answers there are: whoever runs the gate once more has
    /// read that, and asks for another (docs/design.md, Executors). One not read yet is read.
    pub again: BTreeMap<String, (usize, crate::shared::Answer)>,
    pub waits: Vec<Waited>,
    pub hinted: Vec<(String, Result<(), String>)>,
}

impl Elsewhere<'_> {
    /// Whether there is still something to wait for: an error once the commit could not be
    /// published whatever another machine answers.
    fn still(&mut self) -> Result<(), String> {
        if self.asked_at.is_some_and(|at| at.elapsed() < STILL) {
            return Ok(());
        }
        self.asked_at = Some(Instant::now());
        match self.overtaken.is_some_and(|overtaken| overtaken()) {
            true => Err(
                "the commit could no longer be published, so it was not judged and no other machine is waited for"
                    .into(),
            ),
            false => Ok(()),
        }
    }

    /// The systems, but this machine's, that a check in `checked` lacks a pass of.
    pub fn lacking(&self, checked: &[Requirement]) -> Vec<String> {
        let mut systems: Vec<String> = checked
            .iter()
            .filter(|r| !r.met && r.system != self.local_system)
            .map(|r| r.system.clone())
            .collect();
        systems.dedup();
        systems
    }

    /// Which answer of `system`'s is the first that this gate has not read before.
    fn next_answer(&self, system: &str) -> usize {
        self.again.get(system).map_or(0, |(read, _)| *read) + 1
    }

    fn read_before(&self, system: &str) -> Option<(usize, crate::shared::Answer)> {
        let answers = self.place?.answers(&self.options.target, self.commit, system).ok()?;
        let last = answers.last()?;
        refused_here(self.state, &self.options.target, self.commit, last).then(|| (answers.len(), last.clone()))
    }

    /// Ask the machines of `systems` for their part, and tell them to look now: each would
    /// look by itself within its interval. One that refused the commit before is asked again.
    pub fn ask(&mut self, systems: &[String]) -> Result<String, String> {
        let mut anew = vec![];
        for system in systems.iter().filter(|system| !self.again.contains_key(*system)) {
            anew.extend(self.read_before(system).map(|read| (system.clone(), read)));
        }
        self.again.extend(anew.iter().cloned());
        let after: Vec<String> = self.again.values().map(|(_, refusal)| refusal.refused()).collect();
        let asked = signers(&self.options.cache.routes, self.target).and_then(|signers| {
            ask(
                &self.options.flake,
                &self.options.target,
                self.commit,
                &[],
                &after,
                &signers.publication(self.target),
            )
        });
        if asked.is_err() {
            // Nobody was asked, so no other answer is coming: the one there is what is read.
            for (system, _) in &anew {
                self.again.remove(system);
            }
            return asked;
        }
        self.hinted.extend(crate::hint::send(&self.options.hints));
        for (system, (_, refusal)) in &anew {
            eprintln!(
                "provable admit: the machine of {system} refused this commit at {}, which this machine has read; asked \
                 again: {}",
                refusal.at,
                refusal.said()
            );
        }
        asked
    }

    /// Say that a wait begins and for what, on standard error: a gate that says nothing for
    /// minutes looks stuck.
    fn say_wait(&self, lacks: &str, asked: &Result<String, String>) {
        let asked = match asked {
            Ok(at) => format!(
                "asked for it ({} at {at})",
                provable_observation::request::reference(&self.options.target, self.commit)
            ),
            Err(why) => format!("no machine was asked ({why})"),
        };
        eprintln!(
            "provable admit: {lacks}; {asked}; waiting up to {}s",
            self.wait.as_secs()
        );
    }

    /// What the checks the target requires come to, once what other machines are to prove
    /// was waited for. A required check of a system this machine is not passes on a machine
    /// of that system, which is asked as for a build (the same signed request) and waited
    /// for, when the gate was told how long: what is waited for is a pass under the key this
    /// evaluation names, shared and signed by a key the target pins.
    pub fn passes(
        &mut self,
        judging: &Judging,
        (mut checked, mut passed): (Vec<Requirement>, Passed),
    ) -> Result<(Vec<Requirement>, Passed), String> {
        let lacked = self.lacking(&checked);
        let Some(place) = self.place.filter(|_| !self.wait.is_zero() && !lacked.is_empty()) else {
            return Ok((checked, passed));
        };
        self.still()?;
        let asked = self.ask(&lacked);
        self.say_wait(
            &format!("no pass is shared for a check of {}", lacked.join(", ")),
            &asked,
        );
        let mut heard = Heard::default();
        loop {
            heard.listen(self, place, &checked);
            let waiting_on = self
                .lacking(&checked)
                .iter()
                .any(|system| !heard.answered.contains_key(system) && !heard.unreadable(system));
            if !waiting_on || self.began.elapsed() >= self.wait {
                // An answer is given after that machine's passes are shared: the ones it
                // made are there now, and are read before this gate judges.
                if !heard.answered.is_empty() {
                    (checked, passed) = judging.checks()?;
                    heard.look(self.local_system, &checked);
                }
                break;
            }
            self.still()?;
            pause(self.options.wait_poll.min(self.wait), &lacked.join(" and "), self.stop)?;
            // Judged again while the wait lasts: what is shared is read anew each time.
            (checked, passed) = judging.checks()?;
        }
        for requirement in checked.iter_mut().filter(|r| !r.met) {
            heard.explain(requirement, self.local_system, asked.is_ok());
        }
        let still = self.lacking(&checked);
        let seconds = self.began.elapsed().as_secs();
        for system in lacked {
            let lacking = still.contains(&system);
            self.waits.push(heard.waited(system, lacking, seconds, &asked));
        }
        Ok((checked, passed))
    }

    /// Wait for what the binary cache lacks of `needed`, outputs of `system`'s: that machine
    /// is asked (a signed request where the channel is published), when the gate was told
    /// how long to wait. Nothing reaches out to that machine, and what is waited for is the
    /// output paths this evaluation names, so no build of another commit ends the wait. None
    /// when nothing was waited for.
    pub fn wait_for_builds(
        &mut self,
        system: &str,
        needed: &[String],
        cache: &crate::binary_cache::BinaryCache,
    ) -> Result<Option<Waited>, String> {
        let nix = self.nix;
        let lacks = || {
            nix.cache_missing(&cache.url, needed, cache.reads.as_ref())
                .is_ok_and(|missing| !missing.is_empty())
        };
        if system == self.local_system || self.wait.is_zero() || !lacks() {
            return Ok(None);
        }
        self.still()?;
        let asked = self.ask(&[system.to_owned()]);
        self.say_wait(&format!("the binary cache lacks a build for {system}"), &asked);
        let began = Instant::now();
        // As for passes: what that machine says is unmet there is not coming. Its answer
        // follows its builds, so they are looked for once more after it.
        let nth = self.next_answer(system);
        let (place, target, commit) = (self.place, &self.options.target, self.commit);
        let refusal = || {
            let answers = place?.answers(target, commit, system).ok()?;
            let last = answers.last().filter(|_| answers.len() >= nth)?;
            (!last.unmet.is_empty()).then(|| last.said())
        };
        let (mut held, mut said) = (false, None);
        while !held && said.is_none() && self.began.elapsed() < self.wait {
            self.still()?;
            pause(self.options.wait_poll.min(self.wait), system, self.stop)?;
            said = refusal();
            held = !lacks();
        }
        let waited = Waited {
            other_keys: false,
            system: system.to_owned(),
            seconds: began.elapsed().as_secs(),
            asked,
            held,
            passes: false,
            said: said.filter(|_| !held),
            taken: None,
            waits: None,
        };
        self.waits.push(waited.clone());
        Ok(Some(waited))
    }

    /// Each time a machine of another system refused the commit in an answer it shared.
    pub fn refusals(&self) -> Vec<Refusal> {
        let mut refusals = vec![];
        let Some(place) = self.place else {
            return refusals;
        };
        let systems = self.target.checks.keys().chain(self.target.builds.keys());
        let elsewhere: BTreeSet<&String> = systems.filter(|system| *system != self.local_system).collect();
        for system in elsewhere {
            match place.answers(&self.options.target, self.commit, system) {
                Ok(answers) => {
                    let refused = answers.iter().filter(|answer| !answer.unmet.is_empty());
                    refusals.extend(refused.map(|answer| Refusal {
                        system: system.clone(),
                        at: answer.at.clone(),
                        said: answer.said(),
                    }));
                }
                Err(why) => eprintln!(
                    "provable admit: whether a machine of {system} refused this commit is not on this admission's \
                     record: its answers cannot be read: {why}"
                ),
            }
        }
        refusals
    }
}
