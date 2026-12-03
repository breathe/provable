# The channels a machine follows, as `provable.follow`: the option the home-manager module
# (`follow.nix`) and the NixOS module (`nixos.nix`) both declare.
{ lib }:
lib.mkOption {
  default = { };
  description = "provable channels to follow, by the name of the flake input that names each.";
  type = lib.types.attrsOf (
    lib.types.submodule (
      { name, ... }:
      {
        options = {
          repository = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The repository on this machine whose gate publishes the channel: its main checkout, not a worktree. A move of its channel starts the follower at once. Without one, the follower asks the input's source every `interval` seconds.";
          };
          signedBy = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            default = [ ];
            description = "SSH public keys (`ssh-ed25519 AAAA…`), one of which must have signed the channel's commit for it to be followed: the publisher's `channelKeys`, pinned here. Empty: any commit the ref names is followed.";
          };
          qualifiedBy = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "A deployment's name: follow what that deployment proved (its ref `refs/provable/qualified/<target>/<deployment>`, which the input then names) rather than everything the gate admitted. `signedBy` is then that deployment's key.";
          };
          cacheKeyFile = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The file holding this machine's key to the binary cache that offered builds are fetched from (a shared credentials file, mode 600): the cache's read authority as this machine has it. Nothing else the user has for an object store is used. `null`: the cache is asked with no credentials.";
          };
          cacheAuthority = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The name of the authority that reads the binary cache offered builds are fetched from, as the machine's routes file (`provable.routes`) has it: a sealed secret or a file. In place of `cacheKeyFile`.";
          };
          interval = lib.mkOption {
            type = lib.types.ints.positive;
            default = 30;
            description = "Seconds between runs of the machine's follower, which asks every followed channel and the configuration's remote; the smallest any channel names is used.";
          };
          target = lib.mkOption {
            type = lib.types.str;
            default = "main";
            description = "The provable target whose channel to follow.";
          };
          input = lib.mkOption {
            type = lib.types.str;
            default = name;
            description = "The flake input naming the channel.";
          };
          deploy = lib.mkOption {
            default = null;
            description = "Put what the channel offers into place: run `command` with `path` until it succeeds.";
            type = lib.types.nullOr (
              lib.types.submodule {
                options = {
                  path = lib.mkOption {
                    type = lib.types.str;
                    description = "The store path to deploy, usually from the input's packages.";
                  };
                  channel = lib.mkOption {
                    type = lib.types.attrs;
                    description = "The input's `channel` record: the admitted commit that offered the path.";
                  };
                  command = lib.mkOption {
                    type = lib.types.str;
                    description = "An executable called with the path: exit 0 deployed everywhere, 75 not yet, anything else failed.";
                  };
                  timeout = lib.mkOption {
                    type = lib.types.ints.positive;
                    default = 3600;
                    description = "Seconds the command may run before its processes are stopped (and the attempt failed).";
                  };
                  retryInterval = lib.mkOption {
                    type = lib.types.ints.positive;
                    default = 60;
                    description = "Seconds between runs while the deployment is pending.";
                  };
                  verify = lib.mkOption {
                    type = lib.types.nullOr lib.types.str;
                    default = null;
                    description = "An executable called with the path once it is deployed, to prove it: exit 0 every place runs it, 75 it cannot tell now, anything else one does not. It has the same time limit as `command`.";
                  };
                  qualifiedKey = lib.mkOption {
                    type = lib.types.nullOr lib.types.str;
                    default = null;
                    description = "An SSH secret key file without a passphrase. With one, each path `verify` proves is published, signed with it, on `refs/provable/qualified/<target>/<name>` of the repository, for others to follow.";
                  };
                  qualifiedRemote = lib.mkOption {
                    type = lib.types.nullOr lib.types.str;
                    default = null;
                    description = "A Git remote of the repository, by name or URL, that ref is pushed to.";
                  };
                  verifyInterval = lib.mkOption {
                    type = lib.types.ints.positive;
                    default = 3600;
                    description = "Seconds between runs of `verify` once the path is deployed.";
                  };
                };
              }
            );
          };
        };
      }
    )
  );
}
