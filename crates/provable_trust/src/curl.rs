//! One request to a remote service, sent with `curl`. What to ask is told on its standard
//! input, so no token and no secret is an argument.

use std::io::Write as _;
use std::process::{Command, Stdio};

/// Send what `config` asks of `what`: the status it answered with, and the body.
pub fn request(what: &str, config: &str) -> Result<(String, Vec<u8>), String> {
    let failed = |error: std::io::Error| format!("{what}: curl: {error}");
    let mut child = Command::new("curl")
        .args(["--silent", "--show-error", "--max-time", "30", "--config", "-"])
        .args(["--write-out", "\n%{http_code}"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Nothing of the caller's reaches it: no proxy's credentials, no netrc.
        .env_remove("CURL_HOME")
        .spawn()
        .map_err(failed)?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes()).map_err(failed)?;
    }
    let mut output = child.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        return Err(format!(
            "{what}: the request could not be made: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let at = output.stdout.iter().rposition(|byte| *byte == b'\n').unwrap_or(0);
    let status = String::from_utf8_lossy(&output.stdout[at..]).trim().to_owned();
    output.stdout.truncate(at);
    Ok((status, output.stdout))
}

/// A value inside the double quotes of what `curl` is told.
pub fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
