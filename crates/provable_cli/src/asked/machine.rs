//! `provable machine …`, read: a machine's upkeep.

use super::{Request, UPKEEP, cache_root};
use crate::given::Given;
use provable_steps::machine_state;
use std::path::PathBuf;
use std::time::Duration;

/// A service request, and whether whoever asks already holds the service's turn.
pub struct ServiceAsked {
    pub request: ServiceRequest,
    pub holding: bool,
}

/// `provable machine service …`.
pub enum ServiceRequest {
    Restart {
        label: String,
        plist: PathBuf,
        installed: Option<PathBuf>,
        domain: Option<String>,
        /// How long after it starts it must still be running, when it should be.
        running: Option<std::time::Duration>,
        if_running: bool,
        while_stopped: Option<Vec<String>>,
        program: Option<PathBuf>,
        within: std::time::Duration,
    },
    Remove {
        label: String,
        installed: Option<PathBuf>,
        domain: Option<String>,
        within: std::time::Duration,
    },
    /// Stop an agent and leave it stopped.
    Stop {
        label: String,
        domain: Option<String>,
        program: Option<PathBuf>,
        within: std::time::Duration,
    },
}

pub struct CollectedCache {
    pub url: String,
    pub authority: Option<String>,
    pub routes: Option<String>,
}

pub(super) fn machine(command: &str, mut given: Given) -> Result<Request, String> {
    match command {
        "gc" => {
            let cache = cache_root(given.path("--cache")?)?;
            // A binary cache is collected as an authority that may delete from it.
            let binary_cache = match given.text("--binary-cache")? {
                Some(url) => Some(CollectedCache {
                    url,
                    authority: given.text("--cache-authority")?,
                    routes: given.text("--routes")?,
                }),
                None => None,
            };
            given.nothing_more()?;
            Ok(Request::Gc { cache, binary_cache })
        }
        "hint" => {
            let takes = given.wrong("it takes send HOST:PORT ..., or drain");
            let mut words = given.words()?;
            match words.first().map(String::as_str) {
                Some("send") if words.len() > 1 => Ok(Request::HintSend(words.split_off(1))),
                Some("drain") if words.len() == 1 => Ok(Request::HintDrain),
                _ => Err(takes),
            }
        }
        "answer" => {
            let state = given.path("--state")?.or_else(|| machine_state("prove"));
            let mut proves = crate::answer::Proves {
                name: String::new(),
                url: given.needed("--url")?,
                project: given.needed("--project")?,
                target: given.needed("--target")?,
                signed_by: given.all("--signed-by")?,
                state: state.ok_or_else(|| given.wrong("HOME is not set"))?,
                provable: std::env::current_exe().map_err(|error| given.wrong(error))?,
                observer: super::observer(&mut given)?,
                turn: turn(&mut given)?,
            };
            proves.name = job(given)?;
            proves.turn.name = format!("prove-{}", proves.name);
            proves.turn.asked = true;
            Ok(Request::Answer(proves))
        }
        "turn" => {
            let command = given.after()?;
            let command = given.need(command, "the job's command after --")?;
            let mut turn = turn(&mut given)?;
            turn.asked = given.flag("--asked");
            turn.holds = given.all("--holds")?;
            turn.name = job(given)?;
            Ok(Request::Turn(turn, command))
        }
        "command" => {
            let (word, mut given) = given.under();
            if word != "stop" {
                return Err("provable machine command: it takes stop".into());
            }
            let run = given.needed("--run")?.into();
            let check = given.needed("--check")?;
            let job = given.text("--job")?;
            given.nothing_more()?;
            Ok(Request::CommandStop { run, check, job })
        }
        "service" => service(given),
        "" => Err(String::new()),
        other => Err(format!(
            "provable machine: {other:?} is not one of {}",
            UPKEEP.join(", ")
        )),
    }
}

/// Seconds since 1970, by this machine's clock.
pub(super) fn now() -> u64 {
    provable_observe::now_ms() as u64 / 1000
}

/// The turn a job of this machine's takes, but whose it is.
fn turn(given: &mut Given) -> Result<crate::turn::Asked, String> {
    let root = given.path("--turns")?.or_else(|| machine_state("turns"));
    Ok(crate::turn::Asked {
        root: root.ok_or_else(|| given.wrong("HOME is not set"))?,
        name: String::new(),
        asked: false,
        holds: vec![],
        capacity: given.above_zero("--capacity")?.unwrap_or(2),
        interval: given.seconds("--interval")?.unwrap_or(60),
        now: now(),
    })
}

/// The one word that is left: a job's name, which names files.
fn job(given: Given) -> Result<String, String> {
    let wrong = given.wrong("a name has no / and no .");
    let name = given.one("one name")?;
    match name.is_empty() || name.contains(['/', '.']) {
        true => Err(wrong),
        false => Ok(name),
    }
}

fn service(given: Given) -> Result<Request, String> {
    let (word, mut given) = given.under();
    let holding = given.flag("--holding");
    if word == "return" {
        let name = given.one("the name of a service")?;
        return Ok(Request::ServiceReturn { name, holding });
    }
    let within = Duration::from_secs(given.seconds("--within")?.unwrap_or(30));
    let request = match word.as_str() {
        "restart" => {
            let settle = Duration::from_secs(given.seconds("--settle")?.unwrap_or(2));
            ServiceRequest::Restart {
                plist: given.needed("--plist")?.into(),
                installed: given.path("--installed")?,
                domain: given.text("--domain")?,
                running: given.flag("--running").then_some(settle),
                if_running: given.flag("--if-running"),
                while_stopped: given.after()?,
                program: given.path("--program")?,
                within,
                label: launchd(given)?,
            }
        }
        "remove" => ServiceRequest::Remove {
            installed: given.path("--installed")?,
            domain: given.text("--domain")?,
            within,
            label: launchd(given)?,
        },
        "stop" => ServiceRequest::Stop {
            domain: given.text("--domain")?,
            program: given.path("--program")?,
            within,
            label: launchd(given)?,
        },
        _ => {
            return Err("provable machine service: it takes restart, stop or remove, launchd, and a label; or return and a name".into());
        }
    };
    Ok(Request::Service(ServiceAsked { request, holding }))
}

/// The label of a service of the one manager there is.
fn launchd(given: Given) -> Result<String, String> {
    let takes = given.wrong("it takes launchd, and a label");
    match given.exactly("launchd, and a label")? {
        [manager, label] if manager == "launchd" => Ok(label),
        _ => Err(takes),
    }
}
