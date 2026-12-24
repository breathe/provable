//! Whether a deployment's command is called: what is judged before it is.

use serde::{Deserialize, Serialize};

/// What the records say of a deployment, and what is asked of it now.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// The path wanted, and the one last put in place.
    pub wanted: &'a str,
    pub deployed: Option<&'a str>,
    /// What is wanted changed, or the last attempt did not put it in place.
    pub pending: bool,
    /// The earlier run that was cut short, if one was: what is in place is not known.
    pub cut_short: Option<&'a str>,
    /// The id the command said it holds for what is wanted, and whether something
    /// authorizes that id now.
    pub held: Option<&'a str>,
    pub authorized: bool,
    /// Started by the machine, and not by a person.
    pub by_machine: bool,
    /// Asked to call the command whatever is recorded.
    pub forced: bool,
}

/// Why the command is called: the first of these that holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "because", rename_all = "snake_case")]
pub enum Because {
    /// It may act on this id, which it held and which was authorized.
    Approved { id: String },
    /// It was asked for, whatever is recorded.
    Forced,
    /// A person asked again of one that holds: it says afresh what it would do.
    AskedAgain { id: String },
    /// What an earlier run left in place is not known.
    CutShort { run: String },
    /// Another path is in place, or none is known to be.
    NotInPlace,
    /// The path was put in place before, and the last attempt since did not do so again, or
    /// another command is to.
    Pending,
}

/// Why the command is not called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDue {
    Deployed,
    /// It holds for an approval nobody gave.
    Held,
}

/// That a deployment is due. What it deploys has yet to be judged ([`Due::arrived`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Due {
    path: String,
    approved: Option<String>,
    because: Because,
}

/// That a deployment's command may be called, once, with this path and to act on this id.
/// Only this module makes one, and the call uses it up.
#[derive(Debug, PartialEq, Eq)]
pub struct MayDeploy {
    path: String,
    approved: Option<String>,
}

/// How the path wanted came to be on this machine.
#[derive(Debug, Clone, Copy)]
pub enum Came<'a> {
    /// It was not fetched: whoever wants it brought it.
    Brought,
    /// It is here, and this machine's store records this hash of what it holds.
    Holds(&'a str),
    /// It is not here, and why.
    Not(&'a str),
}

/// Why a deployment that is due is not carried out: nothing is touched for either.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MayNotDeploy {
    /// The path is not here yet: the store it comes from may answer on the next attempt.
    NotYet(String),
    /// What came is not what the channel's record names, and fetching again brings the same.
    Another(String),
}

/// Whether a deployment's command is to be called now.
pub fn judge_due(place: &Place) -> Result<Due, NotDue> {
    let because = match place.held {
        Some(id) if place.authorized => Because::Approved { id: id.to_owned() },
        // Without that a machine leaves it be, since asking again would change nothing.
        Some(_) if place.by_machine && !place.forced => return Err(NotDue::Held),
        _ if place.forced => Because::Forced,
        Some(id) => Because::AskedAgain { id: id.to_owned() },
        None => match place.cut_short {
            Some(run) => Because::CutShort { run: run.to_owned() },
            None if place.deployed != Some(place.wanted) => Because::NotInPlace,
            None if place.pending => Because::Pending,
            None => return Err(NotDue::Deployed),
        },
    };
    Ok(Due {
        path: place.wanted.to_owned(),
        approved: match &because {
            Because::Approved { id } => Some(id.clone()),
            _ => None,
        },
        because,
    })
}

impl Due {
    pub fn because(&self) -> &Because {
        &self.because
    }

    /// Whether what came is what was wanted. `named` is the hash the channel's record names
    /// for it, when it names one: whoever made the cache say otherwise deploys nothing.
    pub fn arrived(self, came: Came, named: Option<&str>) -> Result<MayDeploy, MayNotDeploy> {
        match (came, named) {
            (Came::Not(why), _) => Err(MayNotDeploy::NotYet(why.to_owned())),
            (Came::Holds(holds), Some(named)) if holds != named => Err(MayNotDeploy::Another(format!(
                "{} holds {holds}, not {named}, the hash the channel's record names for it; not deploying it",
                self.path
            ))),
            _ => Ok(MayDeploy {
                path: self.path,
                approved: self.approved,
            }),
        }
    }
}

