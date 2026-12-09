# The repositories whose checks that run of themselves this machine runs when they are due,
# as `provable.due`: the option the home-manager module (`follow.nix`) declares.
{ lib }:
lib.mkOption {
  default = { };
  description = "Repositories on this machine whose checks that run of themselves (`on.every`) are run here when due (`provable due`): how often each is due, the repository's flake says; whether it is due now, its records say. The machine only says where the checkout is and how often to look.";
  type = lib.types.attrsOf (
    lib.types.submodule {
      options = {
        flake = lib.mkOption {
          type = lib.types.str;
          description = "A checkout of the repository on this machine. Its state folder (`.provable`) holds the records that say when each check last ran.";
        };
        interval = lib.mkOption {
          type = lib.types.int;
          default = 3600;
          description = "Seconds between looks at what is due: the machine's one follower runs at the smallest interval any channel, build, take or due names. A check is run no sooner than its `every` and up to this much later.";
        };
      };
    }
  );
}
