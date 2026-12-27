{
  description = "A Cargo workspace checked, built and gated by provable";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    provable.url = "github:breathe/provable";
    provable.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    {
      self,
      nixpkgs,
      provable,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      # The systems a commit must have passed on before it lands: keep those you check on.
      mainSystems = systems;
      forSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      system = pkgs: pkgs.stdenv.hostPlatform.system;
      # What the checks run with: the Rust that provable gives every project. The provable
      # command is not in it, so a new provable makes every check run again only when it
      # brings a new Rust.
      toolchain =
        pkgs:
        pkgs.mkShell {
          packages = [
            (provable.lib.rust { inherit self pkgs; })
            pkgs.cargo-nextest
          ];
        };
    in
    {
      devShells = forSystems (pkgs: {
        checks = toolchain pkgs;
        # The toolchain, and provable to run the checks.
        default = pkgs.mkShell {
          inputsFrom = [ (toolchain pkgs) ];
          packages = [ provable.packages.${system pkgs}.provable ];
        };
      });

      # `fmt`, `clippy`, `compile`, and `tests.<binary>` for each test binary, which runs again
      # only when that binary changes. Narrow `src` to what the crates read (nixpkgs'
      # lib.fileset), so editing a README builds nothing, and give `data` when the tests
      # read files at run time.
      provable.checks = forSystems (
        pkgs:
        provable.lib.cargo {
          inherit pkgs;
          src = ./.;
          shell = self.devShells.${system pkgs}.checks;
        }
      );

      # In a session loaded with `provable shell-env`, Cargo's home is a folder of the session's
      # own, so nothing in ~/.cargo reaches it.
      provable.homes = [ "CARGO_HOME" ];

      # This project's name: what is signed of its targets says it, and what follows the
      # project names it. Change it before anything does.
      provable.project = "example";

      # A commit admitted to `main` has passed every check above on these systems. To leave
      # one out, say why: `except.<system>.<check> = "the reason";`.
      provable.targets.main.systems = mainSystems;
    };
}
