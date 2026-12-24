//! Named credentials, never ambient ones.
//!
//! Code asks for an authority by name. A machine says how each name is had there: its
//! routes. The credential then reaches the one child process that needs it and no other,
//! and every child is started without the credentials its parent happened to have: no
//! inherited cloud variables, no `~/.aws`.
//!
//! This is the first slice of the design's Trust. What a machine has is a route: for now
//! one kind, a key in a file only its owner can read. How a tool is given it is a delivery,
//! said by the code that starts the tool. Each family of tools says what is ambient for it,
//! and [`start`] starts a child with all of that taken away and the authorities it was
//! given. Chains from roots, hardware keys and sealed secrets in place of files, minted
//! short-lived credentials, the broker and the audit are not built.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub mod algorithms;
pub mod base64;
pub mod curl;
pub mod hardware;
pub mod vault;

#[cfg(test)]
mod tests;

/// How this machine has each authority it has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Routes {
    routes: BTreeMap<String, Route>,
    /// The program that speaks to this machine's hardware key store, for the forms that
    /// need one.
    pub helper: Option<hardware::Helper>,
}

/// One authority as a machine has it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// The party it belongs to. A chain stays in one domain.
    #[serde(default)]
    pub domain: Option<String>,
    /// The authority it is had from; none: a root.
    #[serde(default)]
    pub parent: Option<String>,
    pub form: Form,
    /// What the form keeps on this machine: a key file, a sealed box, a hardware key's handle.
    pub source: PathBuf,
}

/// The form a route takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// A key in a file only its owner can read. The form that exists today; it goes when
    /// the other two do everywhere it is used.
    File,
    /// A secret sealed to this machine's hardware, unsealed for one child.
    Sealed,
    /// A key this machine's hardware holds: it signs and is never read.
    Hardware,
    /// A secret a vault keeps, had from the route's parent, a hardware key, by an exchange
    /// for the one use (see [`vault`]).
    Vault,
}

/// A machine's routes as it writes them down: `provable.routes.v1`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    schema: String,
    #[serde(default)]
    helper: Option<hardware::Helper>,
    authorities: BTreeMap<String, Route>,
}

/// An authority, had: its name, the chain it stands on, and the file a child reads its key
/// from. For a key file that is the route's own file. For a sealed secret it is a private
/// file that holds the secret unsealed, in a folder only this user can enter, and that is
/// there for as long as this value, or a copy of it, is: keep it until the child has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acquired {
    pub authority: String,
    pub file: PathBuf,
    /// The party it belongs to, when the machine says.
    pub domain: Option<String>,
    /// The authorities it is had through, root first, itself last.
    pub chain: Vec<String>,
    /// The route's form, and what it keeps on this machine.
    pub form: Form,
    pub source: PathBuf,
    /// What was unsealed for it, removed when the last copy of this value goes.
    opened: Option<std::sync::Arc<Opened>>,
}

/// A secret unsealed into a private folder; the folder goes when this does.
#[derive(Debug, PartialEq, Eq)]
struct Opened {
    folder: PathBuf,
}

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Acquired {
    /// What a record says of a use: the domain and the chain by name, root first, and what
    /// the machine keeps for it, never a secret nor where one was unsealed.
    pub fn used(&self) -> String {
        let domain = self.domain.as_ref().map(|d| format!("{d}: ")).unwrap_or_default();
        let kept = match self.form {
            Form::File => "key file",
            Form::Sealed => "sealed in",
            Form::Hardware => "hardware key",
            Form::Vault => "kept by the vault named in",
        };
        format!("{domain}{} ({kept} {})", self.chain.join(" > "), self.source.display())
    }
}

