# The collector as a package (docs/design.md, An observer of what a step's processes do),
# for Linux: its two crates alone, in the workspace beside this file. And `machineTool`, what
# the test of it in a machine of its own runs there (crates/provable_observe/examples/),
# which the package does not hold.
#
# `bpf` is what its build script is told, for the programs that run in the kernel: a clang
# that is not wrapped for the machine's own target, since they are compiled for the kernel's
# virtual machine, and the kernel's and libbpf's headers. The development shell sets the
# same, so the crate builds there too.
{ pkgs, crates }:
let
  bpf = {
    PROVABLE_BPF_CLANG = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang";
    PROVABLE_BPF_INCLUDE = "${pkgs.libbpf}/include:${pkgs.linuxHeaders}/include";
  };
  # Each crate as a store path of its own, named by its content alone.
  crate =
    name:
    builtins.path {
      path = crates + "/${name}";
      inherit name;
    };
  workspace = {
    version = "0.0.0";
    src = pkgs.runCommand "provable-collector-source" { } ''
      mkdir -p $out/crates
      cp -r ${crate "provable_observe"} $out/crates/provable_observe
      cp -r ${crate "provable_collector"} $out/crates/provable_collector
      cp ${./Cargo.toml} $out/Cargo.toml
      cp ${./Cargo.lock} $out/Cargo.lock
    '';
    cargoLock.lockFile = ./Cargo.lock;
    # Their tests run as checks of provable's own workspace.
    doCheck = false;
  };
in
{
  inherit bpf;
  package = pkgs.rustPlatform.buildRustPackage (
    workspace
    // {
      pname = "provable-collector";
      env = bpf;
      meta.mainProgram = "provable-collector";
    }
  );
  machineTool = pkgs.rustPlatform.buildRustPackage (
    workspace
    // {
      pname = "collector-machine";
      cargoBuildFlags = [
        "--package=provable-observe"
        "--example=collector_machine"
      ];
      # The hook that installs takes a package's programs, and an example is not one.
      installPhase = ''
        runHook preInstall
        install -D -t $out/bin target/*/release/examples/collector_machine
        runHook postInstall
      '';
      meta.mainProgram = "collector_machine";
    }
  );
}
