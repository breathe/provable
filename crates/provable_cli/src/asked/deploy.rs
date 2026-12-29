//! `provable deploy …`, read.

use crate::deploy::{self, Deployment, RunOptions, WaitOptions};
use crate::given::Given;
use provable_observation::observer::Asked;
use std::time::Duration;

#[allow(clippy::large_enum_variant)]
pub enum DeployRequest {
    Want(Deployment),
    /// As `Want`, with the commit and the path read from a channel when it is asked.
    WantOffered(Deployment, crate::offered::From, Option<String>),
    Run(String, RunOptions),
    /// Whether it is the agent that asks, and who watches the command.
    Verify(String, bool, Option<Asked>),
    Status(String),
    Wait(String, WaitOptions),
    /// An approval of the held id, or a blessing of a scope: the id or scope, for how long,
    /// and what signs it.
    Authorize {
        name: String,
        blessing: bool,
        covers: String,
        seconds: Option<u64>,
        authority: Option<String>,
        routes: Option<String>,
    },
    Confirm {
        name: String,
        id: String,
        by: Option<String>,
    },
    Revoke(String, Option<String>),
    /// Back to the last path that verified, who asks, and who watches what that runs.
    Undo(String, Option<String>, Option<Asked>),
}

pub(super) fn deploy(word: &str, mut given: Given) -> Result<DeployRequest, String> {
    let name = |given: Given| given.one("a deployment's name");
    match word {
        "want" => want(given),
        "run" => {
            let options = RunOptions {
                agent: given.flag("--agent"),
                force: given.flag("--force"),
                observer: super::observer(&mut given)?,
            };
            Ok(DeployRequest::Run(name(given)?, options))
        }
        "verify" => {
            let agent = given.flag("--agent");
            let observer = super::observer(&mut given)?;
            Ok(DeployRequest::Verify(name(given)?, agent, observer))
        }
        "status" => Ok(DeployRequest::Status(name(given)?)),
        "approve" | "bless" => {
            let blessing = word == "bless";
            Ok(DeployRequest::Authorize {
                blessing,
                covers: given.needed(if blessing { "--scope" } else { "--id" })?,
                seconds: given.seconds("--for")?,
                authority: given.text("--authority")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "confirm" => Ok(DeployRequest::Confirm {
            id: given.needed("--id")?,
            by: given.text("--by")?,
            name: name(given)?,
        }),
        "revoke" => {
            let by = given.text("--by")?;
            Ok(DeployRequest::Revoke(name(given)?, by))
        }
        "undo" => {
            let by = given.text("--by")?;
            let observer = super::observer(&mut given)?;
            Ok(DeployRequest::Undo(name(given)?, by, observer))
        }
        "wait" => {
            let options = WaitOptions {
                commit: given.text("--commit")?,
                verified: given.flag("--verified"),
                timeout: Duration::from_secs(given.seconds("--timeout")?.unwrap_or(900)),
                poll: Duration::from_secs(2),
            };
            Ok(DeployRequest::Wait(name(given)?, options))
        }
        "" => Err("provable deploy needs want, run, verify, status, wait, approve, bless, confirm or revoke".into()),
        // The word this had is no command.
        "qualify" => Err(format!(
            "unknown provable deploy command {word:?}: it is provable deploy verify"
        )),
        _ => Err(format!("unknown provable deploy command {word:?}")),
    }
}

/// What is wanted is told (`--commit` and `--path`) or read from a channel (`--channel`, with
/// the project, the offer and the system): one or the other.
fn want(mut given: Given) -> Result<DeployRequest, String> {
    let target = given.needed("--target")?;
    let (commit, path) = (given.text("--commit")?, given.text("--path")?);
    let from = match given.text("--channel")? {
        None => None,
        Some(_) if commit.is_some() || path.is_some() => {
            return Err(given.wrong("--channel says what is wanted, so it takes no --commit and no --path"));
        }
        Some(url) => Some(crate::offered::From {
            url,
            project: given.needed("--project")?,
            offer: given.needed("--offer")?,
            system: given.needed("--system")?,
            target: target.clone(),
            signed_by: given.all("--signed-by")?,
        }),
    };
    let told = |value: Option<String>, name: &str| match from {
        Some(_) => Ok(String::new()),
        None => given.need(value, &format!("{name}, or --channel")),
    };
    let (commit, path) = (told(commit, "--commit")?, told(path, "--path")?);
    let mut wanted = Deployment {
        name: String::new(),
        repository: given.text("--repository")?,
        target,
        commit,
        path,
        command: given.needed("--command")?,
        verify: given.text("--verify")?,
        verify_detached: given.flag("--verify-detached"),
        verified_authority: given.text("--verified-authority")?,
        routes: given.text("--routes")?,
        verified_remote: given.text("--verified-remote")?,
        approved_by: given.all("--approved-by")?,
        approve_authority: given.text("--approve-authority")?,
        service: given.text("--service")?,
        from: given.text("--from")?,
        from_authority: given.text("--cache-authority")?,
        nar_hash: None,
        retry_interval: given.seconds("--retry-interval")?,
        state: deploy::STATE,
        log: given.text("--log")?,
        timeout: given.seconds("--timeout")?,
    };
    wanted.name = given.one("a deployment's name")?;
    Ok(match from {
        // Where the path is fetched from is this machine's to say (`--from`); with nothing
        // said, the channel's record is asked.
        Some(from) => {
            let store = wanted.from.clone();
            DeployRequest::WantOffered(wanted, from, store)
        }
        None => DeployRequest::Want(wanted),
    })
}
