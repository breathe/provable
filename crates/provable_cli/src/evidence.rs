//! `provable show evidence`: the records behind an admitted commit, read together.
//!
//! Each record was checked when it was made: a pass under its key, each run of that pass
//! again, the admission that names the passes it rests on, the channel's move that names
//! the commit. This reads them afterwards, as they are now, and says whether the chain is
//! complete: the admission is of this commit and admitted it, each pass it names is still
//! here under that key and did not fail the last time it ran, and the channel named the
//! commit signed by a key the target pinned. It runs nothing and evaluates nothing. As it
//! stands it reaches no other machine: a pass another machine made is said to have been
//! taken signed, not read. Asked to (`shared`), it reads each such pass from where the
//! admission says passes were shared and checks its signature itself against the keys the
//! admission pinned, and then judges it as a pass of this machine's own; one it cannot
//! read so does not hold.
//!
//! `proofs/evidence.lean` states the same chain ([`Chain`]) and the same judgement
//! ([`complete`]) and proves what a complete chain means; a change here is a change there,
//! and a test holds the two to each other by having Lean judge chains this writes
//! ([`lean`]).

use crate::channel;
use crate::git::short;
use crate::shared::Runs;
use provable_judgement::{Admission, Pass};
use provable_records::{DirectoryStore, Name, Schema, Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub struct Options {
    /// A folder of the repository whose channel refs are read.
    pub flake: PathBuf,
    /// Where the admissions, passes and rechecks are.
    pub state: PathBuf,
    pub target: String,
    /// The commit; the repository's HEAD when unset.
    pub commit: Option<String>,
    /// Read the passes other machines made from where they are shared, and check each
    /// one's signature here, where the admission says where that is and which keys it
    /// pinned: the one thing this then asks of another machine.
    pub shared: bool,
}

/// A pass, as a chain holds it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PassLink {
    /// The key the admission names for the check.
    pub named: String,
    /// The key the pass record itself holds; none when this machine does not have the
    /// record.
    pub held: Option<String>,
    /// How its run was confined (`provable`, `inherited`, `none`); none for a pass not read
    /// here, or a host check's.
    pub confined: Option<String>,
    /// How often it was run again, and how often that failed.
    pub runs: usize,
    pub failed: usize,
    /// How many of those runs an observer watched, and what the newest of them saw of the
    /// command: for whoever reads the chain, and no part of the judgement.
    pub watched: usize,
    pub observed: Option<provable_steps::output::Observed>,
    /// Whether the newest of those runs failed.
    pub newest_failed: bool,
    /// The pinned key that signed it, when it was taken from another machine.
    pub signed_by: Option<String>,
    /// The run that made it, and why its record could not be read: for whoever reads the
    /// chain, and no part of the judgement.
    pub run: Option<String>,
    pub unread: Option<String>,
    /// Where it was read from and checked now, when not from this machine's records.
    pub read_from: Option<String>,
    /// How many of `runs` were another machine's, shared signed and checked now; and why
    /// what other machines shared of it could not be read, when it could not.
    pub elsewhere: usize,
    pub unseen: Option<String>,
    /// What the step that made it was scanned for marked data and what was in it, when
    /// that step's record is among this machine's: none for a pass made elsewhere, or by a
    /// provable from before steps were scanned. For whoever reads the chain, and no part
    /// of the judgement.
    pub marks: Option<crate::marks::Scanned>,
}

/// One thing the target requires of the commit, as the admission lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RequirementLink {
    /// Its kind, system and name, as one name.
    pub name: String,
    pub met: bool,
    /// The pass it rests on, when it is a check that was met.
    pub pass: Option<PassLink>,
    /// What the admission said it stands on, or why it was not met: its words, for whoever
    /// reads the chain.
    pub said: Option<String>,
}

