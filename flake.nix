{
  description = "Provable builds, tests and deploys with Nix: every result carries its evidence";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      lib = nixpkgs.lib;

      # What the Rust workspace reads: nothing else changes the tests' key.
      source = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./rustfmt.toml
          ./crates
          # The tests hold this catalogue to the code.
          ./docs/reference.md
        ];
      };

      # The crates Cargo.lock names, fetched by Nix, so the tests run offline.
      vendor = pkgs: pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
    in
    {
      # The workspace compiled, then its tests run, in the development shell in a kept copy of
      # the source with a kept target folder, so a change rebuilds only the crates it touches.
      # Two checks, so each has its own time and result; they share one cache slot, so
      # `tests` finds what `compile` built (checks run in name order).
      provable.checks = forSystems (pkgs:
        let
          nextest = extra: {
            shell = self.devShells.${pkgs.stdenv.hostPlatform.system}.default;
            inputs = source;
            cache = [ "CARGO_TARGET_DIR" ];
            cacheSlot = "workspace";
            # nextest runs cargo again itself, so the source replacement is given to nextest,
            # which passes it on, rather than to the outer cargo.
            command = [
              "cargo"
              "nextest"
              "run"
              "--config"
              ''source.crates-io.replace-with="vendored"''
              "--config"
              ''source.vendored.directory="${vendor pkgs}"''
              "--workspace"
              "--offline"
            ] ++ extra;
          };
        in {
          compile = nextest [ "--no-run" ];
          tests = nextest [ "--no-fail-fast" ];
        });

      # What may be built and pushed: the provable command. A binary cache's folder and keys
      # belong to a machine, so they are given to `provable build` and `gate` as flags.
      provable.builds = forSystems (pkgs: {
        provable = self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
      });

      # What a commit of provable must meet before it lands, on the Mac where it runs today:
      # both checks passed, and the provable command in the binary cache given to the gate.
      # Linux joins once a pass made on a Linux runner can be read here.
      provable.targets.main = {
        checks.aarch64-darwin = [
          "compile"
          "tests"
        ];
        builds.aarch64-darwin = [ "provable" ];
      };

      packages = forSystems (pkgs: rec {
        provable = pkgs.rustPlatform.buildRustPackage {
          pname = "provable";
          version = "0.0.0";
          src = source;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [
            "--bin"
            "provable"
          ];
          # The tests run as the check `tests`, which needs the Nix daemon a build has not.
          doCheck = false;
          meta.mainProgram = "provable";
        };
        default = provable;
      });

      devShells = forSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo
            pkgs.rustc
            pkgs.clippy
            pkgs.rustfmt
            pkgs.cargo-nextest
            # provable runs `nix`; its tests run it against real flakes.
            pkgs.nix
            # On macOS the shell points DEVELOPER_DIR at Nix's SDK, where the system's
            # /usr/bin/git shim finds no git.
            pkgs.gitMinimal
          ];
          # provable's tests build a fixture flake's shell from the same nixpkgs.
          PROVABLE_TEST_NIXPKGS = "${nixpkgs}";
        };
      });

      formatter = forSystems (pkgs: pkgs.nixfmt-rfc-style);
    };
}
