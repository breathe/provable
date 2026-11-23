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
        ];
      };

      # Runs the workspace's tests offline from a copy of the source, with the crates
      # Cargo.lock names fetched by Nix.
      tests =
        pkgs:
        let
          vendor = pkgs.rustPlatform.importCargoLock { lockFile = ./Cargo.lock; };
        in
        pkgs.writeShellApplication {
          name = "provable-tests";
          runtimeInputs = [
            pkgs.cargo
            pkgs.rustc
            pkgs.cargo-nextest
            pkgs.stdenv.cc
            pkgs.coreutils
            # The tests run nix against a real flake.
            pkgs.nix
          ];
          # A check starts with an empty environment, so it sets what `nix develop` would for
          # the linker: on macOS, the SDK and the libiconv that Rust's standard library links.
          text =
            lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
              export DEVELOPER_DIR=${pkgs.apple-sdk}
              export SDKROOT=${pkgs.apple-sdk}/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk
              export MACOSX_DEPLOYMENT_TARGET=${pkgs.stdenv.hostPlatform.darwinMinVersion}
              export LIBRARY_PATH=${pkgs.libiconv}/lib
            ''
            + ''
              cp -R "$PROVABLE_INPUTS" source
              chmod -R u+w source
              cd source
              mkdir -p .cargo
              cat > .cargo/config.toml <<EOF
              [source.crates-io]
              replace-with = "vendored-sources"
              [source.vendored-sources]
              directory = "${vendor}"
              EOF
              export CARGO_HOME="$HOME/.cargo"
              exec cargo nextest run --workspace --offline --no-fail-fast
            '';
        };
    in
    {
      provable.checks = forSystems (pkgs: {
        tests = {
          command = [ (lib.getExe (tests pkgs)) ];
          inputs = source;
        };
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
          ];
        };
      });

      formatter = forSystems (pkgs: pkgs.nixfmt-rfc-style);
    };
}
