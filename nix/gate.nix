# The program of a repository this machine gates: one turn of its gate (`provable gate`),
# with what a background service has no login shell to say (this machine's routes file and
# binary cache, and where Git and Nix are).
#
# A job of its own, started by the machine's service manager on its interval. A turn takes
# each input whose channel moved, runs the checks whose time has come, and admits each
# target that judges the branch at the commit it names now: whatever of those there is,
# it runs the repository's checks, which may take minutes. So it asks for its turn among
# the machine's jobs first (`turn.nix`), and holds the repository's checkout while it runs.
{ pkgs, lib }:
{
  # Names the program (`provable-gate-<name>`).
  name,
  path,
  inputs ? { },
  target ? "main",
  branch ? "main",
  remote ? "origin",
  provable,
  routes ? null,
  binaryCache ? null,
  wait ? 900,
  # Whether the machine's collector watches the checks it runs. `null`: where there is one.
  observe ? null,
  # How many jobs the machine runs at a time, and the seconds until this one is started again.
  capacity ? 2,
  interval ? 60,
}:
pkgs.writeShellScriptBin "provable-gate-${name}" ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.gitMinimal
      # What is shared in an object store, what a channel holds there, and what a vault keeps
      # are asked for and said with curl.
      pkgs.curl
      # Git checks a commit's SSH signature with ssh-keygen, and reaches a remote over SSH.
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
  ${lib.optionalString (
    binaryCache != null
  ) "export PROVABLE_BINARY_CACHE=${lib.escapeShellArg binaryCache}"}
  ${import ./turn.nix { inherit lib; } {
    inherit provable capacity interval;
    job = "gate-${name}";
    holds = [ path ];
  }}
  status=0
  ${
    lib.escapeShellArgs (
      [
        "${provable}/bin/provable"
        "gate"
        "--flake"
        path
        "--remote"
        remote
        "--branch"
        branch
        "--target"
        target
        "--wait"
        (toString wait)
      ]
      ++ lib.optional (observe != null) (if observe then "--observe" else "--no-observe")
      ++ lib.concatLists (
        lib.mapAttrsToList (
          input: of:
          [
            "--input"
            input
            "--channel"
            of.channel
            "--project"
            of.project
          ]
          ++ lib.concatMap (key: [
            "--signed-by"
            key
          ]) of.signedBy
        ) inputs
      )
    )
  } || status=$?
  # 1: a take is held, a check that was due did not pass, or a target was not admitted;
  # the repository's records say which and why. Anything else: a part could not be done.
  if ((status > 1)); then
    echo "$(date '+%F %T') provable-gate-${name}: a part of this turn could not be done (exit $status)"
  fi
  exit 0
''
