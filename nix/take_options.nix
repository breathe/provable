# The repositories this machine keeps at the newest admitted commit of an input, as
# `provable.take`: the option the home-manager module (`follow.nix`) declares.
{ lib }:
lib.mkOption {
  default = { };
  description = "Repositories on this machine that take the newest commit of a flake input that the input's gate admitted (`provable take`): the lock is moved on a commit of its own, in a checkout of its own, and that commit goes through the repository's own target. Admitted, it is pushed to the branch; refused, nothing is pushed and the repository's records say which commit it does not pass with, and at what.";
  type = lib.types.attrsOf (
    lib.types.submodule {
      options = {
        flake = lib.mkOption {
          type = lib.types.str;
          description = "A checkout of the repository that takes, on this machine: asked for its remote and its objects, and never written to. Its state folder (`.provable`) holds the records.";
        };
        input = lib.mkOption {
          type = lib.types.str;
          default = "provable";
          description = "The flake input to move, locked to a Git source that publishes a channel.";
        };
        target = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The repository's own target, which the commit that moves the lock is admitted to.";
        };
        channel = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The input's target, whose channel says what its gate admitted: `refs/provable/channel/<channel>`.";
        };
        branch = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The branch the lock is moved on.";
        };
        remote = lib.mkOption {
          type = lib.types.str;
          default = "origin";
          description = "The Git remote of the checkout that has the branch, by name or URL: read before a take, and pushed to, never forced, after one that is admitted.";
        };
        signedBy = lib.mkOption {
          type = lib.types.listOf lib.types.str;
          default = [ ];
          description = "SSH public keys, one of which must have signed the input's channel commit for it to be taken. `[ ]`: any commit the ref names is.";
        };
        binaryCache = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "This machine's binary cache for the repository's gate (`PROVABLE_BINARY_CACHE`). `null`: the flake's.";
        };
        wait = lib.mkOption {
          type = lib.types.int;
          default = 900;
          description = "Seconds the repository's gate waits for what a machine of another system must make (`--wait`).";
        };
        interval = lib.mkOption {
          type = lib.types.int;
          default = 300;
          description = "Seconds between looks at the input's channel: the machine's one follower runs at the smallest interval any channel, build or take names.";
        };
      };
    }
  );
}
