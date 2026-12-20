//! What may start now, and why the rest wait: the one decision every run of steps makes
//! (docs/design.md, Every action a step). It is a function of the steps declared, those
//! that have ended and those running, and nothing else, so the same state always gives the
//! same decision and the decision can be recorded beside what came of it.
//!
//! A step may start when every step it follows has ended, no running step holds a
//! resource it holds, fewer steps run than the capacity allows, and neither it nor a
//! running step must run alone. Steps are considered in the order given, which is their
//! priority: one that cannot start does not hold back one after it that can.

use serde::Serialize;
use std::collections::BTreeSet;

/// One step as the scheduler sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub name: String,
    /// The steps that must have ended before it starts.
    pub follows: Vec<String>,
    /// What it holds alone while it runs: a machine-wide lock, a borrowed service, a cache
    /// slot. Two steps that name one resource never run at once.
    pub holds: Vec<String>,
    /// It runs with no other step: nothing starts beside it, and it starts beside nothing.
    pub alone: bool,
}

/// Why a step that has not started could not start now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "for", rename_all = "snake_case")]
pub enum Wait {
    /// A step it follows has not ended.
    Step { step: String },
    /// A running step, or one starting now, holds a resource it holds.
    Resource { resource: String, held_by: String },
    /// As many steps run as the capacity allows.
    Capacity { running: usize },
    /// It must run alone and others run, or one runs that must run alone.
    Alone { beside: String },
}

/// Of `tasks`, in priority order, the ones to start now, by index, and why each other one
/// that has neither ended nor started waits. `ended` names steps that have ended; `running`
/// holds the indices of those running. A capacity of 0 is taken as 1.
pub fn next(
    tasks: &[Task],
    ended: &BTreeSet<String>,
    running: &[usize],
    capacity: usize,
) -> (Vec<usize>, Vec<(usize, Wait)>) {
    let capacity = capacity.max(1);
    let mut start: Vec<usize> = vec![];
    let mut waits: Vec<(usize, Wait)> = vec![];
    for (index, task) in tasks.iter().enumerate() {
        if ended.contains(&task.name) || running.contains(&index) {
            continue;
        }
        let busy: Vec<usize> = running.iter().chain(start.iter()).copied().collect();
        let wait = if let Some(step) = task.follows.iter().find(|step| !ended.contains(*step)) {
            Some(Wait::Step { step: step.clone() })
        } else if let Some(other) = busy.iter().find(|other| task.alone || tasks[**other].alone) {
            Some(Wait::Alone {
                beside: tasks[*other].name.clone(),
            })
        } else if let Some((resource, other)) = task.holds.iter().find_map(|resource| {
            busy.iter()
                .find(|other| tasks[**other].holds.contains(resource))
                .map(|other| (resource, other))
        }) {
            Some(Wait::Resource {
                resource: resource.clone(),
                held_by: tasks[*other].name.clone(),
            })
        } else if busy.len() >= capacity {
            Some(Wait::Capacity { running: busy.len() })
        } else {
            None
        };
        match wait {
            Some(wait) => waits.push((index, wait)),
            None => start.push(index),
        }
    }
    (start, waits)
}

