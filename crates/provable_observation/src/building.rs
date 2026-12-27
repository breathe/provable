//! What Nix says while it builds, read: a line of its machine-readable log, and what a whole
//! build did.

/// What a build did, from Nix's machine-readable log: each derivation built and the machine
/// that built it (`None`: this one), and each path fetched instead and where from.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct BuildLog {
    pub built: Vec<Built>,
    pub substituted: Vec<Substituted>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Built {
    pub drv: String,
    /// The builder machine Nix sent it to; `None` when this machine built it.
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Substituted {
    pub path: String,
    pub from: String,
}

impl BuildLog {
    /// Take in one line of Nix's `--log-format internal-json`: the builds (activity 105,
    /// fields [drv, machine, …]) and substitutions (activity 108, fields [path, store]) it
    /// started, and into `messages` what is the error when it fails. What the line says of
    /// the build is given back.
    pub fn take_in(&mut self, line: &str, messages: &mut Vec<String>) -> Option<Building> {
        let (said, message) = build_line(line);
        match &said {
            Some(Building::Built(built)) => self.built.push(built.clone()),
            Some(Building::Substituted(substituted)) => self.substituted.push(substituted.clone()),
            Some(Building::Line(_)) | None => {}
        }
        messages.extend(message);
        said
    }
}

/// What Nix says while it builds, as it says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Building {
    /// A line for a reader: what a builder printed, or what Nix itself said of the build.
    Line(String),
    /// It started building a derivation.
    Built(Built),
    /// It started fetching a path instead.
    Substituted(Substituted),
}

/// One line of Nix's `--log-format internal-json`: what it says of the build, and, when
/// it is one, the message that is the error should the build fail (a warning or an error,
/// or a line that is not of the format).
pub fn build_line(line: &str) -> (Option<Building>, Option<String>) {
    let Some(event) = line
        .strip_prefix("@nix ")
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
    else {
        let said = (!line.trim().is_empty()).then(|| line.to_owned());
        return (said.clone().map(Building::Line), said);
    };
    let field = |i: usize| event["fields"][i].as_str().unwrap_or_default().to_owned();
    match (event["action"].as_str(), event["type"].as_u64()) {
        (Some("start"), Some(105)) => (
            Some(Building::Built(Built {
                drv: field(0),
                machine: Some(field(1)).filter(|m| !m.is_empty()),
            })),
            None,
        ),
        (Some("start"), Some(108)) => (
            Some(Building::Substituted(Substituted {
                path: field(0),
                from: field(1),
            })),
            None,
        ),
        // A builder's own output (101), and that of a hook run after it (104).
        (Some("result"), Some(101 | 104)) => (Some(Building::Line(field(0))), None),
        (Some("msg"), _) => {
            let text = event["msg"].as_str().unwrap_or_default().to_owned();
            match event["level"].as_u64() {
                Some(level) if level <= 1 => (Some(Building::Line(text.clone())), Some(text)),
                // What Nix says to whoever watches: not its chatter.
                Some(level) if level <= 3 => (Some(Building::Line(text)), None),
                _ => (None, None),
            }
        }
        _ => (None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nix's machine-readable build log gives what was built and on which machine, what was
    /// fetched and from where, and the error messages; other lines are kept as messages.
    #[test]
    fn nix_build_logs_name_the_machine_that_built() {
        let stderr = concat!(
            r#"@nix {"action":"start","id":1,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/a-x.drv","",1,1]}"#,
            "\n",
            r#"@nix {"action":"start","id":2,"level":3,"parent":0,"text":"building","type":105,"fields":["/nix/store/b-y.drv","ssh-ng://builder",1,1]}"#,
            "\n",
            r#"@nix {"action":"start","id":3,"level":4,"parent":0,"text":"copying","type":108,"fields":["/nix/store/c-z","https://cache.example"]}"#,
            "\n",
            r#"@nix {"action":"msg","level":0,"msg":"error: builder failed"}"#,
            "\n",
            r#"@nix {"action":"msg","level":3,"msg":"chatter"}"#,
            "\nwarning: plain text\n"
        );
        let (mut log, mut messages) = (BuildLog::default(), vec![]);
        for line in stderr.lines() {
            log.take_in(line, &mut messages);
        }
        assert_eq!(
            log.built,
            [
                Built {
                    drv: "/nix/store/a-x.drv".into(),
                    machine: None
                },
                Built {
                    drv: "/nix/store/b-y.drv".into(),
                    machine: Some("ssh-ng://builder".into())
                },
            ]
        );
        assert_eq!(
            log.substituted,
            [Substituted {
                path: "/nix/store/c-z".into(),
                from: "https://cache.example".into()
            }]
        );
        assert_eq!(messages, ["error: builder failed", "warning: plain text"]);
    }
}
