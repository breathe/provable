{
  description = "Provable builds, tests and deploys with Nix: every result carries its evidence";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # Rust's own release binaries by exact version, where nixpkgs follows some weeks behind.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  # Read only by provable's own tests, which evaluate `homeManagerModules.machine` in it: a
  # flake that uses provable never fetches it.
  inputs.home-manager = {
    url = "github:nix-community/home-manager";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      home-manager,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      # A public key kept in a file, as a target names it.
      key = file: lib.removeSuffix "\n" (builtins.readFile file);
      lib = nixpkgs.lib;

      # The one Rust toolchain (cargo, rustc, clippy, rustfmt) the shell and the package use.
      # A new release is a new version here and `nix flake update rust-overlay`.
      rust = pkgs: (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.0".default;

      # What the Rust workspace reads: nothing else changes the tests' key.
      source = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./rustfmt.toml
          ./crates
          # The tests hold this catalogue and the Nix helpers to the code, when they compile.
          ./docs/reference.md
          ./nix/lib.nix
          # The options of the modules, which the catalogue names.
          ./nix/collector.nix
          ./nix/deploy_channel_options.nix
          ./nix/deploy_options.nix
          ./nix/deployment_options.nix
          ./nix/gate_options.nix
          ./nix/gc_options.nix
          ./nix/home_manager.nix
          ./nix/nixos.nix
          ./nix/prove_options.nix
          ./nix/root.nix
          # And the event tools' and the collector's own workspaces to this one.
          ./nix/event_tools/Cargo.toml
          ./nix/event_tools/Cargo.lock
          ./nix/collector/Cargo.toml
        ];
      };
      # The collector for Linux, and what its build is told (nix/collector/package.nix).
      collector =
        pkgs:
        import ./nix/collector/package.nix {
          inherit pkgs;
          crates = ./crates;
        };
      # The collector under its own unit in a machine of its own, where the test is root: one
      # test for each kernel, and with `provable` a real run of it is observed there. What
      # the test leaves is the check's inputs, so it is made, or made again, only when
      # something the machine is built from changed.
      collectorTried =
        pkgs: machine:
        self.lib.check {
          inputs = pkgs.testers.runNixOSTest (
            import ./nix/collector/machine.nix (
              {
                module = self.nixosModules.collector;
                tool = (collector pkgs).machineTool;
              }
              // machine
            )
          );
          command = [ "${pkgs.coreutils}/bin/true" ];
        };
      # The files of the repository that have a formatter other than rustfmt, for the check
      # that holds them to it, and the shell files among them, for the one that lints them.
      formatted = lib.fileset.fileFilter (
        file: file.hasExt "nix" || file.hasExt "toml" || file.hasExt "sh"
      ) ./.;
      shellFiles = lib.fileset.fileFilter (file: file.hasExt "sh") ./.;
      # The flake's formatter: nixfmt for Nix, taplo for TOML, shfmt for shell, each as its
      # own program would be run. `nix fmt` writes the files it is given, or every such file
      # Git tracks; with `--check` first it changes nothing and fails on a file that is not
      # as it would write it, which is the check `formats`.
      format =
        pkgs:
        pkgs.writeShellApplication {
          name = "provable-format";
          runtimeInputs = [
            pkgs.nixfmt
            pkgs.taplo
            pkgs.shfmt
            pkgs.gitMinimal
          ];
          text = ''
            check=
            if [ "''${1:-}" = --check ]; then
              check=1
              shift
            fi
            if [ $# -eq 0 ]; then
              mapfile -t files < <(git ls-files -- '*.nix' '*.toml' '*.sh')
            else
              files=("$@")
            fi
            nix=()
            toml=()
            shell=()
            for file in "''${files[@]}"; do
              case $file in
                *.nix) nix+=("$file") ;;
                *.toml) toml+=("$file") ;;
                *.sh) shell+=("$file") ;;
              esac
            done
            status=0
            # Two spaces, a `case`'s patterns indented, a space after a redirection, and a
            # line that continues beginning with its operator.
            shfmt=(shfmt -i 2 -ci -sr -bn)
            if [ -n "$check" ]; then
              [ ''${#nix[@]} -eq 0 ] || nixfmt --check "''${nix[@]}" || status=1
              [ ''${#toml[@]} -eq 0 ] || taplo fmt --check "''${toml[@]}" || status=1
              [ ''${#shell[@]} -eq 0 ] || "''${shfmt[@]}" -d "''${shell[@]}" || status=1
            else
              [ ''${#nix[@]} -eq 0 ] || nixfmt "''${nix[@]}" || status=1
              [ ''${#toml[@]} -eq 0 ] || taplo fmt "''${toml[@]}" || status=1
              [ ''${#shell[@]} -eq 0 ] || "''${shfmt[@]}" -w "''${shell[@]}" || status=1
            fi
            exit "$status"
          '';
        };
      # What the tests read when they run. A change to it runs every test binary of the
      # family that reads it again; a change to a crate runs the binaries built from it.
      # Most tests read only the front pages when they run. What each family reads was
      # found by watching (a step's `inputs_read`), and a file a test wants and is not
      # given fails that test, so a list too short shows at once.
      frontPages = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          # The front pages, which a test holds to the commands and record values the code
          # has.
          ./README.md
          ./SECURITY.md
          # The model `provable show evidence` reads by: its test has Lean judge the chains it
          # writes. (It copies the file, which on macOS clones it and reads no byte of it,
          # so watching did not show this one: the test failing without it did.)
          ./proofs/evidence.lean
        ];
      };
      # And the tests that call Nix itself read the Nix helpers and the templates.
      data = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./nix
          ./templates
          # An example whose page a test holds to what provable does.
          ./examples/reuse
          # The nixpkgs it locks, which a fixture flake names by source and hash so that Nix
          # finds it in the store and does not hash the whole of it at each evaluation.
          ./flake.lock
          # The front pages, which a test holds to the commands and record values the code
          # has.
          ./README.md
          ./SECURITY.md
          # The model `provable show evidence` reads by: its test has Lean judge the chains it
          # writes.
          ./proofs/evidence.lean
          # The two crates the event tools are built from, which a fixture flake gives
          # `lib.nix` so that its tests send their results as events.
          ./crates/provable_events
          ./crates/provable_event_tools
        ];
      };
    in
    {
      # Helpers for declaring checks, for any project: `provable.lib`.
      lib = import ./nix/lib.nix {
        lib = nixpkgs.lib;
        crates = ./crates;
      };

      # A new project that provable checks from its first commit: `nix flake init -t`.
      templates.cargo = {
        path = ./templates/cargo;
        description = "A Cargo workspace checked, built and gated by provable";
      };
      templates.default = self.templates.cargo;

      # A home-manager module for what a machine does of provable's (it gates, proves for
      # and deploys): see nix/home_manager.nix.
      # Its deployments run this flake's provable command (`provable.package`).
      homeManagerModules.machine =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/home_manager.nix ];
          provable.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
        };

      # The same for a NixOS machine: see nix/nixos.nix.
      nixosModules.machine =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/nixos.nix ];
          provable.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
        };

      # Root on a NixOS machine through provable's root service, approved by its owner's
      # presence: see nix/root.nix.
      nixosModules.root =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/root.nix ];
          provable.root.package = lib.mkDefault self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
        };

      # A NixOS machine's collector, which says what a run's processes did: see
      # nix/collector.nix.
      nixosModules.collector =
        { lib, pkgs, ... }:
        {
          imports = [ ./nix/collector.nix ];
          provable.collector.package =
            lib.mkDefault
              self.packages.${pkgs.stdenv.hostPlatform.system}.collector;
        };

      # The workspace formatted, linted and compiled, then each test binary run alone, in the
      # development shell: `fmt`, `clippy`, `compile`, and one `tests.<binary>` for each
      # binary `compile` made, each with its own time and result.
      # And `proofs`: Lean checks what provable's rules are stated to rest on (proofs/), so a
      # commit that breaks a theorem is not admitted.
      provable.checks = forSystems (
        pkgs:
        self.lib.cargo {
          inherit pkgs;
          src = source;
          data = frontPages;
          shell = self.devShells.${pkgs.stdenv.hostPlatform.system}.default;
          cargoLock = ./Cargo.lock;
          # The files that hold only tests: a fix's changes to these are run against the
          # parent's code (red). A test inline in a module's own file is not among them.
          testFiles = [
            "crates/*/src/tests.rs"
            "crates/*/src/tests/**"
            "crates/*/tests/**"
          ];
          # The tests that call Nix itself take most of the suite's time (`provable show costs`),
          # so they are a check of their own: the rest answer in a third of the time, and
          # the target requires both. They read the Nix helpers and the templates, which
          # the others do not, so only they run again when one of those changes.
          apart.real-nix = {
            filter = "test(/real_nix_/)";
            inherit data;
          };
          # And the one that drives real shells, the longest of all, reads none of that.
          apart.real-shells = "test(/real_shells_/)";
        }
        // {
          proofs = {
            shell = self.devShells.${pkgs.stdenv.hostPlatform.system}.default;
            inputs = ./proofs;
            command = [
              "sh"
              "prove.sh"
            ];
          };
          # Every Nix, TOML and shell file is as the flake's formatter (`nix fmt`) writes it:
          # with `fmt`, which holds the Rust to rustfmt, nothing committed that has a
          # formatter is formatted another way.
          formats = {
            inputs = lib.fileset.toSource {
              root = ./.;
              fileset = formatted;
            };
            command = [
              "${format pkgs}/bin/provable-format"
              "--check"
            ]
            ++ map (file: lib.path.removePrefix ./. file) (lib.fileset.toList formatted);
          };
          # And every shell file passes ShellCheck. A script written inside a Nix file is
          # checked when it is built, where it is made with `writeShellApplication`.
          shell-lint = {
            inputs = lib.fileset.toSource {
              root = ./.;
              fileset = shellFiles;
            };
            command = [
              "${pkgs.shellcheck}/bin/shellcheck"
            ]
            ++ map (file: lib.path.removePrefix ./. file) (lib.fileset.toList shellFiles);
          };
        }
        # The newest kernel, and the one a machine has when it asks for none.
        // lib.optionalAttrs (pkgs.stdenv.hostPlatform.system == "x86_64-linux") {
          collector-latest = collectorTried pkgs {
            kernel = pkgs.linuxPackages_latest;
            provable = self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
          };
          collector-default = collectorTried pkgs { kernel = pkgs.linuxPackages; };
        }
      );

      # In a session loaded with `provable shell-env`, Cargo keeps its home in a folder of the
      # session's own: nothing in the caller's ~/.cargo (its bin, its config) reaches it.
      provable.homes = [ "CARGO_HOME" ];

      # Whose the records signed of this repository are: what follows it names this, and
      # refuses another project's though the same machine signed it.
      provable.project = "provable";

      # What may be built and pushed: the provable command. A binary cache's folder belongs to
      # a machine, so it is given to `provable build` and `gate` (`PROVABLE_BINARY_CACHE`).
      provable.builds = forSystems (
        pkgs:
        {
          provable = self.packages.${pkgs.stdenv.hostPlatform.system}.provable;
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          enclave-key = self.packages.${pkgs.stdenv.hostPlatform.system}.enclave-key;
          # Kept in the binary cache, so they can be read when where they were published is
          # gone. That is a copy for whoever may read the cache: a cache open to anyone is no
          # place for them.
          papers = self.packages.${pkgs.stdenv.hostPlatform.system}.papers;
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          tpm-key = self.packages.${pkgs.stdenv.hostPlatform.system}.tpm-key;
          collector = self.packages.${pkgs.stdenv.hostPlatform.system}.collector;
        }
      );

      # The binary cache the builds go to is shared by the machines that build provable, each
      # for its own system; where it is belongs to a machine (`PROVABLE_BINARY_CACHE`). It is
      # read and written as these authorities, which a machine has by a route, and each machine
      # signs what it built with its own key under the one name `provable-build`: the public
      # halves are these. A cache given for a run as a folder needs neither of the first two.
      provable.binaryCache = {
        readAuthority = "nix-cache-read";
        writeAuthority = "nix-cache-write";
        signAuthority = "provable-build";
        publicKeys = [
          "provable-local-1:ljfb3MN8IoTJ8puUmznalOMFpmuOzR4qwQX5sdN3G0Q="
          "provable-local-2:HkF5haUDszTqAmrzpYJ+LNJ+pWkPrmuV4Ic/4xdlFb0="
        ];
      };

      # What a commit of provable must meet before it lands: its checks passed on the Mac,
      # where it is gated, and on Linux, and the provable command built for both. The
      # gating machine checks and builds its own system's; the other system's is checked and
      # built by a machine of that system when the gate asks (`provable admit --wait`).

      # provable is checked by the provable it builds: a machine that checks a commit of
      # this repository for a gate elsewhere uses that commit's own command, as the gate
      # does, so that both compute a check's key the same way.
      provable.checkedBy = "provable";
      # Its checks run only where provable confines them itself: a pass means one thing.
      provable.requireConfined = true;
      # Every run of its checks tries passes again behind itself.
      provable.recheckAfter = true;

      # Several commits that belong together reach whoever takes provable as one move of the
      # channel. Each is admitted here first, which judges what it claims against its parent
      # and publishes nothing; the last of them is then admitted to `main`, from the same
      # passes. Linux is asked for its part of a commit ahead of that with `provable ask main`.
      provable.targets.candidate = {
        inherit (self.provable.targets.main) claims requireConfined;
        checks = { inherit (self.provable.targets.main.checks) aarch64-darwin; };
      };

      provable.targets.main = {
        # A commit that says what it is (`Change:`, `Test:`, `Metric:`) is held to it: one
        # whose claim the evidence contradicts does not land. A claim not yet tried, and a
        # commit that claims nothing, land as before.
        claims = "uncontradicted";
        checks.aarch64-darwin = [
          "fmt"
          "clippy"
          "compile"
          "tests"
          "tests-real-nix"
          "tests-real-shells"
          "proofs"
          "formats"
          "shell-lint"
        ];
        # And on Linux, where a machine of that system runs them when the gate asks and
        # shares its passes: a change is run on each kind of machine before any follows it.
        checks.x86_64-linux = [
          "fmt"
          "clippy"
          "compile"
          "tests"
          "tests-real-nix"
          "tests-real-shells"
          "proofs"
          "formats"
          "shell-lint"
          "collector-latest"
          "collector-default"
        ];
        builds.aarch64-darwin = [
          "provable"
          "enclave-key"
          "papers"
        ];
        builds.x86_64-linux = [
          "provable"
          "tpm-key"
          "collector"
        ];
        # The channel of admitted commits offers that command: a machine deploys provable as
        # it deploys anything provable gates.
        channel.aarch64-darwin.provable = {
          build = "provable";
        };
        # And the Mac's hardware key program, which a machine's routes file names.
        channel.aarch64-darwin.enclave-key = {
          build = "enclave-key";
        };
        # The same for a Linux machine: the command, and the hardware key program for a TPM.
        channel.x86_64-linux.provable = {
          build = "provable";
        };
        channel.x86_64-linux.tpm-key = {
          build = "tpm-key";
        };
        # And its collector, which `nixosModules.collector` runs.
        channel.x86_64-linux.collector = {
          build = "collector";
        };
        # The channel is pushed to where the repository is published, and each of its commits
        # is signed by a key the gating machine's hardware holds: whoever takes it names this
        # public key (`signedBy`) and takes nothing another key signed.
        channelRemote = "origin";
        # The channel gives this flake's own outputs too, from the admitted commit: the
        # modules, `lib`, and the packages it has no build to offer for. Everything this flake
        # reads is what they are made of, so a commit that changes none of it (a document, an
        # agent's instructions) gives whoever takes it nothing new.
        channelSource.code = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            ./flake.nix
            ./flake.lock
            ./Cargo.toml
            ./Cargo.lock
            ./rustfmt.toml
            ./crates
            ./docs/reference.md
            ./hardware
            ./keys
            ./nix
            ./templates
          ];
        };
        # Signed by the key of whichever machine gates: `this-machine` is each machine's name,
        # in its routes, for its own. And co-signed by a post-quantum key the same hardware
        # holds (ML-DSA-65), over the record, the generated flake and the count of the
        # channel's moves: the commit's own signature is of an algorithm a quantum computer
        # breaks, and this one is not. A taker that names both keys requires both.
        channelAuthority = "this-machine";
        channelCosigner = "this-machine-pq";
        # The two machines that may gate: a key each one's hardware holds, and its co-signing
        # key (a TPM has no post-quantum signature of its own, so it seals that one).
        channelKeys = [
          (key ./keys/machine_1.pub)
          (key ./keys/machine_1_mldsa65.pub)
          (key ./keys/machine_2.pub)
          (key ./keys/machine_2_mldsa65.pub)
        ];
        # Either machine may gate, and neither can run the other's checks: a gate shares the
        # passes it made beside the builds, signed by its post-quantum key, and takes the
        # ones the other shared, when one of these keys signed them.
        passAuthority = "this-machine-pq";
        # A gate told no wait waits this long for the Linux machine's checks and builds; an
        # admit starts a recheck behind itself; and an admitted commit lands on main.
        wait = 900;
        # And only a pass made so counts as evidence for this target.
        requireConfined = true;
        recheckAfter = true;
        land = {
          remote = "origin";
          branch = "main";
        };
        passKeys = [
          (key ./keys/machine_1_mldsa65.pub)
          (key ./keys/machine_2_mldsa65.pub)
          # They sign nothing now. A pass they signed is taken while its key stands.
          (key ./keys/channel_mldsa65.pub)
          (key ./keys/channel_mldsa65_2.pub)
        ];
      };

      packages = forSystems (
        pkgs:
        rec {
          provable =
            (pkgs.makeRustPlatform {
              cargo = rust pkgs;
              rustc = rust pkgs;
            }).buildRustPackage
              (
                {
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
                  # The Nix store's database is read with SQLite, linked as the shell links it.
                  nativeBuildInputs = [ pkgs.pkg-config ];
                  buildInputs = [ pkgs.sqlite ];
                  meta.mainProgram = "provable";
                }
                # On Linux a check is confined in namespaces made by bubblewrap, whose place
                # provable is told when it is compiled.
                // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                  PROVABLE_BWRAP = "${pkgs.bubblewrap}/bin/bwrap";
                }
              );
          default = provable;
          papers = import ./nix/papers.nix { inherit pkgs; };
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          # The Mac's hardware key program (hardware/enclave_key.swift): it links only what the
          # system itself provides, CryptoKit among it.
          enclave-key = pkgs.stdenv.mkDerivation {
            name = "enclave-key";
            src = ./hardware/enclave_key.swift;
            dontUnpack = true;
            nativeBuildInputs = [ pkgs.swift ];
            # The interface of the Secure Enclave's ML-DSA keys, which macOS has from 26; on an
            # earlier system the program still runs, and says so when asked for one.
            buildInputs = [ pkgs.apple-sdk_26 ];
            # Named `provable-key`, since the system names the program in each prompt a key
            # that asks for its holder shows ("provable-key is trying to approve …");
            # `enclave-key`, its name before, is the same program.
            buildPhase = "swiftc -O $src -o provable-key";
            installPhase = "mkdir -p $out/bin && cp provable-key $out/bin/ && ln -s provable-key $out/bin/enclave-key";
            meta.mainProgram = "provable-key";
          };
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          # What reads the kernel for a run that asks what its processes did.
          collector = (collector pkgs).package;
          # The hardware key program for a machine with a TPM 2.0 (hardware/tpm_key.sh), with the
          # tools it calls.
          tpm-key = pkgs.writeShellApplication {
            name = "tpm-key";
            runtimeInputs = [
              pkgs.tpm2-tools
              pkgs.openssl
              pkgs.jq
              pkgs.coreutils
              pkgs.gnused
            ];
            # The script sets its own options and is checked where it is written.
            bashOptions = [ ];
            checkPhase = "";
            text = builtins.readFile ./hardware/tpm_key.sh;
          };
        }
      );

      devShells = forSystems (pkgs: {
        default = pkgs.mkShell (
          {
            # The Nix store's database is read with SQLite, linked as the package links it.
            buildInputs = [ pkgs.sqlite ];
            packages = [
              (rust pkgs)
              pkgs.cargo-nextest
              pkgs.pkg-config
              # provable runs `nix`; its tests run it against real flakes.
              pkgs.nix
              # On macOS the shell points DEVELOPER_DIR at Nix's SDK, where the system's
              # /usr/bin/git shim finds no git.
              pkgs.gitMinimal
              # Git signs and checks a channel's commit with ssh-keygen.
              pkgs.openssh
              # The shells `provable shell-hook` writes for; its test runs each (bash is the
              # shell's own).
              pkgs.fish
              pkgs.zsh
              # A post-quantum signature is checked with it (ML-DSA, from OpenSSL 3.5), as a
              # channel's co-signature is; the tests' stand-in for a hardware key signs with it.
              pkgs.openssl
              # What a vault keeps is asked for over HTTP with it; the test's server answers.
              pkgs.curl
              # Checks the proofs of what provable's rules rest on (proofs/).
              pkgs.lean4
            ];
            # provable's tests build a fixture flake's shell from the same nixpkgs.
            PROVABLE_TEST_NIXPKGS = "${nixpkgs}";
            # And evaluate the home-manager module in this home-manager.
            PROVABLE_TEST_HOME_MANAGER = "${home-manager}";
          }
          # On Linux a check is confined in namespaces made by bubblewrap, whose place provable
          # is told when it is compiled: the tests' provable here, as the packaged one. And
          # the collector's build is told what compiles its programs for the kernel.
          // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux (
            {
              PROVABLE_BWRAP = "${pkgs.bubblewrap}/bin/bwrap";
            }
            // (collector pkgs).bpf
          )
        );
      });

      formatter = forSystems format;
    };
}
