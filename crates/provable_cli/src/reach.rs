//! Asking another machine's own `provable`, over `ssh`.
//!
//! What a machine recorded is read by that machine's provable, and its answer is its word.
//! `ssh` gives the words of a command to the login shell there as one line, whichever shell
//! that is, so each word is written so that `sh`, `bash`, `zsh` and `fish` read it back as
//! it was given.

use std::process::Command;

/// What `ssh` ends with when it could not run the command there: no command of provable's
/// ends so.
pub const NOT_REACHED: i32 = 255;

/// `word` as one word of a shell's line. A backslash before a character that means
/// something to a shell is read alike by all four; a quote inside quotes is not. A line's
/// end cannot be written so, and no argument of provable's has one.
fn quoted(word: &str) -> Result<String, String> {
    if word.is_empty() {
        return Ok("''".into());
    }
    let mut line = String::new();
    for c in word.chars() {
        if c.is_control() {
            return Err(format!(
                "{word:?} has a character that cannot be given to another machine"
            ));
        }
        if c.is_ascii() && !c.is_ascii_alphanumeric() && !"_-./:,@+".contains(c) {
            line.push('\\');
        }
        line.push(c);
    }
    Ok(line)
}

/// The line a login shell on another machine reads as `provable` given `arguments`.
pub fn line(arguments: &[String]) -> Result<String, String> {
    let words: Result<Vec<String>, String> = arguments.iter().map(|word| quoted(word)).collect();
    Ok(format!("provable {}", words?.join(" ")))
}

/// The command that runs `provable` with `arguments` on `host`. It asks for nothing at a
/// terminal, and ends by itself when the machine cannot be reached or goes away.
pub fn command(host: &str, arguments: &[String]) -> Result<Command, String> {
    if host.is_empty() || host.starts_with('-') {
        return Err(format!("{host:?} names no machine"));
    }
    let mut command = Command::new("ssh");
    command
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .args(["-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"])
        .args([host, &line(arguments)?])
        .stdin(std::process::Stdio::null());
    Ok(command)
}

/// The status `host` gives of itself (`provable status --json`), or why it gave none.
pub fn status(host: &str) -> Result<serde_json::Value, String> {
    let output = command(host, &["status".into(), "--json".into()])?
        .output()
        .map_err(|error| format!("ssh {host}: {error}"))?;
    // A status that wants attention exits otherwise and is a status all the same.
    serde_json::from_slice(&output.stdout).map_err(|_| {
        format!(
            "ssh {host} provable status --json ended with {} and no status: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn what_no_shell_line_can_carry_is_refused_and_an_option_is_no_machine() {
        assert!(line(&["a\nb".to_owned()]).unwrap_err().contains("cannot be given"));
        assert!(
            command("-oProxyCommand=x", &[])
                .unwrap_err()
                .contains("names no machine")
        );
        assert!(command("", &[]).is_err());
    }
}
