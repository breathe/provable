//! One step of a run: from what it is given to its record. A pass is looked for under its
//! key; when none stands, what it needs is made and held, its command runs, and what the
//! command did is judged and kept. Each thing seen of it is put in its record as soon as it
//! is known, so a step that ends early says what it got to.

use crate::cache::{CacheConfig, evict};
use crate::check::{Given, Member, Phases, Refused, StoreWatch, Within, cause};
use crate::check::{key_inputs, scratch_folder, system_updated};
use crate::confine::Confinement;
use crate::nix::{Nix, Spec};
use crate::passes::Records;
use crate::prepared::{Kept, Prepared, Preparing, realise};
use crate::roots::{self, ExclusiveError, OutputsError, Released, check_root, expire, hold_outputs, mark_used};
use crate::said;
use provable_effect::service::{self, Borrowed, Holder};
use provable_judgement::{
    CameTo, Consumed, Ending, Key, KeyInputs, Manifest, MayKeep, NotTried, Outputs, Pass, Remade, Reuse, Source,
    Stopped, compare, explain, find_pass, judge_ending, judge_trying, pass_name, read_manifest, record_manifest,
    record_pass, record_remade, seen_since,
};
use provable_records::{Name, Store};
use provable_steps::output::RanOn;
use provable_steps::{ActsAs, Cause, Kind, Process, State, StepRecord, timestamp};
use provable_supervise::{Limits, Reason, Supervision};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// A step, and what of its run it is run with.
pub(crate) struct Step<'a> {
    pub nix: &'a dyn Nix,
    pub store: &'a Records,
    pub cache: &'a CacheConfig,
    pub interrupted: &'a AtomicBool,
    /// Whether it runs although it has a pass, to try the pass again.
    pub recheck: bool,
    pub until: Option<Within<'a>>,
    /// The flake, and whether its checks run only under provable's own confinement: asked
    /// of it once, by the first step to need the answer.
    pub confined_only: &'a (String, OnceLock<bool>),
    pub flake: &'a Path,
    /// The folder of roots that holds what its check uses, and the one that holds its outputs.
    pub root: &'a Path,
    pub outputs_root: &'a Path,
    /// Whether it runs although it has a pass, when the pass's outputs are gone.
    pub demanded: bool,
    pub run: &'a str,
    pub run_dir: &'a Path,
    pub system: &'a str,
    pub source: Option<&'a Source>,
    pub provable: &'a str,
    pub position: u32,
    pub spec: &'a Spec,
    pub record_name: &'a Name,
}

/// How a step ended: its state, and why when that is no success. A part of a step that ends
/// it answers with this as its error, and `?` ends the step.
pub(crate) struct Ended {
    pub state: State,
    pub cause: Option<Cause>,
}

impl Ended {
    fn well(state: State) -> Ended {
        Ended { state, cause: None }
    }

    pub fn failed(code: &str, summary: impl Into<String>, details: Value) -> Ended {
        Ended {
            state: State::Failed,
            cause: cause(code, summary, details, vec![]),
        }
    }

    /// And where to look for more of it.
    fn see(mut self, file: String) -> Ended {
        self.cause.iter_mut().for_each(|cause| cause.see.push(file.clone()));
        self
    }

    fn not_started(code: &str, summary: impl Into<String>, details: Value) -> Ended {
        Ended {
            state: State::NotStarted,
            ..Ended::failed(code, summary, details)
        }
    }
}

impl From<Refused> for Ended {
    fn from(refused: Refused) -> Ended {
        Ended::failed(refused.code, refused.summary, refused.details)
    }
}

/// What was found under a step's key when nothing stood for it, so its command runs.
struct Before {
    /// The run that made the pass, and the pass's outputs.
    run: Option<String>,
    outputs: Option<Outputs>,
    /// The pass whose outputs the store no longer has, which are needed.
    remake: Option<(String, Outputs)>,
    /// The newest run under the key, when it failed.
    contradicted: Option<String>,
    /// The version of the system the pass was made on, and this machine's.
    updated: Option<(Option<String>, String)>,
    /// Whether it is a pass that runs again.
    again: bool,
    /// The key's turn: with it held no other step runs what this one is about to.
    _turn: Option<roots::KeyTurn>,
}

/// The services a step holds, and what its record says of each.
type Services = (Vec<Borrowed>, Vec<Value>);

/// What a step that runs is known by.
struct Keyed {
    key: Key,
    inputs: KeyInputs,
    manifest: Manifest,
}

/// What a command that ran came to, for its step to be judged by.
struct Commanded {
    exit_code: Option<i32>,
    signal: Option<i32>,
    supervision: Supervision,
    /// What it left was looked through for marked data.
    marks: crate::marks::Scanned,
}

