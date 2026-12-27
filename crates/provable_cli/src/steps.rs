//! The steps of a run: which there are, when each starts, and what is recorded as it ends.
//! How one is made is in [`crate::step`].

use crate::check::{Observing, Options, Taken, Within};
use crate::nix::Nix;
use crate::passes::{Records, system_updated};
use crate::phases::Phases;
use crate::report::Outcome;
use crate::roots::{check_root, outputs_root};
use crate::scratch;
use crate::step::Step;
use provable_judgement::chosen::Chosen;
use provable_judgement::declared::Spec;
use provable_judgement::keying::{
    Member, Origin, Refused, consumed_from_passes, key_inputs, member_spec, members, members_from_passes,
};
use provable_judgement::order::{before, each_source, producers};
use provable_judgement::{Consumed, Pass, Tally, find_pass, read_manifest, rechecked, seen_since};
use provable_observation::observer::Commanded;
use provable_records::{Name, Store, files};
use provable_steps::{Cause, State, StepRecord};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime};

/// The steps of a run: what each is made with, the same for all of them.
pub(crate) struct Steps<'a> {
    pub nix: &'a dyn Nix,
    pub options: &'a Options,
    pub until: Option<Within<'a>>,
    pub state: &'a Path,
    pub run: &'a str,
    pub run_dir: &'a Path,
    pub store: &'a Records,
    pub flake: &'a Path,
    /// Whose outputs those of the run are held as: the checkout's, or those of the state
    /// folder of the runs that were given something.
    pub holder: &'a Path,
    pub taken: &'a Taken,
    pub chosen: &'a Chosen,
    /// The checks to look at, in the order they run.
    pub specs: &'a [Spec],
    /// The checks whose outputs are to be here when the run ends, whatever reads them.
    pub offered: &'a [String],
    pub provable: &'a str,
    /// Whether the flake asks for provable's own confinement: asked of the run's subject, and
    /// only when a step needs the answer.
    pub confined_only: (String, std::sync::OnceLock<bool>),
    /// How many run at once.
    pub capacity: usize,
    /// How long the run took to evaluate the flake, and what it waited for before its first
    /// step: a collection, and another run in this checkout (or why that could not be told).
    pub evaluated: f64,
    pub collected: Option<f64>,
    pub waited: Option<Result<Option<f64>, String>>,
}

/// What a check that passed made, or what was given in its place, as the checks that consume
/// it take it.
#[derive(Debug, Clone)]
pub(crate) struct Made {
    pub consumed: Consumed,
    pub from: Origin,
}

/// What a step is given: the outputs it consumes, by variable, and for a member of a family
/// its item; or why it cannot run, and the state that leaves it in.
pub(crate) type Given = Result<(Vec<(String, Made)>, Option<Member>), (State, Refused)>;

/// A step known to the run, started or not.
struct Queued {
    /// Its place among the steps: its check's in the run's order, then its own in the check.
    priority: (usize, usize),
    task: provable_judgement::schedule::Task,
    /// The check it is a step of.
    family: String,
    spec: Spec,
    /// Taken when it starts.
    given: Option<Given>,
    /// When it became known, and every reason it was given to wait since.
    known: Instant,
    waited: Vec<provable_judgement::schedule::Wait>,
}

/// A step that ended, as its thread hands it back.
struct Ran {
    index: usize,
    record: StepRecord,
    record_name: Name,
    phases: Phases,
    scratched: serde_json::Map<String, serde_json::Value>,
    scheduled: serde_json::Value,
    kept: PathBuf,
    started: Instant,
    /// Where the run's observer wrote as the step started.
    place: u64,
}

/// What a step holds alone while it runs: each machine-wide lock it names, each service it
/// borrows, and its cache slot, which checks that keep folders share by name.
fn holds(spec: &Spec) -> Vec<String> {
    let mut held: Vec<String> = spec.exclusive.iter().map(|name| format!("exclusive:{name}")).collect();
    held.extend(spec.borrows.keys().map(|name| format!("service:{name}")));
    if !spec.cache.is_empty() {
        held.push(format!("slot:{}", spec.cache_slot.as_deref().unwrap_or(&spec.name)));
    }
    held
}

