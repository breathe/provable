# The program that proves for a gate elsewhere: a machine of a system that gate is not
# makes the builds and runs the checks the target requires of its system, when asked, and
# shares them as itself. What it does is `provable machine answer`
# (crates/provable_cli/src/answer.rs); this gives it what the machine's configuration says.
#
# A job of its own, started each time the machine looks (`look.nix`).
{ pkgs, lib }:
{
  # Names the program (`provable-prove-<name>`) and its state.
  name,
  # The repository the requests are published in: where the target's channel is pushed.
  url,
  # The project a request must be of.
  project,
  target ? "main",
  # SSH public keys, one of which must have signed a request for it to be built.
  signedBy,
  # The provable command that builds, and this machine's routes file and binary cache.
  provable,
  routes ? null,
  binaryCache ? null,
  # Whether the machine's collector watches the checks it runs. `null`: where there is one.
  observe ? null,
  # How many jobs the machine runs at a time, and the seconds until this one is started again.
  capacity ? 2,
  interval ? 30,
}:
assert lib.assertMsg (
  lib.filter (key: !lib.hasPrefix "mldsa65 " key) signedBy != [ ]
) "provable.prove.${name}.signedBy names no SSH key: a request nobody signed is not built";
pkgs.writeShellScriptBin "provable-prove-${name}" ''
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.gitMinimal
      # What is shared in an object store, and what a vault keeps, is asked for with curl.
      pkgs.curl
      # Git checks a commit's SSH signature with ssh-keygen.
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
  ${lib.optionalString (
    binaryCache != null
  ) "export PROVABLE_BINARY_CACHE=${lib.escapeShellArg binaryCache}"}
  exec ${
    lib.escapeShellArgs (
      [
        "${provable}/bin/provable"
        "machine"
        "answer"
        name
        "--url"
        url
        "--project"
        project
        "--target"
        target
        "--capacity"
        (toString capacity)
        "--interval"
        (toString interval)
      ]
      ++ lib.optional (observe != null) (if observe then "--observe" else "--no-observe")
      ++ lib.concatMap (key: [
        "--signed-by"
        key
      ]) signedBy
    )
  }
''
