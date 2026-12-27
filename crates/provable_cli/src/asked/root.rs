//! `provable root …`, read.

use crate::given::Given;
use std::path::PathBuf;

/// `provable root …`.
pub enum RootAsked {
    /// The root service.
    Serve {
        config: PathBuf,
        state: PathBuf,
        socket: PathBuf,
    },
    /// Ask to run a command as root here, and wait for what it comes to.
    Ask {
        socket: PathBuf,
        by: Option<String>,
        command: Vec<String>,
    },
    /// Ask the service here one thing, and print its answer.
    Here { socket: PathBuf, asked: crate::root::Asked },
    /// Pass one message on standard input to the service here (for `ssh HOST`).
    Submit { socket: PathBuf },
    /// From the owner's machine, to the service on `host`, over `ssh`.
    Remote {
        host: String,
        what: RootRemote,
        authority: String,
        routes: Option<String>,
    },
}

pub enum RootRemote {
    Approve(String),
    Grant {
        scope: String,
        holder: Option<String>,
        seconds: u64,
    },
    Revoke,
    Pending,
}

/// The socket of the root service.
const ROOT_SOCKET: &str = "/run/provable/root.sock";

pub(super) fn root(given: Given) -> Result<RootAsked, String> {
    use crate::root::Asked;
    let (word, mut given) = given.under();
    let or_root = |authority: Option<String>| authority.unwrap_or_else(|| "root".into());
    let at = |socket: Option<PathBuf>| socket.unwrap_or_else(|| ROOT_SOCKET.into());
    match word.as_str() {
        // On this machine: the service, and what is asked of it.
        "serve" | "ask" | "submit" | "declared" => {
            let socket = at(given.path("--socket")?);
            let request = match word.as_str() {
                "serve" => RootAsked::Serve {
                    config: given.needed("--config")?.into(),
                    state: given.needed("--state")?.into(),
                    socket,
                },
                "ask" => {
                    let command = given.after()?;
                    RootAsked::Ask {
                        socket,
                        by: given.text("--as")?,
                        command: given.need(command, "-- COMMAND ...")?,
                    }
                }
                "submit" => RootAsked::Submit { socket },
                _ => RootAsked::Here {
                    socket,
                    asked: Asked::Declared,
                },
            };
            given.nothing_more()?;
            Ok(request)
        }
        "show" | "status" => {
            let socket = at(given.path("--socket")?);
            let id = given.one("the ID of what was asked")?;
            let asked = match word == "show" {
                true => Asked::Show(id),
                false => Asked::Status(id),
            };
            Ok(RootAsked::Here { socket, asked })
        }
        // What waits is asked of the service here, or of a host's.
        "pending" => {
            let (socket, authority, routes) = (
                given.path("--socket")?,
                given.text("--authority")?,
                given.text("--routes")?,
            );
            let mixed = given.wrong("--socket is for the service here, --authority and --routes for a HOST's");
            match given.at_most_one("host")? {
                None if authority.is_none() && routes.is_none() => Ok(RootAsked::Here {
                    socket: at(socket),
                    asked: Asked::Pending,
                }),
                Some(host) if socket.is_none() => Ok(RootAsked::Remote {
                    host,
                    what: RootRemote::Pending,
                    authority: or_root(authority),
                    routes,
                }),
                _ => Err(mixed),
            }
        }
        // From the owner's machine, to the service on a host.
        "approve" | "grant" | "revoke" => {
            let authority = or_root(given.text("--authority")?);
            let routes = given.text("--routes")?;
            let (host, what) = match word.as_str() {
                "approve" => {
                    let [host, id] = given.exactly("a HOST, and the ID of what was asked there")?;
                    (host, RootRemote::Approve(id))
                }
                "grant" => {
                    let holder = given.text("--holder")?;
                    let seconds = given.seconds("--for")?.unwrap_or(86_400);
                    let [host, scope] = given.exactly("a HOST, and a SCOPE it declares")?;
                    let grant = RootRemote::Grant { scope, holder, seconds };
                    (host, grant)
                }
                _ => (given.one("a HOST")?, RootRemote::Revoke),
            };
            Ok(RootAsked::Remote {
                host,
                what,
                authority,
                routes,
            })
        }
        _ => Err(
            "provable root: it needs serve, ask, submit, pending, declared, show, status, approve, grant or revoke"
                .into(),
        ),
    }
}