/// How far a run has got.
#[derive(Default)]
pub(crate) struct Going {
    /// The steps known so far, in the order they may start: a check's steps are known once
    /// every check it follows has ended, since a family's members are what its producer made.
    queued: Vec<Queued>,
    /// Of each check whose steps are known, how many there are, how many have ended, and
    /// whether all of those passed.
    counted: BTreeMap<String, (usize, usize, bool)>,
    /// The steps that run, by index, how many have started, and those that ended.
    running: Vec<usize>,
    started: u32,
    ended: BTreeSet<String>,
    /// The checks whose steps have all ended, and those of them whose steps all passed.
    complete: BTreeSet<String>,
    passed: BTreeSet<String>,
    /// What each check that passed in this run made, for the checks that consume it.
    made: BTreeMap<String, Made>,
    pub outcomes: Vec<Outcome>,
    pub tally: Tally,
}

impl Going {
    /// Of a run that was `given` what these checks would have made.
    pub fn beside(given: BTreeMap<String, Made>) -> Going {
        Going {
            complete: given.keys().cloned().collect(),
            made: given,
            ..Default::default()
        }
    }

    /// The steps to start now, in priority order: the order the checks run in, and a family's
    /// members in theirs, whenever each became known. Why each other one waits is kept.
    fn next(&mut self, capacity: usize) -> Vec<usize> {
        let mut ranked: Vec<usize> = (0..self.queued.len()).collect();
        ranked.sort_by_key(|index| self.queued[*index].priority);
        let tasks: Vec<provable_judgement::schedule::Task> =
            ranked.iter().map(|index| self.queued[*index].task.clone()).collect();
        let running: Vec<usize> = self
            .running
            .iter()
            .filter_map(|index| ranked.iter().position(|ranked| ranked == index))
            .collect();
        let (start, waits) = provable_judgement::schedule::next(&tasks, &self.ended, &running, capacity);
        for (at, wait) in waits {
            let waited = &mut self.queued[ranked[at]].waited;
            if !waited.contains(&wait) {
                waited.push(wait);
            }
        }
        start.into_iter().map(|at| ranked[at]).collect()
    }

    /// The names of the steps that run.
    fn names(&self) -> Vec<String> {
        let running = self.running.iter();
        running.map(|index| self.queued[*index].task.name.clone()).collect()
    }

    /// Count a step of `family` that ended.
    fn count(&mut self, family: &str, well: bool) {
        let (total, ended, all_passed) = self.counted.get_mut(family).expect("a known check");
        *ended += 1;
        *all_passed &= well;
        if *ended == *total {
            self.complete.insert(family.to_owned());
            if *all_passed {
                self.passed.insert(family.to_owned());
            }
        }
    }
}

/// The threads of the steps that run, by the step's index.
type Threads<'scope> = BTreeMap<usize, std::thread::ScopedJoinHandle<'scope, ()>>;