/// Why an authority was not had, with what was asked and what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The machine names no route for it.
    NoRoute { authority: String, known: Vec<String> },
    /// The route's file is not there, or is no file.
    Unreadable {
        authority: String,
        file: PathBuf,
        error: String,
    },
    /// The route's file can be read by others than its owner.
    Exposed {
        authority: String,
        file: PathBuf,
        mode: u32,
    },
    /// The chain is not one: a parent the machine has no route for, a chain that comes back
    /// to itself, or a link that leaves its domain.
    Chain { authority: String, why: String },
    /// The route's form is not one this provable can use yet.
    NotBuilt { authority: String, form: Form },
    /// What was asked for is a key the hardware holds, and this is not one, or the routes
    /// name no helper to ask it with.
    NotHeld { authority: String, form: Form },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoRoute { authority, known } => write!(
                f,
                "this machine has no route for the authority {authority:?} (it has {known:?}); name the machine's routes with PROVABLE_AUTHORITIES"
            ),
            Refusal::Unreadable { authority, file, error } => write!(
                f,
                "what this machine keeps for the authority {authority:?}, {}, cannot be used: {error}",
                file.display()
            ),
            Refusal::Exposed { authority, file, mode } => write!(
                f,
                "the key file of the authority {authority:?}, {}, has mode {mode:o}: others than its owner can read it (chmod 600)",
                file.display()
            ),
            Refusal::Chain { authority, why } => {
                write!(f, "the authority {authority:?} has no chain to a root: {why}")
            }
            Refusal::NotBuilt { authority, form } => write!(
                f,
                "the authority {authority:?} is {form:?} on this machine, a form this provable cannot use yet"
            ),
            Refusal::NotHeld { authority, form } => write!(
                f,
                "the authority {authority:?} is {form:?} on this machine: only a key the hardware holds signs this, through the helper the routes name"
            ),
        }
    }
}

impl Routes {
    /// Routes written `NAME=FILE`, several separated by commas. A file is an absolute path.
    pub fn parse(text: &str) -> Result<Routes, String> {
        let mut routes = Routes::default();
        for route in text.split(',').filter(|route| !route.trim().is_empty()) {
            routes.add(route.trim())?;
        }
        Ok(routes)
    }

    /// One more route, `NAME=FILE`; a name given again replaces the one before.
    pub fn add(&mut self, route: &str) -> Result<(), String> {
        let wrong = || format!("{route:?} is not a route: write NAME=FILE, FILE an absolute path");
        let (name, file) = route.split_once('=').ok_or_else(wrong)?;
        let named = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
        if !named || !Path::new(file).is_absolute() {
            return Err(wrong());
        }
        let route = Route {
            domain: None,
            parent: None,
            form: Form::File,
            source: PathBuf::from(file),
        };
        self.routes.insert(name.to_owned(), route);
        Ok(())
    }

    /// The routes a machine wrote down in `file`: JSON, `provable.routes.v1`, an object of
    /// routes by authority name, each with its `form` and `source` and, when it has them,
    /// its `domain` and `parent`. The file holds no secret; it says where each is, so it is
    /// refused when others than its owner can write it.
    pub fn read(file: &Path) -> Result<Routes, String> {
        let said = |error: String| format!("the routes file {}: {error}", file.display());
        let metadata = std::fs::metadata(file).map_err(|e| said(e.to_string()))?;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o022 != 0 {
            return Err(said(format!(
                "has mode {mode:o}: others than its owner can write it (chmod go-w)"
            )));
        }
        let bytes = std::fs::read(file).map_err(|e| said(e.to_string()))?;
        let written: Written = serde_json::from_slice(&bytes).map_err(|e| said(e.to_string()))?;
        if written.schema != "provable.routes.v1" {
            return Err(said(format!("is {:?}, not provable.routes.v1", written.schema)));
        }
        for (name, route) in &written.authorities {
            if !route.source.is_absolute() {
                return Err(said(format!("the source of {name:?} is not an absolute path")));
            }
        }
        Ok(Routes {
            routes: written.authorities,
            helper: written.helper,
        })
    }

