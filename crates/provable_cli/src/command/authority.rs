//! `authority`: the keys and secrets this machine acts with.

use crate::{Done, ended, status_of, zero_if};
use provable_cli::asked::AuthorityAsked;
use provable_cli::deploy::machine_routes;
use provable_cli::nix::{Nix, NixCli};
use provable_cli::{authorities, print, println};
use provable_judgement::declared::DeclaredCache;
use provable_judgement::declared::Target;
use provable_observation::audit::{Declared, Use, last_uses};
use provable_observation::{channel, signed};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn command(asked: AuthorityAsked) -> ExitCode {
    match asked {
        AuthorityAsked::Make {
            make_key,
            algorithm,
            presence,
            helper,
            out,
        } => ended(
            "authority",
            make(make_key, algorithm.as_deref(), presence, helper, &out),
        ),
        AuthorityAsked::With { name, routes, command } => ended("authority", with(&name, routes.as_deref(), &command)),
        AuthorityAsked::Git { name, routes, asked } => ended(
            "authority git",
            machine_routes(routes.as_deref())
                .and_then(|routes| provable_effect::signing::sign_for_git(&routes, &name, &asked))
                .map(|code| ExitCode::from(u8::try_from(code).unwrap_or(1))),
        ),
        AuthorityAsked::Sync {
            flake,
            routes,
            machine,
            keys_only,
        } => ended("authority sync", sync(&flake, routes.as_deref(), &machine, keys_only)),
        AuthorityAsked::Endorse {
            flake,
            routes,
            name,
            by,
        } => ended("authority endorse", endorse(&flake, routes.as_deref(), &name, &by)),
        AuthorityAsked::Jwk { name, routes } => ended("authority jwk", jwk(&name, routes.as_deref())),
        AuthorityAsked::Audit {
            routes,
            flake,
            state,
            check,
        } => ended(
            "authority audit",
            audit(routes.as_deref(), &flake, state).map(|replaceable| zero_if(!check || replaceable == 0)),
        ),
    }
}

fn endorse(flake: &Path, routes: Option<&str>, name: &str, by: &str) -> Done {
    authorities::endorse(flake, name, by, routes)?;
    println!(
        "provable authority endorse: {name} endorsed by {by} in {}",
        flake.join(authorities::LOCK).display()
    );
    Ok(ExitCode::SUCCESS)
}

fn jwk(name: &str, routes: Option<&str>) -> Done {
    let key = provable_trust::vault::jwk(&machine_routes(routes)?.public_key(name)?)?;
    println!("{}", serde_json::json!({ "keys": [key] }));
    Ok(ExitCode::SUCCESS)
}

/// Seal the secret on standard input into `out`, or make a hardware key and keep its handle
/// there, with the machine's helper: the one given, or the one its routes file names. What
/// to write in the routes file for it is printed.
fn make(make_key: bool, algorithm: Option<&str>, presence: bool, helper: Option<PathBuf>, out: &Path) -> Done {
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
    Ok(ExitCode::SUCCESS)
}

/// Run `command` with the authority `name` as its only credentials for an S3-compatible
/// store, had for as long as the command runs; its exit status.
fn with(name: &str, routes: Option<&str>, command: &[String]) -> Done {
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
/// recorded under `state` used: printed, and nothing changed. How many of its mechanisms are
/// replaceable.
fn audit(routes: Option<&str>, flake: &Path, state: Option<PathBuf>) -> Result<usize, String> {
    let routes = machine_routes(routes)?;
    let reference = NixCli.resolve(flake)?.reference;
    let targets = NixCli.targets(&reference)?;
    let mut declared = Declared::default();
    for (name, target) in &targets {
        declared_by_target(&mut declared, name, target);
    }
    if let Some(cache) = NixCli.builds(&reference, &NixCli.system()?)?.binary_cache {
        declared_by_cache(&mut declared, cache);
    }
    let state = state.unwrap_or_else(|| flake.join(".provable"));
    let (mut uses, unread) = last_uses(&state);
    // A channel's signature is on the channel's own commit, not on a step: the newest commit
    // of each channel says whether its authority signed it, and when.
    for (name, target) in &targets {
        if let Some(authority) = &target.channel_authority
            && let Ok(public) = routes.public_key(authority)
            && let Ok(Some((at, _))) = channel::current(flake, name)
            && signed::signed_by(flake, &at, &[public]).unwrap_or(false)
        {
            let when = provable_supervise::git::git(flake, &["log", "-1", "--format=%cI", &at]).unwrap_or_default();
            uses.insert(
                authority.clone(),
                (when, format!("{} at {at}", channel::reference(name))),
            );
        }
    }
    let variables: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    let report = provable_observation::audit::audit(&routes, &declared, &uses, &variables, &|authority| {
        routes.public_key(authority)
    });
    print!("{report}");
    if let Some(unread) = unread.said() {
        println!("last used, as far as the records could be read: {unread}");
    }
    Ok(report.replaceable.len())
}

/// The authorities and keys the target `name` declares.
fn declared_by_target(declared: &mut Declared, name: &str, target: &Target) {
    let attribute = |what: &str| format!("provable.targets.{name}.{what}");
    let named = [
        (&target.channel_authority, "channelAuthority"),
        (&target.channel_cosigner, "channelCosigner"),
        (&target.pass_authority, "passAuthority"),
    ];
    for (authority, by) in named {
        declared.authorities.extend(authority.clone().map(|authority| Use {
            authority,
            by: attribute(by),
            algorithm: None,
        }));
    }
    // A target that publishes a channel and pins no key for it publishes it unsigned.
    if target.has_channel() && target.channel_keys.is_empty() {
        declared.unpinned.push(attribute("channelKeys"));
    }
    for (keys, list) in [(&target.channel_keys, "channelKeys"), (&target.pass_keys, "passKeys")] {
        let keys = keys.iter().map(|key| (attribute(list), key.clone()));
        declared.keys.extend(keys);
    }
}

/// The authorities and keys the binary cache declares.
fn declared_by_cache(declared: &mut Declared, cache: DeclaredCache) {
    let named = [
        (cache.read_authority, "readAuthority", None),
        (cache.write_authority, "writeAuthority", None),
        (
            cache.sign_authority,
            "signAuthority",
            Some("ed25519 (a Nix signing key)"),
        ),
    ];
    for (authority, by, algorithm) in named {
        declared.authorities.extend(authority.map(|authority| Use {
            authority,
            by: format!("provable.binaryCache.{by}"),
            algorithm: algorithm.map(str::to_owned),
        }));
    }
    let list = "provable.binaryCache.publicKeys";
    let keys = cache.public_keys.into_iter().map(|key| (list.to_owned(), key));
    declared.keys.extend(keys);
}

fn sync(flake: &Path, routes: Option<&str>, machine: &str, keys_only: bool) -> Done {
    let reference = NixCli.resolve(flake)?.reference;
    let declared = authorities::declared(&NixCli, &reference)?;
    let routes = machine_routes(routes)?;
    let synced = match keys_only {
        true => authorities::make_keys(flake, &declared, machine, &routes),
        false => authorities::sync(flake, &declared, machine, &routes),
    }?;
    for one in &synced {
        println!(
            "provable authority sync: {} {}: {}",
            one.authority, one.what, one.public
        );
    }
    Ok(zero_if(synced.iter().all(|one| one.what != "differs")))
}