/// The channel's part: the commit it names, and whether a pinned key signed that.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChannelLink {
    pub names: String,
    pub signed: bool,
    /// The pinned keys that signed it, the signing key and then the co-signing one: for
    /// whoever reads the chain, and no part of the judgement.
    pub signed_by: Vec<String>,
    /// The channel's own commit that says so; none when the channel was never published
    /// in this repository.
    pub at: Option<String>,
}

/// The records behind one commit of one target.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chain {
    pub target: String,
    pub commit: String,
    /// The admission record read.
    pub admission: String,
    pub admitted: bool,
    pub admission_target: String,
    pub admission_commit: String,
    pub requirements: Vec<RequirementLink>,
    pub require_confined: bool,
    /// None for a target with no channel.
    pub channel: Option<ChannelLink>,
}

impl PassLink {
    /// As `PassLink.holds` in `proofs/evidence.lean`.
    pub fn holds(&self, require_confined: bool) -> bool {
        match &self.held {
            Some(key) => {
                *key == self.named
                    && !self.newest_failed
                    && (!require_confined || self.confined.as_deref() == Some("provable") || self.confined.is_none())
            }
            None => self.signed_by.is_some(),
        }
    }
}

impl RequirementLink {
    /// As `RequirementLink.holds` there.
    pub fn holds(&self, require_confined: bool) -> bool {
        self.met && self.pass.as_ref().is_none_or(|pass| pass.holds(require_confined))
    }
}

/// Whether the chain is complete: as `Chain.complete` there, clause for clause.
pub fn complete(chain: &Chain) -> bool {
    chain.admitted
        && chain.admission_target == chain.target
        && chain.admission_commit == chain.commit
        && chain
            .requirements
            .iter()
            .all(|requirement| requirement.holds(chain.require_confined))
        && chain
            .channel
            .as_ref()
            .is_none_or(|channel| channel.names == chain.commit && channel.signed)
}

/// Each link that does not hold, in words: none exactly when the chain is complete.
pub fn gaps(chain: &Chain) -> Vec<String> {
    let mut gaps = vec![];
    if !chain.admitted {
        gaps.push(format!("{} refused the commit", chain.admission));
    }
    if chain.admission_target != chain.target || chain.admission_commit != chain.commit {
        gaps.push(format!(
            "{} is of {} at {}, not of this target and commit",
            chain.admission, chain.admission_target, chain.admission_commit
        ));
    }
    for requirement in &chain.requirements {
        if !requirement.met {
            gaps.push(format!(
                "{} is not met: {}",
                requirement.name,
                requirement.said.as_deref().unwrap_or("the admission does not say why")
            ));
        }
        let Some(pass) = &requirement.pass else { continue };
        match &pass.held {
            None if pass.signed_by.is_none() => gaps.push(format!(
                "{}: the pass the admission names ({}) is not among this machine's records{}, and no signature of a \
                 pinned key stands for it",
                requirement.name,
                short(&pass.named),
                match &pass.unread {
                    Some(why) => format!(" ({why})"),
                    None => String::new(),
                }
            )),
            None => {}
            Some(key) => {
                if *key != pass.named {
                    gaps.push(format!(
                        "{}: the record under the key the admission names ({}) is a pass under another ({})",
                        requirement.name,
                        short(&pass.named),
                        short(key)
                    ));
                }
                if pass.newest_failed {
                    gaps.push(format!(
                        "{}: its pass failed the last time it ran again ({} of {} runs since failed)",
                        requirement.name, pass.failed, pass.runs
                    ));
                }
                if chain.require_confined && !matches!(pass.confined.as_deref(), Some("provable") | None) {
                    gaps.push(format!(
                        "{}: its pass was made where {}, and the target takes only passes made under provable's own \
                         confinement",
                        requirement.name,
                        match pass.confined.as_deref() {
                            Some("inherited") => "a sandbox around provable confined the check",
                            _ => "nothing confined the check",
                        }
                    ));
                }
            }
        }
    }
    match &chain.channel {
        None => {}
        Some(ChannelLink { at: None, .. }) => gaps.push(format!(
            "{} has never been published in this repository",
            channel::reference(&chain.target)
        )),
        Some(named) => {
            if named.names != chain.commit {
                gaps.push(format!(
                    "no move of {} names this commit; it names {} now",
                    channel::reference(&chain.target),
                    named.names
                ));
            } else if !named.signed {
                gaps.push(format!(
                    "{} named this commit at {}, and no key the target pins for its channel signed that",
                    channel::reference(&chain.target),
                    named.at.as_deref().unwrap_or_default()
                ));
            }
        }
    }
    gaps
}