    /// These routes with `over`'s put over them, name by name.
    pub fn with(mut self, over: Routes) -> Routes {
        self.routes.extend(over.routes);
        self.helper = over.helper.or(self.helper);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// Every authority this machine names a route for, with its route.
    pub fn named(&self) -> impl Iterator<Item = (&String, &Route)> {
        self.routes.iter()
    }

    /// The chain `authority` is had through, root first and itself last, and its domain:
    /// every parent has a route here, no authority is its own ancestor, and every link is in
    /// the domain of the one before it.
    fn chain(&self, authority: &str) -> Result<(Vec<String>, Option<String>), Refusal> {
        let broken = |why: String| Refusal::Chain {
            authority: authority.to_owned(),
            why,
        };
        let mut chain = vec![authority.to_owned()];
        let domain = self.routes[authority].domain.clone();
        let mut at = authority;
        while let Some(parent) = &self.routes[at].parent {
            let Some(route) = self.routes.get(parent) else {
                return Err(broken(format!(
                    "{at:?} is had from {parent:?}, which this machine has no route for"
                )));
            };
            if chain.contains(parent) {
                return Err(broken(format!("{parent:?} is had from itself, through {at:?}")));
            }
            if route.domain != domain {
                return Err(broken(format!(
                    "{at:?} is of the domain {domain:?} and its parent {parent:?} of {:?}: a chain stays in one domain",
                    route.domain
                )));
            }
            chain.push(parent.clone());
            at = parent;
        }
        chain.reverse();
        Ok((chain, domain))
    }

    /// The authority, when this machine has a route for it and the route's file is a file
    /// only its owner can read. One look, no retry.
    pub fn acquire(&self, authority: &str) -> Result<Acquired, Refusal> {
        let Some(route) = self.routes.get(authority) else {
            return Err(Refusal::NoRoute {
                authority: authority.to_owned(),
                known: self.routes.keys().cloned().collect(),
            });
        };
        let had = self.check(authority)?;
        let (file, opened) = match route.form {
            Form::File => (route.source.clone(), None),
            Form::Sealed => {
                let opened = self.unseal(authority, &route.source)?;
                (opened.folder.join("secret"), Some(std::sync::Arc::new(opened)))
            }
            Form::Vault => {
                let opened = self.kept_by_vault(authority, route)?;
                (opened.folder.join("secret"), Some(std::sync::Arc::new(opened)))
            }
            // A hardware key is never read: it signs where it is.
            Form::Hardware => {
                return Err(Refusal::NotBuilt {
                    authority: authority.to_owned(),
                    form: route.form,
                });
            }
        };
        Ok(Acquired {
            authority: authority.to_owned(),
            file,
            domain: had.domain,
            chain: had.chain,
            form: route.form,
            source: route.source.clone(),
            opened,
        })
    }

    /// Unseal what `sealed` holds, with the machine's helper, into a file of a new folder
    /// that only this user can enter.
    fn unseal(&self, authority: &str, sealed: &Path) -> Result<Opened, Refusal> {
        let refused = |error: String| Refusal::Unreadable {
            authority: authority.to_owned(),
            file: sealed.to_path_buf(),
            error,
        };
        let Some(helper) = &self.helper else {
            return Err(refused(
                "it is sealed, and the routes name no helper for this machine's hardware".into(),
            ));
        };
        let secret = helper.open(sealed).map_err(refused)?;
        Self::private(&secret).map_err(refused)
    }

    /// The secret a vault keeps for `authority`, had by its parent's hardware key, into a
    /// file of a new folder that only this user can enter.
    fn kept_by_vault(&self, authority: &str, route: &Route) -> Result<Opened, Refusal> {
        let refused = |error: String| Refusal::Unreadable {
            authority: authority.to_owned(),
            file: route.source.clone(),
            error,
        };
        let parent = route.parent.as_ref().and_then(|parent| self.routes.get(parent));
        let Some(parent) = parent.filter(|parent| parent.form == Form::Hardware) else {
            return Err(Refusal::Chain {
                authority: authority.to_owned(),
                why: "what a vault keeps is had from a parent that is a key the hardware holds, and it has none".into(),
            });
        };
        let Some(helper) = &self.helper else {
            return Err(refused(
                "it is had by a hardware key, and the routes name no helper for this machine's hardware".into(),
            ));
        };
        let kept = vault::Kept::read(&route.source).map_err(|error| Refusal::Unreadable {
            authority: authority.to_owned(),
            file: route.source.clone(),
            error,
        })?;
        let secret = vault::secret(helper, &parent.source, &kept).map_err(&refused)?;
        Self::private(&secret).map_err(refused)
    }

    /// `secret` in a file named `secret` of a new folder that only this user can enter.
    fn private(secret: &[u8]) -> Result<Opened, String> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let refused = |error: String| error;
        let folder = std::env::temp_dir().join(format!(
            "provable-authority-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .map_err(|e| refused(format!("{}: {e}", folder.display())))?;
        // From here the folder is removed whatever happens.
        let opened = Opened { folder };
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(opened.folder.join("secret"))
            .and_then(|mut file| file.write_all(secret));
        written.map_err(|e| refused(format!("{}: {e}", opened.folder.display())))?;
        Ok(opened)
    }

    /// Whether this machine has `authority`, without using it: its route, its chain, and
    /// that what the route keeps is there. For the file form, that only its owner can read
    /// it: a file, or a folder and everything in it (what a tool keeps its configuration
    /// in). Nothing is unsealed and no hardware is asked.
    /// The route the machine declares for `authority`, as declared: whether or not what it
    /// names is there yet.
    pub fn route(&self, authority: &str) -> Option<&Route> {
        self.routes.get(authority)
    }

    pub fn check(&self, authority: &str) -> Result<Had, Refusal> {
        let Some(route) = self.routes.get(authority) else {
            return Err(Refusal::NoRoute {
                authority: authority.to_owned(),
                known: self.routes.keys().cloned().collect(),
            });
        };
        let (chain, domain) = self.chain(authority)?;
        let source = &route.source;
        let unreadable = |file: &Path, error: String| Refusal::Unreadable {
            authority: authority.to_owned(),
            file: file.to_path_buf(),
            error,
        };
        let metadata = std::fs::metadata(source).map_err(|e| unreadable(source, e.to_string()))?;
        if route.form == Form::File {
            // Every file and folder of it, the top first.
            let mut left = vec![source.clone()];
            while let Some(at) = left.pop() {
                let metadata = std::fs::symlink_metadata(&at).map_err(|e| unreadable(&at, e.to_string()))?;
                let mode = metadata.permissions().mode() & 0o777;
                if !metadata.file_type().is_symlink() && mode & 0o077 != 0 {
                    return Err(Refusal::Exposed {
                        authority: authority.to_owned(),
                        file: at,
                        mode,
                    });
                }
                if metadata.is_dir() {
                    for entry in std::fs::read_dir(&at).map_err(|e| unreadable(&at, e.to_string()))? {
                        left.push(entry.map_err(|e| unreadable(&at, e.to_string()))?.path());
                    }
                }
            }
        } else if !metadata.is_file() {
            return Err(unreadable(source, "it is not a file".into()));
        }
        Ok(Had {
            authority: authority.to_owned(),
            domain,
            chain,
            form: route.form,
            source: source.clone(),
        })
    }

    /// The key of `authority`, which this machine's hardware holds.
    pub fn key(&self, authority: &str) -> Result<hardware::Key, Refusal> {
        let had = self.check(authority)?;
        match &self.helper {
            Some(helper) if had.form == Form::Hardware => Ok(hardware::Key {
                helper: helper.clone(),
                handle: had.source,
            }),
            _ => Err(Refusal::NotHeld {
                authority: authority.to_owned(),
                form: had.form,
            }),
        }
    }

    /// The SSH public key line of a hardware route's key, as the machine's helper gives it
    /// from the handle: to show, and to pin where signatures by it are required.
    pub fn public_key(&self, authority: &str) -> Result<String, String> {
        self.key(authority).map_err(|refusal| refusal.to_string())?.public()
    }
}

/// An authority this machine has, as [`Routes::check`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Had {
    pub authority: String,
    pub domain: Option<String>,
    /// The authorities it is had through, root first, itself last.
    pub chain: Vec<String>,
    pub form: Form,
    pub source: PathBuf,
}

/// The variables through which a child would find credentials its parent never meant it to
/// have: static keys, a session, a profile, a role to assume.
pub const AMBIENT: [&str; 9] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_ROLE_ARN",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
];

