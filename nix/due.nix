# The program that runs what is due in a repository: `provable prove --due` in a checkout,
# the checks that run of themselves, and, where the machine names a branch, `provable admit
# --due`, the targets that judge that branch at the commit it names now. With what a
# background service has no login shell to say (where Git and Nix are, this machine's
# routes and binary cache). Which checks and targets those are, the repository's flake
# says (`on.every`, `on.branch`); whether one is due now, its records say.
#
# Run by the machine's one follower (`follow_all.nix`) last, without its lock.
{ pkgs, lib }:
{
  # Names the program (`provable-due-<name>`).
  name,
  flake,
  provable,
  routes ? null,
  branch ? null,
  remote ? "origin",
  binaryCache ? null,
  wait ? 900,
}:
pkgs.writeShellScriptBin "provable-due-${name}" ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.gitMinimal
      # Git checks a commit's SSH signature with ssh-keygen, and reaches a remote over SSH.
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
  ${lib.optionalString (
    binaryCache != null
  ) "export PROVABLE_BINARY_CACHE=${lib.escapeShellArg binaryCache}"}
  status=0
  ${lib.escapeShellArg "${provable}/bin/provable"} prove --due --brief --flake ${lib.escapeShellArg flake} || status=$?
  # 1: a check that was due did not pass; its records say why. Anything else could not be
  # run at all.
  if ((status > 1)); then echo "$(date '+%F %T') provable-due-${name}: could not run (exit $status)"; fi
  ${lib.optionalString (branch != null) ''
    status=0
    ${lib.escapeShellArg "${provable}/bin/provable"} admit --due --brief --flake ${lib.escapeShellArg flake} \
      --remote ${lib.escapeShellArg remote} --branch ${lib.escapeShellArg branch} \
      --wait ${toString wait} || status=$?
    # 1: a target was not admitted; its records say why.
    if ((status > 1)); then echo "$(date '+%F %T') provable-due-${name}: could not admit what is due (exit $status)"; fi
  ''}
  exit 0
''