/// An admission, as it is read back.
#[derive(Deserialize)]
struct Admitted {
    target: String,
    commit: String,
    admitted: bool,
    requirements: Vec<Required>,
    #[serde(default)]
    require_confined: bool,
    #[serde(default)]
    channel_keys: Option<Vec<String>>,
    #[serde(default)]
    shared: Option<provable_judgement::SharedFrom>,
}

impl Schema for Admitted {
    const SCHEMA: &'static str = Admission::SCHEMA;
    const BEFORE: &'static [&'static str] = Admission::BEFORE;
}

#[derive(Deserialize)]
struct Required {
    kind: String,
    system: String,
    name: String,
    met: bool,
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    why: Option<String>,
    #[serde(default)]
    pass: Option<String>,
    #[serde(default)]
    signed_by: Option<String>,
    #[serde(default)]
    host: bool,
}

/// The chain behind `target` at a commit, from this machine's records and the repository's
/// channel ref: the newest admission that admitted the commit, or with none the newest.
pub fn gather(options: &Options) -> Result<Chain, String> {
    let commit = channel::commit_of(&options.flake, options.commit.as_deref().unwrap_or("HEAD"))?;
    gather_at(options, commit)
}

/// As [`gather`], of the commit `commit` as an admission names it.
pub fn gather_at(options: &Options, commit: String) -> Result<Chain, String> {
    crate::passes::settle(&options.state)?;
    let store = DirectoryStore::new(&options.state);
    let prefix = Name::new(format!("admissions/{}/{commit}", options.target)).map_err(|e| e.to_string())?;
    let mut names = store.list(&prefix).map_err(|e| format!("{prefix}: {e}"))?;
    names.sort_by_key(Name::to_string);
    let again = format!(
        "run provable admit --only-judge {} --rev {commit}, which judges from the passes there are and runs nothing",
        options.target
    );
    if names.is_empty() {
        return Err(format!(
            "no admission of {} at {commit} is in {}; {again}",
            options.target,
            options.state.display()
        ));
    }
    // Run ids sort as time does: the newest that admitted it, else the newest.
    let mut read: Vec<(Name, Admitted)> = vec![];
    let mut unread = vec![];
    for name in names {
        match provable_records::read::<Admitted>(&store, &name) {
            Ok(Some(admission)) => read.push((name, admission)),
            Ok(None) => {}
            Err(error) => unread.push(format!("{name}: {error}")),
        }
    }
    let chosen = read
        .iter()
        .rposition(|(_, admission)| admission.admitted)
        .or(read.len().checked_sub(1));
    let Some(chosen) = chosen else {
        return Err(format!(
            "no admission of {} at {commit} can be read as this provable writes one (an earlier provable's does \
             not name the passes it rests on): {}; {again}",
            options.target,
            unread.join("; ")
        ));
    };
    let (name, admission) = read.swap_remove(chosen);

    // Where the passes of other machines are shared, when that is to be asked: the place
    // and the keys the admission itself names, so what is checked now is what the gate
    // checked then.
    let place = match (options.shared, &admission.shared) {
        (true, Some(shared)) => Some(crate::shared::Place {
            objects: crate::objects::Objects::of(&shared.url)?,
            url: shared.url.clone(),
            // The authority the gate read the cache as, as this machine has it: had by
            // name for this reading, and gone with it.
            reads: match &shared.read_authority {
                Some(authority) => Some(crate::deploy::machine_routes(None)?.acquire(authority).map_err(
                    |refusal| {
                        format!(
                            "the passes are shared in {}, read as the authority {authority}, which this machine \
                                 does not have: {refusal}",
                            shared.url
                        )
                    },
                )?),
                None => None,
            },
            keys: shared.keys.clone(),
            // Only passes are read here, and they name none.
            project: None,
        }),
        _ => None,
    };
    let requirements = admission
        .requirements
        .into_iter()
        .map(|mut required| {
            let pass = required.pass.as_ref().map(|key| {
                let name = Name::new(format!("passes/{key}.json")).map_err(|e| e.to_string());
                let record = name
                    .clone()
                    .and_then(|record| provable_records::read::<Pass>(&store, &record).map_err(|e| e.to_string()));
                // What was seen of it since: this machine's runs of it again, and, asked to,
                // those other machines shared signed.
                let again = Runs::of(&store, key, place.as_ref());
                let seen = again.since();
                let watched = || again.runs.values().filter_map(|recheck| recheck.observed.as_ref());
                let (mut held, mut unread) = match record {
                    Ok(held) => (held, None),
                    Err(why) => (None, Some(why)),
                };
                // A pass that is not here and that the admission took signed is read from
                // where it is shared, its signature checked against the pinned keys. One
                // that cannot be read so is not taken on the admission's word: that was
                // what was asked not to be done.
                let mut read_from = None;
                if let (None, Some(_), Some(place)) = (&held, &required.signed_by, &place) {
                    let taken = name.and_then(|name| place.take(&name)).and_then(|taken| match taken {
                        Some(crate::shared::Taken {
                            record,
                            signed: Some(shared),
                        }) => provable_records::decode::<Pass>(&record)
                            .map(|pass| (pass, shared.public))
                            .map_err(|e| format!("what is shared in {} is not a pass: {e}", place.url)),
                        _ => Err(format!("nothing is shared for it in {}", place.url)),
                    });
                    match taken {
                        Ok((pass, signer)) => {
                            held = Some(pass);
                            required.signed_by = Some(signer);
                            read_from = Some(place.url.clone());
                        }
                        Err(why) => {
                            required.signed_by = None;
                            unread = Some(why);
                        }
                    }
                }
                PassLink {
                    named: key.clone(),
                    // A host check's pass says nothing of confinement; another's that says
                    // nothing was made before passes said, where nothing is known to have
                    // confined it.
                    confined: held.as_ref().and_then(|pass| match required.host {
                        true => None,
                        false => Some(pass.confined.clone().unwrap_or_else(|| "none".into())),
                    }),
                    marks: held.as_ref().and_then(|pass| pass.marks.clone()),
                    run: held.as_ref().map(|pass| pass.run.clone()),
                    held: held.map(|pass| pass.key.to_string()),
                    watched: watched().count(),
                    observed: watched().next_back().cloned(),
                    runs: seen.runs,
                    failed: seen.failed,
                    newest_failed: seen.newest_failed.is_some(),
                    signed_by: required.signed_by.clone(),
                    unread,
                    read_from,
                    elsewhere: again.runs.len() - again.here.len(),
                    unseen: again.unseen.clone(),
                }
            });
            RequirementLink {
                name: format!("{} {}/{}", required.kind, required.system, required.name),
                met: required.met,
                pass,
                said: required.evidence.or(required.why),
            }
        })
        .collect();

    let channel = match &admission.channel_keys {
        None => None,
        Some(keys) => Some(match channel::named(&options.flake, &options.target, &commit, keys)? {
            Some(named) => ChannelLink {
                names: named.names,
                signed: named.signed,
                signed_by: named.signed_by,
                at: Some(named.at),
            },
            None => ChannelLink {
                names: String::new(),
                signed: false,
                signed_by: vec![],
                at: None,
            },
        }),
    };
    Ok(Chain {
        target: options.target.clone(),
        commit,
        admission: name.to_string(),
        admitted: admission.admitted,
        admission_target: admission.target,
        admission_commit: admission.commit,
        requirements,
        require_confined: admission.require_confined,
        channel,
    })
}

