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