/// Start `command` with one authority of the S3 family and no other credentials of that
/// family: what provable's own `nix` calls use. The other families are left as the caller
/// has them, since Nix fetches a flake's inputs with the caller's Git and SSH credentials.
pub fn deliver(command: &mut Command, acquired: Option<&Acquired>) {
    neutralise(command, &[AWS]);
    if let Some(acquired) = acquired {
        give(
            command,
            &Given {
                acquired,
                delivery: Delivery::AWS_CREDENTIALS,
            },
        );
    }
}

/// A family of tools, and what is ambient for it: the variables a child would find
/// credentials through, removed, and the variables that point its tools away from what the
/// user's home folder holds, set. Removing variables is not enough for a tool that looks in
/// the home folder when it is told nothing.
///
/// The table cannot be complete: a caller that starts arbitrary tools adds a family of its
/// own for what it knows of. And some tools read the home folder with no variable to move
/// them: `ssh`, `scp` and `rsync` started by anything but Git read `~/.ssh`, and curl reads
/// `~/.netrc`. Only another home folder, or a wrapper on the PATH, keeps those from a child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Family {
    pub name: &'static str,
    /// Variables to remove: a name, or every variable that starts with what is before a
    /// final `*`.
    pub remove: &'static [&'static str],
    pub point_away: &'static [(&'static str, &'static str)],
}