/// The chain as a term of `proofs/evidence.lean`, with what this provable judged of it as a
/// statement Lean decides: a file that checks only if Lean's `Chain.complete` says of these
/// records what [`complete`] said. `name` is the definition's name.
pub fn lean_term(chain: &Chain, name: &str) -> String {
    let text = |text: &str| {
        let mut quoted = String::from("\"");
        for character in text.chars() {
            match character {
                '"' => quoted.push_str("\\\""),
                '\\' => quoted.push_str("\\\\"),
                '\n' => quoted.push_str("\\n"),
                other => quoted.push(other),
            }
        }
        quoted.push('"');
        quoted
    };
    let option = |value: &Option<String>| match value {
        Some(value) => format!("some {}", text(value)),
        None => "none".into(),
    };
    let mut out = format!(
        "def {name} : Chain := {{\n  target := {}\n  commit := {}\n  admitted := {}\n  admission_target := {}\n  \
         admission_commit := {}\n  requirements := [",
        text(&chain.target),
        text(&chain.commit),
        chain.admitted,
        text(&chain.admission_target),
        text(&chain.admission_commit)
    );
    for (index, requirement) in chain.requirements.iter().enumerate() {
        let pass = match &requirement.pass {
            None => "none".to_owned(),
            Some(pass) => format!(
                "some {{ named := {}, held := {}, confined := {}, runs := {}, failed := {}, newest_failed := {}, \
                 signed_by := {} }}",
                text(&pass.named),
                option(&pass.held),
                match pass.confined.as_deref() {
                    None => "none",
                    Some("provable") => "some .provable",
                    Some("inherited") => "some .inherited",
                    Some(_) => "some .nothing",
                },
                pass.runs,
                pass.failed,
                pass.newest_failed,
                option(&pass.signed_by)
            ),
        };
        out.push_str(&format!(
            "{}\n    {{ name := {}, met := {}, pass := {pass} }}",
            if index == 0 { "" } else { "," },
            text(&requirement.name),
            requirement.met
        ));
    }
    out.push_str(&format!(
        "]\n  require_confined := {}\n  channel := {} }}\n\nexample : {name}.complete = {} := by decide\n",
        chain.require_confined,
        match &chain.channel {
            None => "none".to_owned(),
            Some(channel) => format!("some ({}, {})", text(&channel.names), channel.signed),
        },
        complete(chain)
    ));
    out
}

