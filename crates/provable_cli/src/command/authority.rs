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
        if let Some(authority) = target.signer()
            && let Ok(public) = routes.public_key(authority)
            && let Ok(Some((at, _))) = channel::current(flake, name)
            && signed::signed_by(flake, &at, &[public]).unwrap_or(false)
        {
            let when = provable_supervise::git::git(flake, &["log", "-1", "--format=%cI", &at]).unwrap_or_default();
            uses.insert(
                authority.to_owned(),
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

/// The keys the target `name` declares, and the authorities that sign for it, each by the
/// list its public key is to be one of.
fn declared_by_target(declared: &mut Declared, name: &str, target: &Target) {
    let attribute = |what: &str| format!("provable.targets.{name}.{what}");
    let sign = [
        (target.signer(), "channel.keys"),
        (target.cosigner(), "channel.keys"),
        (target.pass_signer(), "passKeys"),
    ];
    for (authority, list) in sign {
        declared.authorities.extend(authority.map(|authority| Use {
            authority: authority.to_owned(),
            by: attribute(list),
            algorithm: None,
        }));
    }
    // A target that publishes a channel and pins no key for it publishes it unsigned.
    if target.publishes().is_some() && target.keys().is_empty() {
        declared.unpinned.push(attribute("channel.keys"));
    }
    for (keys, list) in [(target.keys(), "channel.keys"), (&target.pass_keys[..], "passKeys")] {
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

#[cfg(test)]
mod tests {
    use super::*;
    use provable_judgement::declared::{Channel, ChannelSource};

    /// A target lists keys and names no authority, and the audit says which of the machine's
    /// own sign for it: the SSH key where the channel lists one, the post-quantum key where
    /// the channel or the passes list one, and neither where nothing is listed. Only a channel
    /// that is published is said to be unsigned.
    #[test]
    fn the_audit_names_the_authority_each_list_of_keys_is_signed_by() {
        let audited = |source: Option<ChannelSource>, channel: Option<&[&str]>, passes: &[&str]| {
            let list = |keys: &[&str]| keys.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>();
            let channel = channel.map(|keys| Channel {
                keys: list(keys),
                source,
                ..Default::default()
            });
            let target = Target {
                channel,
                pass_keys: list(passes),
                ..Default::default()
            };
            let mut declared = Declared::default();
            declared_by_target(&mut declared, "main", &target);
            let uses = declared.authorities.into_iter();
            let uses: Vec<String> = uses.map(|used| format!("{} {}", used.authority, used.by)).collect();
            (uses, declared.unpinned)
        };
        let named =
            |channel: Option<&[&str]>, passes: &[&str]| audited(Some(ChannelSource::default()), channel, passes);
        let (ssh, mldsa) = ("ssh-ed25519 AAAA", "mldsa65 BBBB");
        let channel = "provable.targets.main.channel.keys";
        let signed = format!("this-machine {channel}");
        let cosigned = format!("this-machine-pq {channel}");
        let shared = "this-machine-pq provable.targets.main.passKeys".to_owned();
        assert_eq!(named(None, &[]), (vec![], vec![]));
        assert_eq!(named(Some(&[]), &[]), (vec![], vec![channel.to_owned()]));
        assert_eq!(named(Some(&[ssh]), &[]), (vec![signed.clone()], vec![]));
        assert_eq!(audited(None, Some(&[]), &[]), (vec![], vec![]));
        assert_eq!(
            named(Some(&[ssh, mldsa]), &[mldsa]),
            (vec![signed, cosigned, shared.clone()], vec![])
        );
        assert_eq!(named(None, &[mldsa]), (vec![shared], vec![]));
    }
}
