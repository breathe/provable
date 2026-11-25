# Helpers for declaring provable checks in a flake. A project takes them from provable's flake
# as `provable.lib`; they are plain functions over nixpkgs' `lib`.
{ lib }:
let
  # Every attribute a check may have: see docs/reference.md, Flake attributes.
  known = [
    "command"
    "inputs"
    "shell"
    "cache"
    "cacheSlot"
    "outputs"
    "consumes"
    "each"
    "copies"
    "needs"
    "always"
    "generates"
    "host"
    "timeout"
  ];
  list = lib.concatStringsSep ", ";
in
rec {
  # One check, its attributes checked: a misspelt one is an error here, where provable itself
  # would read past it.
  check =
    attrs:
    let
      unknown = lib.subtractLists known (builtins.attrNames attrs);
      missing = lib.subtractLists (builtins.attrNames attrs) [
        "command"
        "inputs"
      ];
    in
    assert lib.assertMsg (
      unknown == [ ]
    ) "provable.lib.check: unknown attribute ${list unknown}; a check has ${list known}";
    assert lib.assertMsg (missing == [ ]) "provable.lib.check: a check needs ${list missing}";
    attrs;

  # A Cargo workspace's checks: `fmt` (`cargo fmt --check`), `clippy` (warnings denied),
  # `compile` (built with `cargo nextest run --no-run`) and `tests` (run), each with its own
  # time and result, run offline in `shell` (which must provide cargo, rustfmt, clippy,
  # cargo-nextest and a linker) on the crates `cargoLock` names, fetched by Nix. Those that
  # build share one kept target folder, so `tests` finds what `compile` built.
  cargo =
    {
      pkgs,
      # Everything the workspace reads, as a store path: its key.
      src,
      shell,
      cargoLock ? src + "/Cargo.lock",
      # For git dependencies, as nixpkgs' importCargoLock takes them.
      outputHashes ? { },
      # The kept slot the two checks share.
      slot ? "workspace",
      timeout ? null,
    }:
    let
      vendor = pkgs.rustPlatform.importCargoLock (
        { lockFile = cargoLock; } // lib.optionalAttrs (outputHashes != { }) { inherit outputHashes; }
      );
      # The crates come from Nix, never the network.
      vendored = [
        "--config"
        ''source.crates-io.replace-with="vendored"''
        "--config"
        ''source.vendored.directory="${vendor}"''
        "--workspace"
        "--offline"
      ];
      # A check that builds: it keeps the target folder, in the slot the others share.
      building =
        command:
        check (
          {
            inherit shell command;
            inputs = src;
            cache = [ "CARGO_TARGET_DIR" ];
            cacheSlot = slot;
          }
          // lib.optionalAttrs (timeout != null) { inherit timeout; }
        );
      # nextest runs cargo again itself, so the source replacement is given to nextest, which
      # passes it on, rather than to the outer cargo.
      nextest =
        extra:
        building (
          [
            "cargo"
            "nextest"
            "run"
          ]
          ++ vendored
          ++ extra
        );
    in
    {
      # Read-only and builds nothing, so it keeps nothing. Without `--all`, which would
      # resolve dependencies: from a workspace's root that is every member.
      fmt = check (
        {
          inherit shell;
          inputs = src;
          command = [
            "cargo"
            "fmt"
            "--check"
          ];
        }
        // lib.optionalAttrs (timeout != null) { inherit timeout; }
      );
      clippy = building (
        [
          "cargo"
          "clippy"
        ]
        ++ vendored
        ++ [
          "--all-targets"
          "--"
          "--deny"
          "warnings"
        ]
      );
      compile = nextest [ "--no-run" ];
      tests = nextest [ "--no-fail-fast" ];
    };
}
