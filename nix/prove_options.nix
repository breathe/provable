# The repositories a machine proves for when asked, as `provable.prove`: the option the
# home-manager module (`home_manager.nix`) and the NixOS module (`nixos.nix`) both declare.
{ lib }:
lib.mkOption {
  default = { };
  description = "Repositories whose gates this machine builds and checks for: each asks, where its target's channel is published, for a commit's builds and passes (`provable admit --wait`), and this machine makes the builds for its system, pushes them to the binary cache, runs the checks the target requires of its system and shares their passes.";
  type = lib.types.attrsOf (
    lib.types.submodule {
      options = {
        url = lib.mkOption {
          type = lib.types.str;
          description = "The Git repository the requests are published in, as Git reaches it from this machine: where the target's channel is pushed (`channelRemote`).";
        };
        project = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "The repository's project, by the name its flake declares (`provable.project`): a request of another project, or of none, is refused, though a key of `signedBy` signed it. `null`: any project's is built, which is safe only while no key of `signedBy` signs for another project, and is warned of.";
        };
        target = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The target whose requests are built: `refs/provable/wanted/<target>`.";
        };
        signedBy = lib.mkOption {
          type = lib.types.listOf lib.types.str;
          description = "The keys a request must be signed by for it to be built: the target's channel keys. A request no named SSH key signed is refused, whoever can write the ref, and, when a co-signing key (`mldsa65 …`) is named, one it did not co-sign (`wanted.sig`), as a deployment of the channel requires both.";
        };
        binaryCache = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "This machine's binary cache for these builds (`PROVABLE_BINARY_CACHE`), over the one the repository's flake declares. `null`: the flake's.";
        };
        interval = lib.mkOption {
          type = lib.types.int;
          default = 30;
          description = "Seconds between looks at what is asked for: the machine looks at the smallest interval a deployment or a repository it proves for names.";
        };
      };
    }
  );
}
