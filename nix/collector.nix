# A NixOS module: the machine's collector, which says what a run's processes did
# (docs/design.md, An observer of what a step's processes do). Every run of provable by one
# of `users` asks it, unless told `--no-observe`.
#
#   imports = [ provable.nixosModules.collector ];
#   provable.collector = {
#     enable = true;
#     users = [ "me" ];
#   };
#
# It runs as a user of its own, not root, with the two capabilities the kernel asks of a
# program that loads tracing programs and reads the machine's counters (CAP_BPF and
# CAP_PERFMON), and no other. Those two let it read anything the kernel holds; they do not
# let it write. It listens on a socket in its own folder under /run, which `users` may reach:
# each may have a process of their own followed, and root any. It needs a kernel that describes
# its own types (`/sys/kernel/btf/vmlinux`), as NixOS's do: on one that refuses its programs
# it runs, and tells each run why it cannot watch.
{
  config,
  lib,
  ...
}:
let
  cfg = config.provable.collector;
  name = "provable-collector";
in
{
  options.provable.collector = {
    enable = lib.mkEnableOption "the machine's collector, which observes a run's processes for whoever asks, several runs at once";
    package = lib.mkOption {
      type = lib.types.package;
      description = "The provable-collector package.";
    };
    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Who may ask: members of the group that may reach the collector's socket.";
    };
    bufferBytes = lib.mkOption {
      type = lib.types.ints.positive;
      default = 64 * 1024 * 1024;
      description = "The size of the buffer the kernel's records wait in, a power of two, held while the collector runs. Records that find it full are dropped, and said to be.";
    };
  };

  config = lib.mkIf cfg.enable {
    users.groups.${name}.members = cfg.users;
    users.users.${name} = {
      isSystemUser = true;
      group = name;
      description = "provable's collector";
    };

    systemd.services.${name} = {
      description = "provable's collector: says what a run's processes did";
      wantedBy = [ "multi-user.target" ];
      serviceConfig = {
        ExecStart = "${lib.getExe cfg.package} --socket /run/${name}/collector.sock --buffer ${toString cfg.bufferBytes}";
        User = name;
        Group = name;
        RuntimeDirectory = name;
        RuntimeDirectoryMode = "0750";
        UMask = "0007";
        Restart = "on-failure";

        AmbientCapabilities = [
          "CAP_BPF"
          "CAP_PERFMON"
        ];
        CapabilityBoundingSet = [
          "CAP_BPF"
          "CAP_PERFMON"
        ];
        NoNewPrivileges = true;

        # It reads and writes nothing of the machine's but its own folder under /run.
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        PrivateDevices = true;
        PrivateNetwork = true;
        RestrictAddressFamilies = [ "AF_UNIX" ];
        ProtectKernelModules = true;
        ProtectKernelLogs = true;
        ProtectControlGroups = true;
        ProtectClock = true;
        ProtectHostname = true;
        RestrictNamespaces = true;
        # It may ask not to be put off its processor by an ordinary task, and does while it
        # reads its counts: the kernel passes over the programs that see a file asked for on
        # that processor until it is through.
        LimitRTPRIO = 1;
        RestrictSUIDSGID = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        SystemCallArchitectures = "native";
        SystemCallFilter = [
          "@system-service"
          "bpf"
          "perf_event_open"
        ];
      };
    };
  };
}
