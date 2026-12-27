//! What this machine keeps of the channels it publishes: a move of one, and the hold that
//! goes with it. What the channel names now and what it named before are held from garbage
//! collection, and what it lets go is deleted from the store unless something else holds it.

use crate::nix::Nix;
use crate::roots::{Released, mark_used};
use provable_effect::channel::Published;
use provable_effect::refs::Publication;
use provable_judgement::MayLand;
use provable_observation::channel::{Channel, FILE};
use provable_observation::refs::record_at;
use provable_records::digest;
use provable_supervise::git::git;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Publish `channel` ([`provable_effect::channel::publish`]); where that moved it, hold what
/// it names now and named before under `cache`, and delete what it no longer holds.
pub fn publish(
    nix: &dyn Nix,
    flake: &Path,
    cache: &Path,
    may: MayLand,
    channel: &Channel,
    message: &str,
    to: &Publication,
) -> Result<Published, String> {
    let published = provable_effect::channel::publish(flake, may, channel, message, to)?;
    if let Published::Moved { before, .. } = &published {
        let before = before.as_deref().map(|at| record_at::<Channel>(flake, at, FILE));
        let repository = git(flake, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let folder = root(cache, &repository, &channel.target);
        hold(nix, &folder, &nix.system()?, channel, before.transpose()?.as_ref())?;
    }
    Ok(published)
}

/// The root folder of a target's channel in a repository: one for all its checkouts.
pub fn root(cache: &Path, repository: &str, target: &str) -> PathBuf {
    cache
        .join("roots")
        .join(format!("channel-{target}-{}", digest(repository)))
}

/// Every offer of `channel` for `system`, as `<system>-<offer>` and its store path.
fn offers<'a>(channel: &'a Channel, system: &'a str) -> impl Iterator<Item = (String, &'a String)> {
    let local = channel.systems.iter().filter(move |(named, _)| *named == system);
    local.flat_map(|(system, of)| {
        of.offers
            .iter()
            .map(move |(name, offer)| (format!("{system}-{name}"), offer.path()))
    })
}

/// Make `folder` hold the offers of `now` (`current-<system>-<offer>`) and of `before`
/// (`previous-…`), and nothing else; delete from the store what it held and no longer does.
/// An offer of `before` that the store no longer has is not held. Only offers for `system`,
/// this machine's, are held: another system's are not in this store, and the binary cache
/// that holds them is what a machine of that system fetches them from.
fn hold(
    nix: &dyn Nix,
    folder: &Path,
    system: &str,
    now: &Channel,
    before: Option<&Channel>,
) -> Result<Vec<Released>, String> {
    mark_used(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let links = || -> Result<Vec<PathBuf>, String> {
        let mut links = vec![];
        for entry in fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                links.push(path);
            }
        }
        links.sort();
        Ok(links)
    };
    let held: BTreeSet<PathBuf> = links()?.iter().filter_map(|link| fs::read_link(link).ok()).collect();
    for link in links()? {
        fs::remove_file(&link).map_err(|e| format!("{}: {e}", link.display()))?;
    }
    let mut kept = BTreeSet::new();
    for (name, path) in offers(now, system) {
        nix.add_root(&folder.join(format!("current-{name}")), std::slice::from_ref(path))
            .map_err(|e| format!("the channel's offer {path} could not be held: {e}"))?;
        kept.insert(PathBuf::from(path));
    }
    for (name, path) in before.into_iter().flat_map(|before| offers(before, system)) {
        if Path::new(path).exists()
            && nix
                .add_root(&folder.join(format!("previous-{name}")), std::slice::from_ref(path))
                .is_ok()
        {
            kept.insert(PathBuf::from(path));
        }
    }
    Ok(held
        .difference(&kept)
        .map(|path| crate::roots::release(nix, folder.parent().unwrap_or(folder), path, "channel"))
        .collect())
}