/// The first characters of a key: enough to find it by.
fn start(key: &str) -> String {
    key.chars().take(12).collect()
}

/// What `provable show evidence` prints: the chain behind the commit, link by link, then
/// what does not hold.
pub fn said(chain: &Chain) -> Vec<String> {
    let mut lines = vec![
        format!(
            "provable show evidence: {} at {}: {}",
            chain.target,
            chain.commit,
            if complete(chain) { "complete" } else { "not complete" }
        ),
        format!(
            "  {}: {}{}",
            chain.admission,
            if chain.admitted { "admitted" } else { "refused" },
            if chain.require_confined {
                "; the target takes only passes made under provable's own confinement"
            } else {
                ""
            }
        ),
    ];
    for requirement in &chain.requirements {
        let stands = match &requirement.pass {
            None => requirement.said.clone().unwrap_or_default(),
            Some(pass) => pass_said(pass),
        };
        let met = if requirement.met { "met" } else { "not met" };
        lines.push(format!("  {}: {met}; {stands}", requirement.name));
        let Some(pass) = &requirement.pass else { continue };
        lines.extend(pass.observed.as_ref().map(observed_said));
        lines.extend(pass.marks.iter().flat_map(|marks| &marks.seen).map(mark_said));
    }
    lines.extend(passes_said(chain));
    lines.extend(chain.channel.as_ref().map(|channel| channel_said(chain, channel)));
    lines.extend(gaps(chain).iter().map(|gap| format!("  does not hold: {gap}")));
    lines
}