impl<'a> Steps<'a> {
    /// Run every step, each once all it follows have ended, `capacity` at a time.
    pub fn run(&self, going: &mut Going, observing: Option<&Observing>) -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::channel::<Ran>();
        std::thread::scope(|scope| {
            let mut threads = Threads::new();
            loop {
                self.learn(going);
                for index in going.next(self.capacity) {
                    let place = observing.map_or(0, |observing| observing.as_ref().map_or(0, |by| by.place()));
                    threads.insert(index, self.start(scope, going, index, place, sender.clone())?);
                }
                if going.running.is_empty() {
                    // Nothing runs and nothing could start: every step has ended.
                    return Ok(());
                }
                let ran = next_ended(&receiver, &mut threads)?;
                threads.remove(&ran.index);
                self.ended(going, ran, observing)?;
            }
        })
    }

    /// Queue the steps of every check whose steps can be known now: each check it follows has
    /// ended.
    fn learn(&self, going: &mut Going) {
        while let Some((rank, family)) = self.specs.iter().enumerate().find(|(_, family)| {
            !going.counted.contains_key(&family.name) && before(family).all(|p| going.complete.contains(p))
        }) {
            let steps = steps_of(
                family,
                &going.made,
                &going.passed,
                self.store,
                &self.taken.specs,
                &self.chosen.members,
            );
            going.counted.insert(family.name.clone(), (steps.len(), 0, true));
            if steps.is_empty() {
                going.complete.insert(family.name.clone());
                going.passed.insert(family.name.clone());
            }
            for (member, (spec, given)) in steps.into_iter().enumerate() {
                going.queued.push(Queued {
                    priority: (rank, member),
                    task: provable_judgement::schedule::Task {
                        name: spec.name.clone(),
                        follows: vec![],
                        holds: holds(&spec),
                        // An exclusive check runs with no other step of this run beside it;
                        // the machine's lock keeps every other run's steps out.
                        alone: spec.alone,
                    },
                    family: family.name.clone(),
                    spec,
                    given: Some(given),
                    known: Instant::now(),
                    waited: vec![],
                });
            }
        }
    }

    /// Whether the check `name` is to be tried again though it has a pass. Asked of the checks
    /// named, when any is: one that runs only to give a named check its outputs is not tried
    /// again for that.
    fn rechecks(&self, name: &String) -> bool {
        let Chosen { whole, members, .. } = self.chosen;
        self.options.recheck && (self.options.only.is_empty() || whole.contains(name) || members.contains_key(name))
    }

    /// Start the step at `index` on a thread of its own, which sends what it came to.
    fn start<'scope>(
        &'scope self,
        scope: &'scope std::thread::Scope<'scope, '_>,
        going: &mut Going,
        index: usize,
        place: u64,
        sender: std::sync::mpsc::Sender<Ran>,
    ) -> Result<std::thread::ScopedJoinHandle<'scope, ()>, String> {
        let options = self.options;
        let beside = going.names();
        going.running.push(index);
        going.started += 1;
        let position = going.started;
        let queued = &mut going.queued[index];
        let (spec, family) = (queued.spec.clone(), queued.family.clone());
        let given = queued.given.take().expect("a step starts once");
        let scheduled = json!({
            "waited_seconds": queued.known.elapsed().as_secs_f64(),
            "waited_for": queued.waited,
            "beside": beside,
            "capacity": self.capacity,
        });
        let record_name = Name::new(format!("runs/{}/steps/{position:02}_{}.json", self.run, spec.name))
            .map_err(|e| format!("check {:?}: {e}", spec.name))?;
        // The scratch folder an earlier failure of this check kept is of no use once the
        // check is looked at again; and one whose check has not run for its time to live goes
        // too. So a check keeps at most one, its latest failure's.
        let kept = scratch::kept(&options.cache.root, self.flake, &spec.name);
        let mut scratched = serde_json::Map::new();
        if !options.interrupted.load(Ordering::SeqCst) {
            match scratch::forget(&kept) {
                Ok(None) => {}
                Ok(Some(removed)) => drop(scratched.insert("removed".into(), removed.into())),
                Err(error) => drop(scratched.insert("remove_error".into(), error.to_string().into())),
            }
            match scratch::expire(&options.cache.root, SystemTime::now()) {
                Ok(expired) if expired.is_empty() => {}
                Ok(expired) => drop(scratched.insert("expired".into(), json!(expired))),
                Err(error) => drop(scratched.insert("expire_error".into(), error.to_string().into())),
            }
        }
        // Whether it runs although it has a pass, when that pass's outputs are gone. Asked
        // now that what it consumes is known: before that, a check behind one that had to run
        // could not be told from one that must run too. Behind another run none is made
        // again: that is not what the run is for. In a run that was given something every one
        // is, since what the passes say of a check that did not run is not asked.
        let demanded = spec.outputs.is_some()
            && self.until.is_none()
            && (self.holder != self.flake || demanded(self, &going.complete).contains(&spec.name));
        Ok(scope.spawn(move || {
            let started = Instant::now();
            let mut phases = Phases::default();
            let step = Step {
                nix: self.nix,
                store: self.store,
                cache: &options.cache,
                interrupted: &options.interrupted,
                recheck: self.rechecks(&family),
                until: self.until,
                confined_only: &self.confined_only,
                flake: self.flake,
                root: &check_root(&options.cache.root, self.flake, &family),
                outputs_root: &outputs_root(&options.cache.root, self.holder, &spec.name),
                demanded,
                run: self.run,
                run_dir: self.run_dir,
                system: &self.taken.system,
                source: self.taken.source.as_ref(),
                provable: self.provable,
                position,
                spec: &spec,
                record_name: &record_name,
            };
            let record = step.run(given, &mut phases);
            // A step that ended is always said, so the run does not wait for it.
            let _ = sender.send(Ran {
                index,
                record,
                record_name,
                phases,
                scratched,
                scheduled,
                kept,
                started,
                place,
            });
        }))
    }

    /// A step that ended: its record says what was seen of it, and is written; and what it
    /// made is there for the checks that follow it.
    fn ended(&self, going: &mut Going, ran: Ran, observing: Option<&Observing>) -> Result<(), String> {
        let Ran {
            index,
            mut record,
            record_name,
            phases,
            mut scratched,
            scheduled,
            kept,
            started,
            place,
        } = ran;
        going.running.retain(|running| *running != index);
        let (spec, family) = (going.queued[index].spec.clone(), going.queued[index].family.clone());
        going.ended.insert(spec.name.clone());
        if let Some(observing) = observing {
            self.observed(observing, place, &spec, &mut record);
        }
        // A pass run again: whether it ended as the pass says is recorded, and a failure
        // under the same key is said as what it is.
        if let Err(error) = rechecked(self.store, self.run, &mut record, &mut going.tally) {
            record.observe("recheck_error", error);
        }
        returned(&mut record);
        if record.state.is_success()
            && let Some(outputs) = record.output.get("outputs")
            && let (Some(path), Some(manifest)) = (outputs["path"].as_str(), outputs["manifest"].as_str())
        {
            let made = Made {
                consumed: Consumed {
                    check: spec.name.clone(),
                    path: path.into(),
                    manifest: manifest.into(),
                },
                from: Origin::Step(record_name.to_string()),
            };
            going.made.insert(spec.name.clone(), made);
        }
        // What the step left of its scratch folder is kept, and named so that it can be
        // removed later.
        let folder = scratch::step_folder(self.run, &spec.name);
        if folder.exists() {
            scratched.insert("kept".into(), folder.display().to_string().into());
            if let Err(error) = scratch::remember(&kept, &folder) {
                scratched.insert("unnamed".into(), error.to_string().into());
            }
        }
        if !scratched.is_empty() {
            record.observe("scratch", scratched);
        }
        record.observe("phases", json!(&phases));
        // What it waited for before it started, and what ran beside it.
        record.observe("scheduled", scheduled);
        // A check that runs of itself says how often, so when it is next due can be
        // judged from its records alone (`provable status`).
        if let Some(every) = spec.on.every {
            record.observe("on", json!({ "every": every }));
        } else if spec.on.named {
            record.observe("on", json!({ "named": true }));
        }
        self.beginning(&mut record);
        // The step's end, among its events before its record: a reader that sees the
        // record has seen the event. Every step says it, whether or not anything ran.
        let ended = json!({
            "kind": "step",
            "check": spec.name,
            "phase": "ended",
            "state": record.state,
            "seconds": started.elapsed().as_secs_f64(),
        });
        if let Err(error) = crate::events::say(self.run_dir, &spec.name, ended) {
            record.observe("event_error", error.to_string());
        }
        // The numbers its command sent, kept when its events are gone; before its record
        // too, for the same reason.
        if !record.processes.is_empty()
            && let Err(error) = provable_observation::measured::keep(self.state, &record)
        {
            record.observe("measurement_error", error);
        }
        let of_it = |e: &dyn std::fmt::Display| format!("check {}: {e}", spec.name);
        let bytes = record.encode().map_err(|e| of_it(&e))?;
        self.store.create(&record_name, &bytes).map_err(|e| of_it(&e))?;
        going.count(&family, record.state.is_success());
        going.outcomes.push(Outcome {
            name: spec.name.clone(),
            record,
            record_name,
            seconds: started.elapsed().as_secs_f64(),
        });
        Ok(())
    }

    /// What went before the run's first step, once for the run: each step names it, so that a
    /// record read alone shows it.
    fn beginning(&self, record: &mut StepRecord) {
        record.observe("evaluation_seconds", self.evaluated);
        if let Some(seconds) = self.collected {
            record.observe("waited_for_collection_seconds", seconds);
        }
        match &self.waited {
            Some(Ok(Some(seconds))) => record.observe("waited_for_run_seconds", *seconds),
            Some(Err(error)) => record.observe("run_lock_error", error.clone()),
            _ => {}
        }
    }

    /// What the machine's observer saw of the step's command: the files its processes opened
    /// outside the step's own folders and the store. A step whose command did not run was not
    /// there to observe.
    fn observed(&self, observing: &Observing, place: u64, spec: &Spec, record: &mut StepRecord) {
        let Some(process) = record.processes.first() else {
            return;
        };
        let started = provable_steps::millis(&process.started);
        let seen = observing.as_ref().map_err(String::clone).and_then(|observer| {
            let started = started.ok_or("the step does not say when its command started")?;
            // Where steps run beside one another, the step is what descends from its command.
            let leader = match observer.by_descent() {
                true => Some(leader(record).ok_or("the step does not say which process its command was")?),
                false => None,
            };
            let ended = process.ended.as_deref().and_then(provable_steps::millis);
            let named = |folder: PathBuf| folder.canonicalize().unwrap_or(folder);
            let own = [
                scratch::step_folder(self.run, &spec.name),
                self.options.cache.root.clone(),
                PathBuf::from(self.nix.store()),
            ]
            .map(named);
            // The folder the command worked in, as the system names it.
            let worked = named(PathBuf::from(&process.directory));
            // What the step's confinement hid: a read there that failed is one it refused.
            // All but what is named.
            let reads = record.output.get("reads").and_then(|reads| reads.as_str());
            let hidden = (reads == Some("named")).then(|| Path::new("/"));
            let ran = Commanded {
                place,
                leader,
                started_ms: started,
                ended_ms: ended.unwrap_or(started),
            };
            observer.step(&ran, &own, Some(&worked), hidden)
        });
        let passed = process.exit_code == Some(0);
        match seen {
            Ok((observed, within)) => {
                let covers = observed.covers.clone();
                record.observe("observed", serde_json::to_value(observed).unwrap_or_default());
                // What the step read of its inputs, as the observer saw it, in place of what
                // access times showed: kept for the check's next run to predict from (`reads`).
                if let Some(within) = within {
                    observed_reads(self.store, self.run, spec, record, within, &covers, passed);
                }
            }
            Err(why) => record.observe("observed", json!({ "not_observed": why })),
        }
    }
}

