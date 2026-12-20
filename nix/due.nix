# The program that runs what is due in a repository: `provable prove --due` in a checkout,
# the checks that run of themselves, and, where the machine names a branch, `provable admit
# --due`, the targets that judge that branch at the commit it names now. With what a
# background service has no login shell to say (where Git and Nix are, this machine's
# routes and binary cache). Which checks and targets those are, the repository's flake
# says (`on.every`, `on.branch`); whether one is due now, its records say.
#
# A job of its own, started by the machine's service manager on its interval. It asks for
# its turn among the machine's jobs first (`turn.nix`) and holds the repository's checkout
# while it runs, as a take of that repository does.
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
  # How many jobs the machine runs at a time, and the seconds until this one is started again.
  capacity ? 2,
  interval ? 300,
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
   ${import ./turn.nix { inherit lib; } {
     inherit provable capacity interval;
     job = "due-${name}";
     holds = [ flake ];
   }}
   status=0
   ${lib.escapeShellArg "${provable}/bin/provable"} prove --due
  --brief --flake ${lib.escapeShellArg flake} || status=$?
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
