//! `authority`: the keys and secrets this machine acts with.

use crate::{Done, status_of, zero_if};
use provable_cli::deploy::machine_routes;
use provable_cli::nix::{Nix, NixCli};
use provable_cli::{print, println};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Seal the secret on standard input into `out`, or make a hardware key and keep its handle
/// there, with the machine's helper: the one given, or the one its routes file names. What
/// to write in the routes file for it is printed.
pub fn authority(
    make_key: bool,
    algorithm: Option<&str>,
    presence: bool,
    helper: Option<PathBuf>,
    out: &std::path::Path,
) -> Result<(), String> {
    use std::io::Read;
    let helper = match helper {
        Some(program) => provable_trust::hardware::Helper { program },
        None => machine_routes(None)?
            .helper
            .ok_or("no helper: give --helper PROGRAM, or name in PROVABLE_AUTHORITIES a routes file that has one")?,
    };
    let out = std::path::absolute(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let form = if make_key {
        let (handle, public) = match (algorithm, presence) {
            (Some(algorithm), true) => helper.make_key_asking(algorithm)?,
            (Some(algorithm), false) => helper.make_key_of(algorithm)?,
            (None, _) => helper.make_key()?,
        };
        provable_trust::hardware::keep(&out, handle.as_bytes())?;
        println!("{public}");
        "hardware"
    } else {
        let mut secret = vec![];
        std::io::stdin()
            .read_to_end(&mut secret)
            .map_err(|e| format!("the secret on standard input: {e}"))?;
        provable_trust::hardware::keep(&out, &helper.seal(&secret)?)?;
        "sealed"
    };
    println!("{}", serde_json::json!({ "form": form, "source": out }));
    Ok(())
}

/// Run `command` with the authority `name` as its only credentials for an S3-compatible
/// store, had for as long as the command runs; its exit status.
pub fn authority_with(name: &str, routes: Option<&str>, command: &[String]) -> Result<ExitCode, String> {
    let acquired = machine_routes(routes)?
        .acquire(name)
        .map_err(|refusal| refusal.to_string())?;
    let mut child = std::process::Command::new(&command[0]);
    child.args(&command[1..]);
    provable_trust::deliver(&mut child, Some(&acquired));
    let status = child.status().map_err(|e| format!("{}: {e}", command[0]))?;
    // Held until here: a sealed secret is there for the command and gone after it.
    drop(acquired);
    Ok(status_of(status))
}

/// What this machine can act as, beside what the flake at `flake` asks for and what the steps
/// recorded under `state` used: printed, and nothing changed.
pub fn authority_audit(routes: Option<&str>, flake: &std::path::Path, state: Option<PathBuf>) -> Result<usize, String> {
    use provable_cli::audit::{Declared, Use, audit, last_uses};
    use provable_cli::nix::Nix;
    let routes = machine_routes(routes)?;
    let nix = provable_cli::nix::NixCli;
    let reference = nix.resolve(flake)?.reference;
    let mut declared = Declared::default();
    for (name, target) in nix.targets(&reference)? {
        let has_channel = target.has_channel();
        for (authority, by) in [
            (target.channel_authority, "channelAuthority"),
            (target.channel_cosigner, "channelCosigner"),
            (target.pass_authority, "passAuthority"),
        ] {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.targets.{name}.{by}"),
                    algorithm: None,
                });
            }
        }
        let list = format!("provable.targets.{name}.channelKeys");
        // A target that publishes a channel and pins no key for it publishes it unsigned.
        if has_channel && target.channel_keys.is_empty() {
            declared.unpinned.push(list.clone());
        }
        declared
            .keys
            .extend(target.channel_keys.into_iter().map(|key| (list.clone(), key)));
        let list = format!("provable.targets.{name}.passKeys");
        declared
            .keys
            .extend(target.pass_keys.into_iter().map(|key| (list.clone(), key)));
    }
    if let Some(cache) = nix.builds(&reference, &nix.system()?)?.binary_cache {
        let uses = [
            (cache.read_authority, "readAuthority", None),
            (cache.write_authority, "writeAuthority", None),
            (
                cache.sign_authority,
                "signAuthority",
                Some("ed25519 (a Nix signing key)"),
            ),
        ];
        for (authority, by, algorithm) in uses {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.binaryCache.{by}"),
                    algorithm: algorithm.map(str::to_owned),
                });
            }
        }
        let list = "provable.binaryCache.publicKeys".to_owned();
        declared
            .keys
            .extend(cache.public_keys.into_iter().map(|key| (list.clone(), key)));
    }
    let state = state.unwrap_or_else(|| flake.join(".provable"));
    let (mut uses, unread) = last_uses(&state);
    // A channel's signature is on the channel's own commit, not on a step: the newest commit
    // of each channel says whether its authority signed it, and when.
    for (name, target) in nix.targets(&reference)? {
        let Some(authority) = &target.channel_authority else {
            continue;
        };
        let Ok(public) = routes.public_key(authority) else {
            continue;
        };
        let Ok(Some((at, _))) = provable_cli::channel::current(flake, &name) else {
            continue;
        };
        if provable_cli::channel::signed_by(flake, &at, &[public]).unwrap_or(false) {
            let when = provable_cli::git::git(flake, &["log", "-1", "--format=%cI", &at]).unwrap_or_default();
            uses.insert(
                authority.clone(),
                (when, format!("{} at {at}", provable_cli::channel::reference(&name))),
            );
        }
    }
    let variables: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    let report = audit(&routes, &declared, &uses, &variables, &|authority| {
        routes.public_key(authority)
    });
    print!("{report}");
    if let Some(unread) = unread.said() {
        println!("last used, as far as the records could be read: {unread}");
    }
    Ok(report.replaceable.len())
}

pub fn authority_sync(flake: &Path, routes: Option<&str>, machine: &str, keys_only: bool) -> Done {
    let reference = NixCli.resolve(flake)?.reference;
    let declared = provable_cli::authorities::declared(&NixCli, &reference)?;
    let routes = machine_routes(routes)?;
    let synced = match keys_only {
        true => provable_cli::authorities::make_keys(flake, &declared, machine, &routes),
        false => provable_cli::authorities::sync(flake, &declared, machine, &routes),
    }?;
    for one in &synced {
        println!(
            "provable authority sync: {} {}: {}",
            one.authority, one.what, one.public
        );
    }
    Ok(zero_if(synced.iter().all(|one| one.what != "differs")))
}
