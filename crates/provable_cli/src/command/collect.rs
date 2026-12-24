//! `machine gc`: collecting the store and a binary cache.

use crate::NOT_NOW;
use provable_cli::asked::CollectedCache;
use provable_cli::deploy::machine_routes;
use provable_cli::{eprintln, println};

/// Collect the binary cache `collected` when its collection is due (docs/design.md, What the
/// binary cache keeps), and say what it came to; its exit code: 0 when it collected, or
/// nothing was due, or nothing could be deleted yet; 1 when it failed.
pub fn collect_binary_cache(cache: &std::path::Path, collected: &CollectedCache) -> u8 {
    use provable_cli::holds;
    let now = std::time::SystemTime::now();
    let url = &collected.url;
    if !holds::due(cache, url, now) {
        println!("provable gc: {url}: no collection due: one ran less than a day ago");
        return 0;
    }
    let with = match &collected.authority {
        None => None,
        Some(name) => match machine_routes(collected.routes.as_deref())
            .and_then(|routes| routes.acquire(name).map_err(|refusal| refusal.to_string()))
        {
            Ok(with) => Some(with),
            Err(why) => {
                eprintln!("provable gc: {url}: not collected: the authority {name}: {why}");
                return 1;
            }
        },
    };
    let collection = provable_cli::objects::Objects::of(url)
        .and_then(|objects| holds::collect(cache, url, &objects, with.as_ref(), now));
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30));
    match collection {
        Ok(c) => {
            let lapsed = c.holds.iter().filter(|held| held.lapsed).count();
            println!(
                "provable gc: {url}: {} holds files ({lapsed} lapsed) hold {} of its {} paths; {} younger than the grace are kept",
                c.holds.len(),
                c.held,
                c.paths,
                c.young
            );
            match (c.deleting, c.collectable) {
                (_, 0) => println!("provable gc: {url}: nothing to delete"),
                (true, n) => println!("provable gc: {url}: deleted {n} paths ({})", gib(c.collectable_bytes)),
                (false, n) => println!(
                    "provable gc: {url}: would delete {n} paths ({}), and deletes nothing until holds files have been seen for {} days{}",
                    gib(c.collectable_bytes),
                    holds::LAPSE.as_secs() / 86_400,
                    match &c.holds_since {
                        Some(since) => format!(" (since {since})"),
                        None => " (none has been seen)".into(),
                    }
                ),
            }
            for error in &c.errors {
                eprintln!("provable gc: {url}: {error}");
            }
            u8::from(!c.errors.is_empty())
        }
        Err(why) => {
            eprintln!("provable gc: {url}: not collected: {why}");
            1
        }
    }
}

/// Say what a look at the store came to (`provable machine gc`, and `provable prove --due` after its
/// checks), as `command`; and its exit code: 0 when it collected or nothing was due,
/// [`NOT_NOW`] when runs held the store, 1 when it failed.
pub fn say_collection(looked: Result<provable_cli::collect::Looked, String>, command: &str) -> u8 {
    use provable_cli::collect::{Due, Looked};
    let gib = |bytes: Option<u64>| {
        bytes
            .map(|bytes| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30)))
            .unwrap_or_else(|| "?".into())
    };
    match looked {
        Ok(Looked::NotDue { last }) => {
            println!(
                "provable {command}: no garbage collection due: nothing let go since the last, which ended {last}"
            );
            0
        }
        Ok(Looked::NotNow { due, held_by }) => {
            let why = match due {
                Due::First => "none has run here".to_owned(),
                Due::Released { releases, since } => format!("{releases} releases since {since}"),
                Due::Not { .. } => "asked".to_owned(),
            };
            println!(
                "provable {command}: garbage collection due ({why}), not now: runs hold the store ({})",
                held_by.join("; ")
            );
            NOT_NOW
        }
        Ok(Looked::Collected(collection)) => match &collection.error {
            None => {
                println!(
                    "provable {command}: collected the store ({}) in {:.1}s: {}; free {} -> {}",
                    collection.why,
                    collection.seconds,
                    collection.said,
                    gib(collection.free_before),
                    gib(collection.free_after),
                );
                0
            }
            Some(error) => {
                eprintln!("provable {command}: garbage collection failed: {error}");
                1
            }
        },
        Err(error) => {
            eprintln!("provable {command}: the store was not looked at: {error}");
            1
        }
    }
}
