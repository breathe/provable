# The program of a machine's collection (`provable machine gc`), when the machine collects
# a binary cache (`provable.binaryCache.collectAuthority`): its store, and the cache, whose collection is due once a
# day (docs/design.md, What the binary cache keeps). A job of its own, started by the
# machine's service manager on its interval, that asks for its turn among the machine's
# jobs first (`turn.nix`).
{ pkgs, lib }:
{
  provable,
  routes ? null,
  binaryCache,
  cacheAuthority ? null,
  capacity ? 2,
}:
pkgs.writeShellScriptBin "provable-gc" ''
  set -euo pipefail
  # What is asked of an object store is asked with curl.
  export PATH="${lib.makeBinPath [ pkgs.curl ]}:$PATH:/nix/var/nix/profiles/default/bin"
  ${import ./turn.nix { inherit lib; } {
    inherit provable capacity;
    interval = (import ./every.nix).gc;
    job = "gc";
  }}
  status=0
  ${
    lib.escapeShellArgs (
      [
        "${provable}/bin/provable"
        "machine"
        "gc"
        "--binary-cache"
        binaryCache
      ]
      ++ lib.optionals (cacheAuthority != null) [
        "--cache-authority"
        cacheAuthority
      ]
      ++ lib.optionals (routes != null) [
        "--routes"
        routes
      ]
    )
  } || status=$?
  if ((status != 0 && status != 75)); then
    echo "$(date '+%F %T') provable-gc: the collection could not be done (exit $status)"
  fi
  exit 0
''