impl MayDeploy {
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The id the command may act on, when one was authorized.
    pub fn approved(&self) -> Option<&str> {
        self.approved.as_deref()
    }
}

/// Whether the path in place before is put back, when what replaced it is not healthy: not
/// when there was none, nor when it is the same one. No approval goes with it, since what
/// was approved was the path that failed.
pub fn judge_putting_back(before: Option<&str>, failed: &str) -> Option<MayDeploy> {
    before.filter(|before| *before != failed).map(|before| MayDeploy {
        path: before.to_owned(),
        approved: None,
    })
}

/// The attempts at one path so far, as they were last recorded.
#[derive(Debug, Clone, Copy)]
pub struct Before<'a> {
    pub attempts: u64,
    /// When the first of them began.
    pub first: &'a str,
    /// The record that holds the answer they last gave.
    pub record: &'a str,
    /// Whether the attempt that just ended gave that answer again.
    pub repeated: bool,
}

/// The attempts at one path, the one that just ended included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempted {
    pub attempts: u64,
    pub first: String,
    /// The record that already holds this answer; none when the answer is new and a record
    /// of it is to be written.
    pub recorded: Option<String>,
}

/// Count an attempt that began at `started`. A deployment is tried again and again, so an
/// attempt that gave the same answer as the one before it is counted and not recorded
/// again, unless it was `insisted` on.
pub fn count_attempt(before: Option<Before>, started: &str, insisted: bool) -> Attempted {
    match before {
        None => Attempted {
            attempts: 1,
            first: started.to_owned(),
            recorded: None,
        },
        Some(before) => Attempted {
            attempts: before.attempts + 1,
            first: before.first.to_owned(),
            recorded: (before.repeated && !insisted).then(|| before.record.to_owned()),
        },
    }
}

/// One answer of a deployment's verify command about a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proven<'a> {
    pub path: &'a str,
    /// Whether every place ran the path; none when the command could not tell.
    pub verified: Option<bool>,
}