impl Step<'_> {
    /// Take the step from what it is `given` to its record.
    pub(crate) fn run(&self, given: Given, phases: &mut Phases) -> StepRecord {
        let spec = self.spec;
        let mut record = StepRecord {
            run: self.run.into(),
            position: self.position,
            step: spec.name.clone(),
            attempt: 1,
            // What it declares of the world: the machine itself, a network, or a time after
            // which its answer is due again.
            kind: match spec.host || spec.network || spec.on.every.is_some() {
                true => Kind::Observation,
                false => Kind::Computation,
            },
            acts_as: ActsAs::Nobody,
            state: State::Failed,
            cause: None,
            key: None,
            reused_from: None,
            output: Default::default(),
            processes: vec![],
            trust: vec![],
            started: Some(timestamp(SystemTime::now())),
            ended: None,
        };
        let ended = self.taken(given, &mut record, phases).unwrap_or_else(|ended| ended);
        record.state = ended.state;
        record.cause = ended.cause;
        record.ended = Some(timestamp(SystemTime::now()));
        record
    }

    fn taken(&self, given: Given, record: &mut StepRecord, phases: &mut Phases) -> Result<Ended, Ended> {
        let spec = self.spec;
        if self.is_interrupted() {
            return Err(self.interrupted("", json!({})));
        }
        // A check runs only on outputs its producers made or held in this run.
        let (consumed, member) = given.map_err(|(state, refused)| Ended {
            state,
            ..refused.into()
        })?;
        if let Some(member) = &member {
            let mut named = json!(&member.item);
            named["from"] = json!(member.from);
            named["step"] = json!(member.step);
            record.observe("item", named);
        }
        if !consumed.is_empty() {
            let named: BTreeMap<&String, Value> = consumed
                .iter()
                .map(|(variable, made)| {
                    let mut named = json!(&made.consumed);
                    named["step"] = json!(made.step);
                    (variable, named)
                })
                .collect();
            record.observe("consumes", json!(named));
        }
        let consumed: BTreeMap<String, Consumed> = consumed
            .into_iter()
            .map(|(variable, made)| (variable, made.consumed))
            .collect();
        record.observe("roots", self.roots());
        if let Some(source) = self.source {
            record.observe("source", json!(source));
        }
        let item = member.as_ref().map(|member| member.item.clone());
        let inputs = key_inputs(spec, self.system, consumed.clone(), item);
        if !inputs.selected.is_empty() {
            record.observe("selected", json!(inputs.selected));
        }
        let asked = Instant::now();
        let key = inputs.key(self.nix.store()).map_err(|error| {
            let summary = format!("{} cannot be keyed: {error}", spec.name);
            Ended::failed("unkeyable_check", summary, json!({}))
        })?;
        record.key = Some(key.to_string());
        let Some(before) = self.look(&key, asked, record, phases)? else {
            return Ok(Ended::well(State::Reused));
        };

        // The check will run. Its inputs are built first, since they may be a derivation's
        // output; their manifest is what explain compares now and what the pass will record.
        // What the store gains from here on is observed, phase by phase (`output.store`).
        let mut gained = StoreWatch::start(self.nix);
        let realised = realise(self.nix, spec, phases);
        gained.mark(self.nix, "realise", record);
        realised.map_err(|refused| self.not_begun(refused))?;
        let manifest = phases
            .time("manifest", || Manifest::of(Path::new(&spec.inputs)))
            .map_err(|error| {
                let summary = format!("the inputs of {} cannot be read: {error}", spec.name);
                Ended::failed("inputs_unreadable", summary, json!({ "inputs": spec.inputs }))
            })?;
        let keyed = Keyed { key, inputs, manifest };
        let reuse = self.why(&keyed, &before, phases)?;
        observe_reuse(record, &reuse);
        // A key moved only by files the pass it is compared with never read: the step is
        // predicted to end as that pass did, said before it runs (`reads`).
        if let Some(predicted) = crate::reads::predicted(self.store.root(), &spec.name, &reuse) {
            record.observe("predicted", json!(predicted));
        }
        self.all_there(&consumed)?;
        if let Some(shell) = &spec.shell {
            record.observe("shell", shell.path.clone());
        }
        let ready = self.ready(&consumed, member.as_ref(), record, phases);
        // Its shell and copies are made by now, or what could be of them: what that fetched
        // or built.
        gained.mark(self.nix, "prepare", record);
        let (mut prepared, borrowed) = ready?;
        let commanded = self.command(&keyed, &mut prepared, borrowed, &mut gained, record, phases)?;
        self.judge(keyed, &before, &prepared, commanded, record, phases)
    }

    fn is_interrupted(&self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }

    /// The step did not start, since its run was interrupted, `at` something it waited for.
    fn interrupted(&self, at: &str, details: Value) -> Ended {
        let summary = format!("{} did not start: the run was interrupted{at}", self.spec.name);
        Ended::not_started("interrupted", summary, details)
    }

    /// How the step ends when `refused` kept its command from starting. In a run that was
    /// interrupted that says nothing of the commit, since what stopped the run stops what it
    /// was building too: the step did not start, and what was refused is kept as
    /// `details.stopped`.
    fn not_begun(&self, refused: Refused) -> Ended {
        if !self.is_interrupted() {
            return refused.into();
        }
        let Refused { code, summary, details } = refused;
        let stopped = json!({ "stopped": { "code": code, "summary": summary, "details": details } });
        self.interrupted(" while what it needs was made", stopped)
    }

    /// Say that the step waits for whoever holds what it needs, among its events.
    fn waits(&self, on: &str, more: Value, holder: Option<&Holder>) {
        let mut event = json!({ "kind": "wait", "check": self.spec.name, "for": on, "holder": holder });
        for (name, value) in more.as_object().into_iter().flatten() {
            event[name] = value.clone();
        }
        let _ = crate::events::say(self.run_dir, &self.spec.name, event);
    }

    /// Whom a wait is for: this step, as it says itself to whoever waits for it.
    fn purpose(&self) -> String {
        format!("check {} in run {}", self.spec.name, self.run)
    }

    /// The check's root folder is used now, reused or not, so what it holds outlives it by
    /// its time to live; roots unused for theirs are let go.
    fn roots(&self) -> Value {
        let mut held = json!({ "root": self.root.display().to_string() });
        if let Err(error) = mark_used(self.root) {
            held["error"] = error.to_string().into();
        }
        // And the one that holds what its variables name, a member's its own.
        if !self.spec.env.is_empty()
            && let Err(error) = mark_used(&check_root(&self.cache.root, self.flake, &self.spec.name))
        {
            held["error"] = error.to_string().into();
        }
        match expire(self.nix, &self.cache.root, SystemTime::now()) {
            Ok(expired) if expired.is_empty() => {}
            Ok(expired) => held["expired"] = json!(expired),
            Err(error) => held["expire_error"] = error.to_string().into(),
        }
        held
    }

    /// Look for a pass that stands for the step: none when one does, which its record then
    /// says; otherwise what was found, for the step to run on. When none stands the key's
    /// turn is taken and it is looked for again: another run may have made one since, or
    /// while this one waited for it to.
    fn look(
        &self,
        key: &Key,
        asked: Instant,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Option<Before>, Ended> {
        let (spec, store) = (self.spec, self.store);
        let mut asked = Some(asked);
        let mut turn: Option<roots::KeyTurn> = None;
        loop {
            let found = find_pass(store, key).map_err(|error| {
                let summary = format!("the pass stored under {key} cannot be read: {error}");
                Ended::failed("passes_unreadable", summary, json!({}))
            })?;
            if let Some(asked) = asked.take() {
                phases.since("key", asked);
            }
            // The newest run under the key decides: a pass whose latest run failed is not
            // taken, and one that has passed since is.
            let contradicted = found
                .as_ref()
                .and_then(|_| seen_since(store, &key.to_string()).newest_failed);
            // Behind another run a check runs again because it is asked to, and for nothing else.
            let updated = found
                .as_ref()
                .filter(|_| self.until.is_none())
                .and_then(|found| system_updated(self.nix, store, spec, found));
            // A check that runs every time reads what its key does not hold, so its pass is
            // never taken for it here; the gate, which runs nothing, still reads it.
            let again =
                !spec.always && found.is_some() && (self.recheck || contradicted.is_some() || updated.is_some());
            if let Some(within) = self.until {
                self.in_time(within, found.as_ref())?;
            }
            let mut before = Before {
                run: found.as_ref().map(|found| found.run.clone()),
                outputs: found.as_ref().and_then(|found| found.outputs.clone()),
                remake: None,
                contradicted,
                updated,
                again,
                _turn: None,
            };
            if let Some(found) = found.filter(|_| !spec.always && !again) {
                before.remake = self.stands(found, key, record, phases)?;
                if before.remake.is_none() {
                    return Ok(None);
                }
            }
            // One that runs whatever passes there are has none to wait for.
            if turn.is_some() || spec.always || self.recheck {
                before._turn = turn;
                return Ok(Some(before));
            }
            let mut waiting = |holder: Option<&Holder>| {
                let who = holder.map_or("another run".to_owned(), |holder| {
                    format!("{} (process {})", holder.purpose, holder.pid)
                });
                eprintln!(
                    "provable: {} waits for {who}, which runs the same check of the same inputs",
                    spec.name
                );
                self.waits("pass", json!({}), holder);
            };
            // One turn for the machine: what another checkout's run is about to pass is found here.
            let asked = Instant::now();
            let root = &self.cache.root;
            match roots::key_turn(root, &key.to_string(), &self.purpose(), &mut waiting, self.interrupted) {
                Ok(Some(taken)) => {
                    if let Some(waited) = taken.waited {
                        phases.since("turn", asked);
                        let waited = json!({ "waited_seconds": waited, "waited_for": taken.holder });
                        record.observe("turn", waited);
                    }
                    turn = Some(taken);
                }
                Ok(None) => {
                    let at = " while it waited for another run of the same check";
                    return Err(self.interrupted(at, json!({})));
                }
                // Where the turn cannot be taken the check runs as it would, and says that
                // another run may be doing the same.
                Err(error) => {
                    record.observe("turn", json!({ "untaken": error.to_string() }));
                    return Ok(Some(before));
                }
            }
        }
    }

    /// Behind another run nothing runs for the first time, and nothing starts late: what such
    /// a run is for is trying passes, in the time it was given.
    fn in_time(&self, within: Within, found: Option<&Pass>) -> Result<(), Ended> {
        let left = (within.left)();
        let expected = found.and_then(|found| took(self.store, &found.step_record));
        let judged = judge_trying(found.is_some(), self.recheck, left, expected, within.overrun);
        let (why, details) = match judged {
            Ok(()) => return Ok(()),
            Err(NotTried::NoPass) => ("has no pass to try again".to_owned(), json!({})),
            Err(NotTried::TimeUsed) => (
                "was not tried again: the time given to rechecks was used".to_owned(),
                json!({}),
            ),
            Err(NotTried::TooLong { expected }) => (
                format!("was not tried again yet: it took {expected:.0}s when it passed, and {left:.0}s were left"),
                json!({ "expected_seconds": expected }),
            ),
        };
        let summary = format!("{} {why}", self.spec.name);
        Err(Ended::not_started("not_rechecked", summary, details))
    }

    /// Take the pass `found` for the step, and say so in its record; or, when the store no
    /// longer has the pass's outputs and they are needed, the pass and what it made.
    fn stands(
        &self,
        found: Pass,
        key: &Key,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Option<(String, Outputs)>, Ended> {
        let (spec, root) = (self.spec, self.outputs_root);
        let pass = pass_name(key).to_string();
        // A pass's outputs are held when the store has them, since they are what the check
        // would have made.
        if let Some(outputs) = found.outputs {
            match phases.time("outputs", || hold_outputs(self.nix, root, &outputs.path)) {
                Ok(released) => record.observe("outputs", outputs_held(&outputs, root, released)),
                Err(OutputsError::Gone) if self.demanded => return Ok(Some((pass, outputs))),
                // Gone and not needed: the pass stands, and names what it made. A check that
                // consumes them is keyed by that name, and its own pass needs no bytes.
                Err(OutputsError::Gone) => {
                    let named = json!({ "path": outputs.path, "manifest": outputs.manifest, "held": false });
                    record.observe("outputs", named);
                }
                Err(OutputsError::Unrooted(error)) => {
                    return Err(outputs_unrooted(&spec.name, &outputs.path, root, error).into());
                }
            }
        }
        // That nothing will run here, and where its evidence is, said as an event: a reader
        // of this step is told at once, and is not left to take a step that ended with
        // nothing in it for one that ran and said nothing.
        let mut reused = json!({ "kind": "reused", "check": spec.name, "pass": pass, "run": found.run });
        // Its run is recorded where it was made.
        if let Some(state) = crate::passes::found_in(self.store, &key.to_string()) {
            reused["found_in"] = state.clone().into();
            record.observe("found_in", state);
        }
        if let Err(error) = crate::events::say(self.run_dir, &spec.name, reused) {
            record.observe("event_error", error.to_string());
        }
        let hit = Reuse::Hit {
            pass: pass.clone(),
            run: found.run,
        };
        observe_reuse(record, &hit);
        record.reused_from = Some(pass);
        Ok(None)
    }

    /// Why the step runs, from what was found under its key.
    fn why(&self, keyed: &Keyed, before: &Before, phases: &mut Phases) -> Result<Reuse, Ended> {
        // Nothing the key binds changed, so there is nothing to compare.
        if let Some((pass, outputs)) = &before.remake {
            return Ok(Reuse::OutputsGone {
                pass: pass.clone(),
                outputs: outputs.path.clone(),
            });
        }
        if self.spec.always {
            return Ok(Reuse::Always);
        }
        if !before.again {
            let explained = phases.time("explain", || explain(self.store, &keyed.inputs, &keyed.manifest));
            return explained.map_err(|error| {
                let summary = format!("the stored passes of {} cannot be read: {error}", self.spec.name);
                Ended::failed("passes_unreadable", summary, json!({}))
            });
        }
        let pass = pass_name(&keyed.key).to_string();
        let run = before.run.clone().unwrap_or_default();
        Ok(match (before.contradicted.clone(), before.updated.clone()) {
            (Some(by), _) => Reuse::Contradicted { pass, run, by },
            (None, Some((was, now))) => Reuse::SystemUpdated { pass, run, was, now },
            (None, None) => Reuse::Recheck { pass, run },
        })
    }

    /// What it reads must be there: a producer whose pass stood without its outputs was not
    /// expected to be needed.
    fn all_there(&self, consumed: &BTreeMap<String, Consumed>) -> Result<(), Ended> {
        let Some((variable, gone)) = consumed
            .iter()
            .find(|(_, consumed)| fs::symlink_metadata(&consumed.path).is_err())
        else {
            return Ok(());
        };
        let summary = format!(
            "{}: {variable}, the outputs of {}, is no longer in the store; run `provable prove {}` to make them",
            self.spec.name, gone.check, gone.check
        );
        let details = json!({ "variable": variable, "check": gone.check, "outputs": gone.path });
        // Behind another run nothing is made for a pass to be tried again.
        Err(match self.until {
            Some(_) => Ended::not_started("not_rechecked", summary, details),
            None => Ended::failed("consumed_gone", summary, details),
        })
    }

    /// All its command needs, made and held: what it runs in, the machine and the locks it
    /// names, and the services it borrows.
    fn ready(
        &self,
        consumed: &BTreeMap<String, Consumed>,
        member: Option<&Member>,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<(Prepared, Services), Ended> {
        let mut prepared = self.prepared(consumed, member, record, phases)?;
        self.hold_machine(&mut prepared, record, phases)?;
        self.hold_locks(&mut prepared, record, phases)?;
        let borrowed = self.borrow(phases)?;
        Ok((prepared, borrowed))
    }

    /// What its command runs in, and what of the machine that lets it reach.
    fn prepared(
        &self,
        consumed: &BTreeMap<String, Consumed>,
        member: Option<&Member>,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Prepared, Ended> {
        let spec = self.spec;
        // Scratch space outside any source tree, so nothing the check runs finds the user's
        // repository by walking up from it. Kept when the check fails, removed when it passes.
        let scratch = scratch_folder(self.run, &spec.name);
        let preparing = Preparing {
            nix: self.nix,
            spec,
            consumed,
            member,
            scratch: &scratch,
            cache: self.cache,
            flake: self.flake,
            root: self.root,
        };
        let prepared = preparing
            .prepare(&spec.command, phases)
            .map_err(|refused| self.not_begun(refused))?;
        // What a host check was given of the machine: evidence, since the key holds only that
        // it is a host check.
        if spec.host {
            let given = json!({ "home": prepared.environment.get("HOME"), "path": prepared.environment.get("PATH") });
            record.observe("host", given);
        }
        // What kept the command to its own folders: provable, the sandbox provable runs in, or
        // on a system without confinement, nothing.
        let confinement = &prepared.confinement;
        if let Some(by) = confinement.by() {
            record.observe("confined", by);
        }
        self.may_confine(confinement)?;
        // And its network: cut, declared by the check, or open because nothing here cuts it.
        if let Some(network) = confinement.network(spec.network) {
            record.observe("network", network);
        }
        // And the graphics processors it was given, for a check that declares it uses one:
        // which one a pass was made on is in no key, so the pass says.
        if spec.gpu && !spec.host {
            let given = json!({
                "devices": crate::confine::gpus(Path::new(crate::confine::RENDER_NODES)),
                // Where its shaders are kept between runs, where it has a cache of its own.
                "shader_cache": crate::confine::shader_cache(self.root)
                    .map(|(_, folder)| folder)
                    .filter(|folder| folder.join(crate::confine::SHADER_CACHES[0]).is_dir()),
            });
            record.observe("gpu", given);
        }
        // And what it could read of the home folder of whoever runs provable: nothing but its
        // own folders, or everything because nothing here hid it.
        if let Some(reads) = confinement.reads() {
            record.observe("reads", reads);
        }
        Ok(prepared)
    }

    /// A flake may say its checks run only under provable's own confinement. Where provable
    /// cannot give it (inside a sandbox that forbids another, or built without the means),
    /// such a check does not run: a pass made there would say less than every other pass of
    /// the check, under the same key, and could not be made again. Asked of the flake only
    /// here, where the answer matters.
    fn may_confine(&self, confinement: &Confinement) -> Result<(), Ended> {
        let Some(by @ ("inherited" | "none")) = confinement.by() else {
            return Ok(());
        };
        let (flake, required) = self.confined_only;
        let homes = || self.nix.homes(flake);
        if !*required.get_or_init(|| homes().is_ok_and(|declared| declared.require_confined)) {
            return Ok(());
        }
        let here = match confinement {
            Confinement::Inherited { why } => {
                format!("provable runs inside a sandbox that does not let it apply its own ({why})")
            }
            _ => "this provable was built without the means to confine a check".to_owned(),
        };
        let summary = format!(
            "{} did not run: this flake's checks run only under provable's own confinement \
             (provable.requireConfined), and {here}; run provable prove outside that sandbox",
            self.spec.name
        );
        Err(Ended::failed("not_confined", summary, json!({ "confined": by })))
    }

    /// Who holds the machine or a lock while the step runs, as one that waits is told it.
    fn holder(&self) -> String {
        let (run, name) = (self.run, &self.spec.name);
        format!("run {run}, check {name}, in {}", roots::named(self.flake))
    }

    /// The machine, held shared by every step whose command runs, and alone by an exclusive
    /// one, from here to the end of the step: an exclusive check's command runs with no other
    /// step's of provable's on this machine. What it waited for is said, and an exclusive one
    /// says so.
    fn hold_machine(&self, prepared: &mut Prepared, record: &mut StepRecord, phases: &mut Phases) -> Result<(), Ended> {
        let spec = self.spec;
        let asked = Instant::now();
        let root = &self.cache.root;
        match roots::machine(root, spec.alone, &self.holder(), Some(self.interrupted)) {
            Ok(machine) => {
                if machine.exclusive || machine.waited.is_some() {
                    // A phase where it counts: an exclusive check's, or one that waited for one.
                    phases.since("machine", asked);
                    let held = json!({
                        "exclusive": machine.exclusive,
                        "waited_seconds": machine.waited,
                        "waited_for": machine.waited_for,
                    });
                    record.observe("machine", held);
                }
                prepared.machine = Some(machine);
                Ok(())
            }
            Err(ExclusiveError::Interrupted(_)) => {
                Err(self.interrupted(" while it waited for the machine", json!({ "machine": spec.alone })))
            }
            // Where the cache folder cannot hold the lock, a step that need not be alone runs as
            // it would and says the machine was not held; an exclusive one cannot, and fails.
            Err(ExclusiveError::Io(_, error)) if !spec.alone => {
                record.observe("machine", json!({ "unheld": error.to_string() }));
                Ok(())
            }
            Err(ExclusiveError::Name(_) | ExclusiveError::Io(..)) => {
                let summary = format!(
                    "{}: the machine's lock under {} could not be taken, so it cannot have the machine to itself",
                    spec.name,
                    root.display()
                );
                let details = json!({ "exclusive": spec.alone });
                Err(Ended::failed("machine_lock_failed", summary, details))
            }
        }
    }

    /// The machine-wide locks it names, held from here to the end of the step. Waiting for
    /// one is no part of the command's time, so none of its timeout.
    fn hold_locks(&self, prepared: &mut Prepared, record: &mut StepRecord, phases: &mut Phases) -> Result<(), Ended> {
        let (spec, root) = (self.spec, &self.cache.root);
        if spec.exclusive.is_empty() {
            return Ok(());
        }
        let held = phases.time("exclusive", || {
            roots::exclusive(root, &spec.exclusive, &self.holder(), Some(self.interrupted))
        });
        prepared.exclusive = held.map_err(|error| match error {
            ExclusiveError::Interrupted(name) => {
                let at = format!(" while it waited for the lock {name:?}");
                self.interrupted(&at, json!({ "exclusive": name }))
            }
            ExclusiveError::Name(name) => {
                let summary = format!(
                    "{}: {name:?} cannot name a lock; a name is ASCII letters, digits, '.', '_' and '-', not starting with '.'",
                    spec.name
                );
                Ended::failed("exclusive_refused", summary, json!({ "exclusive": spec.exclusive }))
            }
            ExclusiveError::Io(name, error) => {
                let summary = format!(
                    "{}: the lock {name:?} under {} could not be taken: {error}",
                    spec.name,
                    root.display()
                );
                Ended::failed("exclusive_failed", summary, json!({ "exclusive": name }))
            }
        })?;
        let taken: Vec<Value> = prepared
            .exclusive
            .iter()
            .map(|lock| json!({ "name": lock.name, "waited_seconds": lock.waited, "holder": lock.holder }))
            .collect();
        record.observe("exclusive", json!(taken));
        Ok(())
    }

    /// The services of the machine it holds while its command runs, and what is said of
    /// them: each is taken in its turn, asked its health, and stopped when the check wants
    /// it stopped. What is wrong with one before the command is the machine's, not the
    /// commit's: the check does not start, and says so.
    fn borrow(&self, phases: &mut Phases) -> Result<Services, Ended> {
        let spec = self.spec;
        // Each is read before any is taken: a service is not stopped for a check that is
        // then refused.
        let mut wanted = vec![];
        for (name, mode) in &spec.borrows {
            let how = match mode.as_str() {
                "stopped" => service::Mode::Stopped,
                "running" => service::Mode::Running,
                other => {
                    let summary = format!(
                        "{}: borrows.{name} is {other:?}; a service is borrowed \"stopped\" or \"running\"",
                        spec.name
                    );
                    let details = json!({ "borrows": spec.borrows });
                    return Err(Ended::failed("borrows_refused", summary, details));
                }
            };
            wanted.push((name, mode, how));
        }
        let (mut borrowed, mut held) = (Vec::<Borrowed>::new(), vec![]);
        for (name, mode, how) in wanted {
            // A wait for the service's turn is said among the step's events while it lasts,
            // with who holds it, before the command starts (time to explain, case 29).
            let mut waiting = |holder: Option<&Holder>| self.waits("service", json!({ "service": name }), holder);
            match phases.time("borrow", || service::borrow(name, how, &self.purpose(), &mut waiting)) {
                Ok(service) => {
                    held.push(json!({ "service": name, "mode": mode, "here": service.here() }));
                    borrowed.push(service);
                }
                Err(why) => {
                    // What was taken before it is given back.
                    for earlier in borrowed.drain(..).rev() {
                        let _ = earlier.give_back();
                    }
                    let summary = format!("{} did not start: {why}", spec.name);
                    let details = json!({ "service": name });
                    return Err(Ended::not_started("service_not_ready", summary, details));
                }
            }
        }
        Ok((borrowed, held))
    }

    /// Run the command, and see what it did: what it read, wrote, used and left.
    fn command(
        &self,
        keyed: &Keyed,
        prepared: &mut Prepared,
        (borrowed, held): Services,
        gained: &mut StoreWatch,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Commanded, Ended> {
        let spec = self.spec;
        let log_path = self.run_dir.join(self.log());
        let limits = Limits {
            timeout: spec.timeout.map(Duration::from_secs),
            ..Limits::default()
        };
        // Which of its inputs the command reads is watched from here, and asked the moment it
        // has ended, before anything of provable's reads the folder (`reads`).
        // Not of a check that keeps a cache between runs: a command that finds its work done
        // there (a build that is up to date) reads less than it depends on, so what it read
        // says nothing of what it needs.
        let watching = phases.time("watch", || match spec.cache.is_empty() {
            true => crate::reads::Watch::begin(&prepared.directory, &keyed.manifest),
            false => Err(crate::reads::KEEPS_A_CACHE.to_owned()),
        });
        let (process, supervised, quiet, wrote) = phases.time("command", || {
            launch(spec, prepared, &log_path, limits, self.interrupted)
        });
        match watching.map(crate::reads::Watch::end) {
            Ok(seen) => {
                let read = json!({ "files": seen.files, "read": seen.read.len() });
                record.observe("inputs_read", read);
                // Kept for the next run of the check to predict from, when the command ended
                // well: only a pass is compared with.
                if process.exit_code == Some(0) {
                    let pass = pass_name(&keyed.key).to_string();
                    let (root, basis) = (self.store.root(), crate::reads::BASIS);
                    if let Err(error) = crate::reads::keep(root, &spec.name, &pass, self.run, &seen, basis) {
                        record.observe("inputs_read_error", error);
                    }
                }
            }
            Err(why) => record.observe("inputs_read", json!({ "unobserved": why })),
        }
        gained.mark(self.nix, "command", record);
        // What a check predicted to write nothing to its standard error wrote there.
        if let Some(wrote) = wrote {
            record.observe("stderr", json!(wrote));
        }
        // The longest the command went without adding to its log: what a later run's silence
        // is compared with (docs/design.md, Sampling a run, the wake policy).
        if let Some(quiet) = quiet {
            record.observe("quiet_seconds", quiet);
        }
        // What the command left is looked through for marked data (src/marks.rs): strings
        // planted where nothing a flake declares should consume them. The record says what was
        // scanned and what was in it, whatever became of the command; nothing is refused for it.
        let marks = phases.time("marks", || {
            let events = crate::events::file(self.run_dir, &spec.name);
            let mut scanned = crate::marks::scan(&[("log", log_path.as_path()), ("events", &events)]);
            // And what it left in its outputs folder, for a check that declares one: a marker
            // there is in what the check made, and goes wherever that does.
            if let Some(outputs) = prepared.outputs.as_deref().filter(|outputs| outputs.is_dir()) {
                crate::marks::scan_folder(&mut scanned, "outputs", outputs);
            }
            scanned
        });
        record.observe("marks", json!(&marks));
        // Given back whatever became of the command, in the reverse of the order taken: started
        // again when it was stopped, and asked its health. A service that is not as it was is
        // said in the step, which the run then fails by (see `check::returned`).
        if !held.is_empty() {
            let not_returned: Vec<String> = phases.time("return", || {
                let latest_first = borrowed.into_iter().rev();
                latest_first.filter_map(|service| service.give_back().err()).collect()
            });
            let borrows = json!({ "held": held, "not_returned": not_returned });
            record.observe("borrows", borrows);
        }
        if let Some(kept) = prepared.kept.take() {
            record.observe("cache", self.slot_used(&kept, phases));
        }
        let (exit_code, signal) = (process.exit_code, process.signal);
        record.processes.push(process);
        let supervision = supervised.map_err(|error| {
            let summary = format!("{} could not be started: {error}", spec.name);
            Ended::failed("launch_failed", summary, json!({}))
        })?;
        record.observe("supervision", json!(&supervision));
        // What its processes used of the machine (docs/design.md, What a step used).
        record.observe("usage", crate::usage::recorded(supervision.usage.as_ref()));
        let ran_on = RanOn {
            system: self.system.to_owned(),
            version: self.nix.system_version(),
            processor: provable_supervise::processor(),
        };
        record.observe("ran_on", json!(ran_on));
        // What it said it found, whatever comes of the step: a measurement that failed or
        // could not observe now says why in its numbers as much as one that passed.
        if spec.summary.is_some() {
            match summary_of(&prepared.scratch.join(SUMMARY_FILE)) {
                Some(Ok(line)) => record.observe("summary", line),
                Some(Err(withheld)) => record.observe("summary_withheld", withheld),
                None => {}
            }
        }
        Ok(Commanded {
            exit_code,
            signal,
            supervision,
            marks,
        })
    }

    /// The step's log, in its run's folder.
    fn log(&self) -> String {
        format!("logs/{}.log", self.spec.name)
    }

    /// The slot a check kept its folders in, measured, and what others' were let go for it.
    fn slot_used(&self, kept: &Kept, phases: &mut Phases) -> Value {
        let mut used = json!({
            "slot": kept.slot.dir.display().to_string(),
            "synced": kept.synced,
            "budget": self.cache.budget(),
            "slot_limit": self.cache.slot_limit,
        });
        if let Some(bytes) = kept.slot.reset {
            used["reset"] = json!({ "bytes": bytes, "why": "the slot held more than its limit" });
        }
        match phases.time("measure", || kept.slot.measure()) {
            Ok(bytes) => used["bytes"] = bytes.into(),
            Err(error) => used["measure_error"] = error.to_string().into(),
        }
        match phases.time("evict", || {
            evict(self.cache, &kept.slot.dir, roots::outputs_bytes(&self.cache.root))
        }) {
            Ok(evicted) if evicted.is_empty() => {}
            Ok(evicted) => used["evicted"] = json!(evicted),
            Err(error) => used["evict_error"] = error.to_string().into(),
        }
        used
    }

    /// How the step ends, by what its command came to.
    fn judge(
        &self,
        keyed: Keyed,
        before: &Before,
        prepared: &Prepared,
        commanded: Commanded,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<Ended, Ended> {
        let (spec, log) = (self.spec, self.log());
        let log_path = self.run_dir.join(&log);
        let Commanded {
            exit_code,
            signal,
            supervision,
            marks,
        } = commanded;
        let ending = Ending {
            exit_code,
            gone: supervision.gone,
            stopped: match supervision.reason {
                Reason::Exited => None,
                Reason::TimedOut => Some(Stopped::TimedOut),
                Reason::Interrupted => Some(Stopped::Interrupted),
            },
        };
        let came = match judge_ending(ending, spec.not_now) {
            CameTo::NotNow(code) => {
                let summary = format!(
                    "{} could not observe now (exit code {code}, its `notNow`); it is due again at the next look; see {log}",
                    spec.name
                );
                let details = json!({ "exit_code": code, "log_tail": said::tail(&log_path, 20) });
                let _ = fs::remove_dir_all(&prepared.scratch);
                return Err(Ended::not_started("not_now", summary, details).see(log));
            }
            CameTo::Passed(may) => {
                self.keep((may, marks), keyed, before, prepared, record, phases)?;
                return Ok(Ended::well(State::Succeeded));
            }
            came => came,
        };
        // What the command said of its tests before it ended or was stopped: which failed,
        // and which had started and never finished.
        let tests = said::tests(self.run_dir, &spec.name);
        let and_tests = tests.as_ref().map(|(_, said)| format!("; {said}")).unwrap_or_default();
        let mut details = json!({
            "log_tail": said::tail(&log_path, 20),
            "scratch": prepared.scratch.display().to_string(),
        });
        if let Some((tests, _)) = tests {
            details["tests"] = tests;
        }
        let mut stopped = |state: State, code: &str, why: String| {
            details["group"] = json!(supervision.group);
            details["signals"] = json!(supervision.signals);
            details["timeout"] = json!(spec.timeout);
            let summary = format!("{} {why}{and_tests}; see {log}", spec.name);
            let ended = Ended::failed(code, summary, details.take()).see(log.clone());
            Err(Ended { state, ..ended })
        };
        match came {
            CameTo::LeftRunning => {
                let group = supervision.group;
                let why = format!("left processes in group {group} that could not be stopped");
                return stopped(State::Uncertain, "not_stopped", why);
            }
            CameTo::Stopped(Stopped::TimedOut) => {
                let why = format!("ran past its timeout of {}s and was stopped", spec.timeout.unwrap_or(0));
                return stopped(State::Failed, "timed_out", why);
            }
            CameTo::Stopped(Stopped::Interrupted) => {
                return stopped(State::Failed, "interrupted", "was interrupted".into());
            }
            _ => {}
        }
        details["exit_code"] = json!(exit_code);
        details["signal"] = json!(signal);
        let ended = match (exit_code, signal) {
            (Some(code), _) => format!("exit code {code}"),
            (None, Some(signal)) => format!("signal {signal}"),
            _ => "an unknown status".into(),
        };
        // What provable hid from it, when its log says it reached for that, is said in the
        // summary.
        let (home, own) = (prepared.home.as_deref(), &prepared.own);
        let summary = match said::hidden(&log_path, &prepared.confinement, spec.network, home, own) {
            Some(hidden) => {
                details[hidden.detail] = json!(hidden.lines);
                format!(
                    "{} ended with {ended}, and its log says {}: {}; see {log}",
                    spec.name, hidden.why, hidden.lines[0]
                )
            }
            None => format!("{} ended with {ended}{and_tests}; see {log}", spec.name),
        };
        Err(Ended::failed("check_failed", summary, details).see(log))
    }

    /// The command passed: what it generated is held to what is committed, what it made goes
    /// to the store, and its pass is recorded.
    fn keep(
        &self,
        (_, marks): (MayKeep, crate::marks::Scanned),
        keyed: Keyed,
        before: &Before,
        prepared: &Prepared,
        record: &mut StepRecord,
        phases: &mut Phases,
    ) -> Result<(), Ended> {
        let (spec, store) = (self.spec, self.store);
        let with_scratch = |mut refused: Refused| -> Ended {
            refused.details["scratch"] = prepared.scratch.display().to_string().into();
            refused.into()
        };
        // What it generated must be what is committed: the files at the same places in its
        // inputs, which the key holds.
        if let Some(folder) = &prepared.generated {
            let files = generated(&spec.name, folder, Path::new(&spec.inputs), &keyed.manifest);
            let files = files.map_err(with_scratch)?;
            record.observe("generated", json!({ "files": files }));
        }
        // What the command left in its outputs folder goes to the store, held, before the
        // scratch folder that holds it is removed and before the pass that names it.
        let mut outputs = None;
        if let Some(folder) = &prepared.outputs {
            // A run that only tries a pass again leaves the pass's outputs as they are.
            let keep = before.outputs.as_ref().filter(|_| before.again);
            let root = self.outputs_root;
            let (made, released, set_aside) = phases
                .time("outputs", || {
                    store_outputs(self.nix, store, &spec.name, folder, root, keep)
                })
                .map_err(with_scratch)?;
            let mut held = outputs_held(&made, root, released);
            let beside = self.beside_the_pass(&keyed.key, before, &made, set_aside, &mut held);
            // Stored and held by now, whatever could be written of them.
            record.observe("outputs", held);
            beside?;
            outputs = Some(made);
        }
        // Scratch only; what is worth keeping is in the log, the record and the store.
        let _ = fs::remove_dir_all(&prepared.scratch);
        let events = fs::read_to_string(crate::events::file(self.run_dir, &spec.name));
        let Keyed { key, inputs, manifest } = keyed;
        // The manifest is stored before the pass that names it, so a pass never names a
        // manifest that is not there.
        let stored = record_manifest(store, &manifest).and_then(|inputs_manifest| {
            let pass = Pass {
                key,
                key_inputs: inputs,
                run: self.run.into(),
                step_record: self.record_name.to_string(),
                at: timestamp(SystemTime::now()),
                inputs_manifest: inputs_manifest.to_string(),
                outputs,
                source: self.source.cloned(),
                provable: self.provable.into(),
                confined: prepared.confinement.by().map(str::to_owned),
                network: prepared.confinement.network(spec.network).map(str::to_owned),
                marks: Some(marks),
                tests: Some(
                    events
                        .map(|events| crate::events::outcomes(&events))
                        .unwrap_or_default(),
                ),
                system_version: self.nix.system_version(),
            };
            record_pass(store, &pass)
        });
        stored.map(drop).map_err(|error| {
            let summary = format!("{} passed but its pass was not stored: {error}", spec.name);
            Ended::failed("pass_not_stored", summary, json!({}))
        })
    }

    /// What is `held` of the outputs `made`, beside what the pass under the key names: where
    /// they differ, what the pass's are from now on, and what was let go to make room.
    fn beside_the_pass(
        &self,
        key: &Key,
        before: &Before,
        made: &Outputs,
        set_aside: Option<Outputs>,
        held: &mut Value,
    ) -> Result<(), Ended> {
        let (store, cache) = (self.store, self.cache);
        match (&set_aside, &before.outputs) {
            // Made again and not the same: the pass's are kept, and the record says what the
            // run made instead.
            (Some(instead), _) => {
                held["made_again"] = differs(store, &pass_name(key).to_string(), made, instead);
            }
            // Made under a key whose pass names others, which are gone or which this check
            // replaces every run: what the pass's outputs are from now on is recorded, since
            // the pass itself is not rewritten.
            (None, Some(earlier)) if earlier.path != made.path => {
                let remade = Remade {
                    key: key.clone(),
                    run: self.run.into(),
                    at: timestamp(SystemTime::now()),
                    outputs: made.clone(),
                };
                let name = record_remade(store, &remade).map_err(|error| {
                    let summary = format!(
                        "{} passed but its outputs, which are not the ones its pass names, could not be recorded: {error}",
                        self.spec.name
                    );
                    Ended::failed("pass_not_stored", summary, json!({}))
                })?;
                held["remade"] = json!({ "record": name.to_string(), "earlier": earlier.path });
            }
            _ => {}
        }
        // Outputs count toward the cache budget with the slots, and go first: other checks'
        // least recently used, never these.
        let over = (crate::cache::held(cache) + roots::outputs_bytes(&cache.root)).saturating_sub(cache.budget());
        match roots::evict_outputs(self.nix, &cache.root, self.outputs_root, over) {
            Ok(evicted) if evicted.is_empty() => {}
            Ok(evicted) => held["evicted"] = json!(evicted),
            Err(error) => held["evict_error"] = error.to_string().into(),
        }
        // The pass under this key is kept as it is, so the record says when the outputs made
        // now are not the ones it names.
        if let Some((pass, earlier)) = &before.remake
            && earlier.path != made.path
        {
            held["differs_from_pass"] = differs(store, pass, earlier, made);
        }
        Ok(())
    }
}

fn observe_reuse(record: &mut StepRecord, reuse: &Reuse) {
    record.observe("reuse", json!(reuse));
    record.observe("reuse_summary", reuse.summary());
}

/// How long the step that made a pass took, from its record's phases; none when the record
/// is not here (a pass another machine shared).
fn took(store: &dyn Store, step_record: &str) -> Option<f64> {
    let bytes = store.read(&Name::new(step_record).ok()?).ok()??;
    let record: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let phases = record["output"]["phases"].as_array()?;
    Some(phases.iter().filter_map(|phase| phase["seconds"].as_f64()).sum())
}

/// The file in a step's scratch folder that its `summary` variable names.
pub(crate) const SUMMARY_FILE: &str = "summary.txt";
/// The file of the tests a run asked for, in the step's scratch folder (`selectTests`).
pub(crate) const SELECTED_FILE: &str = "selected_tests.txt";
/// The most of a summary that is kept, in bytes.
pub const SUMMARY_BYTES: usize = 200;

/// The first line of the summary file at `file`, without control characters and cut to
/// [`SUMMARY_BYTES`] at a character's end; or, when it holds marked data, why it is not
/// kept. None when there is no file or no line.
fn summary_of(file: &Path) -> Option<Result<String, String>> {
    use std::io::Read as _;
    let mut bytes = vec![];
    fs::File::open(file).ok()?.take(4096).read_to_end(&mut bytes).ok()?;
    if !crate::marks::find(&bytes).is_empty() {
        return Some(Err("it holds marked data".into()));
    }
    let text = String::from_utf8_lossy(&bytes);
    let line: String = text.lines().next()?.chars().filter(|c| !c.is_control()).collect();
    let line = line.trim();
    let mut end = line.len().min(SUMMARY_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (!line.is_empty()).then(|| Ok(line[..end].to_owned()))
}

/// The most a generated or committed file may hold for its differing lines to be shown.
const DIFF_BYTES: u64 = 64 << 10;
/// The most differing lines shown for one file.
const DIFF_LINES: usize = 20;

/// The lines `committed` has and `made` has not, each after `-`, then the lines `made` has
/// and `committed` has not, each after `+`: enough to see what a small text file's change
/// is. Nothing for a file that is large or not text.
fn differing_lines(committed: &Path, made: &Path) -> Option<Vec<String>> {
    let text = |path: &Path| {
        let small = fs::metadata(path).is_ok_and(|meta| meta.len() <= DIFF_BYTES);
        match fs::read(path) {
            Ok(bytes) if small => String::from_utf8(bytes).ok(),
            // A file that is not committed has no lines.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
            _ => None,
        }
    };
    let (old, new) = (text(committed)?, text(made)?);
    let only = |sign: char, from: &str, other: &str| -> Vec<String> {
        let other: BTreeSet<&str> = other.lines().collect();
        from.lines()
            .filter(|line| !other.contains(line))
            .map(|line| format!("{sign}{line}"))
            .collect()
    };
    let mut lines = only('-', &old, &new);
    lines.extend(only('+', &new, &old));
    lines.truncate(DIFF_LINES);
    Some(lines)
}

/// The files the command of `name` left in `folder`, its generated files, by path relative
/// to it, when each equals the committed file at the same path in `inputs` (whose manifest
/// is `committed`). Otherwise why not: it generated nothing, or something that is not a
/// file, or files that differ, each named with its differing lines.
fn generated(name: &str, folder: &Path, inputs: &Path, committed: &Manifest) -> Result<Vec<String>, Refused> {
    use provable_judgement::Entry;
    let made = Manifest::of(folder).map_err(|error| Refused {
        code: "generated_unreadable",
        summary: format!("{name} passed but what it generated could not be read: {error}"),
        details: json!({ "generated": folder.display().to_string() }),
    })?;
    let mut files = vec![];
    let mut differs = vec![];
    for (path, entry) in &made.entries {
        let sha256 = match entry {
            Entry::Directory => continue,
            Entry::File { sha256, .. } => sha256,
            Entry::Link { .. } => {
                return Err(Refused {
                    code: "generated_refused",
                    summary: format!("{name} generated {path}, a symbolic link; it generates files"),
                    details: json!({ "path": path }),
                });
            }
        };
        files.push(path.clone());
        let same = matches!(committed.entries.get(path), Some(Entry::File { sha256: held, .. }) if held == sha256);
        if !same {
            let mut file = json!({ "path": path, "committed": committed.entries.contains_key(path) });
            if let Some(lines) = differing_lines(&inputs.join(path), &folder.join(path)) {
                file["lines"] = json!(lines);
            }
            differs.push(file);
        }
    }
    if files.is_empty() {
        return Err(Refused {
            code: "generated_nothing",
            summary: format!("{name} passed but generated no file, so it showed nothing to be up to date"),
            details: json!({ "generated": folder.display().to_string() }),
        });
    }
    if differs.is_empty() {
        return Ok(files);
    }
    // For a person: each file, and the first lines that differ.
    let shown: Vec<String> = differs
        .iter()
        .take(3)
        .map(|file| {
            let lines: Vec<&str> = file["lines"]
                .as_array()
                .map(|lines| lines.iter().filter_map(|line| line.as_str()).take(4).collect())
                .unwrap_or_default();
            let path = file["path"].as_str().unwrap_or_default();
            match (file["committed"].as_bool(), lines.is_empty()) {
                (Some(false), _) => format!("{path} is not in its inputs"),
                (_, true) => path.to_owned(),
                (_, false) => format!("{path}: {}", lines.join(" ")),
            }
        })
        .collect();
    let more = if differs.len() > shown.len() { "; ..." } else { "" };
    Err(Refused {
        code: "generated_differs",
        summary: format!(
            "{name}: what is committed is not what it generates ({}{more}); run `provable update {name}`",
            shown.join("; ")
        ),
        details: json!({ "files": differs }),
    })
}

/// What a step record says of outputs it holds: their store path, their manifest, the root
/// folder that keeps them from collection, and the outputs that root let go for them.
fn outputs_held(outputs: &Outputs, root: &Path, released: Option<Released>) -> serde_json::Value {
    let mut held = json!({
        "path": outputs.path,
        "manifest": outputs.manifest,
        "root": root.display().to_string(),
    });
    if let Some(released) = released {
        held["released"] = serde_json::to_value(released).expect("plain data");
    }
    held
}

fn outputs_unrooted(name: &str, path: &str, root: &Path, error: String) -> Refused {
    Refused {
        code: "outputs_unrooted",
        summary: format!(
            "the outputs of {name} could not be held from garbage collection under {}",
            root.display()
        ),
        details: json!({ "error": error, "outputs": path, "root": root.display().to_string() }),
    }
}

/// Add `folder`, which a passing check's command filled, to the Nix store, hold it by
/// `root`, and store its manifest. Nothing here is skipped when it fails: outputs that are
/// not in the store, held and described make no pass.
fn store_outputs(
    nix: &dyn Nix,
    store: &Records,
    name: &str,
    folder: &Path,
    root: &Path,
    keep: Option<&Outputs>,
) -> Result<(Outputs, Option<Released>, Option<Outputs>), Refused> {
    let shown = folder.display().to_string();
    if !fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Err(Refused {
            code: "outputs_missing",
            summary: format!("{name} passed but left no folder at {shown}, where its outputs go"),
            details: json!({ "outputs": shown }),
        });
    }
    let path = nix
        .add_to_store(&format!("{name}-outputs"), folder)
        .map_err(|error| Refused {
            code: "outputs_not_stored",
            summary: format!("{name} passed but its outputs could not be added to the Nix store"),
            details: json!({ "error": error, "outputs": shown }),
        })?;
    let described = |path: String| -> Result<Outputs, Refused> {
        let manifest = Manifest::of(Path::new(&path))
            .map_err(|error| error.to_string())
            .and_then(|manifest| record_manifest(store, &manifest).map_err(|error| error.to_string()))
            .map_err(|error| Refused {
                code: "outputs_unreadable",
                summary: format!("{name} passed but the manifest of its outputs could not be stored: {error}"),
                details: json!({ "outputs": path }),
            })?;
        Ok(Outputs {
            manifest: manifest.to_string(),
            path,
        })
    };
    // Outputs to keep that the store still has, and that these are not: they stay held, and
    // what was made now is named and left for the store to collect.
    if let Some(kept) = keep.filter(|kept| kept.path != path && Path::new(&kept.path).exists()) {
        return Ok((kept.clone(), None, Some(described(path)?)));
    }
    let released = hold_outputs(nix, root, &path).map_err(|error| {
        let error = match error {
            OutputsError::Gone => "the store no longer has them".into(),
            OutputsError::Unrooted(error) => error,
        };
        outputs_unrooted(name, &path, root, error)
    })?;
    Ok((described(path)?, released, None))
}

/// How outputs made now differ from the ones `pass` names: the earlier store path, and the
/// files that differ, from the two manifests.
fn differs(store: &Records, pass: &str, earlier: &Outputs, now: &Outputs) -> serde_json::Value {
    let mut differs = json!({ "pass": pass, "path": earlier.path });
    let files = read_manifest(store, &earlier.manifest)
        .and_then(|old| read_manifest(store, &now.manifest).map(|new| compare(&old, &new)));
    match files {
        Ok(files) => differs["files"] = serde_json::to_value(files).expect("plain data"),
        Err(error) => differs["files_error"] = error.to_string().into(),
    }
    differs
}

/// Run the check's command and record its process. The error, if any, is why it never ran.
fn launch(
    spec: &Spec,
    prepared: &Prepared,
    log_path: &Path,
    limits: Limits,
    interrupted: &AtomicBool,
) -> (
    Process,
    Result<Supervision, String>,
    Option<f64>,
    Option<crate::stderr::Wrote>,
) {
    let mut process = Process {
        program: prepared.program.clone(),
        arguments: prepared.arguments.clone(),
        directory: prepared.directory.display().to_string(),
        started: timestamp(SystemTime::now()),
        ended: None,
        exit_code: None,
        signal: None,
        logs: vec![log_path.display().to_string()],
    };
    let mut quiet = None;
    let mut wrote = None;
    let result = (|| -> std::io::Result<Supervision> {
        let log = log_begun(log_path, spec)?;
        if spec.silent && spec.detached {
            return Err(std::io::Error::other(
                "a detached check's output is written by the machine's service manager, so it cannot be silent",
            ));
        }
        // The step's own events (docs/design.md, Sampling a run): its start here, its end
        // when its record is written. An event says when, so a reader knows how long the
        // command has run.
        let run_dir = log_path.parent().and_then(Path::parent).expect("<run>/logs/<name>.log");
        crate::events::say(
            run_dir,
            &spec.name,
            json!({ "kind": "step", "check": spec.name, "phase": "started" }),
        )?;
        let mut command = prepared
            .confinement
            .seeing(log_path)
            .command(&prepared.program, &prepared.arguments);
        command
            .current_dir(&prepared.directory)
            .env_clear()
            .envs(&prepared.environment)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?);
        // A check predicted to write nothing to its standard error is given a pipe for it:
        // what comes through is copied to the log and counted (`stderr`).
        let copying = match spec.silent {
            true => {
                let (pipe, copying) = crate::stderr::copy(log)?;
                command.stderr(pipe);
                Some(copying)
            }
            false => {
                command.stderr(log);
                None
            }
        };
        let watching = Quiet::watch(log_path);
        let mut history = crate::usage::History::begin(run_dir, &spec.name);
        // What the command sends on its channel is recorded among the step's events as it
        // arrives, and all of it before the step says its end.
        let following = crate::events::Follow::start(&crate::events::channel(&prepared.scratch), run_dir, &spec.name)?;
        let supervised = if spec.detached {
            // Started by the machine's service manager, apart from provable's processes;
            // only a host check may be.
            if !spec.host {
                Err(std::io::Error::other(
                    "a detached check is started by the machine's service manager and so is a host check: give it host = true",
                ))
            } else {
                drop(command);
                let run = run_dir.file_name().and_then(|run| run.to_str()).unwrap_or_default();
                let job = crate::detached::Job {
                    label: format!("provable.check.{run}.{}", spec.name),
                    program: &prepared.program,
                    arguments: &prepared.arguments,
                    directory: &prepared.directory,
                    environment: &prepared.environment,
                    log: log_path,
                    scratch: &prepared.scratch.join(".provable").join("detached"),
                };
                crate::detached::run(&job, limits, interrupted, &mut |used| history.told(used))
            }
        } else {
            provable_supervise::run_telling(command, limits, interrupted, &mut |used| history.told(used))
        };
        following.finish();
        quiet = Some(watching.longest());
        wrote = copying.and_then(crate::stderr::Copy::finish);
        supervised
    })();
    process.ended = Some(timestamp(SystemTime::now()));
    match result {
        Ok(supervision) => {
            process.exit_code = supervision.status.and_then(|s| s.code());
            process.signal = supervision.status.and_then(|s| s.signal());
            (process, Ok(supervision), quiet, wrote)
        }
        Err(error) => (process, Err(error.to_string()), quiet, wrote),
    }
}

/// The longest a command goes without adding to its log, measured while it runs: the log's
/// size is looked at a few times a second, by its metadata, and never read. The command is
/// given the file itself, so this is the only place its silences can be timed.
pub(crate) struct Quiet {
    stop: std::sync::mpsc::Sender<()>,
    watcher: std::thread::JoinHandle<Duration>,
}

impl Quiet {
    /// How often the log's size is looked at.
    const EVERY: Duration = Duration::from_millis(250);

    pub(crate) fn watch(log: &Path) -> Quiet {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let log = log.to_path_buf();
        let watcher = std::thread::spawn(move || {
            let size = || fs::metadata(&log).map(|meta| meta.len()).unwrap_or(0);
            let (mut held, mut since, mut longest) = (size(), Instant::now(), Duration::ZERO);
            loop {
                // Told to stop, or whoever would tell is gone: the last stretch counts too.
                let over = !matches!(
                    stopped.recv_timeout(Self::EVERY),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                );
                let now = size();
                if now != held || over {
                    longest = longest.max(since.elapsed());
                    (held, since) = (now, Instant::now());
                }
                if over {
                    return longest;
                }
            }
        });
        Quiet { stop, watcher }
    }

    /// Stop watching: the longest stretch, in seconds.
    pub(crate) fn longest(self) -> f64 {
        let _ = self.stop.send(());
        self.watcher.join().map(|longest| longest.as_secs_f64()).unwrap_or(0.0)
    }
}

/// The step's log, open to add to: made with its header line when it does not exist yet.
fn log_begun(log_path: &Path, spec: &Spec) -> std::io::Result<File> {
    fs::create_dir_all(log_path.parent().expect("logs/<name>.log"))?;
    let mut log = fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    if log.metadata()?.len() == 0 {
        writeln!(log, "# provable prove {}: {:?}", spec.name, spec.command)?;
    }
    Ok(log)
}