/// One pass: where it was read, and how it ended when it was run again.
fn pass_said(pass: &PassLink) -> String {
    let again = match (pass.runs, pass.failed) {
        (0, _) => "never run again".to_owned(),
        (1, 0) => "ran again once and passed".to_owned(),
        (runs, 0) => format!("ran again {runs} times and passed each"),
        (runs, failed) => {
            let newest = if pass.newest_failed {
                "the newest among them"
            } else {
                "the newest passed"
            };
            format!("ran again {runs} times, {failed} failed, {newest}")
        }
    };
    // Of those, the runs another machine saw, shared signed; and what could not be read of
    // what other machines shared.
    let again = match (pass.elsewhere, &pass.unseen) {
        (0, None) => again,
        (elsewhere, None) => format!("{again} ({elsewhere} of them on another machine, shared signed)"),
        (_, Some(why)) => format!("{again}; what other machines saw of it could not be read: {why}"),
    };
    let named = start(&pass.named);
    match (&pass.held, &pass.signed_by) {
        (Some(_), signer) => format!(
            "pass {named} (run {}) {}, {}; {again}",
            pass.run.as_deref().unwrap_or_default(),
            match (&pass.read_from, signer) {
                (Some(from), Some(signer)) => format!(
                    "made on another machine, read from {from} and its signature by {} checked here",
                    crate::shared::short(signer)
                ),
                _ => "read here".to_owned(),
            },
            match pass.confined.as_deref() {
                Some("provable") => "made under provable's confinement",
                Some("inherited") => "made inside a sandbox around provable",
                Some(_) => "made where nothing confined it",
                None => "a host check's",
            }
        ),
        (None, Some(signer)) => format!(
            "pass {named} not read here: made on another machine, taken signed by {} (--shared reads it and checks that)",
            crate::shared::short(signer)
        ),
        (None, None) => format!("pass {named} is not among this machine's records"),
    }
}