/// The process a step's command was, which its process group is named for. None for one that
/// the machine's service manager started, or that never started.
fn leader(record: &StepRecord) -> Option<i64> {
    record.observed("supervision")["group"]
        .as_i64()
        .filter(|group| *group > 0)
}

/// The next step to end. A step's thread that ended without saying so panicked: its panic is
/// the run's, rather than a wait that never ends.
fn next_ended(receiver: &std::sync::mpsc::Receiver<Ran>, threads: &mut Threads) -> Result<Ran, String> {
    use std::sync::mpsc::RecvTimeoutError;
    loop {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(ran) => return Ok(ran),
            // One that ended and said so is joined here and read from the channel next.
            Err(RecvTimeoutError::Timeout) => {
                let finished: Vec<usize> = threads
                    .iter()
                    .filter(|(_, thread)| thread.is_finished())
                    .map(|(index, _)| *index)
                    .collect();
                for thread in finished.iter().filter_map(|index| threads.remove(index)) {
                    if let Err(panic) = thread.join() {
                        std::panic::resume_unwind(panic);
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the run's steps stopped saying what became of them".into());
            }
        }
    }
}

/// The steps `family` stands for, once every check it follows has ended: itself, or one for
/// each item of the outputs its family is made from. A check that cannot start is one step
/// that says why; so is a family whose items cannot be known.
fn steps_of(
    family: &Spec,
    made: &BTreeMap<String, Made>,
    passed: &BTreeSet<String>,
    store: &dyn Store,
    declared: &[Spec],
    chosen: &BTreeMap<String, Vec<String>>,
) -> Vec<(Spec, Given)> {
    let not_passed = |producer: &str| {
        let summary = format!(
            "{} did not start: {producer}, whose outputs it consumes, did not pass",
            family.name
        );
        let details = json!({ "producer": producer });
        (
            State::NotStarted,
            Refused {
                code: "producer_not_passed",
                summary,
                details,
            },
        )
    };
    // The outputs this check consumes, or the first producer that has none to give.
    let consumed: Result<Vec<(String, Made)>, (State, Refused)> = family
        .consumes
        .iter()
        .map(|(variable, producer)| match made.get(producer) {
            Some(made) => Ok((variable.clone(), made.clone())),
            None => Err(not_passed(producer)),
        })
        .collect();
    // A check it needs that did not pass in this run: it does not start, pass stored or
    // not, since what that check stands for does not hold now.
    let consumed = match family.needs.iter().find(|need| !passed.contains(*need)) {
        None => consumed,
        Some(need) => {
            let summary = format!("{} did not start: {need}, which it needs, did not pass", family.name);
            Err((
                State::NotStarted,
                Refused {
                    code: "needed_not_passed",
                    summary,
                    details: json!({ "needs": need }),
                },
            ))
        }
    };
    let alone = |given: Given| vec![(family.clone(), given)];
    match (family.each.values().next(), consumed) {
        (None, consumed) => alone(consumed.map(|consumed| (consumed, None))),
        (Some(_), Err(refused)) => alone(Err(refused)),
        (Some(source), Ok(consumed)) => match made.get(each_source(source).0) {
            None => alone(Err(not_passed(each_source(source).0))),
            Some(produced) => match members(store, declared, family, &produced.consumed) {
                Err(refused) => alone(Err((State::Failed, refused))),
                Ok(mut found) => {
                    let absent: Vec<&String> = chosen
                        .get(&family.name)
                        .into_iter()
                        .flatten()
                        .filter(|item| !found.iter().any(|m| &&m.item.name == item))
                        .collect();
                    if absent.is_empty() {
                        if let Some(chosen) = chosen.get(&family.name) {
                            found.retain(|m| chosen.contains(&m.item.name));
                        }
                        found
                            .into_iter()
                            .map(|mut member| {
                                member.origin = Some(produced.from.clone());
                                (member_spec(family, &member), Ok((consumed.clone(), Some(member))))
                            })
                            .collect()
                    } else {
                        let items: Vec<&String> = found.iter().map(|m| &m.item.name).collect();
                        let summary = format!(
                            "{} has no item {absent:?}: the outputs of {source} hold {items:?}",
                            family.name
                        );
                        let details = json!({ "absent": absent, "items": items, "outputs": produced.consumed.path });
                        alone(Err((
                            State::Failed,
                            Refused {
                                code: "no_such_item",
                                summary,
                                details,
                            },
                        )))
                    }
                }
            },
        },
    }
}

/// The checks that have a pass whose outputs the store no longer has and that must make
/// them again: one named on the command line (`asked`), and one whose outputs a check that
/// may run consumes. Read from records and the store, as they are when it is asked. A check
/// may run when it or a member of it has no pass or one that is not taken (its newest run
/// failed, it has not passed on the system's version, or `rechecks` says that it is to be
/// tried again), when a check it consumes from may run (its outputs are then not known yet),
/// or when it is itself to make its outputs again. One of `ended` ran in this run or was
/// reused, and does not run again. `specs` are in an [`order`].
fn demanded(steps: &Steps, ended: &BTreeSet<String>) -> BTreeSet<String> {
    let (nix, store, specs, declared, system, asked) = (
        steps.nix,
        steps.store,
        steps.specs,
        &steps.taken.specs,
        steps.taken.system.as_str(),
        steps.offered,
    );
    let nix_store = nix.store();
    let (mut may_run, mut gone): (BTreeSet<&str>, BTreeSet<&str>) = (BTreeSet::new(), BTreeSet::new());
    for spec in specs {
        let over = ended.contains(&spec.name);
        // The pass under a key, when it is one that would be taken.
        let taken = |key: &provable_judgement::Key| {
            let pass = find_pass(store, key).ok()??;
            let stands = seen_since(store, &key.to_string()).newest_failed.is_none()
                && system_updated(nix, store, spec, &pass).is_none();
            (over || stands).then_some(pass)
        };
        let stands = || -> Option<bool> {
            if !over && (spec.always || steps.rechecks(&spec.name)) {
                return None;
            }
            let consumed = consumed_from_passes(store, nix_store, declared, system, spec).ok()?;
            if spec.each.is_empty() {
                let key = key_inputs(spec, system, consumed, None).key(nix_store).ok()?;
                let outputs = taken(&key)?.outputs;
                return Some(outputs.is_some_and(|outputs| fs::symlink_metadata(outputs.path).is_err()));
            }
            // Nothing consumes a member's outputs, so none is ever needed again.
            for member in members_from_passes(store, nix_store, declared, system, spec).ok()? {
                let unit = member_spec(spec, &member);
                let key = key_inputs(&unit, system, consumed.clone(), Some(member.item))
                    .key(nix_store)
                    .ok()?;
                taken(&key)?;
            }
            Some(false)
        };
        match stands() {
            _ if producers(spec).any(|producer| may_run.contains(producer)) => may_run.insert(&spec.name),
            None => may_run.insert(&spec.name),
            Some(true) => gone.insert(&spec.name),
            Some(false) => false,
        };
    }
    let mut demanded: BTreeSet<String> = asked
        .iter()
        .filter(|name| gone.contains(name.as_str()))
        .cloned()
        .collect();
    loop {
        let before = demanded.len();
        for spec in specs {
            let runs = may_run.contains(spec.name.as_str())
                || demanded.contains(&spec.name)
                || producers(spec).any(|producer| demanded.contains(producer));
            if runs {
                demanded.extend(
                    producers(spec)
                        .filter(|producer| gone.contains(*producer))
                        .map(str::to_owned),
                );
            }
        }
        if demanded.len() == before {
            return demanded;
        }
    }
}

/// Say in a step's record which of its inputs the machine's observer saw its command open
/// or ask about (`output.inputs_read`, `by` the observer), and keep them for the check's
/// next run to predict from when the command ended well.
///
/// `within` is every path the step's processes opened or asked about in the folder the
/// command worked in; those that are files of the check's inputs are what it read of them.
/// A check that keeps a cache is kept only from an observer that covers `look`: a build
/// that finds its work done opens none of its sources, and asks about each.
fn observed_reads(
    store: &Records,
    run: &str,
    spec: &Spec,
    record: &mut StepRecord,
    within: BTreeSet<String>,
    covers: &[String],
    passed: bool,
) {
    let Some(key) = record.key.clone() else { return };
    let pass = format!("passes/{key}.json");
    // The inputs' files, from the manifest the pass names: only a pass is compared with.
    let files: Option<BTreeSet<String>> = files::record::<Pass>(&store.root().join(&pass))
        .map(|pass| pass.inputs_manifest)
        .and_then(|manifest| read_manifest(store, &manifest).ok())
        .map(|manifest| {
            manifest
                .entries
                .into_iter()
                .filter(|(_, entry)| matches!(entry, provable_judgement::Entry::File { .. }))
                .map(|(path, _)| path)
                .collect()
        });
    let Some(files) = files else { return };
    let looks = covers.iter().any(|kind| kind == "look");
    if !spec.cache.is_empty() && !looks {
        return;
    }
    let seen = provable_observation::reads::Seen {
        files: files.len(),
        read: within.into_iter().filter(|path| files.contains(path)).collect(),
    };
    let read = json!({ "files": seen.files, "read": seen.read.len(), "by": "observer", "looks": looks });
    record.observe("inputs_read", read);
    if passed
        && let Err(error) = provable_observation::reads::keep(
            store.root(),
            &spec.name,
            &pass,
            run,
            &seen,
            provable_observation::reads::OBSERVED,
        )
    {
        record.observe("inputs_read_error", error);
    }
}

/// A check that borrowed a service and did not leave it as it was: its step fails by that,
/// though its command passed. The pass, when there is one, stands: it is true of the commit,
/// and what is wrong is the machine, which the step's cause says and no later run hides.
fn returned(record: &mut StepRecord) {
    let not_returned: Vec<String> = record
        .output
        .get("borrows")
        .and_then(|borrows| borrows["not_returned"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|why| why.as_str().map(str::to_owned))
        .collect();
    if not_returned.is_empty() || !record.state.is_success() {
        return;
    }
    record.state = State::Failed;
    record.cause = Some(Cause {
        code: "service_not_returned".into(),
        summary: format!(
            "{} passed, and a service it borrowed is not as it was: {}",
            record.step,
            not_returned.join("; ")
        ),
        details: json!({ "not_returned": not_returned }),
        see: vec![],
    });
}