/// A file that holds nothing, and a folder that holds nothing and that no one can write to.
/// A tool that also writes where it is pointed (a login, its own logs) fails there, loudly.
const NO_FILE: &str = "/dev/null";
const NO_FOLDER: &str = "/var/empty";

/// Object stores that speak the S3 protocol, and what else reads those credentials.
pub const AWS: Family = Family {
    name: "aws",
    remove: &AMBIENT,
    point_away: &[
        ("AWS_CONFIG_FILE", NO_FILE),
        ("AWS_SHARED_CREDENTIALS_FILE", NO_FILE),
        ("AWS_EC2_METADATA_DISABLED", "true"),
    ],
};

/// The GitHub command and what reads its tokens.
pub const GITHUB: Family = Family {
    name: "github",
    remove: &[
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ],
    point_away: &[("GH_CONFIG_DIR", NO_FOLDER)],
};

/// Google Cloud's command and libraries, and the metadata server they would ask.
pub const GCLOUD: Family = Family {
    name: "gcloud",
    remove: &[
        "GOOGLE_APPLICATION_CREDENTIALS",
        "GOOGLE_OAUTH_ACCESS_TOKEN",
        "CLOUDSDK_AUTH_ACCESS_TOKEN",
        "CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE",
        "CLOUDSDK_CORE_ACCOUNT",
    ],
    point_away: &[
        ("CLOUDSDK_CONFIG", NO_FOLDER),
        ("GCE_METADATA_HOST", "metadata.invalid"),
    ],
};

/// Azure's command and libraries.
pub const AZURE: Family = Family {
    name: "azure",
    remove: &[
        "AZURE_CLIENT_SECRET",
        "AZURE_CLIENT_CERTIFICATE_PATH",
        "AZURE_FEDERATED_TOKEN_FILE",
        "AZURE_USERNAME",
        "AZURE_PASSWORD",
    ],
    point_away: &[("AZURE_CONFIG_DIR", NO_FOLDER)],
};

