//! `mark`: marked data, planted and looked for.

use crate::Done;
use provable_cli::{eprintln, println};
use std::path::PathBuf;
use std::process::ExitCode;

pub fn mark(what: &str, marks: PathBuf, planted: Option<String>, files: Vec<PathBuf>) -> Done {
    use provable_observation::marks;
    let short = |marker: &str| marker.chars().take(12).collect::<String>();
    let done = match what {
        // The marker is printed once, here, for whoever plants it; what is kept is
        // its hash and where they said it went.
        "new" => marks::new().and_then(|marker| {
            let said = planted.as_deref().unwrap_or("not said");
            let written = marks::register(&marks, &marker, said, None)?;
            println!("{marker}");
            eprintln!(
                "provable mark: marker {} written down as planted: {said}",
                short(&written.marker)
            );
            Ok(0)
        }),
        "plant" => marks::plant(&marks, &files[0], planted.as_deref()).map(|written| {
            println!(
                "provable mark: marker {} planted: {}",
                short(&written.marker),
                written.planted
            );
            0
        }),
        "list" => {
            let registered = marks::registered(&marks);
            for marker in &registered {
                println!(
                    "{} planted {}: {}{}",
                    short(&marker.marker),
                    marker.at,
                    marker.planted,
                    match marks::in_place(marker) {
                        Some(true) => "; in place",
                        Some(false) => "; no longer in its file",
                        None => "",
                    }
                );
            }
            if registered.is_empty() {
                println!("provable mark: none written down in {}", marks.display());
            }
            Ok(0)
        }
        _ if files.iter().any(|file| !file.is_file()) => Err(format!(
            "{} is not a file",
            files.iter().find(|file| !file.is_file()).expect("one is not").display()
        )),
        _ => {
            // Each file by its own path; what is seen is said with where this
            // machine wrote down that it was planted, when it did.
            let named: Vec<(String, &PathBuf)> = files.iter().map(|file| (file.display().to_string(), file)).collect();
            let asked: Vec<(&str, &std::path::Path)> = named
                .iter()
                .map(|(name, file)| (name.as_str(), file.as_path()))
                .collect();
            let scanned = marks::scan(&asked);
            let seen: Vec<serde_json::Value> = scanned
                .seen
                .iter()
                .map(|seen| {
                    let mut said = serde_json::to_value(seen).unwrap_or_default();
                    said["planted"] = marks::planted(&marks, &seen.marker).into();
                    said
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({ "scanned": scanned.scanned, "bytes": scanned.bytes, "seen": seen, "unread": scanned.unread })
            );
            match (scanned.unread.is_empty(), scanned.seen.is_empty()) {
                (false, _) => Ok(2),
                (true, false) => Ok(1),
                (true, true) => Ok(0),
            }
        }
    };
    done.map(ExitCode::from)
}
