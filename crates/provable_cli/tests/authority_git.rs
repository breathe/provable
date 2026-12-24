//! `provable authority git`: Git signs a person's commits with a key the machine's hardware
//! holds, and Git itself runs every command here.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The built command: where nextest put it when the tests run from an archive, else where
/// Cargo built it.
fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

/// A public key of a Mac's Secure Enclave, and the signature it made for one exact commit:
/// the one `commit` makes.
const PUBLIC: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBE7z/UhlMmA3UlSiB8OATVP7QSoy0Ph1bHbO0Vf+lBNBVLJKKGscxMwCFUpC7ZfjlRmeBWdx6nAKtDFYabcOf5Y=";
const SIGNATURE: &str = "6cfe194f99e4a78c329fd33896bb852de0e337e52b2a14da76983d7105dc43bc6ea60344ca9376c9fec3351ee328233e86f9675501793559105ecf21309336da";

fn program(file: &Path, text: &str) {
    fs::write(file, format!("#!/bin/sh\n{text}\n")).unwrap();
    fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Git in `folder`, with no configuration of the machine's.
fn git(folder: &Path, arguments: &[&str]) -> Output {
    Command::new("git")
        .current_dir(folder)
        .args(arguments)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "provable")
        .env("GIT_AUTHOR_EMAIL", "provable@localhost")
        .env("GIT_COMMITTER_NAME", "provable")
        .env("GIT_COMMITTER_EMAIL", "provable@localhost")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .output()
        .unwrap()
}

fn worked(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// `git commit -S` makes a commit that `git verify-commit` accepts, though no file holds the
/// secret key. When the key Git names is not the authority's, or the hardware does not sign,
/// there is no commit at all: never one left unsigned.
#[test]
fn git_signs_a_commit_with_a_key_the_hardware_holds() {
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    let raw: Vec<u8> = (0..64)
        .map(|i| u8::from_str_radix(&SIGNATURE[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    fs::write(at("signature"), raw).unwrap();
    fs::write(at("handle"), "opaque").unwrap();
    program(
        &at("helper"),
        &format!(
            "case \"$1\" in public) echo '{PUBLIC}' ;; sign) cat > /dev/null; cat '{}' ;; *) exit 2 ;; esac",
            at("signature").display()
        ),
    );
    let routes = serde_json::json!({
        "schema": "provable.routes.v1",
        "helper": at("helper"),
        "authorities": { "commits": { "form": "hardware", "source": at("handle") } },
    });
    fs::write(at("routes.json"), routes.to_string()).unwrap();
    program(
        &at("signs"),
        &format!(
            "exec '{}' authority git commits --routes '{}' -- \"$@\"",
            provable().display(),
            at("routes.json").display()
        ),
    );
    fs::write(at("allowed"), format!("provable@localhost {PUBLIC}\n")).unwrap();

    let repo = at("repo");
    fs::create_dir(&repo).unwrap();
    worked(git(&repo, &["init", "-q", "-b", "main"]));
    let set = |name: &str, value: &str| worked(git(&repo, &["config", name, value]));
    set("gpg.format", "ssh");
    set("gpg.ssh.program", at("signs").to_str().unwrap());
    set("gpg.ssh.allowedSignersFile", at("allowed").to_str().unwrap());
    fs::write(repo.join("channel.json"), "{\"fixture\":true}\n").unwrap();
    worked(git(&repo, &["add", "channel.json"]));
    let commit = || git(&repo, &["commit", "-q", "-S", "-m", "a channel commit"]);
    let has_commit = || git(&repo, &["rev-parse", "-q", "--verify", "HEAD"]).status.success();

    // Git is set to sign with a key that is not the authority's.
    set("user.signingKey", "key::ecdsa-sha2-nistp256 AAAA");
    let refused = commit();
    assert!(!refused.status.success() && !has_commit(), "{refused:?}");
    let why = String::from_utf8(refused.stderr).unwrap();
    assert!(why.contains("is not commits's key") && why.contains(PUBLIC), "{why}");

    // The hardware does not sign.
    set("user.signingKey", &format!("key::{PUBLIC}"));
    fs::rename(at("signature"), at("away")).unwrap();
    let refused = commit();
    assert!(!refused.status.success() && !has_commit(), "{refused:?}");
    fs::rename(at("away"), at("signature")).unwrap();

    worked(commit());
    worked(git(&repo, &["verify-commit", "HEAD"]));
    let shown = worked(git(&repo, &["log", "-1", "--format=%G? %GS"]));
    assert_eq!(shown.trim(), "G provable@localhost");

    // Nothing but what Git asks for is signed.
    fs::write(at("message"), "a message").unwrap();
    fs::write(at("key"), PUBLIC).unwrap();
    let (key, message) = (at("key"), at("message"));
    let asked = ["-Y", "sign", "-n", "file", "-f", key.to_str().unwrap()];
    let refused = Command::new(at("signs")).args(asked).arg(&message).output().unwrap();
    assert!(!refused.status.success() && !at("message.sig").exists(), "{refused:?}");
}
