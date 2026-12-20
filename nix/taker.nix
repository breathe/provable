# The program that keeps one repository at the newest admitted commit of one of its
# inputs: `provable take`, with what a background service has no login shell to say (this
# machine's routes file and binary cache, and where Git and Nix are).
#
# A job of its own, started by the machine's service manager on its interval: a take runs a
# repository's checks and its gate, which may take minutes, so it asks for its turn among
# the machine's jobs first (`turn.nix`) and holds the repository's checkout while it runs.
{ pkgs, lib }:
{
  # Names the program (`provable-take-<name>`).
  name,
  flake,
  input ? "provable",
  target ? "main",
  channel ? "main",
  branch ? "main",
  remote ? "origin",
  signedBy ? [ ],
  provable,
  routes ? null,
  binaryCache ? null,
  wait ? 900,
  # How many jobs the machine runs at a time, and the seconds until this one is started again.
  capacity ? 2,
  interval ? 300,
}:
pkgs.writeShellScriptBin "provable-take-${name}" ''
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
  say() { echo "$(date '+%F %T') provable-take-${name}: $*"; }
  ${import ./turn.nix { inherit lib; } {
    inherit provable capacity interval;
    job = "take-${name}";
    holds = [ flake ];
  }}
  status=0

  ${lib.escapeShellArg "${provable}/bin/provable"} take --brief \
    --flake ${lib.escapeShellArg flake} \
    --branch ${lib.escapeShellArg branch} --remote ${lib.escapeShellArg remote} \
    --channel ${lib.escapeShellArg channel} --wait ${toString wait} \
    ${lib.concatMapStringsSep " " (key: "--signed-by ${lib.escapeShellArg key}") signedBy} \
    ${lib.escapeShellArg input} ${lib.escapeShellArg target} || status=$?
  # 1: held, or tried and not admitted; the repository's records say why. Anything else
  # could not be tried at all.
  if ((status > 1)); then say "could not take ${input} (exit $status)"; fi
  exit 0
''
