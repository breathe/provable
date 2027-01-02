# The repositories a machine gates, as `provable.gate` (`machine_options.nix`).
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
        project = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          defaultText = lib.literalMD "the entry's own name, where `provable.projects` has it";
          description = "The project the repository is, one of `provable.projects`: what this machine shows of the repository's takes is believed when that project's keys signed it. Without one it is shown as unsigned.";
        };
        inputs = lib.mkOption {
          default = { };
          example = {
            library = { };
          };
          description = "The flake inputs of the repository that are taken here, each locked to a Git source that publishes a channel: the lock is moved on a commit of its own, in a checkout of its own, and that commit goes through the repository's own target. Admitted, it is pushed to the branch; refused, nothing is pushed and the repository's records say which commit it does not pass with, and at what.";
          type = lib.types.attrsOf (
            lib.types.submodule (
              { name, ... }:
              {
                options = {
                  project = lib.mkOption {
                    type = lib.types.str;
                    default = name;
                    defaultText = lib.literalMD "the input's own name";
                    description = "The project the input is, one of `provable.projects`: its channel is taken only when that project's keys signed it.";
                  };
                  target = lib.mkOption {
                    type = lib.types.str;
                    default = "main";
                    description = "The input's target whose channel is followed: `refs/provable/channel/<target>`.";
                  };
                };
              }
            )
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
        wait = lib.mkOption {
          type = lib.types.int;
          default = 900;
          description = "Seconds the gate waits for what a machine of another system must make (`--wait`). An admission that waited in vain is asked again at a later turn.";
        };
      };
    }
  );
}
