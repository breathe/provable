# The one program the machine's user (`provable.user`) may run as root on a NixOS machine:
# switch to a system that is already built. It is given a store path and nothing else; it
# reads no checkout and evaluates nothing, so root runs only what Nix built.
#
# Whoever may run it may make the machine any system they can build, which is what deploying
# a system unattended means; the rule that allows it names this program alone.
{ pkgs }:
pkgs.writeShellScriptBin "provable-switch" ''
  set -euo pipefail
  if [[ $# -ne 1 ]]; then
    echo "usage: provable-switch SYSTEM (the store path of a built NixOS system)" >&2
    exit 2
  fi
  # The path itself, with no link on the way and nothing after it.
  system=$(${pkgs.coreutils}/bin/realpath -e -- "$1") || {
    echo "provable-switch: $1 is not there" >&2
    exit 2
  }
  if [[ "$system" != "$1" || ! "$system" =~ ^/nix/store/[a-z0-9]{32}-[A-Za-z0-9+._?=-]+$ ]]; then
    echo "provable-switch: $1 is not a store path" >&2
    exit 2
  fi
  if [[ ! -x "$system/bin/switch-to-configuration" ]]; then
    echo "provable-switch: $system is not a NixOS system (no bin/switch-to-configuration)" >&2
    exit 2
  fi
  ${pkgs.nix}/bin/nix-env --profile /nix/var/nix/profiles/system --set "$system"
  if [[ "$(${pkgs.coreutils}/bin/realpath /run/current-system)" == "$system" ]]; then
    echo "provable-switch: $system is the running system already"
    exit 0
  fi
  # In a unit of the system's own, as nixos-rebuild does it: the switch restarts and waits
  # on the managers of the users logged in, and must not be a child of one of them.
  exec /run/current-system/systemd/bin/systemd-run --collect --no-ask-password --pipe --quiet \
    --service-type=exec --unit=provable-switch-to-configuration --wait \
    "$system/bin/switch-to-configuration" switch
''
