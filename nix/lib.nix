# Helpers for declaring provable checks in a flake. A project takes them from provable's flake
# as `provable.lib`; they are plain functions over nixpkgs' `lib`. `crates` is provable's
# own crates folder, which the flake gives: the event tools are built from two of them.
# Imported alone, with none, there are no event tools and `cargo` runs its tests without
# sending their results. `rustBin` gives Rust's releases for a nixpkgs (rust-overlay's
# `mkRustBin { }`), which `rust` picks from.
{
  lib,
  crates ? null,
  rustBin ? null,
}:
let
  # The version `rust` gives. It is changed here, with `nix flake update rust-overlay` when
  # the locked rust-overlay does not have it yet.
  rustVersion = "1.100.1";
  # Every attribute a check may have: see docs/reference.md, Flake attributes.
  known = [
    "command"
    "inputs"
    "shell"
    "env"
    "cache"
    "cacheSlot"
    "outputs"
    "consumes"
    "each"
    "members"
    "copies"
    "needs"
    "always"
    "generates"
    "host"
    "network"
    "gpu"
    "exclusive"
    "borrows"
    "timeout"
    "on"
    "quiet"
    "detached"
    "silent"
    "notNow"
    "summary"
    "testFiles"
    "selectTests"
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
    # A check runs in a copy of its inputs, so they are a folder: a file given here would fail
    # only when the check starts. Only a path is looked at; a derivation is not built for it.
    assert lib.assertMsg (
      !(builtins.isPath attrs.inputs) || builtins.readFileType attrs.inputs == "directory"
    ) "provable.lib.check: `inputs` is a folder the check runs in a copy of, not a file";
    # A detached check runs on the machine as launchd starts it, so it is a host check.
    assert lib.assertMsg (
      !(attrs.detached or false) || (attrs.host or false)
    ) "provable.lib.check: a `detached` check is a host check: give it `host = true`";
    # A detached check's output is written by the service manager, so provable cannot tell
    # its standard error from its standard output.
    assert lib.assertMsg (!(attrs.silent or false) || !(attrs.detached or false))
      "provable.lib.check: a `detached` check cannot be `silent`: its output is written by the machine's service manager";
    # `exclusive` is the whole machine or the locks it names. `quiet` is the older name for
    # the whole machine, still read.
    assert lib.assertMsg (
      !(attrs ? exclusive) || attrs.exclusive == true || builtins.isList attrs.exclusive
    ) "provable.lib.check: `exclusive` is true, for the whole machine, or a list of lock names";
    assert lib.assertMsg (
      !(attrs ? on)
      || (
        builtins.attrNames attrs.on == [ "every" ] && builtins.isInt attrs.on.every && attrs.on.every > 0
      )
      || attrs.on == { named = true; }
    ) "provable.lib.check: `on` is { every = SECONDS; }, a whole number above 0, or { named = true; }";
    # The exit code by which the command says it could not observe now: not 0, which is a
    # pass, and one a process can exit with.
    assert lib.assertMsg (
      !(attrs ? notNow) || (builtins.isInt attrs.notNow && attrs.notNow > 0 && attrs.notNow < 256)
    ) "provable.lib.check: `notNow` is an exit code from 1 to 255";
    # Which of the repository's files are tests: patterns relative to its root, as Git
    # matches them (`tests/**`, `**/test_*.py`).
    assert lib.assertMsg (
      !(attrs ? testFiles)
      || (builtins.isList attrs.testFiles && builtins.all builtins.isString attrs.testFiles)
    ) "provable.lib.check: `testFiles` is a list of patterns, such as [ \"tests/**\" ]";
    # A member of a family has variables of its own and nothing else.
    assert lib.assertMsg
      (builtins.all (member: lib.subtractLists [ "env" ] (builtins.attrNames member) == [ ]) (
        lib.attrValues (attrs.members or { })
      ))
      "provable.lib.check: `members` is { <item>.env = { VARIABLE = VALUE; }; }; a member declares nothing else";
    attrs;

  # A check that a Cargo git dependency is what the flake's lock has for the input that
  # names the same repository: a project that takes one source both as a flake input (for
  # its Nix parts) and as a crate has two pins, and this holds them to one source. A crate
  # may be at another commit than the input when what it is built from is the same at both:
  # its folder, and the `[workspace]` sections of the manifests above it. `provable take`
  # leaves such a crate where it is (`provable.takes.<input>.crates`). It reads `flake.lock`
  # and `Cargo.lock` of `src`, and fails, naming both commits, when a crate from the input's
  # repository is different at the commit it is locked at, or when there is none.
  cargoPin =
    {
      pkgs,
      # A store path holding `flake.lock` and `Cargo.lock`.
      src,
      # The flake input.
      input,
    }:
    let
      flakeLock = builtins.fromJSON (builtins.readFile "${src}/flake.lock");
      locked = flakeLock.nodes.${flakeLock.nodes.root.inputs.${input}}.locked;
      url = locked.url or null;
      rev = locked.rev or null;
      # Each crate that comes from the input's repository, with the commit it is at.
      crates =
        map
          (package: {
            inherit (package) name;
            at = lib.last (lib.splitString "#" package.source);
          })
          (
            builtins.filter (
              package:
              lib.hasPrefix "git+${url}?" (package.source or "")
              || lib.hasPrefix "git+${url}#" (package.source or "")
            ) (builtins.fromTOML (builtins.readFile "${src}/Cargo.lock")).package
          );
      elsewhere = builtins.filter (crate: crate.at != rev) crates;
      # The repository as it is at a commit: fetched only when a crate is at another.
      tree =
        commit:
        builtins.fetchGit {
          inherit url;
          rev = commit;
          allRefs = true;
        };
      awk = "${pkgs.gawk}/bin/awk";
    in
    assert lib.assertMsg (
      url != null && rev != null
    ) "provable.lib.cargoPin: flake.lock locks no input ${input} to a Git commit";
    assert lib.assertMsg (crates != [ ])
      "provable.lib.cargoPin: Cargo.lock has no crate from ${url}, the repository of the flake input ${input}";
    check {
      inputs = src;
      command = [
        (pkgs.writeShellScript "provable-cargo-pin" ''
          set -euo pipefail
          # The folder in the tree $1 of the crate $2, from the tree's root.
          folder() {
            (cd "$1" && ${pkgs.findutils}/bin/find . -name Cargo.toml -exec ${awk} -v name="$2" '
              /^\[/ { within = $0 == "[package]" }
              within && /^name *=/ { split($0, said, "\""); if (said[2] == name) print FILENAME }' {} +) |
              ${pkgs.gnused}/bin/sed 's|/Cargo.toml$||'
          }
          workspace() { [ ! -f "$1" ] || ${awk} '/^\[/ { within = /^\[workspace/ } within && NF' "$1"; }
          # Whether the crate $1 is built from the same in the trees $2 and $3.
          same() {
            local at now above
            at=$(folder "$2" "$1")
            now=$(folder "$3" "$1")
            [ -n "$at" ] && [ "$at" = "$now" ] || return 1
            ${pkgs.diffutils}/bin/diff -rq "$2/$at" "$3/$at" >&2 || return 1
            above=$at
            while [ "$above" != . ]; do
              above=$(${pkgs.coreutils}/bin/dirname "$above")
              [ "$(workspace "$2/$above/Cargo.toml")" = "$(workspace "$3/$above/Cargo.toml")" ] || return 1
            done
          }
          ${lib.concatMapStringsSep "\n" (crate: ''
            same ${crate.name} ${tree crate.at} ${tree rev} || {
              echo "the flake input ${input} is locked at ${rev}, and Cargo.lock has the crate ${crate.name} of that repository at ${crate.at}, where it is not the same" >&2
              exit 1
            }
          '') elsewhere}
        '')
      ];
    };

  # The Rust toolchain every project uses: cargo, rustc, clippy and rustfmt, one package, at
  # the version provable has. A new version therefore reaches a project as a take, which its
  # own gate tries. A project adds the systems it compiles for beside the machine's own
  # (`targets`) and further parts of the release (`components`).
  #
  # One that has to stay at another version says so in its flake, with the reason:
  # `provable.differs.rust = { version = "1.99.0"; why = "…"; };`. It is read from there, so
  # what a project says of itself is what it uses, and `provable converge` lists it.
  # Removing that line is all it takes to be at provable's version again.
  rust =
    {
      # The project's flake.
      self,
      pkgs,
      targets ? [ ],
      components ? [ ],
    }:
    let
      declared = self.provable.differs or { };
      unknown = lib.subtractLists [ "rust" ] (builtins.attrNames declared);
      differs = declared.rust or null;
      version = if differs == null then rustVersion else differs.version;
      releases = (rustBin pkgs).stable;
    in
    assert lib.assertMsg (rustBin != null)
      "provable.lib.rust: this library was imported without Rust's releases; take it from provable's flake (provable.lib)";
    assert lib.assertMsg (
      unknown == [ ]
    ) "provable.differs: provable gives no ${list unknown} a project could differ from; it has rust";
    assert lib.assertMsg (
      differs == null
      ||
        builtins.attrNames differs == [
          "version"
          "why"
        ]
        && builtins.all (said: builtins.isString said && said != "") (builtins.attrValues differs)
    ) "provable.differs.rust is { version = \"1.99.0\"; why = \"the reason\"; }, and both are needed";
    assert lib.assertMsg (
      releases ? ${version}
    ) "provable.differs.rust: the locked rust-overlay has no stable Rust ${version}";
    releases.${version}.default.override {
      inherit targets;
      extensions = components;
    };

  # A check that this Mac's Xcode is the one a committed file names, for the checks that
  # build with it. Nix cannot hold Xcode, so no key sees it change: those checks read the
  # file as one of their inputs, and name this one in `needs`. After an Xcode upgrade it
  # fails until `provable update` writes the file, and committing that runs them again. The
  # SDKs are part of Xcode, so its build number says which they are too. The file is one
  # line, `Xcode 27.3 (27C47)`. `DEVELOPER_DIR` chooses the Xcode when set, as it does for
  # Apple's own tools.
  xcode =
    {
      pkgs,
      # The project's folder, and the file's path in it.
      root,
      file,
    }:
    check {
      host = true;
      always = true;
      generates = "GENERATED";
      timeout = 60;
      # A file that is not there yet is written by `provable update` too.
      inputs = lib.fileset.toSource {
        inherit root;
        fileset = lib.fileset.maybeMissing (root + "/${file}");
      };
      command = [
        (pkgs.writeShellScript "provable-xcode" ''
          set -euo pipefail
          developer=''${DEVELOPER_DIR:-$(/usr/bin/xcode-select -p)}
          about=$developer/../version.plist
          value() { ${pkgs.gnused}/bin/sed -n "/<key>$1<\/key>/{n;s/.*<string>\(.*\)<\/string>.*/\1/p}" "$about"; }
          if [ ! -f "$about" ] || [ -z "$(value ProductBuildVersion)" ]; then
            echo "$developer is not in an Xcode: choose one with xcode-select --switch" >&2
            exit 1
          fi
          to="$GENERATED/"${lib.escapeShellArg file}
          ${pkgs.coreutils}/bin/mkdir -p "$(${pkgs.coreutils}/bin/dirname "$to")"
          echo "Xcode $(value CFBundleShortVersionString) ($(value ProductBuildVersion))" > "$to"
        '')
      ];
    };

  # The programs that send events for what cannot send its own (docs/design.md, Sampling a
  # run): `provable-nextest-events`, which runs a test command and sends each result it
  # reports, and `provable-event`, which sends one event made from a script's words. A
  # package of their own, built from the two small crates alone in a workspace of their own
  # (nix/event_tools), so it is built again only when they change. `cargo` below uses the
  # first; a check whose script sends events has this package in its shell, or names
  # `${provable.lib.eventTools pkgs}/bin/provable-event` in its command. Either way its path
  # is in the check's key: a change to the two crates, whatever it is, runs every Cargo test
  # of every project again, once each has taken it. A test holds them to what they were, so
  # that one is meant; what only provable needs goes in provable.
  eventTools =
    pkgs:
    let
      # Each crate as a store path of its own, named by its content alone: the package is
      # then built again only when one of the two changes, not with the rest of provable.
      crate =
        name:
        builtins.path {
          path = crates + "/${name}";
          inherit name;
        };
    in
    assert lib.assertMsg (crates != null)
      "provable.lib.eventTools: this library was imported without provable's crates; take it from provable's flake (provable.lib)";
    pkgs.rustPlatform.buildRustPackage {
      pname = "provable-event-tools";
      version = "0.0.0";
      src = pkgs.runCommand "provable-event-tools-source" { } ''
        mkdir -p $out/crates
        cp -r ${crate "provable_events"} $out/crates/provable_events
        cp -r ${crate "provable_event_tools"} $out/crates/provable_event_tools
        cp ${./event_tools/Cargo.toml} $out/Cargo.toml
        cp ${./event_tools/Cargo.lock} $out/Cargo.lock
      '';
      cargoLock.lockFile = ./event_tools/Cargo.lock;
      # Their tests run as checks of provable's own workspace.
      doCheck = false;
    };

  # A Cargo workspace's checks: `fmt` (`cargo fmt --check`), `clippy` (warnings denied),
  # `compile` (built with `cargo nextest run --no-run`) and `tests`, each with its own time
  # and result, run offline in `shell` (which must provide cargo, rustfmt, clippy,
  # cargo-nextest and a linker) on the crates `cargoLock` names, fetched by Nix. `clippy`
  # and `compile` share one kept target folder.
  #
  # `compile`'s outputs hold one folder for each test binary, and `tests` is a family with
  # one member for each: `tests.<binary>` runs that binary alone, in a copy of `data`, and
  # runs again only when its binary or `data` changes. A binary's name is nextest's id for
  # it with `::` written `.` and `/` written `-` (`app.bin-app`).
  cargo =
    {
      pkgs,
      # Everything the workspace reads, as a store path: its key.
      src,
      shell,
      cargoLock ? src + "/Cargo.lock",
      # For git dependencies, as nixpkgs' importCargoLock takes them: the hash of each, or
      # `allowBuiltinFetchGit` for ones only the caller's own Git can fetch (a private
      # repository), which are then fetched when the flake is evaluated, at the commit
      # `Cargo.lock` names.
      outputHashes ? { },
      allowBuiltinFetchGit ? false,
      # The kept slot `clippy` and `compile` share.
      slot ? "workspace",
      # What the tests read when they run, as a store path laid out as the workspace is
      # (found through `CARGO_MANIFEST_DIR` read at run time). The less it holds, the fewer
      # changes run every binary again: the workspace's `Cargo.toml` is in it only when a test
      # reads it, since a dependency that moves or a crate that joins changes that file.
      data ? src,
      # Variables the tests are given beside the shell's, such as the store path of a
      # dataset: every test binary's (`env`), and one binary's own, by its name
      # (`members."app.reads_corpus".env = { CORPUS = corpus; }`), in every family it has
      # tests in. A binary runs again only for its own, and what they name is fetched only
      # when it runs. A variable in `shell` instead is every check's. A test must fail
      # without a variable it needs: one that skips then passes having tested nothing.
      env ? { },
      members ? { },
      timeout ? null,
      # Which of the repository's files hold only tests (`testFiles`), from its root: a
      # fix's changes to these are what red runs against the parent's code. Tests written
      # beside their code (`#[cfg(test)] mod tests`) need none: red takes a fix's test
      # modules into the parent's version of the file.
      testFiles ? [ ],
      # Tests run apart from the rest, by name: each value is a nextest filter
      # (`test(/slow_/)`), and its tests are a check of their own, `tests-<name>`, a family
      # as `tests` is, which then runs every test but those. For tests much slower than
      # the rest: the others' answer no longer waits for them, and a target requires both.
      # A value may also be `{ filter; data; }`, for tests that read other files when they
      # run than the rest do: `data` is then what that family reads, in place of the
      # workspace's `data`, so each family runs again only for the files its own tests read.
      # And `{ filter; gpu = true; }`, for tests that use the machine's graphics processor:
      # that family's check then declares `gpu`, and the others stay without one. And
      # `{ filter; env; }`, for variables that family alone is given, beside `env`.
      apart ? { },
      # Whether the checks' builds are incremental. Off, a test binary is of its source
      # alone: built incrementally, a binary also depends on what was built before it in the
      # slot, so a comment reworded, or an edit undone, gives a new binary, and every test
      # in it runs again. Off costs a crate edited the whole crate's compile (9.5 s in place
      # of 2 s for provable's largest); a person's own builds in `shell` are untouched.
      incremental ? false,
    }:
    let
      vendor = pkgs.rustPlatform.importCargoLock (
        {
          lockFile = cargoLock;
          inherit allowBuiltinFetchGit;
        }
        // lib.optionalAttrs (outputHashes != { }) { inherit outputHashes; }
      );
      # Where Cargo finds every source the lock names, crates.io's and each git
      # dependency's: the configuration nixpkgs writes beside the vendored crates, with
      # the folder it stands for written out.
      sources = pkgs.runCommand "provable-cargo-sources.toml" { } ''
        sed 's|directory = "cargo-vendor-dir"|directory = "${vendor}"|' ${vendor}/.cargo/config.toml > $out
      '';
      # The crates come from Nix, never the network.
      replaced = [
        "--config"
        "${sources}"
        "--offline"
      ];
      vendored = replaced ++ [ "--workspace" ];
      limited = lib.optionalAttrs (timeout != null) { inherit timeout; };
      # The fixed paths a slot's folders are written as, in what the checks build and in
      # what `compile` says of it, so that two slots of the same source make the same.
      placed = {
        source = "/provable/source";
        target = "/provable/target";
      };
      # Cargo's rustc wrapper for the building checks: runs rustc (or the wrapper the shell
      # named, first in `provable-rustc` in the target folder) with what Cargo gave it,
      # then the remaps that file holds. It is in the store, so its path is no slot's.
      remapped = pkgs.writeShellScript "provable-rustc" ''
        set -euo pipefail
        mapfile -t given < "$CARGO_TARGET_DIR/provable-rustc"
        exec ''${given[0]:+"''${given[0]}"} "$@" "''${given[@]:1}"
      '';
      # Before a command that builds in the kept target folder. A build script may copy a
      # file out of a vendored crate, which is read-only, into its output folder, where
      # the copy stays read-only; when the vendored crates' path changes (any change of
      # the lock), the script runs again and cannot write over its own file. What build
      # scripts left is made writable first. And any Cargo a tool starts by itself, with
      # none of the flags below, is kept from the network.
      #
      # Cargo is also given the vendored crates at a path of the kept folder's own, which no
      # change of the lock moves: a folder of links, one to each crate in the store. The
      # store's folder of crates is a new path for any change of the lock, and Cargo, seeing
      # every crate's source somewhere new, built them all again: a lock that changed by one
      # blank line rebuilt 70 crates here, and a take that moved one git dependency rebuilt
      # 316 elsewhere. A link is replaced only where its crate changed.
      kept = pkgs.writeShellScript "provable-cargo-kept" ''
        set -euo pipefail
        args=("$@")
        if [ -d "''${CARGO_TARGET_DIR:-}" ]; then
          ${pkgs.findutils}/bin/find "$CARGO_TARGET_DIR" -path '*/build/*/out/*' ! -perm -u+w \
            -exec ${pkgs.coreutils}/bin/chmod u+w {} +
          stable="$CARGO_TARGET_DIR/provable-vendor"
          ${pkgs.coreutils}/bin/mkdir -p "$stable"
          for crate in ${vendor}/*; do
            name=''${crate##*/}
            target=$(${pkgs.coreutils}/bin/readlink "$crate" || echo "$crate")
            if [ "$(${pkgs.coreutils}/bin/readlink "$stable/$name" 2>/dev/null || true)" != "$target" ]; then
              ${pkgs.coreutils}/bin/ln -sfn "$target" "$stable/$name"
            fi
          done
          for link in "$stable"/*; do
            [ -e "${vendor}/''${link##*/}" ] || ${pkgs.coreutils}/bin/rm -f "$link"
          done
          ${pkgs.gnused}/bin/sed "s|${vendor}|$stable|" ${sources} > "$CARGO_TARGET_DIR/provable-cargo-sources.toml"
          for i in "''${!args[@]}"; do
            if [ "''${args[$i]}" = ${sources} ]; then
              args[$i]="$CARGO_TARGET_DIR/provable-cargo-sources.toml"
            fi
          done
          # Nor of where it was built: the slot's folders, which differ for each checkout and
          # shell, are written in the binary as fixed paths (rustc's last matching remap
          # wins, so the target folder, which may be inside the workspace, comes last).
          # Given to rustc itself, through `remapped`, after whatever flags Cargo gives it
          # from wherever they come; a wrapper the shell names runs it in turn.
          {
            printf '%s\n' "''${RUSTC_WRAPPER:-}"
            for from in "$PWD" "$(${pkgs.coreutils}/bin/pwd -P)"; do
              printf '%s\n' "--remap-path-prefix=$from=${placed.source}"
            done
            for from in "$CARGO_TARGET_DIR" "$(${pkgs.coreutils}/bin/realpath "$CARGO_TARGET_DIR")"; do
              printf '%s\n' "--remap-path-prefix=$from=${placed.target}"
            done
          } > "$CARGO_TARGET_DIR/provable-rustc"
          export RUSTC_WRAPPER=${remapped}
        fi
        # Debug information names the object files it came from, in the slot, so a check's
        # binaries have none; a panic still says where it was, at the remapped path.
        export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
        ${lib.optionalString (!incremental) "export CARGO_INCREMENTAL=0"}
        export CARGO_NET_OFFLINE=true
        exec "''${args[@]}"
      '';
      # A check that builds: it keeps the target folder, in the slot the others share.
      building =
        attrs:
        check (
          {
            inherit shell;
            inputs = src;
            cache = [ "CARGO_TARGET_DIR" ];
            cacheSlot = slot;
          }
          // limited
          // attrs
          // {
            command = [ kept ] ++ attrs.command;
          }
        );
      jq = "${pkgs.jq}/bin/jq";
      core = "${pkgs.coreutils}/bin";
      # Cargo's description of the workspace, without what no test run reads: for each package
      # only what others link, so not its programs, examples, tests or build script.
      described = pkgs.writeText "provable-cargo-described.jq" ''
        .metadata = null
        | .packages |= map(.metadata = null
          | .targets |= map(select(.kind - ["bin", "example", "test", "bench", "custom-build"] != [])))
      '';
      # And of that, what one `$package`'s binary is built from: itself and what it needs. A
      # binary's description is part of its key, and a crate that it does not need, even one
      # new to the workspace, is no reason to run its tests. So a filter that nextest reads
      # when the tests run (one in the project's nextest.toml) cannot name another crate: it
      # is refused. Those of `apart` can, since `compile` reads them (`families.json`).
      describedFor = pkgs.writeText "provable-cargo-described-for.jq" ''
        def set: map({key: ., value: true}) | from_entries;
        (.resolve.nodes | map({key: .id, value: .dependencies}) | from_entries) as $needs
        | ({seen: ([$package] | set), next: [$package]}
          | until(.next == [];
              .seen as $seen
              | ([.next[] | $needs[.][]] | unique | map(select($seen[.] | not))) as $new
              | {seen: ($seen + ($new | set)), next: $new})
          | .seen) as $built
        | .packages |= map(select($built[.id])
          | if .id == $package then .
            else {id, name, version, source, manifest_path, edition, dependencies, features, targets} end)
        | .workspace_members |= map(select($built[.]))
        | (.workspace_default_members | arrays) |= map(select($built[.]))
        | .resolve.nodes |= map(select($built[.id]))
        | .resolve.root |= (if . != null and $built[.] then . else null end)
      '';
      # Each family set apart, as its filter and what its tests read.
      families = builtins.mapAttrs (
        _: family: if builtins.isString family then { filter = family; } else family
      ) apart;
      hasApart = apart != { };
      defaultFilter = lib.optionalString hasApart "not (${
        lib.concatMapStringsSep " | " (family: "(${family.filter})") (lib.attrValues families)
      })";
      familyFilters = {
        tests = defaultFilter;
      }
      // lib.mapAttrs' (name: family: lib.nameValuePair "tests-${name}" family.filter) families;
      # Builds the test binaries, then lays each out in a folder of its own under OUT, as
      # nextest runs a binary built elsewhere: the binary and what its package built beside
      # it at their places in the target folder, nextest's list cut down to that binary, and
      # Cargo's description of what it is built from. A binary with no test to run (none, or
      # every one ignored) is left out. With `apart`, each binary is laid out once, in
      # `items/<name>`, and linked from the folder of each family it holds tests for
      # (`tests/<name>`, `tests-<apart>/<name>`), so a family has no step for the others.
      # Each filter is read here, over the whole workspace, and what it chose of a binary is
      # laid beside it by name (`families.json`): its tests in each family that has any.
      # Where `tests` would have none it has every binary, so that a project with no tests
      # yet, or with all of them set apart, still has a `tests` that passes.
      compile = pkgs.writeShellScript "provable-cargo-compile" ''
        set -euo pipefail
        # The sources at the kept folder's stable path, which `kept`, run first, wrote.
        sources=(--config "$CARGO_TARGET_DIR/provable-cargo-sources.toml" --offline)
        cargo nextest run --no-run "''${sources[@]}" --workspace
        cargo nextest list --list-type binaries-only --message-format json \
          "''${sources[@]}" --workspace > "$TMPDIR/binaries.json"
        cargo metadata --format-version 1 "''${sources[@]}" > "$TMPDIR/cargo.json"
        target=$(${jq} -r '."rust-build-meta"."target-directory"' "$TMPDIR/binaries.json")
        # Both said at the fixed paths, as the binaries are: nextest is told where each really
        # is when it runs (`--target-dir-remap`, `--workspace-remap`). Once for them all, and
        # not by the shell's own replacement, which copies the whole text for each match: a
        # large workspace's description took it minutes. The resolved path first, since the
        # path as given may be the end of it (`/var/x` of `/private/var/x`).
        target_real=$(${core}/realpath "$target")
        source_real=$(${core}/pwd -P)
        for said in binaries cargo; do
          ${jq} -Rrs 'def placed($at; $from): reduce $from[] as $path (.; split($path) | join($at));
            rtrimstr("\n")
            | placed("${placed.target}"; $ARGS.positional[:2])
            | placed("${placed.source}"; $ARGS.positional[2:])' "$TMPDIR/$said.json" \
            --args "$target_real" "$target" "$source_real" "$PWD" \
            > "$TMPDIR/$said.placed.json"
        done
        ${jq} -f ${described} "$TMPDIR/cargo.placed.json" > "$TMPDIR/cargo.described.json"

        # The tests of a family that a filter chooses, by binary: `{family: {id: [test]}}`.
        choose() {
          local family="$1" filter="$2"
          local expr=()
          if [ -n "$filter" ]; then
            expr=(-E "$filter")
          fi
          cargo nextest list --binaries-metadata "$TMPDIR/binaries.json" \
            --cargo-metadata "$TMPDIR/cargo.json" --message-format json "''${expr[@]}" \
            | ${jq} --arg family "$family" '{($family): (."rust-suites"
                | map_values([.testcases | to_entries[]
                    | select((.value.ignored | not)
                        and ((.value."filter-match".status // "matches") == "matches"))
                    | .key])
                | with_entries(select(.value != [])))}'
        }

        ${core}/mkdir -p "$TMPDIR/families" "$TMPDIR/chosen"
        ${lib.concatStringsSep "\n" (
          lib.mapAttrsToList (fam: filter: ''
            choose ${fam} ${lib.escapeShellArg filter} > "$TMPDIR/chosen/${fam}.json"
            ${jq} -r '.[] | keys[]' "$TMPDIR/chosen/${fam}.json" > "$TMPDIR/families/${fam}"
          '') familyFilters
        )}
        if [ ! -s "$TMPDIR/families/tests" ]; then
          ${jq} -r '."rust-binaries" | keys[]' "$TMPDIR/binaries.json" > "$TMPDIR/families/tests"
        fi
        ${core}/sort -u "$TMPDIR/families/"* > "$TMPDIR/matched.ids"

        ${
          if hasApart then
            ''
              item_root="$OUT/items"
            ''
          else
            ''
              item_root="$OUT"
            ''
        }
        while IFS= read -r id; do
          [ -n "$id" ] || continue
          name=''${id//::/.}
          name=''${name//\//-}
          item="$item_root/$name"
          package=$(${jq} -r --arg id "$id" '."rust-binaries"[$id]."package-id"' "$TMPDIR/binaries.json")
          binary=$(${jq} -r --arg id "$id" '."rust-binaries"[$id]."binary-path"' "$TMPDIR/binaries.json")
          {
            printf '%s\n' "''${binary#"$target"/}"
            ${jq} -r --arg p "$package" '."rust-build-meta"
              | (."non-test-binaries"[$p] // [] | .[].path), (."build-script-out-dirs"[$p] // empty)' \
              "$TMPDIR/binaries.json"
          } | while IFS= read -r path; do
            ${core}/mkdir -p "$item/target/$(${core}/dirname "$path")"
            ${core}/cp -R "$target/$path" "$item/target/$path"
          done
          # What was built for other packages is neither laid out here nor said to be.
          placed=$(${jq} -r --arg id "$id" '."rust-binaries"[$id]."package-id"' "$TMPDIR/binaries.placed.json")
          ${jq} --arg id "$id" --arg package "$placed" '."rust-binaries" |= {($id): .[$id]}
            | ."rust-build-meta" |= (
                (."non-test-binaries", ."build-script-out-dirs") |= with_entries(select(.key == $package)))' \
            "$TMPDIR/binaries.placed.json" > "$item/binaries.json"
          ${jq} --arg package "$placed" -f ${describedFor} "$TMPDIR/cargo.described.json" > "$item/cargo.json"
          ${lib.optionalString hasApart ''
            ${jq} -Ss --arg id "$id" 'add | map_values(.[$id] | arrays)' \
              "$TMPDIR/chosen/"*.json > "$item/families.json"
          ''}
          # A binary that still names a folder of the slot (a path taken in as text when it
          # compiled, `env!("CARGO_MANIFEST_DIR")`) is of this checkout, and no other
          # checkout's build of the same source has its key. Said, not refused.
          for from in "$target" "$target_real" "$PWD" "$source_real"; do
            if ${pkgs.gnugrep}/bin/grep -aFq -- "$from" "$item/target/''${binary#"$target"/}"; then
              echo "provable: test binary $name names $from, a folder of this checkout's slot:" \
                "its tests are of this checkout, and another's build of the same source has" \
                "other keys (read CARGO_MANIFEST_DIR at run time, not with env!)" >&2
              ${lib.optionalString relayed ''
                ${eventTools pkgs}/bin/provable-event names_slot "binary=$name" "path=$from" || true
              ''}
              break
            fi
          done
        done < "$TMPDIR/matched.ids"

        ${lib.optionalString hasApart (
          lib.concatStringsSep "\n" (
            lib.mapAttrsToList (fam: _: ''
              ${core}/mkdir -p "$OUT/${fam}"
              while IFS= read -r id; do
                [ -n "$id" ] || continue
                name=''${id//::/.}
                name=''${name//\//-}
                ${core}/ln -s "../items/$name" "$OUT/${fam}/$name"
              done < "$TMPDIR/families/${fam}"
            '') familyFilters
          )
        )}
      '';
      # Runs the one binary in TEST from the working directory, a copy of `data`: nextest
      # points the binary's paths at TEST and the workspace's at the copy, and wants the
      # folder of the binary's package to be there. Each test's result is sent as an event
      # as it ends: nextest reports them on its standard output as libtest does, and
      # `provable-nextest-events` sends what it reports; what a person reads is on standard
      # error as ever.
      relayed = crates != null;
      relay = lib.optionalString relayed "${eventTools pkgs}/bin/provable-nextest-events -- ";
      # With `apart`, the check's tests are held to those `compile` chose for the family.
      runOnly =
        famName:
        pkgs.writeShellScript "provable-cargo-test" ''
          set -euo pipefail
          package=$(${jq} -r '."rust-binaries"[]."package-id"' "$TEST/binaries.json")
          folder=$(${jq} -r --arg p "$package" '.workspace_root as $root | .packages[]
            | select(.id == $p) | .manifest_path | ltrimstr($root + "/") | rtrimstr("Cargo.toml")' \
            "$TEST/cargo.json")
          ${core}/mkdir -p "./$folder"
          # nextest wants a manifest at the workspace's root, and reads nothing in it.
          [ -e Cargo.toml ] || : > Cargo.toml
          ${lib.optionalString relayed "export NEXTEST_EXPERIMENTAL_LIBTEST_JSON=1"}
          # Only the tests named in the file SELECT_TESTS names, when it is set.
          selected=()
          if [ -n "''${SELECT_TESTS:-}" ]; then
            expression=""
            while IFS= read -r name; do
              [ -n "$name" ] || continue
              expression="''${expression:+$expression | }test(=''${name#*\$})"
            done < "$SELECT_TESTS"
            selected=(-E "$expression")
          fi
          ${lib.optionalString hasApart ''
            chosen=$(${jq} -r --arg family ${famName} '.[$family] // [] | .[]' "$TEST/families.json")
            if [ -n "$chosen" ]; then
              mapfile -t names <<< "$chosen"
              # nextest runs what both the names and the filter choose.
              selected+=(-- --exact "''${names[@]}")
            else
              selected=(-E 'none()')
            fi
          ''}
          exec ${relay}cargo nextest run --binaries-metadata "$TEST/binaries.json" \
            --cargo-metadata "$TEST/cargo.json" --target-dir-remap "$TEST/target" \
            --workspace-remap "$PWD" --no-fail-fast --no-tests pass \
            ${lib.optionalString relayed "--message-format libtest-json-plus"} "''${selected[@]}"
        '';
      testsOnly =
        famName: inputs: more:
        check (
          {
            inherit shell inputs;
            # An entry that gives nothing is no declaration: a binary's variables may all be
            # one system's, where it has no test on the other and so is no member there. One
            # that gives something to no member is refused, as a misspelt name is.
            members = lib.filterAttrs (_: own: own != { } && own != { env = { }; }) members;
            env = env // more;
            command = [ (runOnly famName) ];
            each.TEST = if hasApart then "compile/${famName}" else "compile";
          }
          # Told which tests to run by their names as the events give them
          # (`<binary>$<test>`): the test's part, as a nextest filter. Only where the events
          # are sent, since the names come from them.
          // lib.optionalAttrs relayed { selectTests = "SELECT_TESTS"; }
          // lib.optionalAttrs (testFiles != [ ]) { inherit testFiles; }
          // limited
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
        // limited
      );
      clippy = building {
        command = [
          "cargo"
          "clippy"
        ]
        ++ vendored
        ++ [
          "--all-targets"
          "--"
          "--deny"
          "warnings"
        ];
      };
      compile = building {
        command = [ compile ];
        outputs = "OUT";
      };
      # Every test but those set apart.
      tests = testsOnly "tests" data { };
    }
    # And each set apart, a family of its own: `tests-<name>.<binary>`.
    // lib.mapAttrs' (
      name: family:
      lib.nameValuePair "tests-${name}" (
        testsOnly "tests-${name}" (family.data or data) (family.env or { })
        // lib.optionalAttrs (family.gpu or false) { gpu = true; }
      )
    ) families;

  # A declared authority's public key line (`mldsa65 <base64>`), from the lock beside the
  # flake (`authorities.lock`, written by `provable authority sync`): what a pin names, so
  # no key is copied by hand. `pin ./authorities.lock "root"`.
  pin =
    lock: name:
    let
      read = builtins.fromJSON (builtins.readFile lock);
    in
    assert lib.assertMsg (read.authorities ? ${name})
      "provable.lib.pin: ${toString lock} has no authority ${name}; provable authority sync makes and locks it";
    read.authorities.${name}.public;

  # A machine's routes, from the flake's declared authorities (`provable.authorities`): a
  # hardware route for each authority `machine` holds, its handle at `<keys>/<name>.handle`,
  # where `provable authority sync` makes it. `extra` is the machine's other routes (a
  # sealed secret, one a vault keeps), which win over a generated one of the same name.
  # The attribute set of a routes file: write it with `builtins.toJSON`.
  routes =
    {
      authorities,
      machine,
      helper,
      keys,
      extra ? { },
    }:
    {
      schema = "provable.routes.v1";
      inherit helper;
      authorities =
        lib.mapAttrs (name: _: {
          form = "hardware";
          source = "${keys}/${name}.handle";
        }) (lib.filterAttrs (_: declared: declared.holder == machine) authorities)
        // extra;
    };

  # A pytest suite's check: `tests`, pytest run in a copy of `src` by `python` (an
  # interpreter with pytest, `pkgs.python3.withPackages (p: [ p.pytest ])`), with
  # provable's plugin (./provable_pytest.py): each test's start and end is an event named by
  # its node id, and the check is told which tests to run (`selectTests`), so red runs a
  # fix's named test alone against the parent's code. The project writes no `conftest.py`
  # for it; one of its own still runs.
  pytest =
    {
      pkgs,
      python,
      # Everything the tests read, as a store path: their key. pytest runs from its root.
      src,
      # Which of the repository's files hold only tests (`testFiles`), from the repository's
      # root: a fix's changes to these are what red runs against the parent's code.
      testFiles ? [ ],
      # More arguments for pytest: `[ "tests" ]`, `[ "-x" ]`.
      args ? [ ],
      timeout ? null,
    }:
    let
      plugin = pkgs.runCommand "provable-pytest-plugin" { } ''
        mkdir $out
        cp ${./provable_pytest.py} $out/provable_pytest.py
      '';
      run = pkgs.writeShellScript "provable-pytest" ''
        export PYTHONPATH="${plugin}''${PYTHONPATH:+:$PYTHONPATH}"
        exec ${python}/bin/python -m pytest -p provable_pytest -p no:cacheprovider "$@"
      '';
    in
    {
      tests = check (
        {
          command = [ run ] ++ args;
          inputs = src;
          selectTests = "PYTEST_SELECT";
        }
        // lib.optionalAttrs (testFiles != [ ]) { inherit testFiles; }
        // lib.optionalAttrs (timeout != null) { inherit timeout; }
      );
    };
}
