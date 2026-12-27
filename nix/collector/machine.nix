# A machine with the collector under its own unit, and a user who may ask it. With
# `provable`, a real `provable prove --observe` runs a small flake's one check (fixture/)
# there, and the test reads what provable recorded of the step and what the collector wrote.
#
# What it shows, on the kernel it is given:
# - the kernel takes the programs from a daemon that is not root and holds CAP_BPF and
#   CAP_PERFMON alone;
# - a second collector does not start, and one who may not ask cannot;
# - a file copied with no byte of it read is seen, and what a tree uses is said, to the byte
#   for what it had from another machine and gave it;
# - processes that take processors from each other, however readily the kernel lets them, are
#   each seen to make processes, run programs and ask for files, under their own names;
# - the watch ends when its lease closes, and nothing is followed after;
# - with `provable`: provable's own proof of an observer passes, the step's record says what
#   the step opened outside its own folders, with a file looked for and not there among
#   them, and nothing is lost;
# - and a step that mostly waits (fixture_idle/) says how busy the machine was meanwhile,
#   with a load of a known size beside it and without.
{
  kernel,
  module,
  # What asks the collector as a run does, for what no run asks yet, and moves known numbers
  # of bytes over the network (crates/provable_observe/examples/collector_machine.rs).
  tool,
  provable ? null,
}:
{
  name = "provable-collector-${kernel.kernel.version}";

  nodes.machine =
    { lib, pkgs, ... }:
    {
      imports = [ module ];
      boot.kernelPackages = kernel;
      provable.collector = {
        enable = true;
        users = [ "asker" ];
        bufferBytes = 16 * 1024 * 1024;
      };
      users.users.asker.isNormalUser = true;
      users.users.stranger.isNormalUser = true;
      environment.systemPackages = [
        pkgs.bpftools
        pkgs.btrfs-progs
        tool
      ]
      ++ lib.optional (provable != null) provable;
      environment.etc."observed_fixture".source = ./fixture;
      environment.etc."observed_idle".source = ./fixture_idle;
      nix.settings.experimental-features = [
        "nix-command"
        "flakes"
      ];
      boot.supportedFilesystems = [ "btrfs" ];
      virtualisation.memorySize = 2048;
      virtualisation.cores = 2;
      virtualisation.writableStore = true;
    };

  testScript =
    builtins.readFile ./machine.py
    + (if provable == null then "" else builtins.readFile ./machine_run.py);
}
