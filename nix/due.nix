# The program that runs a repository's checks that run of themselves and are due: `provable
# due` in a checkout, with what a background service has no login shell to say (where Git
# and Nix are). Which checks those are, and how often each is due, the repository's flake
# says (`on.every`); whether one is due now, its records say.
#
# Run by the machine's one follower (`follow_all.nix`) last, without its lock.
{ pkgs, lib }:
{
  # Names the program (`provable-due-<name>`).
  name,
  flake,
  provable,
  routes ? null,
}:
pkgs.writeShellScriptBin "provable-due-${name}" ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.gitMinimal
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
  status=0
  ${lib.escapeShellArg "${provable}/bin/provable"} prove --due --brief --flake ${lib.escapeShellArg flake} || status=$?
  # 1: a check that was due did not pass; its records say why. Anything else could not be
  # run at all.
  if ((status > 1)); then echo "$(date '+%F %T') provable-due-${name}: could not run (exit $status)"; fi
  exit 0
''
