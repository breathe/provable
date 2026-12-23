use super::*;
use crate::{ActsAs, Kind, State, StepRecord};
use serde_json::{Value, json};

fn record(output: Value) -> StepRecord {
    StepRecord {
        run: "r1".into(),
        position: 1,
        step: "unit".into(),
        attempt: 1,
        kind: Kind::Computation,
        acts_as: ActsAs::Nobody,
        state: State::Succeeded,
        cause: None,
        key: None,
        reused_from: None,
        output: serde_json::from_value(output).unwrap(),
        processes: vec![],
        trust: vec![],
        started: None,
        ended: None,
    }
}

/// Records are kept, so what `provable.step.v2` holds is read as these types for as long as
/// it is written: this one, whole, reads and writes back as it is, and so does the least one
/// may say. A change here that fails this is a new version of the record.
#[test]
fn the_values_of_a_kept_record_are_read_and_written_back_as_they_are() {
    let whole = json!({
        "usage": {
            "user_seconds": 1.5, "system_seconds": 0.5, "memory_bytes": 1, "memory_peak_bytes": 2,
            "disk_read_bytes": 3, "disk_written_bytes": 4, "energy_joules": 5.5, "whole": true,
            "processes": 6, "covered": 0.75
        },
        "observed": {
            "observer": "o", "version": "1", "covers": ["open", "usage"], "follows": ["descendants"],
            "adopted": 1, "proven_path_bytes": 1000, "longer": 1, "processes": 2, "opens": 3, "looks": 4,
            "outside": { "/etc": 2 }, "paths": [["/etc/hosts", "r"]],
            "system": { "build": "b", "opens": 5, "folders": { "/usr/lib": 5 } },
            "refused": 6, "unresolved": 1,
            "unplaced": [{ "program": "p", "path": "x", "opens": 2, "failed": 1 }], "unplaced_more": 1,
            "more": 7, "lost": false, "behind": false, "unread": 1,
            "used": {
                "cpu_seconds": 1.5, "machine_cpu_seconds": 2.5, "energy_joules": 3.5, "drawn_joules": 4.5,
                "energy_by": "cores", "received_bytes": 8, "sent_bytes": 9, "whole": true
            }
        },
        "ran_on": { "system": "a-system", "version": "An 1", "processor": "A processor" },
        "phases": [{ "phase": "key", "seconds": 0.25 }, { "phase": "command", "seconds": 2.5 }]
    });
    let least = json!({
        "usage": {
            "user_seconds": 0.0, "system_seconds": 0.0, "memory_bytes": 0, "memory_peak_bytes": 0,
            "disk_read_bytes": 0, "disk_written_bytes": 0, "whole": false, "processes": 0
        },
        "observed": {
            "observer": "o", "version": "1", "covers": [], "proven_path_bytes": 0, "processes": 0, "opens": 0,
            "outside": {}, "paths": [], "lost": false, "behind": false
        },
        "ran_on": { "system": "a-system", "version": null, "processor": null },
        "phases": []
    });
    for kept in [whole, least] {
        let read = record(kept.clone());
        let written = json!({
            "usage": read.usage().unwrap().seen().unwrap(),
            "observed": read.seen().unwrap().seen().unwrap(),
            "ran_on": read.ran_on().unwrap().unwrap(),
            "phases": read.phases().unwrap(),
        });
        assert_eq!(written, kept);
    }
}

/// Nothing said, not seen, and cannot be read are three answers, and none of them is a
/// value of nothing used.
#[test]
fn what_was_not_seen_is_said_apart_from_what_cannot_be_read() {
    let bare = record(json!({}));
    assert_eq!(bare.usage().unwrap(), Said::Nothing);
    assert_eq!(bare.seen().unwrap(), Said::Nothing);
    assert_eq!((bare.ran_on().unwrap(), bare.phases().unwrap()), (None, vec![]));

    let unseen = record(json!({ "usage": { "unobserved": "why" }, "observed": { "not_observed": "because" } }));
    assert_eq!(unseen.usage().unwrap(), Said::Unseen("why".into()));
    assert_eq!(unseen.seen().unwrap(), Said::Unseen("because".into()));

    let spoiled = record(json!({ "usage": { "whole": true }, "observed": 1, "ran_on": [1], "phases": {} }));
    let said = spoiled.usage().unwrap_err().to_string();
    assert!(
        said.starts_with("the step's `usage` cannot be read: missing field"),
        "{said}"
    );
    assert!(spoiled.seen().is_err() && spoiled.ran_on().is_err() && spoiled.phases().is_err());
}
