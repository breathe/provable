# Deployments of what a channel offers, read where the channel is published, as
# `provable.deploy`: the option the home-manager module (`home_manager.nix`) and the NixOS module
# (`nixos.nix`) both declare.
#
# Each asks the channel itself, each time the machine looks: no input names it and no lock
# file moves. That is what a machine's own configuration needs, since
# the configuration cannot name the system it is built into: the repository's target for
# the machine requires that system's build and offers it, and the machine deploys what
# that target's channel names.
#
#   provable.deploy.system = {
#     url = "https://host/owner/configuration";
#     project = "configuration";
#     target = "machine-a";
#     signedBy = [ "ssh-ed25519 AAAA…" ];
#     command = "${switch}";   # `switch <path>`: exit 0 deployed, 75 not yet, else failed
#   };
{ lib }:
lib.mkOption {
  default = { };
  description = "Deployments of what a channel offers, by name: each asks the channel what its target's gate admitted, and runs `command` with the offer's path until it succeeds. No flake input names the channel and no lock file moves.";
  type = lib.types.attrsOf (
    lib.types.submodule (
      { name, ... }:
      {
        options = {
          url = lib.mkOption {
            type = lib.types.str;
            description = "The Git repository the channel is published in, as Git reaches it from this machine: the publisher's own, or where its gate pushes the channel (`channelRemote`).";
          };
          project = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The project whose channel it is, by the name its flake declares (`provable.project`): a channel of another project, or of none, is refused, though a key of `signedBy` signed it. `null`: any project's is believed, which is safe only while no key of `signedBy` signs for another project, and is warned of.";
          };
          target = lib.mkOption {
            type = lib.types.str;
            default = "main";
            description = "The target whose channel says what is deployed: `refs/provable/channel/<target>`.";
          };
          offer = lib.mkOption {
            type = lib.types.str;
            default = name;
            description = "The offer's name in the channel's record, for this machine's system.";
          };
          signedBy = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            default = [ ];
            description = "The keys the channel's commit must carry the signatures of: SSH public keys (`ssh-ed25519 AAAA…`), one of which must have signed it, and co-signing keys (`mldsa65 …`), one of which must have co-signed it. Empty: any commit the ref names is deployed.";
          };
          binaryCache = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The binary cache the offer's path is fetched from when it is not in this machine's store, as this machine reaches it (a Nix store URL). `null`: the address the channel's record gives, and with none there the path is expected to be here.";
          };
          cacheAuthority = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The name of the authority that binary cache is read as, as the machine's routes file (`provable.routes`) has it: a sealed secret, one a vault keeps, or a file. `null`: the cache is asked with no credentials of provable's giving.";
          };
          interval = lib.mkOption {
            type = lib.types.ints.positive;
            default = 30;
            description = "Seconds between looks at the channel: the machine looks at the smallest interval a deployment or a build names.";
          };
        }
        // import ./deploy_options.nix { inherit lib; };
      }
    )
  );
}
