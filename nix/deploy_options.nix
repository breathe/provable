# Deployments, as `provable.deploy` (`machine_options.nix`): each puts a store path into
# place with a command.
#
# Which path is the deployment's source, and it has exactly one. With `project` it is what
# that project's channel offers: the machine asks the channel each time it looks, no flake
# input names it and no lock file moves. A machine's own configuration is deployed so, since
# it cannot name the system it is built into. With `path` it is something the configuration
# itself holds (a folder, a package it builds), which no gate has judged: each switch says
# what it is, and the command may hold until what it would do is approved (`approvedBy`).
#
#   provable.deploy.app = {
#     project = "app";
#     command = "${install}";   # `install <path>`: exit 0 deployed, 75 not yet, else failed
#   };
#   provable.deploy.dns = { path = "${./stacks/dns}"; command = "${apply}"; };
{ lib }:
lib.mkOption {
  default = { };
  description = "Deployments, by name: each runs `command` with the path it is to put in place until it succeeds. The path is what a project's channel offers (`project`) or something of this configuration's own (`path`).";
  type = lib.types.attrsOf (
    lib.types.submodule {
      options = {
        project = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "The project whose channel says what is deployed, one of `provable.projects`. This or `path`.";
        };
        path = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "The store path to deploy, of this configuration's own: a folder of its flake, such as `\"\${./stacks/dns}\"`, or a package it builds. This or `project`.";
        };
        target = lib.mkOption {
          type = lib.types.str;
          default = "main";
          description = "The project's target whose channel is asked (`refs/provable/channel/<target>`). Of a `path`, what the deployment's records and approvals name as its target.";
        };
        offer = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          defaultText = lib.literalMD "the deployment's own name";
          description = "With `project`, the offer's name in the channel's record, for this machine's system.";
        };
        commit = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "With `path`, the configuration's own commit, which wants it. `null`: the commit whose switch records the want, as whatever switches is told it (`PROVABLE_DEPLOY_COMMIT`: by the deployment whose command switches to this configuration), and `unknown` for a switch made by hand. A configuration that names its own commit here (`self.rev`) is a different build at every commit, which a target that requires its build refuses.";
        };
        command = lib.mkOption {
          type = lib.types.str;
          description = "An executable called with the path: exit 0 deployed everywhere, 75 not yet, 77 held until what it names is approved, anything else failed.";
        };
        timeout = lib.mkOption {
          type = lib.types.ints.positive;
          default = 3600;
          description = "Seconds the command may run before its processes are stopped (and the attempt failed).";
        };
        retryInterval = lib.mkOption {
          type = lib.types.ints.positive;
          default = 60;
          description = "Seconds between runs at the same path and command while the deployment is pending. Another path or command is tried at once.";
        };
        verify = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "An executable called with the path once it is deployed, to prove it: exit 0 every place runs it, 75 it cannot tell now, anything else one does not. It has the same time limit as `command`.";
        };
        verifyDetached = lib.mkOption {
          type = lib.types.bool;
          default = false;
          description = "`true` for a `verify` that observes the machine: it is started by the machine's service manager, apart from provable's own processes (on macOS a job of the user's launchd, `provable.deploy.<name>.<run>`). A process below provable is shown less of the machine there: `netstat` lists no other process's sockets. That holds of any ancestor not the system's own, so the command itself must be the system's (a `/bin/sh` script calling the system's tools), not a program from the Nix store. Its output goes to the step's log, and its standard error is not counted apart. macOS only: on NixOS the configuration is refused.";
        };
        verifyInterval = lib.mkOption {
          type = lib.types.ints.positive;
          default = 3600;
          description = "Seconds between runs of `verify` once the path is deployed.";
        };
        approvedBy = lib.mkOption {
          type = lib.types.listOf lib.types.str;
          default = [ ];
          description = "The public keys that may approve what `command` holds (it exits 77 and names what it would do), each as `mldsa65 <base64>`. A held deployment is not acted on until one of them signed an approval of exactly that (`provable-deploy-<name> approve --id ID`), or a blessing of the scope the command judged it within, which someone then confirmed. With none, nothing can authorize a hold.";
        };
        service = lib.mkOption {
          default = null;
          description = "The long-lived program this deployment replaces, when it is one: provable then stops it through its agent before `command` runs, starts it after, and asks its health, and puts back the path deployed before when it does not come back healthy. A check may borrow it by the deployment's name (`borrows`). A launch agent, so for the home-manager module on macOS.";
          type = lib.types.nullOr (
            lib.types.submodule {
              options = {
                label = lib.mkOption {
                  type = lib.types.str;
                  description = "The launch agent's label, which is also what the service's turn is named for.";
                };
                agent = lib.mkOption {
                  type = lib.types.attrs;
                  description = "The launch agent's configuration, as launchd reads it (`ProgramArguments`, `KeepAlive`, `AssociatedBundleIdentifiers` and the rest); `Label` is `label`. The agent is the only thing that starts the program.";
                };
                program = lib.mkOption {
                  type = lib.types.nullOr lib.types.str;
                  default = null;
                  description = "The program the agent runs, by its place. With it, a stop also ends a copy of it that something else opened, and a start is not confirmed while one runs beside the agent's. A copy is a process of that program started with no arguments, as opening the application starts it: the same program run with arguments (a command of its own, from a terminal) is left alone.";
                };
                mayStop = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                  description = "A command that says whether the service may be stopped now: status 0 when it may, 75 when not now (it is doing something a stop would cut short), anything else when that could not be told. Asked while the service still runs, before every stop for a deployment or for a check that borrows it stopped. Not now leaves the service untouched: the deployment is not yet and is tried again after `retryInterval`, and the check does not start. Empty: it may always be stopped.";
                };
                running = lib.mkOption {
                  type = lib.types.bool;
                  default = true;
                  description = "Whether the program stays running once started; `false` for one that is started when something asks.";
                };
                settle = lib.mkOption {
                  type = lib.types.ints.positive;
                  default = 2;
                  description = "Seconds after it starts that it must still be running as the process it started as.";
                };
                health = lib.mkOption {
                  type = lib.types.listOf lib.types.str;
                  default = [ ];
                  description = "A command that says whether the service is healthy: status 0 when it is. Asked after every deployment and before and after every check that borrows the service. Empty: not asked.";
                };
                healthDelay = lib.mkOption {
                  type = lib.types.ints.unsigned;
                  default = 0;
                  description = "Seconds after a start before health is first asked.";
                };
                healthWithin = lib.mkOption {
                  type = lib.types.ints.unsigned;
                  default = 0;
                  description = "For how many seconds health is asked again, once a second, before the service is not healthy.";
                };
              };
            }
          );
        };
        approveAuthority = lib.mkOption {
          type = lib.types.nullOr lib.types.str;
          default = null;
          description = "The name of the authority whose key signs an approval or a blessing made on this machine, as the machine's routes file (`provable.routes`) has it: an `mldsa65` key the hardware holds, one of `approvedBy`. Without it, `approve` and `bless` are given `--authority`.";
        };
      };
    }
  );
}