/// Run `tasks` as [`next`] decides, at most `capacity` at once, each by `act` on a thread of
/// its own. `ended` is told of each, with what `act` gave, on the calling thread and in the
/// order they end; once it answers false no task starts that has not, and those running are
/// waited for and told of. A task that never started is not told of. A task whose thread
/// panics makes the run panic.
pub fn run<T: Send>(
    tasks: &[Task],
    capacity: usize,
    act: &(dyn Fn(usize) -> T + Sync),
    ended: &mut dyn FnMut(usize, T) -> bool,
) {
    let (sender, receiver) = std::sync::mpsc::channel::<(usize, T)>();
    std::thread::scope(|scope| {
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut running: Vec<usize> = vec![];
        let mut handles = std::collections::BTreeMap::new();
        let mut going = true;
        loop {
            if going {
                let (start, _) = next(tasks, &done, &running, capacity);
                for index in start {
                    running.push(index);
                    let sender = sender.clone();
                    handles.insert(
                        index,
                        scope.spawn(move || {
                            let _ = sender.send((index, act(index)));
                        }),
                    );
                }
            }
            if running.is_empty() {
                break;
            }
            let (index, given) = loop {
                match receiver.recv_timeout(std::time::Duration::from_millis(200)) {
                    Ok(said) => break said,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        // A thread that ended without saying so panicked: join it, and the
                        // panic is the run's.
                        let finished: Vec<usize> = handles
                            .iter()
                            .filter(|(_, handle): &(&usize, &std::thread::ScopedJoinHandle<'_, ()>)| {
                                handle.is_finished()
                            })
                            .map(|(index, _)| *index)
                            .collect();
                        for index in finished {
                            if let Some(handle) = handles.remove(&index)
                                && let Err(panic) = handle.join()
                            {
                                std::panic::resume_unwind(panic);
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => unreachable!("the run holds a sender"),
                }
            };
            handles.remove(&index);
            running.retain(|running| *running != index);
            done.insert(tasks[index].name.clone());
            going &= ended(index, given);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn task(name: &str, follows: &[&str], holds: &[&str], alone: bool) -> Task {
        Task {
            name: name.into(),
            follows: follows.iter().map(|s| s.to_string()).collect(),
            holds: holds.iter().map(|s| s.to_string()).collect(),
            alone,
        }
    }

    /// Whatever is declared, a run in which each step that starts ends before the next
    /// decision ends every step, never starts a step before one it follows has ended,
    /// never runs two steps that hold one resource or more than the capacity at once, and
    /// runs a step that must be alone by itself.
    #[test]
    fn every_step_runs_once_and_nothing_runs_that_must_not() {
        let inputs = (
            prop::collection::vec(
                (
                    prop::collection::vec(any::<bool>(), 8),
                    prop::collection::vec(any::<bool>(), 3),
                    prop::bool::weighted(0.15),
                ),
                1..8,
            ),
            1usize..4,
            // Which running step ends at each turn, by its place among those running.
            prop::collection::vec(any::<prop::sample::Index>(), 64),
        );
        crate::properties::holds(&inputs, |(declared, capacity, ending)| {
            let resources = ["slot", "screen", "port"];
            let tasks: Vec<Task> = declared
                .iter()
                .enumerate()
                .map(|(index, (follows, holds, alone))| Task {
                    name: format!("s{index}"),
                    // Only steps declared before it, so the declarations can all run.
                    follows: (0..index).filter(|n| follows[*n]).map(|n| format!("s{n}")).collect(),
                    holds: (0..3).filter(|r| holds[*r]).map(|r| resources[r].to_string()).collect(),
                    alone: *alone,
                })
                .collect();
            let mut ended: BTreeSet<String> = BTreeSet::new();
            let mut running: Vec<usize> = vec![];
            let mut started: Vec<usize> = vec![];
            let mut turn = 0;
            while ended.len() < tasks.len() {
                let (start, waits) = next(&tasks, &ended, &running, capacity);
                for index in &start {
                    for step in &tasks[*index].follows {
                        prop_assert!(ended.contains(step), "{} started before {}", tasks[*index].name, step);
                    }
                    prop_assert!(!started.contains(index), "{} started twice", tasks[*index].name);
                    started.push(*index);
                    running.push(*index);
                }
                prop_assert!(running.len() <= capacity, "{running:?} over {capacity}");
                for (a, b) in running.iter().flat_map(|a| running.iter().map(move |b| (*a, *b))) {
                    if a != b {
                        prop_assert!(!tasks[a].alone, "{} ran beside {}", tasks[a].name, tasks[b].name);
                        prop_assert!(
                            !tasks[a].holds.iter().any(|resource| tasks[b].holds.contains(resource)),
                            "{} and {} held one resource",
                            tasks[a].name,
                            tasks[b].name
                        );
                    }
                }
                // Every step neither ended nor running is said to wait, with a reason.
                prop_assert_eq!(waits.len() + running.len() + ended.len(), tasks.len());
                prop_assert!(
                    !running.is_empty(),
                    "nothing runs and {waits:?} wait: the run would stop"
                );
                let which = ending[turn % ending.len()].index(running.len());
                let done = running.remove(which);
                ended.insert(tasks[done].name.clone());
                turn += 1;
            }
            Ok(())
        });
    }

    /// Steps are taken in the order given: of two that could start, with room for one, the
    /// first; and one that waits does not hold back one after it that can start.
    #[test]
    fn the_order_given_is_the_priority_and_a_waiting_step_holds_back_nothing() {
        let tasks = [
            task("compile", &[], &["slot"], false),
            task("clippy", &[], &["slot"], false),
            task("fmt", &[], &[], false),
            task("tests", &["compile"], &[], false),
        ];
        let (start, waits) = next(&tasks, &BTreeSet::new(), &[], 2);
        assert_eq!(start, [0, 2]);
        assert_eq!(
            waits,
            [
                (
                    1,
                    Wait::Resource {
                        resource: "slot".into(),
                        held_by: "compile".into()
                    }
                ),
                (3, Wait::Step { step: "compile".into() }),
            ]
        );
        // Room for one: the first that can.
        let (start, waits) = next(&tasks, &BTreeSet::new(), &[], 1);
        assert_eq!(start, [0]);
        assert_eq!(waits[1], (2, Wait::Capacity { running: 1 }));
        // Once compile ends, clippy takes the slot and tests start beside it.
        let ended = BTreeSet::from(["compile".to_string(), "fmt".to_string()]);
        let (start, _) = next(&tasks, &ended, &[], 4);
        assert_eq!(start, [1, 3]);
    }

    /// Tasks run as the scheduler decides, at once where they may; each is told of as it ends,
    /// and once told to stop, no task starts that had not.
    #[test]
    fn a_run_does_what_the_scheduler_decides_and_stops_starting_when_told() {
        use std::sync::Mutex;
        let tasks = [
            task("checks", &[], &[], false),
            task("builds", &[], &[], false),
            task("gate", &["checks", "builds"], &[], false),
        ];
        let at_once = Mutex::new((0usize, 0usize));
        let act = |index: usize| {
            {
                let mut now = at_once.lock().unwrap();
                now.0 += 1;
                now.1 = now.1.max(now.0);
            }
            std::thread::sleep(std::time::Duration::from_millis(if index == 0 { 300 } else { 100 }));
            at_once.lock().unwrap().0 -= 1;
            index * 10
        };
        let mut told = vec![];
        run(&tasks, 2, &act, &mut |index, given| {
            told.push((index, given));
            true
        });
        assert_eq!(told, [(1, 10), (0, 0), (2, 20)]);
        assert_eq!(at_once.lock().unwrap().1, 2, "checks and builds ran at once");
        // Told to stop when the checks end: the builds, already running, are still told of;
        // the gate never starts.
        let mut told = vec![];
        run(&tasks, 2, &act, &mut |index, given| {
            told.push((index, given));
            index != 0
        });
        assert_eq!(told, [(1, 10), (0, 0)]);
        // One at a time, in order.
        let mut told = vec![];
        run(&tasks, 1, &act, &mut |index, _| {
            told.push(index);
            true
        });
        assert_eq!(told, [0, 1, 2]);
    }

    /// A step that must run alone waits for the running ones to end, and nothing starts
    /// beside it while it runs.
    #[test]
    fn a_step_that_must_run_alone_runs_by_itself() {
        let tasks = [
            task("a", &[], &[], false),
            task("observed", &[], &[], true),
            task("c", &[], &[], false),
        ];
        let (start, waits) = next(&tasks, &BTreeSet::new(), &[0], 4);
        assert_eq!(start, [2]);
        assert_eq!(waits, [(1, Wait::Alone { beside: "a".into() })]);
        let ended = BTreeSet::from(["a".to_string(), "c".to_string()]);
        let (start, _) = next(&tasks, &ended, &[], 4);
        assert_eq!(start, [1]);
        let tasks = [task("observed", &[], &[], true), task("c", &[], &[], false)];
        let (start, waits) = next(&tasks, &BTreeSet::new(), &[], 4);
        assert_eq!(start, [0]);
        assert_eq!(
            waits,
            [(
                1,
                Wait::Alone {
                    beside: "observed".into()
                }
            )]
        );
    }
}