/// Kubernetes clients.
pub const KUBERNETES: Family = Family {
    name: "kubernetes",
    remove: &[],
    point_away: &[("KUBECONFIG", NO_FILE)],
};

/// Git's own credentials: helpers and stored passwords come from its configuration, the
/// user's, the machine's and what the environment injects, and it would otherwise ask at a
/// terminal. With no configuration Git has no `user.name` or `user.email` either: a child
/// that commits is given a Git configuration, which is a delivery though no secret.
pub const GIT: Family = Family {
    name: "git",
    remove: &[
        "GIT_ASKPASS",
        "SSH_ASKPASS",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_*",
        "GIT_CONFIG_VALUE_*",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_SYSTEM",
    ],
    point_away: &[
        ("GIT_CONFIG_GLOBAL", NO_FILE),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
    ],
};

/// SSH under Git: no agent, no configuration, and none of the keys in the home folder.
pub const SSH: Family = Family {
    name: "ssh",
    remove: &["SSH_AUTH_SOCK", "SSH_AGENT_PID", "GIT_SSH"],
    point_away: &[(
        "GIT_SSH_COMMAND",
        "ssh -F /dev/null -o IdentitiesOnly=yes -o IdentityFile=none",
    )],
};

/// The keys of model providers.
pub const MODELS: Family = Family {
    name: "models",
    remove: &[
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "OPENAI_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
    ],
    point_away: &[],
};

/// Container registries.
pub const DOCKER: Family = Family {
    name: "docker",
    remove: &[],
    point_away: &[("DOCKER_CONFIG", NO_FOLDER)],
};

/// OpenTofu and Terraform.
pub const TERRAFORM: Family = Family {
    name: "terraform",
    remove: &["TF_TOKEN_*"],
    point_away: &[("TF_CLI_CONFIG_FILE", NO_FILE)],
};

/// Tailscale's keys.
pub const TAILSCALE: Family = Family {
    name: "tailscale",
    remove: &[
        "TS_AUTHKEY",
        "TS_API_KEY",
        "TAILSCALE_API_KEY",
        "TAILSCALE_OAUTH_CLIENT_SECRET",
    ],
    point_away: &[],
};

/// GitLab's command and tokens.
pub const GITLAB: Family = Family {
    name: "gitlab",
    remove: &["GITLAB_TOKEN"],
    point_away: &[("GLAB_CONFIG_DIR", NO_FOLDER)],
};

/// Package registries.
pub const REGISTRIES: Family = Family {
    name: "registries",
    remove: &[
        "CARGO_REGISTRY_TOKEN",
        "CARGO_REGISTRIES_*",
        "NPM_TOKEN",
        "NODE_AUTH_TOKEN",
    ],
    point_away: &[],
};

/// Every family: a child started through [`start`], or with [`environment`] over these, has
/// none of their ambient credentials.
pub const FAMILIES: [Family; 13] = [
    AWS, GITHUB, GCLOUD, AZURE, KUBERNETES, GIT, SSH, MODELS, DOCKER, TERRAFORM, TAILSCALE, GITLAB, REGISTRIES,
];

