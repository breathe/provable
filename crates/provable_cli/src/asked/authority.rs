//! `provable authority …`, read.

use super::flake;
use crate::given::Given;
use std::path::PathBuf;

/// `provable authority …`.
pub enum AuthorityAsked {
    /// Make what a route keeps on this machine: seal a secret, or make a hardware key.
    Make {
        make_key: bool,
        /// For `make-key`: the kind of key, when not the hardware's first kind.
        algorithm: Option<String>,
        /// For `make-key`: a key that signs only once its holder is present, each time.
        presence: bool,
        helper: Option<PathBuf>,
        out: PathBuf,
    },
    /// Make the declared keys this machine holds, and put their public keys in the lock.
    Sync {
        flake: PathBuf,
        routes: Option<String>,
        machine: String,
        /// Make the keys and leave the lock as it is.
        keys_only: bool,
    },
    /// Endorse a key in the lock with one it trusts.
    Endorse {
        flake: PathBuf,
        routes: Option<String>,
        name: String,
        by: String,
    },
    /// Print a hardware key's public half as a JSON Web Key, for a vault's provider.
    Jwk { name: String, routes: Option<String> },
    /// Report what this machine can act as beside what the flake asks for; change nothing.
    Audit {
        routes: Option<String>,
        flake: PathBuf,
        state: Option<PathBuf>,
        /// Fail when a replaceable mechanism is still in use.
        check: bool,
    },
    /// Run a command as an authority of the binary cache's kind, and as nothing else of it.
    With {
        name: String,
        routes: Option<String>,
        command: Vec<String>,
    },
    /// Sign what Git asks to have signed, as an authority whose key the hardware holds.
    Git {
        name: String,
        routes: Option<String>,
        asked: Vec<String>,
    },
}

pub(super) fn authority(word: &str, mut given: Given) -> Result<AuthorityAsked, String> {
    let name = |given: Given| given.one("an authority's name");
    match word {
        "seal" | "make-key" => {
            let make_key = word == "make-key";
            let algorithm = if make_key { given.text("--algorithm")? } else { None };
            let presence = make_key && given.flag("--presence");
            if presence && algorithm.is_none() {
                return Err(given.wrong(format!(
                    "--presence is for a key of --algorithm {}, which an approval is signed with",
                    provable_trust::algorithms::COSIGN
                )));
            }
            let request = AuthorityAsked::Make {
                make_key,
                algorithm,
                presence,
                helper: given.path("--helper")?,
                out: given.needed("--out")?.into(),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "jwk" => Ok(AuthorityAsked::Jwk {
            routes: given.text("--routes")?,
            name: name(given)?,
        }),
        "with" => {
            let command = given.after()?;
            Ok(AuthorityAsked::With {
                command: given.need(command, "a command after --")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "git" => {
            let asked = given.after()?;
            Ok(AuthorityAsked::Git {
                asked: given.need(asked, "what Git asks for after --")?,
                routes: given.text("--routes")?,
                name: name(given)?,
            })
        }
        "audit" => {
            let request = AuthorityAsked::Audit {
                routes: given.text("--routes")?,
                flake: flake(&mut given)?,
                state: given.path("--state")?,
                check: given.flag("--check"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "sync" => {
            let request = AuthorityAsked::Sync {
                flake: flake(&mut given)?,
                routes: given.text("--routes")?,
                machine: given.needed("--machine")?,
                keys_only: given.flag("--keys-only"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "endorse" => Ok(AuthorityAsked::Endorse {
            flake: flake(&mut given)?,
            routes: given.text("--routes")?,
            by: given.needed("--by")?,
            name: name(given)?,
        }),
        _ => Err("provable authority needs seal, make-key, with, git, audit, jwk, sync or endorse".into()),
    }
}
