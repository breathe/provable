//! What a run says of a repository's checks: which did not pass in it, and which ended
//! otherwise in it than at an earlier commit.

use provable_steps::State;
use provable_steps::runs::{self, Run, Unread};
use provable_steps::take::Differed;
use std::path::Path;

/// Of the `runs` an attempt made, the one of the repository's checks, and those that did not
/// pass in it.
pub fn checked(state: &Path, runs: &[String]) -> (Option<String>, Vec<String>) {
    let of_checks = |run: &Run| matches!(run.record(), Ok(Some(record)) if record.command != "build");
    let Some(run) = runs.iter().map(|run| Run::of(state, run)).find(of_checks) else {
        return (None, vec![]);
    };
    let steps = Unread::default().steps(&run);
    let failed = steps.into_iter().filter(|step| !step.state.is_success());
    (Some(run.id), failed.map(|step| step.step).collect())
}

/// Of the steps of `run` in `state`, those that ended otherwise than the newest step of the
/// same name in another run here at `at` (with nothing changed in the tree): passed (or
/// reused) there and not in `run`, or the other way. A step with none there is not said.
pub fn differed(state: &Path, run: &str, at: &str) -> Vec<Differed> {
    let mut others = runs::newest(state).unwrap_or_default();
    others.retain(|other| other.id != run);
    let mut differed = vec![];
    for after in Unread::default().steps(&Run::of(state, run)) {
        if after.state == State::NotStarted {
            continue;
        }
        let before = others.iter().find_map(|other| {
            let before = other.step(&after.step).ok()??.read().ok()?;
            let source = before.observed("source");
            (source["revision"] == at && source["dirty"] == false && before.state != State::NotStarted)
                .then_some((&other.id, before.state))
        });
        if let Some((run_before, before)) = before
            && before.is_success() != after.state.is_success()
        {
            differed.push(Differed {
                check: after.step,
                before: format!("{before:?}"),
                after: format!("{:?}", after.state),
                run_before: run_before.clone(),
            });
        }
    }
    differed.sort_by(|a, b| a.check.cmp(&b.check));
    differed
}
