# The repositories this machine gates, as `provable.gate`: the option the home-manager
# module (`home_manager.nix`) and the NixOS module (`nixos.nix`) both declare.
{ lib }:
lib.mkOption {
  default = { };
  description = "Repositories this machine gates: the repository's checkout is here, and everything the repository starts of itself is done here by one job (`provable gate`). Each input named is taken when its channel moves, through the repository's own target; the repository's checks that run of themselves (`on.every`) are run when due; and each of its targets that judges the branch (`on.branch`) is admitted at each commit that lands there. One machine gates a repository.";
  type = lib.types.attrsOf (
    lib.types.submodule {
      options = {
        path = lib.mkOption {
          type = lib.types.str;
          description = "The repository's checkout on this machine: asked for its remote and its objects, and never written to. Its state folder (`.provable`) holds the records.";
        };
        inputs = lib.mkOption {
          default = { };
          description = "The flake inputs of the repository that are taken here, each locked to a Git source that publishes a channel: the lock is moved on a commit of its own, in a checkout of its own, and that commit goes through the repository's own target. Admitted, it is pushed to the branch; refused, nothing is pushed and the repository's records say which commit it does not pass with, and at what.";
          type = lib.types.attrsOf (
            lib.types.submodule {
              options = {
                signedBy = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                  description = "SSH public keys, one of which must have signed the input's channel commit for it to be taken. `[ ]`: any commit the ref names is. The repository cannot say this of itself: whoever can write to it could then widen whom it trusts.";
                };
                project = lib.mkOption {
                  type = lib.types.nullOr lib.types.str;
                  default = null;
                  description = "The input's project, by the name its flake declares (`provable.project`): a channel of another project, or of none, is not taken, though a key of `signedBy` signed it. `null`: any project's is, which is safe only while no key of `signedBy` signs for another project, and is warned of.";
                };
                channel = lib.mkOption {
                  type = lib.types.str;
                  default = "main";
                  description = "The input's target, whose channel says what its gate admitted: `refs/provable/channel/<channel>`.";
                };
              };
            }
          );
        };
        target = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The repository's own target, which a commit that moves the lock is admitted to.";
        };
        branch = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The branch of `remote` the gate is of: a take moves the lock on it, and each target of the repository that judges it is admitted at each commit that lands on it.";
        };
        remote = lib.mkOption {
          type = lib.types.str;
          default = "origin";
          description = "The Git remote of the checkout that has the branch, by name or URL: read at each turn, and pushed to, never forced, after a take that is admitted.";
        };
        binaryCache = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "This machine's binary cache for the repository's gate (`PROVABLE_BINARY_CACHE`). `null`: the flake's.";
        };
        wait = lib.mkOption {
          type = lib.types.int;
          default = 900;
          description = "Seconds the gate waits for what a machine of another system must make (`--wait`). An admission that waited in vain is asked again at a later turn.";
        };
        interval = lib.mkOption {
          type = lib.types.int;
          default = 60;
          description = "Seconds between turns of the gate: how soon a channel that moved, a branch that moved or a check whose time has come is seen. A turn that finds nothing new asks the remote what two refs name and does nothing else. A check that runs of itself runs no sooner than its `every`, and up to this much later.";
        };
      };
    }
  );
}
