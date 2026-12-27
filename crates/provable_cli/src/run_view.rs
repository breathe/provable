//! One run as its own records say it was. The flake is never evaluated to fill what an
//! earlier run left out: what the checkout declares now says nothing of that run.

use crate::attempt::RunStands;
use provable_records::{Name, Schema};
use provable_steps::runs::{OfAttempt, Run, Standing, Subject};
use provable_steps::{State, StepRecord};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Serialize)]
pub struct View {
    run: String,
    command: Option<String>,
    started: Option<String>,
    subject: Option<Subject>,
    attempt: Option<OfAttempt>,
    state: RunStands,
    why: Option<String>,
    checks: Vec<String>,
    steps: Vec<Step>,
}

impl Schema for View {
    const SCHEMA: &'static str = "provable.run_shown.v1";
}

#[derive(Serialize)]
struct Step {
    step: String,
    #[serde(flatten)]
    result: ResultShown,
}

#[derive(Serialize)]
#[serde(tag = "record", rename_all = "snake_case")]
enum ResultShown {
    Pending,
    Unread {
        why: String,
    },
    Read {
        position: u32,
        attempt: u32,
        state: State,
        started: Option<String>,
        ended: Option<String>,
        cause: Option<String>,
        summary: Option<String>,
        /// The check whose outputs this one consumes and that did not pass, when that is why
        /// it did not start.
        #[serde(skip_serializing_if = "Option::is_none")]
        producer: Option<String>,
        key: Option<String>,
        reused_from: Option<String>,
        output: BTreeMap<String, Value>,
    },
}

fn result(mut r: StepRecord) -> ResultShown {
    // Leave out command lines, logs and the unbounded test and file lists.
    r.output.retain(|k, _| {
        matches!(
            k.as_str(),
            "scheduled"
                | "machine"
                | "exclusive"
                | "turn"
                | "borrows"
                | "usage"
                | "unobserved"
                | "machine_activity"
                | "consumes"
                | "item"
                | "found_in"
                | "supervision"
        ) || (k == "reuse" && r.state == State::Reused)
    });
    ResultShown::Read {
        position: r.position,
        attempt: r.attempt,
        state: r.state,
        started: r.started,
        ended: r.ended,
        cause: r.cause.as_ref().map(|c| c.code.clone()),
        producer: r
            .cause
            .as_ref()
            .and_then(|c| Some(c.details.get("producer")?.as_str()?.to_owned())),
        summary: r.cause.map(|c| c.summary),
        key: r.key,
        reused_from: r.reused_from,
        output: r.output,
    }
}

pub fn read(state: &Path, id: &str) -> Result<Option<View>, String> {
    if id.contains('/') || Name::new(id).is_err() {
        return Err(format!("invalid run name {id:?}"));
    }
    let run = Run::of(state, id);
    let why = |e: provable_records::Error| e.to_string();
    let Some(standing) = run.standing().map_err(why)? else {
        return Ok(None);
    };
    let beginning = run.began().map_err(why)?;
    let record = run.record().map_err(why)?;
    if beginning.as_ref().is_none_or(|b| b.kind != "run" || b.name != id)
        || record.as_ref().is_some_and(|r| r.run != id)
    {
        return Err(format!("run records disagree with {id}"));
    }
    let mut pending: BTreeSet<_> = run.begun().map_err(why)?.into_iter().collect();
    let mut steps = vec![];
    for entry in run.steps().map_err(why)? {
        pending.remove(&entry.step);
        let result = match entry.read() {
            Ok(r) if r.run != id || r.step != entry.step || r.position != entry.position => ResultShown::Unread {
                why: "step identity disagrees with its record name".into(),
            },
            Ok(r) => result(r),
            Err(e) => ResultShown::Unread { why: e.to_string() },
        };
        steps.push(Step {
            step: entry.step,
            result,
        });
    }
    steps.extend(pending.into_iter().map(|step| Step {
        step,
        result: ResultShown::Pending,
    }));
    Ok(Some(View {
        run: id.into(),
        state: RunStands::of(&standing, true, record.is_none()),
        why: match standing {
            Standing::Stopped(s) => Some(s),
            _ => None,
        },
        command: record
            .as_ref()
            .map(|r| r.command.clone())
            .or_else(|| beginning.as_ref().map(|b| b.of.clone())),
        started: record
            .as_ref()
            .map(|r| r.started.clone())
            .or_else(|| beginning.as_ref().map(|b| b.began.clone())),
        attempt: beginning.and_then(|b| b.work.attempt),
        subject: record.as_ref().and_then(|r| r.subject.clone()),
        checks: record.map(|r| r.checks).unwrap_or_default(),
        steps,
    }))
}

impl View {
    pub fn said(&self) -> String {
        let mut lines = vec![format!("run {} {:?}", self.run, self.state)];
        if let Some(why) = &self.why {
            lines.push(why.clone())
        }
        for step in &self.steps {
            let what = match &step.result {
                ResultShown::Pending => "no end recorded".into(),
                ResultShown::Unread { why } => format!("unread: {why}"),
                ResultShown::Read {
                    state,
                    summary,
                    reused_from,
                    ..
                } => match summary.as_ref().or(reused_from.as_ref()) {
                    Some(detail) => format!("{state:?} {detail}"),
                    None => format!("{state:?}"),
                },
            };
            lines.push(format!("  {} {what}", step.step));
        }
        lines.join("\n")
    }
}