/// Whether a family's `pattern` removes the variable `name`.
fn removes(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

/// How an authority reaches a child: one of a few forms, each what some tool reads. The
/// code that starts the child says which, since only it knows the tool; the machine's route
/// knows nothing of tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// A variable names the route's file or folder, which the tool reads, and reads again
    /// when what it holds is renewed.
    Path(&'static str),
    /// SSH under Git uses the route's key and no other.
    SshKey,
}

impl Delivery {
    /// A shared credentials file, for what speaks the S3 protocol.
    pub const AWS_CREDENTIALS: Delivery = Delivery::Path("AWS_SHARED_CREDENTIALS_FILE");
    /// The GitHub command's configuration folder.
    pub const GITHUB_CONFIG: Delivery = Delivery::Path("GH_CONFIG_DIR");
    /// Google Cloud's configuration folder.
    pub const GCLOUD_CONFIG: Delivery = Delivery::Path("CLOUDSDK_CONFIG");
    /// A Kubernetes client configuration.
    pub const KUBECONFIG: Delivery = Delivery::Path("KUBECONFIG");
    /// Git's configuration: its identity, and its credential helper if it has one.
    pub const GIT_CONFIG: Delivery = Delivery::Path("GIT_CONFIG_GLOBAL");
    /// A container client's configuration folder.
    pub const DOCKER_CONFIG: Delivery = Delivery::Path("DOCKER_CONFIG");

    /// The variable an authority is delivered through, and what it holds.
    fn variable(&self, acquired: &Acquired) -> (&'static str, std::ffi::OsString) {
        match self {
            Delivery::Path(variable) => (variable, acquired.file.clone().into_os_string()),
            Delivery::SshKey => {
                let mut ssh = std::ffi::OsString::from("ssh -F /dev/null -o IdentitiesOnly=yes -i ");
                ssh.push(&acquired.file);
                ("GIT_SSH_COMMAND", ssh)
            }
        }
    }
}

/// One authority, as one child is given it.
#[derive(Debug, Clone, Copy)]
pub struct Given<'a> {
    pub acquired: &'a Acquired,
    pub delivery: Delivery,
}

/// The environment a child is started with: `base` without what is ambient for `families`,
/// their tools pointed away from the home folder, and each authority `given` where its tool
/// looks. The same as [`neutralise`] and [`give`] do to a command, for a caller that builds
/// an environment and starts the child by other means.
pub fn environment(
    base: impl IntoIterator<Item = (String, String)>,
    families: &[Family],
    given: &[Given],
) -> Vec<(String, String)> {
    let patterns = || families.iter().flat_map(|family| family.remove);
    let mut environment: BTreeMap<String, String> = base
        .into_iter()
        .filter(|(name, _)| !patterns().any(|pattern| removes(pattern, name)))
        .collect();
    for (variable, away) in families.iter().flat_map(|family| family.point_away) {
        environment.insert((*variable).to_owned(), (*away).to_owned());
    }
    for one in given {
        let (variable, value) = one.delivery.variable(one.acquired);
        environment.insert(variable.to_owned(), value.to_string_lossy().into_owned());
    }
    environment.into_iter().collect()
}

/// Take from `command` what is ambient for `families`, as this process has it.
pub fn neutralise(command: &mut Command, families: &[Family]) {
    for family in families {
        for pattern in family.remove {
            match pattern.strip_suffix('*') {
                // What this process has, and what the command was already told to add.
                Some(_) => {
                    let inherited = std::env::vars_os().map(|(name, _)| name);
                    let added: Vec<_> = command.get_envs().map(|(name, _)| name.to_owned()).collect();
                    for name in inherited.chain(added) {
                        if name.to_str().is_some_and(|name| removes(pattern, name)) {
                            command.env_remove(name);
                        }
                    }
                }
                None => {
                    command.env_remove(pattern);
                }
            }
        }
        for (variable, away) in family.point_away {
            command.env(variable, away);
        }
    }
}

/// Give `command` one authority.
pub fn give(command: &mut Command, given: &Given) {
    let (variable, value) = given.delivery.variable(given.acquired);
    command.env(variable, value);
}

/// Start `command` with the authorities `given` and nothing else: every family's ambient
/// credentials are taken away, then each authority is delivered in its form. What the child
/// may still read as its user (another route's file, by its path) it is not kept from: this
/// guards against a tool picking up what it was not given, and is no boundary.
pub fn start(command: &mut Command, given: &[Given]) {
    neutralise(command, &FAMILIES);
    for one in given {
        give(command, one);
    }
}
