//! Whether a pass still stands for a requirement: the judgement of one pass and of what has
//! been seen of its key since.
//!
//! A pass says a check passed once under a key, and reuse predicts it would again. Each run
//! of the check again under that key is a measurement of the prediction, and the newest
//! decides. A caller finds the pass and those runs, here or where another machine shared
//! them; what they come to is decided here, where nothing can run.

use crate::{Key, Pass, Reason, Requirement, Reuse, pass_name};
use std::collections::BTreeSet;

/// What runs of a check again under a key come to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Since {
    /// How many times it ran again, and how many of those its command failed.
    pub runs: usize,
    pub failed: usize,
    /// The newest of those runs, when its command failed: the freshest evidence says the
    /// check does not pass under this key, so its pass is not taken until it passes again.
    pub newest_failed: Option<String>,
}

/// What runs of a pass again come to, each given as its run and whether it ended as the
/// pass says, in the order they began. The newest decides: a failure followed by a run that
/// agreed is a debt and not a refusal.
pub fn since(runs: impl Iterator<Item = (String, bool)>) -> Since {
    let mut seen = Since::default();
    for (run, agreed) in runs {
        seen.runs += 1;
        seen.failed += usize::from(!agreed);
        seen.newest_failed = (!agreed).then_some(run);
    }
    seen
}

/// The start of a public key, to say which one.
pub fn short(public: &str) -> String {
    let start: String = public.chars().take(12).collect();
    format!("{start}…")
}

/// A pass found for a required check, and what a judgement of it reads.
pub struct Found<'a> {
    /// The check, as the requirement names it.
    pub check: &'a str,
    pub key: &'a Key,
    pub pass: &'a Pass,
    /// Every run of it again under the key, this machine's and those shared.
    pub since: &'a Since,
    /// The runs among them that this machine made.
    pub here: &'a BTreeSet<String>,
    /// Why what another machine saw of a pass taken from it could not be read, when it
    /// could not.
    pub unseen: Option<&'a str>,
    /// The pinned key that signed the pass, when it was taken from another machine.
    pub signed_by: Option<String>,
    /// Where shared passes are read, by its URL, when they are.
    pub shared_in: Option<&'a str>,
    /// Whether the check is a host check.
    pub host: bool,
    /// Whether the target takes only passes made under provable's own confinement.
    pub require_confined: bool,
}

/// The requirement a required build comes to. A build has no pass: its output paths are
/// its key, and the binary cache holding them, signed by a pinned key, is its evidence.
/// `held` is what the cache said of the entry, or nothing when the commit declares none of
/// that name.
pub fn judge_build(
    system: &str,
    name: &str,
    commit: &str,
    held: Option<&Result<(), String>>,
    cache: &str,
    keys: &[String],
) -> Requirement {
    let (met, evidence, why) = match held {
        None => (
            false,
            None,
            Some(format!("no build entry {name:?} is declared for {system} at {commit}")),
        ),
        Some(Ok(())) => (
            true,
            Some(format!("{cache} holds it, signed by one of {}", keys.join(", "))),
            None,
        ),
        Some(Err(why)) => (false, None, Some(why.clone())),
    };
    Requirement {
        kind: "build".into(),
        system: system.to_owned(),
        name: name.to_owned(),
        met,
        evidence,
        why,
        ..Default::default()
    }
}

/// No pass was found for a required check, and what a judgement of that reads.
pub struct Missing<'a> {
    pub key: &'a Key,
    /// How the check's key compares with its nearest earlier pass here, or why that could
    /// not be worked out.
    pub explained: Result<Reuse, String>,
    /// Whether its newest run under the key, on this machine, failed.
    pub failed: bool,
    /// The system the check is required of, and the system of this machine.
    pub system: &'a str,
    pub local_system: &'a str,
    /// Where shared passes are read, by its URL, when they are.
    pub shared_in: Option<&'a str>,
    /// Why the passes machines share could not be read, when the target pins keys for them
    /// and they could not.
    pub unshared: Option<&'a str>,
}

