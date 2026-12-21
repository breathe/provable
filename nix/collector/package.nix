# The collector as a package (docs/design.md, An observer of what a step's processes do),
# for Linux: its two crates alone, in the workspace beside this file.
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
in
{
  inherit bpf;
  package = pkgs.rustPlatform.buildRustPackage {
    pname = "provable-collector";
    version = "0.0.0";
    src = pkgs.runCommand "provable-collector-source" { } ''
      mkdir -p $out/crates
      cp -r ${crate "provable_observe"} $out/crates/provable_observe
      cp -r ${crate "provable_collector"} $out/crates/provable_collector
      cp ${./Cargo.toml} $out/Cargo.toml
      cp ${./Cargo.lock} $out/Cargo.lock
    '';
    cargoLock.lockFile = ./Cargo.lock;
    env = bpf;
    # Their tests run as checks of provable's own workspace.
    doCheck = false;
    meta.mainProgram = "provable-collector";
  };
}
