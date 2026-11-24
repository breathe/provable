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
    assert lib.assertMsg (unknown == [ ])
      "provable.lib.check: unknown attribute ${list unknown}; a check has ${list known}";
    assert lib.assertMsg (missing == [ ]) "provable.lib.check: a check needs ${list missing}";
    attrs;

  # A Cargo workspace's checks: `compile` (built with `cargo nextest run --no-run`) and `tests`
  # (run), each with its own time and result, run offline in `shell` (which must provide
  # cargo, cargo-nextest and a linker) on the crates `cargoLock` names, fetched by Nix. They
  # share one kept target folder, so `tests` finds what `compile` built.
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
      nextest =
        extra:
        check (
          {
            inherit shell;
            inputs = src;
            cache = [ "CARGO_TARGET_DIR" ];
            cacheSlot = slot;
            # nextest runs cargo again itself, so the source replacement is given to nextest,
            # which passes it on, rather than to the outer cargo.
            command = [
              "cargo"
              "nextest"
              "run"
              "--config"
              ''source.crates-io.replace-with="vendored"''
              "--config"
              ''source.vendored.directory="${vendor}"''
              "--workspace"
              "--offline"
            ]
            ++ extra;
          }
          // lib.optionalAttrs (timeout != null) { inherit timeout; }
        );
    in
    {
      compile = nextest [ "--no-run" ];
      tests = nextest [ "--no-fail-fast" ];
    };
}
