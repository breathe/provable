# What a machine declares under `provable`, whichever module it imports: the options
# `home_manager.nix` and `nixos.nix` share. `machine.nix` makes the machine's programs of them.
#
# A fact is declared once, by what it is true of. A project says where it is and who signs
# for it (`projects`), and whatever follows it names it. The machine has one binary cache
# and one routes file.
{ lib }:
{
  package = lib.mkOption {
    type = lib.types.package;
    description = "The provable command this machine's jobs and deployments run; provable's flake sets it.";
  };
  flake.path = lib.mkOption {
    type = lib.types.str;
    description = "The checkout of the flake holding this machine's configuration: the repository its deployments of a `path` are recorded as being of.";
  };
  routes = lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    description = "The machine's routes file (`provable.routes.v1`): how it has each authority. Given to the programs this module installs, and to a command typed by hand (`provable/machine.json`).";
  };
  binaryCache = lib.mkOption {
    default = null;
    description = "The binary cache this machine uses, whatever it is doing: what it gates and proves for is pushed there and looked for there, and a deployment fetches from it what is not in this machine's store. `null`: the one a repository's flake declares, or a channel's record gives.";
    type = lib.types.nullOr (
      lib.types.submodule {
        options = {
          url = lib.mkOption {
            type = lib.types.str;
            description = "Its address, as this machine reaches it (a Nix store URL).";
          };
          readAuthority = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The authority a deployment fetches from it as, by the name the machine's routes file has it under. `null`: it is asked with no credentials of provable's giving.";
          };
          collectAuthority = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The authority this machine collects it as, by the name the routes file has it under: one the cache lets delete. With it, a job of its own (`provable-gc`) collects this machine's store and, once a day, deletes from the cache what no gate's holds file holds and has been there longer than the grace (docs/design.md, What the binary cache keeps). It deletes nothing until holds files have been seen there for as long as one lapses, and says meanwhile what it would delete. One machine collects a cache. `null`: this one does not.";
          };
        };
      }
    );
  };
  projects = lib.mkOption {
    default = { };
    description = "The projects this machine follows or works for, by the name each one's flake declares (`provable.project`): a record of another project, or of none, is refused, though the same key signed it. What deploys, proves for or takes a project names it here, and one that is not here is an error.";
    example = lib.literalExpression ''{ app = { url = "https://host/owner/app"; signedBy = [ "ssh-ed25519 AAAA…" ]; }; }'';
    type = lib.types.attrsOf (
      lib.types.submodule {
        options = {
          url = lib.mkOption {
            type = lib.types.str;
            description = "The Git repository its channels and requests are published in, as Git reaches it from this machine: its targets' `remote`.";
          };
          signedBy = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            description = "The keys its channels and requests are signed by, as its targets declare them (`channel.keys`): SSH public keys, one of which must have signed, and post-quantum keys (`mldsa65 …`), one of which must have co-signed. The project cannot say this of itself: whoever can write to it could then widen whom it trusts. `[ ]`: whatever the ref names is accepted.";
          };
        };
      }
    );
  };
  deploy = import ./deploy_options.nix { inherit lib; };
  gate = import ./gate_options.nix { inherit lib; };
  prove = import ./prove_options.nix { inherit lib; };
  capacity = lib.mkOption {
    type = lib.types.ints.positive;
    default = 2;
    description = "How many of the machine's jobs that run a repository's checks (proving for a gate elsewhere, a turn of a gate here) run at a time: more at once is more of the machine taken from whoever is at it. What a gate elsewhere waits for goes before the others whatever the count.";
  };
  hint = {
    listen = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "100.64.0.7:7411";
      description = "Where this machine listens to be told to look (`HOST:PORT`, an address of its own that only machines it trusts to make it look can reach, such as a private network's): a gate elsewhere that asks for a build or moves a channel says so, and the machine looks at once and not at its next interval. A hint carries nothing and decides nothing. On macOS launchd binds the address when the agent is loaded, so one that is not there at login gets no hints until the agent is loaded again: give a Mac one that always is (`127.0.0.1`, with whatever the machine uses to make that port reachable). `null`: the interval alone.";
    };
    tell = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      example = [ "100.64.0.7:7411" ];
      description = "The machines this one tells to look, by where each listens (`HOST:PORT`), when it asks for a build or moves a channel.";
    };
  };
}
