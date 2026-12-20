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
        target = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The target whose requests are built: `refs/provable/wanted/<target>`.";
        };
        signedBy = lib.mkOption {
          type = lib.types.listOf lib.types.str;
          description = "SSH public keys, one of which must have signed a request for it to be built: the target's channel keys. A request no named key signed is refused, whoever can write the ref.";
        };
        path = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "A checkout of the repository on this machine, when the repository has checks that run of themselves (`on.every`) for this machine's system: they are run here when due (`provable prove --due`), as what this machine observes of itself, and its state folder (`.provable`) holds the records that say when each last ran. The machine admits nothing there: the repository is gated elsewhere. `null`: nothing of the repository runs of itself here.";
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
