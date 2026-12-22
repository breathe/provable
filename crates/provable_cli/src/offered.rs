//! What a channel offers a deployment, read where the channel is published.
//!
//! A deployment is usually told what it wants by the configuration that declares it: a
//! switch names the path and the commit that offered it (`provable deploy want --path`).
//! That cannot say what a machine's own configuration is to be, since the configuration
//! that would say it is the thing wanted. So a deployment may instead name a channel
//! (`provable deploy want --channel URL --offer NAME`): what it wants is then whatever the
//! target's channel there offers this system under that name, at the newest commit its
//! gate admitted. No lock file is moved and nothing is evaluated: the record names a store
//! path, and the deployment fetches it and calls its command with it.
//!
//! The channel is believed as a deployment believes one. Its commit carries the signatures
//! the deployment pins, and it comes after the commit last accepted, by Git's history and,
//! where a co-signing key is pinned, by the co-signed count of the channel's moves: whoever
//! can write the ref can neither offer what no gate admitted nor lead the machine back.
//! What was accepted is kept in a small repository in the deployment's folder
//! (`channel.git`), which holds the channel's commits and nothing they name.

use crate::channel::Channel;
use std::path::Path;

/// The channel a deployment reads what it wants from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct From {
    /// The Git repository the channel is published in, as Git fetches it.
    pub url: String,
    /// The project whose channel it is, which the record must name; none: any is believed.
    pub project: Option<String>,
    pub target: String,
    /// The offer's name in the channel's record.
    pub offer: String,
    /// The system whose offers are read.
    pub system: String,
    /// The keys pinned for the channel: SSH public keys and co-signing keys (`mldsa65 …`).
    pub signed_by: Vec<String>,
}

/// What the channel offers now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    /// The admitted commit the record names.
    pub commit: String,
    /// The channel's own commit that holds the record.
    pub at: String,
    /// The offer's store path.
    pub path: String,
    /// The binary cache the record says holds it, when it says.
    pub binary_cache: Option<String>,
    /// The hash of what the path holds, as the record names it, when it names one.
    pub nar_hash: Option<String>,
}

/// The ref, in the deployment's own repository, of the channel commit last accepted.
const ACCEPTED: &str = "refs/provable/accepted";
/// And of the one being read.
const READING: &str = "refs/provable/reading";

fn git(dir: &Path, arguments: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", arguments.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} ended with {}: {}",
            arguments.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Whether `wanted`, which the channel accepted into `dir` names, is `commit` or was admitted
/// after it, as the channel's own commits say: they are the admitted commits in order. A
/// commit no move of the channel named is not known, though a later one may hold it. `commit`
/// may be the beginning of one's id.
pub fn came_to(dir: &Path, commit: &str, wanted: &str) -> Result<bool, String> {
    let holding = dir.join("channel.git");
    if commit.len() < 7 || !holding.is_dir() {
        return Ok(false);
    }
    let names = |at: &str| -> Result<String, String> {
        let record = git(&holding, &["show", &format!("{at}:channel.json")])?;
        Channel::decode(record.as_bytes())
            .map(|channel| channel.commit)
            .map_err(|e| format!("{} at {at}: {e}", holding.display()))
    };
    // A move is accepted a moment before what it offers is wanted: until then what is wanted
    // is an earlier commit, of which this channel's end says nothing.
    if git(&holding, &["rev-parse", "--verify", "--quiet", ACCEPTED]).is_err() || names(ACCEPTED)? != wanted {
        return Ok(false);
    }
    // The moves whose record gained or lost the name, of which one that names it is enough.
    let moves = git(
        &holding,
        &[
            "-c",
            "log.showRoot=true",
            "log",
            "--format=%H",
            &format!("-S{commit}"),
            ACCEPTED,
            "--",
            "channel.json",
        ],
    )?;
    for at in moves.lines() {
        if names(at)?.starts_with(commit) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What `from` offers now, read into the deployment's folder `dir` and accepted: `None`
/// when the channel has not been published there. An error is why nothing was accepted,
/// in words for whoever reads the deployment's status.
pub fn read(dir: &Path, from: &From) -> Result<Option<Offered>, String> {
    let reference = crate::channel::reference(&from.target);
    let url = &from.url;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let holding = dir.join("channel.git");
    if !holding.is_dir() {
        git(dir, &["init", "--quiet", "--bare", &holding.display().to_string()])?;
    }
    let named = git(&holding, &["ls-remote", url, &reference])?;
    let Some(at) = named.split_whitespace().next().map(str::to_owned) else {
        return Ok(None);
    };
    // A look that finds the channel where it was fetches nothing.
    if git(&holding, &["cat-file", "-e", &format!("{at}^{{commit}}")]).is_err() {
        git(&holding, &["fetch", "--quiet", url, &format!("+{reference}:{READING}")])?;
        if git(&holding, &["rev-parse", READING])? != at {
            return Err(format!("{reference} of {url} moved while it was being read"));
        }
    }
    let names = format!("{reference} of {url} names {at}");
    if let Some(why) = crate::channel::not_signed(&holding, &from.target, &at, &from.signed_by)? {
        return Err(format!("{names}, which {why} (signedBy); not deploying it"));
    }
    // Forward only, as the gate moves it.
    let accepted = git(&holding, &["rev-parse", "--verify", "--quiet", ACCEPTED]).ok();
    if let Some(accepted) = accepted.as_deref().filter(|accepted| *accepted != at) {
        if git(&holding, &["merge-base", "--is-ancestor", accepted, &at]).is_err() {
            return Err(format!(
                "{names}, which does not come after {accepted}, the commit last accepted; not deploying it (to \
                 accept it all the same, remove {})",
                holding.display()
            ));
        }
        // And by the co-signed count, which only a later move has more of.
        let moves = |commit: &str| crate::channel::cosignature(&holding, commit).map(|held| held.moves);
        if let (Some(before), Some(now)) = (moves(accepted), moves(&at))
            && now <= before
        {
            return Err(format!(
                "{names}, co-signed as move {now} of the channel, and move {before} was accepted already; not \
                 deploying it (to accept it all the same, remove {})",
                holding.display()
            ));
        }
    }
    let record = git(&holding, &["show", &format!("{at}:channel.json")])?;
    let channel = Channel::decode(record.as_bytes()).map_err(|e| format!("{reference} at {at}: {e}"))?;
    if let Some(why) = crate::project::refused(from.project.as_deref(), channel.project.as_deref()) {
        return Err(format!("{names}, which {why} (project); not deploying it"));
    }
    let offers = channel.systems.get(&from.system).map(|system| &system.offers);
    let Some(offer) = offers.and_then(|offers| offers.get(&from.offer)) else {
        let there: Vec<&str> = offers
            .map(|offers| offers.keys().map(String::as_str).collect())
            .unwrap_or_default();
        return Err(format!(
            "{names} (the admitted commit {}), which offers {} no {:?}; it offers: {}",
            channel.commit,
            from.system,
            from.offer,
            match there.is_empty() {
                true => "nothing".to_owned(),
                false => there.join(", "),
            }
        ));
    };
    let binary_cache = match offer {
        crate::channel::Offer::Build { binary_cache, .. } if !binary_cache.is_empty() => Some(binary_cache.clone()),
        _ => None,
    };
    git(&holding, &["update-ref", ACCEPTED, &at])?;
    Ok(Some(Offered {
        commit: channel.commit,
        path: offer.path().clone(),
        nar_hash: offer.nar_hash().map(str::to_owned),
        binary_cache,
        at,
    }))
}
