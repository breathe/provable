//! Bringing a deployment's path into this machine's Nix store, and holding it there.

use std::fs;
use std::path::Path;

/// Hold a path that just verified in the Nix store, and the one that verified before it: what
/// [`undo`] goes back to. Each deployment holds these two and lets earlier ones go.
pub(super) fn hold_verified(dir: &Path, path: &str) -> Result<(), String> {
    let Some(whole) = store_path(path).filter(|whole| Path::new(whole).exists()) else {
        return Ok(());
    };
    let (newest, before) = (dir.join("verified"), dir.join("verified_before"));
    match fs::read_link(&newest) {
        Ok(held) if held == Path::new(&whole) => return Ok(()),
        Ok(held) if held.exists() => hold_in_store(&held.display().to_string(), &before)?,
        _ => {}
    }
    hold_in_store(&whole, &newest)
}

/// The command that copies `whole` from the Nix store `from` into this machine's: Nix
/// itself, or, read as an authority, Nix as this program gives that authority to one
/// command (`provable authority with`), which unseals it for the copy and no longer.
pub fn fetch_command(
    provable: &str,
    from: &str,
    whole: &str,
    authority: Option<&str>,
    routes: Option<&str>,
) -> Vec<String> {
    let copy = [
        "nix",
        "--extra-experimental-features",
        "nix-command",
        "copy",
        "--from",
        from,
        whole,
    ];
    let mut command: Vec<String> = match authority {
        None => vec![],
        Some(authority) => {
            let mut with = vec![provable.to_owned(), "authority".into(), "with".into(), authority.into()];
            if let Some(routes) = routes {
                with.extend(["--routes".to_owned(), routes.to_owned()]);
            }
            with.push("--".into());
            with
        }
    };
    command.extend(copy.map(str::to_owned));
    command
}

/// What brings a wanted path into this machine's store and holds it there: the store it
/// is fetched from, the path, and the deployment's folder, where what holds it is kept.
/// Its answer is the hash of what the path holds, as this machine's store records it.
pub type Fetch<'a> = &'a dyn Fn(&str, &str, &Path) -> Result<String, String>;

/// The top of a store path: the store's folder and the one name under it.
pub(super) fn store_path(path: &str) -> Option<String> {
    let name = path.strip_prefix("/nix/store/")?.split('/').next()?;
    (!name.is_empty()).then(|| format!("/nix/store/{name}"))
}

/// Run one of Nix's programs; the error is the last thing it said.
fn nix_ran(program: &str, arguments: &[&str]) -> Result<(), String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("it said nothing")
            .trim()
            .to_owned()),
    }
}

/// Hold the store path `whole` by the link `held`, a root of the garbage collector's.
fn hold_in_store(whole: &str, held: &Path) -> Result<(), String> {
    nix_ran(
        "nix-store",
        &["--realise", whole, "--add-root", &held.display().to_string()],
    )
    .map_err(|why| format!("{whole} could not be held by {}: {why}", held.display()))
}

/// Fetch `path` from the Nix store `from` when it is not in this machine's, and hold it:
/// `<folder>/fetched` is a root of the garbage collector's for it, one for the deployment,
/// which moves with what is wanted, so what was held before is let go. Nix checks what it
/// fetches against the keys the machine trusts.
pub(crate) fn held_here(
    from: &str,
    path: &str,
    folder: &Path,
    authority: Option<&str>,
    routes: Option<&str>,
) -> Result<String, String> {
    let whole = store_path(path).ok_or_else(|| format!("{path} is not a path in the Nix store"))?;
    // The store, held shared from the copy, which leaves the path unrooted, until it is
    // held: no collection runs between.
    let _store = crate::cache::CacheConfig::default_root()
        .and_then(|cache| crate::check::held_store("/nix/store", &cache, &format!("deployment fetching {whole}")));
    if !Path::new(&whole).exists() {
        let provable = std::env::current_exe()
            .map_err(|e| format!("provable's own executable cannot be named: {e}"))?
            .display()
            .to_string();
        let command = fetch_command(&provable, from, &whole, authority, routes);
        let arguments: Vec<&str> = command[1..].iter().map(String::as_str).collect();
        nix_ran(&command[0], &arguments).map_err(|why| {
            let read = authority.map_or(String::new(), |authority| format!(" as the authority {authority}"));
            format!("{whole} is not in this machine's store and could not be fetched from {from}{read}: {why}")
        })?;
    }
    // Not `held`: that is what a command holds for an approval.
    hold_in_store(&whole, &folder.join("fetched"))?;
    // What the store records the path holds, which it checked when the path came in.
    use crate::nix::Nix as _;
    crate::nix::NixCli
        .nar_hashes(None, std::slice::from_ref(&whole), None)
        .and_then(|hashes| {
            hashes
                .get(&whole)
                .cloned()
                .ok_or_else(|| format!("this machine's store says nothing of what {whole} holds"))
        })
}