/// What an observer saw of a pass's command, the newest time it was run again watched: the
/// files outside the step's own folders, the store and the system's, by folder.
fn observed_said(observed: &provable_steps::output::Observed) -> String {
    let mut folders: Vec<(&String, &usize)> = observed.outside.iter().collect();
    folders.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let shown: Vec<String> = folders
        .iter()
        .take(6)
        .map(|(folder, opens)| format!("{folder} {opens}"))
        .collect();
    let outside = match shown.is_empty() {
        true => String::new(),
        false => format!(
            " ({}{})",
            shown.join(", "),
            if folders.len() > shown.len() { ", …" } else { "" }
        ),
    };
    let system = observed.system.as_ref().map_or_else(String::new, |system| {
        let build = system.build.as_ref().map(|build| format!(" (build {build})"));
        format!(", {} of the system's{}", system.opens, build.unwrap_or_default())
    });
    let short: Vec<String> = [
        (observed.unresolved > 0).then(|| format!("{} of its opens could not be placed", observed.unresolved)),
        observed.lost.then(|| "events were lost".to_owned()),
        observed.behind.then(|| "the observer was behind".to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(
        "      observed by {} {}: {} processes made {} opens, {} of files that are the machine's own{outside}{system}{}",
        observed.observer,
        observed.version,
        observed.processes,
        observed.opens,
        observed.outside.values().sum::<usize>(),
        match short.is_empty() {
            true => String::new(),
            false => format!("; {}", short.join(", ")),
        }
    )
}

/// Marked data in what a step left: which marker, where in the output it was, and where this
/// machine wrote down that it was planted.
fn mark_said(seen: &crate::marks::Seen) -> String {
    let planted = crate::marks::default_root()
        .and_then(|root| crate::marks::planted(&root, &seen.marker))
        .map_or_else(
            || "planted by nothing this machine wrote down".to_owned(),
            |planted| format!("planted: {planted}"),
        );
    format!(
        "    marked data: marker {} was in its {}, line {} ({planted})",
        start(&seen.marker),
        seen.within,
        seen.line
    )
}

/// Of all the passes: how much was looked through for marked data, so that none seen says
/// something, and how many have a run that an observer watched.
fn passes_said(chain: &Chain) -> Vec<String> {
    let passes: Vec<&PassLink> = chain.requirements.iter().filter_map(|one| one.pass.as_ref()).collect();
    if passes.is_empty() {
        return vec![];
    }
    let scanned: Vec<_> = passes.iter().filter_map(|pass| pass.marks.as_ref()).collect();
    let bytes: u64 = scanned.iter().map(|marks| marks.bytes).sum();
    let watched = passes.iter().filter(|pass| pass.observed.is_some()).count();
    vec![
        format!(
            "  marked data: {} in what the {} steps scanned left ({bytes} bytes of logs, events and outputs){}",
            match scanned.iter().map(|marks| marks.seen.len()).sum::<usize>() {
                0 => "none".to_owned(),
                seen => format!("{seen} seen"),
            },
            scanned.len(),
            match passes.len() - scanned.len() {
                0 => String::new(),
                unscanned =>
                    format!("; {unscanned} passes say nothing of it (not read here, or made before steps were scanned)"),
            }
        ),
        format!(
            "  observed: {watched} of the {} passes have a run of them again that an observer watched{}",
            passes.len(),
            if watched == 0 {
                " (prove --recheck --observe)"
            } else {
                ""
            }
        ),
    ]
}

/// Whether the channel named the commit, and who signed that.
fn channel_said(chain: &Chain, channel: &ChannelLink) -> String {
    let reference = channel::reference(&chain.target);
    let Some(at) = &channel.at else {
        return format!("  {reference}: never published in this repository");
    };
    if channel.names != chain.commit {
        return format!(
            "  {reference}: at {at} it names {}, and no move of it named this commit",
            channel.names
        );
    }
    let signed = match channel.signed {
        false => "not signed by a key the target pins".to_owned(),
        true => {
            // The end of each key: every key of one algorithm begins the same.
            let ends: Vec<String> = channel
                .signed_by
                .iter()
                .filter_map(|key| key.split_once(' '))
                .map(|(algorithm, key)| {
                    let end: String = key.chars().skip(key.chars().count().saturating_sub(12)).collect();
                    format!("{algorithm} …{end}")
                })
                .collect();
            format!("signed as the target pins it, by {}", ends.join(" and "))
        }
    };
    format!("  {reference}: named this commit at {at}, {signed}")
}

/// What `provable show evidence --json` writes: the chain as it was read, whether it is
/// complete, and each gap, for a program to read as the lines are for a person.
pub fn json(chain: &Chain) -> serde_json::Value {
    serde_json::json!({
        "schema": "provable.evidence.v1",
        "complete": complete(chain),
        "gaps": gaps(chain),
        "chain": chain,
    })
}

/// A Lean file of one gathered chain: see [`lean_term`]. It imports the model, so it is
/// checked with `proofs/evidence.lean` compiled where Lean looks.
pub fn lean(chain: &Chain) -> String {
    format!(
        "/-\nThe records behind {} at {}, as provable show evidence gathered them from\n{}.\nLean decides whether the \
         chain is complete, by the definition the theorems of evidence.lean are about.\n-/\nimport evidence\nopen \
         Provable\n\n{}",
        chain.target,
        chain.commit,
        chain.admission,
        lean_term(chain, "gathered")
    )
}
