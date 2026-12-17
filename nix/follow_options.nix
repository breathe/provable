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
          cacheAuthority = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The name of the authority that reads the binary cache offered builds are fetched from, as the machine's routes file (`provable.routes`) has it: a sealed secret, one a vault keeps, or a file. `null`: the cache is asked with no credentials.";
          };
          binaryCache = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The binary cache offered builds are fetched from, as this machine reaches it (a Nix store URL). `null`: the address the channel's record gives, which is where the publisher pushed them and as the publisher reaches it.";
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
                  qualifiedAuthority = lib.mkOption {
                    type = lib.types.nullOr lib.types.str;
                    default = null;
                    description = "The name of the authority whose key signs what this deployment proved, as the machine's routes file (`provable.routes`) has it: a key the hardware holds, a sealed SSH key, or one in a file. With one, each path `verify` proves is published, signed with it, on `refs/provable/qualified/<target>/<name>` of the repository, for others to follow.";
                  };
                  qualifiedRemote = lib.mkOption {
                    type = lib.types.nullOr lib.types.str;
                    default = null;
                    description = "A Git remote of the repository, by name or URL, that ref is pushed to.";
                  };
                }
                // import ./deploy_options.nix { inherit lib; };
              }
            );
          };
        };
      }
    )
  );
}