/// Why a requirement with no pass is not met.
pub fn judge_missing(unmet: Requirement, missing: &Missing) -> Requirement {
    let mut requirement = unmet;
    let (system, elsewhere) = (missing.system, missing.system != missing.local_system);
    requirement.reason = Some(match missing.failed {
        true => Reason::Failed,
        false if elsewhere && missing.unshared.is_some() => Reason::Unreadable,
        false => Reason::NotRun,
    });
    // A check of another system is compared with nothing here: the nearest pass this
    // machine has is one of its own system, and what differs from it says nothing of why
    // none is shared.
    let explained = match &missing.explained {
        Ok(Reuse::Miss { changed, .. }) if elsewhere && changed.iter().any(|part| part == "system") => {
            Ok(Reuse::FirstRun)
        }
        other => other.clone(),
    };
    requirement.why = Some(match explained {
        // A check of another system has its passes made on a machine of that system: none
        // here does not say it never passed anywhere.
        Ok(Reuse::FirstRun) if elsewhere => match (missing.shared_in, missing.unshared) {
            (Some(shared_in), _) => format!(
                "no pass here, and none shared in {shared_in}: a check of {system} passes on a machine of that system, which shares its passes when it gates"
            ),
            (None, Some(why)) => format!(
                "no pass here: a check of {system} passes on a machine of that system, and the passes machines share could not be read: {why}"
            ),
            _ => format!(
                "no pass here: a check of {system} passes on a machine of that system, and this gate reads the passes in its own state folder only"
            ),
        },
        Ok(Reuse::FirstRun) => match missing.shared_in {
            Some(shared_in) => format!("no pass: it has never passed here, and none is shared in {shared_in}"),
            None => "no pass: it has never passed".into(),
        },
        Ok(reuse) => {
            let summary = reuse.summary();
            let since = summary.strip_prefix("ran: ").unwrap_or(&summary);
            format!("no pass as it is at this commit; since its last pass, {since}")
        }
        Err(error) => format!("no pass under its key {}; {error}", missing.key),
    });
    requirement
}

/// The requirement a found pass comes to: met, standing on the pass, or not met and why.
/// `unmet` is the requirement as it is before anything is known of it.
pub fn judge_pass(unmet: Requirement, found: &Found) -> Requirement {
    let mut requirement = unmet;
    let (pass, seen, key) = (found.pass, found.since, found.key);
    // What another machine saw of a pass taken from it is there and cannot be read: not
    // passed over, since it may say the pass failed.
    if let Some(unseen) = found.unseen {
        requirement.why = Some(format!(
            "its pass was made on another machine, and what was seen of it since cannot be read: {unseen}"
        ));
        requirement.reason = Some(Reason::Unreadable);
        return requirement;
    }
    // The newest run under the key decides. A pass whose latest run failed is no evidence
    // that the check passes: a fresh run would say the same, so refusing costs one run of
    // that check and no more.
    if let Some(failed) = &seen.newest_failed {
        let whose = match found.here.contains(failed) {
            true => String::new(),
            false => format!(
                ", on another machine, which shared it in {}",
                found.shared_in.unwrap_or_default()
            ),
        };
        requirement.why = Some(format!(
            "its newest run under this key failed (run {failed}{whose}), after it passed in run {}: {} of {} \
             runs since its pass failed; run provable prove {} again, and fix what makes it differ",
            pass.run, seen.failed, seen.runs, found.check
        ));
        requirement.reason = Some(Reason::Failed);
        return requirement;
    }
    // A target may take only passes made under provable's own confinement: a pass says how
    // its run was confined, and one made inside another sandbox, or where nothing confines,
    // is true of its key and was held to less.
    if found.require_confined && !found.host && pass.confined.as_deref() != Some("provable") {
        requirement.why = Some(format!(
            "its pass (run {}) was made where {}, and this target takes only passes made under \
             provable's own confinement (requireConfined); run provable prove {} where provable \
             confines it",
            pass.run,
            match pass.confined.as_deref() {
                Some("inherited") => "a sandbox around provable confined the check, not provable's own",
                _ => "nothing confined the check",
            },
            found.check
        ));
        return requirement;
    }
    requirement.met = true;
    requirement.pass = Some(key.to_string());
    requirement.signed_by = found.signed_by.clone();
    requirement.host = found.host;
    let mut evidence = match (&found.signed_by, found.shared_in) {
        (Some(signer), Some(shared_in)) => format!(
            "{} (run {}), made on another machine: shared in {shared_in}, signed by mldsa65 {}",
            pass_name(key),
            pass.run,
            short(signer)
        ),
        _ => format!("{} (run {})", pass_name(key), pass.run),
    };
    // A debt, said and not a refusal: it has failed under this key, and passed since.
    if seen.failed > 0 {
        let elsewhere = seen.runs.saturating_sub(found.here.len());
        evidence.push_str(&format!(
            "; of {} runs under this key since{}, {} failed and the newest passed",
            seen.runs,
            match elsewhere {
                0 => String::new(),
                elsewhere => format!(" ({elsewhere} seen on another machine)"),
            },
            seen.failed
        ));
    }
    requirement.evidence = Some(evidence);
    requirement
}