/// Which of the answers `seen`, the newest first, names the path an undo goes back to: the
/// last path that verified, other than the one `wanted`. A path whose latest clear answer
/// was no is passed over, though it verified before that.
pub fn judge_undo(wanted: &str, seen: &[Proven]) -> Option<usize> {
    let mut settled = std::collections::BTreeSet::from([wanted]);
    seen.iter().position(|proven| {
        let Some(verified) = proven.verified else {
            return false;
        };
        // Only the latest clear answer about a path counts.
        settled.insert(proven.path) && verified
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over everything the records can say of a deployment and everyone who can ask: it is
    /// left alone only when what is wanted is known to be in place and nobody insists, or
    /// when a machine alone would call a command that waits for a person; and the command
    /// is given an id to act on only when that id is authorized.
    #[test]
    fn a_deployment_is_left_alone_only_when_done_or_waiting_for_a_person() {
        let either = [false, true];
        let mut seen = std::collections::BTreeSet::new();
        for deployed in [None, Some("/new"), Some("/old")] {
            for cut_short in [None, Some("run")] {
                for held in [None, Some("id")] {
                    for bits in 0..16 {
                        let is = |bit: usize| either[(bits >> bit) & 1];
                        let place = Place {
                            wanted: "/new",
                            deployed,
                            pending: is(0),
                            cut_short,
                            held,
                            authorized: held.is_some() && is(1),
                            by_machine: is(2),
                            forced: is(3),
                        };
                        let known = deployed == Some("/new") && !place.pending && cut_short.is_none();
                        let waits = held.is_some() && !place.authorized;
                        let expected = match place.forced {
                            true => None,
                            false if waits && place.by_machine => Some(NotDue::Held),
                            false if held.is_none() && known => Some(NotDue::Deployed),
                            false => None,
                        };
                        match judge_due(&place) {
                            Err(why) => assert_eq!(Some(why), expected, "{place:?}"),
                            Ok(due) => {
                                assert_eq!(expected, None, "{place:?}");
                                seen.insert(format!("{:?}", due.because()));
                                let may = due.arrived(Came::Brought, None).unwrap();
                                assert_eq!(may.path(), "/new");
                                assert_eq!(may.approved(), held.filter(|_| place.authorized), "{place:?}");
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(seen.len(), 6, "every reason is somebody's: {seen:?}");
    }

    /// Nothing is deployed that is not here, or that is not what the channel's record names.
    #[test]
    fn only_what_the_channel_named_is_deployed() {
        for named in [None, Some("a"), Some("b")] {
            for came in [Came::Brought, Came::Holds("a"), Came::Not("it is away")] {
                let due = judge_due(&Place {
                    wanted: "/new",
                    deployed: None,
                    pending: true,
                    cut_short: None,
                    held: None,
                    authorized: false,
                    by_machine: true,
                    forced: false,
                });
                let may = due.unwrap().arrived(came, named);
                match (came, named) {
                    (Came::Not(why), _) => assert_eq!(may, Err(MayNotDeploy::NotYet(why.into()))),
                    (Came::Holds(_), Some("b")) => assert!(matches!(may, Err(MayNotDeploy::Another(_)))),
                    _ => assert!(may.is_ok(), "{came:?} {named:?}"),
                }
            }
        }
    }

    /// Over every short history of three paths: an undo goes to a path that is not the one
    /// wanted and whose latest clear answer was yes, and to the newest such answer; and it
    /// goes nowhere only when there is none.
    #[test]
    fn an_undo_goes_back_to_the_last_other_path_that_verified() {
        let mut answers = vec![];
        for path in ["/wanted", "/one", "/two"] {
            for verified in [None, Some(false), Some(true)] {
                answers.push(Proven { path, verified });
            }
        }
        let mut histories: Vec<Vec<Proven>> = vec![vec![]];
        for length in 1..=4 {
            let longer: Vec<Vec<Proven>> = histories
                .iter()
                .filter(|history| history.len() == length - 1)
                .flat_map(|history| answers.iter().map(|answer| [&history[..], &[*answer]].concat()))
                .collect();
            histories.extend(longer);
        }
        for seen in &histories {
            let latest = |path: &str| {
                seen.iter()
                    .find(|proven| proven.path == path && proven.verified.is_some())
                    .and_then(|proven| proven.verified)
            };
            let good: Vec<&str> = ["/one", "/two"]
                .into_iter()
                .filter(|path| latest(path) == Some(true))
                .collect();
            match judge_undo("/wanted", seen) {
                None => assert!(good.is_empty(), "{seen:?}"),
                Some(at) => {
                    assert!(
                        good.contains(&seen[at].path) && seen[at].verified == Some(true),
                        "{seen:?}"
                    );
                    let newer = &seen[..at];
                    assert!(
                        !newer.iter().any(|p| good.contains(&p.path) && p.verified.is_some()),
                        "{seen:?}"
                    );
                }
            }
        }
    }

    /// Over every short series of answers, with and without insisting: each attempt is
    /// counted, the first keeps its time, a new record is wanted exactly when the answer
    /// changed or was insisted on, and a repeat names the record that holds its answer.
    #[test]
    fn an_answer_is_recorded_when_it_changes_and_counted_each_time() {
        for series in 0..3usize.pow(4) {
            for insisted in [false, true] {
                let answers: Vec<usize> = (0..4).map(|at| series / 3usize.pow(at) % 3).collect();
                let mut last: Option<(Attempted, String)> = None;
                for (at, answer) in answers.iter().enumerate() {
                    let repeated = at > 0 && answers[at - 1] == *answer;
                    let before = last.as_ref().map(|(attempted, record)| Before {
                        attempts: attempted.attempts,
                        first: &attempted.first,
                        record,
                        repeated,
                    });
                    let now = count_attempt(before, &format!("at {at}"), insisted);
                    assert_eq!((now.attempts, now.first.as_str()), (at as u64 + 1, "at 0"));
                    assert_eq!(now.recorded.is_none(), insisted || !repeated, "{answers:?} at {at}");
                    let record = now.recorded.clone().unwrap_or(format!("{answer} from {at}"));
                    assert!(record.starts_with(&format!("{answer} from ")), "{answers:?} at {at}");
                    last = Some((now, record));
                }
            }
        }
    }

    /// Going back is to another path than the one that failed, and acts on no approval.
    #[test]
    fn going_back_is_to_another_path_and_on_no_approval() {
        assert_eq!(judge_putting_back(None, "/new"), None);
        assert_eq!(judge_putting_back(Some("/new"), "/new"), None);
        let may = judge_putting_back(Some("/old"), "/new").unwrap();
        assert_eq!((may.path(), may.approved()), ("/old", None));
    }
}
