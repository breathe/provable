# A NixOS module: what a machine does of provable's, with the machine's own configuration.
# What `home_manager.nix` does for a home configuration on macOS, for a NixOS system.
#
#   imports = [ provable.nixosModules.machine ];
#   provable.user = "me";
#   provable.deploy.system = {
#     url = "https://host/owner/configuration";
#     project = "configuration";   # the name its flake declares (`provable.project`)
#     target = "this-machine";
#     signedBy = [ "ssh-ed25519 AAAA…" ];
#     command = lib.getExe switchToSystem;   # runs `sudo provable-switch <path>`
#   };
#
# Everything runs as `provable.user`, in that user's systemd units: the look asks the
# channels (`look.nix`), and each repository the machine proves for (`prove.nix`) or gates
# (`gate.nix`) is a job of its own, none
# of which needs root. Switching does. The user is allowed, without a password, exactly one
# command as root: `provable-switch <built system>` (`switch.nix`), which is given a store
# path and switches to it. That user can therefore make the machine any system they can
# build; nothing narrower deploys a system unattended, and the rule names no other command.
#
# The look and each gate run every `interval` seconds of their own (a timer), and the look
# at once when the machine is told to (`provable.hint.listen`, a socket). Each look starts
# what proves for a gate elsewhere, and does not wait for it. Proving for a gate
# elsewhere and a turn of a gate here each ask for a turn before their work (`turn.nix`):
# at most `provable.capacity` run at a time, and what a gate elsewhere waits for goes first.
# Deployments are as in `home_manager.nix`: `provable deploy
# want` after each switch and at login for the configuration's own, an agent while one is
# pending, and `verify` on its interval.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.provable;
  switch = import ./switch.nix { inherit pkgs; };
  # As the user finds them after a switch, whatever was built before it.
  current = "/run/current-system/sw/bin";
  own = import ./deployment_options.nix { inherit lib; };
  # Every deployment of the configuration's own content, which a switch tells what it wants.
  deployments = own.shaped cfg.flake cfg.deployments;
  # Each deployment that asks a channel what it wants (`provable.deploy`), in the shape the
  # units are made from: no switch tells it anything.
  asking = lib.mapAttrs (_: deployment: { deploy = deployment; }) cfg.deploy;
  askingProgram =
    name: deployment:
    import ./deploy_channel.nix { inherit pkgs lib; } {
      inherit name deployment;
      inherit (cfg) package routes;
    };
  # Each repository this machine proves for when asked (`prove.nix`).
  proveProgram =
    name: prove:
    import ./prove.nix { inherit pkgs lib; } {
      inherit name;
      inherit (prove)
        url
        project
        target
        signedBy
        binaryCache
        interval
        ;
      inherit (cfg) routes capacity observe;
      provable = cfg.package;
    };
  # The collection of a binary cache this machine collects (`gc.nix`).
  collects = cfg.gc.binaryCache != null;
  gcProgram = import ./gc.nix { inherit pkgs lib; } {
    inherit (cfg.gc) binaryCache cacheAuthority interval;
    inherit (cfg) routes capacity;
    provable = cfg.package;
  };
  # Each repository this machine gates (`gate.nix`), as the home-manager module has them.
  gateProgram =
    name: gate:
    import ./gate.nix { inherit pkgs lib; } {
      inherit name;
      inherit (gate)
        path
        inputs
        target
        branch
        remote
        binaryCache
        wait
        interval
        ;
      inherit (cfg) routes capacity observe;
      provable = cfg.package;
    };
  # The machine's look, over each part's program in the current system (`look.nix`), when
  # it deploys from a channel or proves for a gate elsewhere.
  looks = cfg.deploy != { } || cfg.prove != { };
  look = import ./look.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    deploys = lib.mapAttrsToList (name: _: "${current}/provable-deploy-${name}") cfg.deploy;
    provers = lib.mapAttrsToList (name: _: [
      "${pkgs.systemd}/bin/systemctl"
      "--user"
      "start"
      "--no-block"
      "provable-prove-${name}.service"
    ]) cfg.prove;
  };
  smallest = lib.foldl' lib.min 86400;
  # Each repository proven for, as a job of its own that a look starts.
  proving = lib.mapAttrs' (
    name: prove:
    lib.nameValuePair "provable-prove-${name}" {
      description = "Prove what the gate of ${prove.url} asks for";
    }
  ) cfg.prove;
  # Each repository gated, as a job of its own: its program's name, what it is, and its
  # interval.
  jobs =
    lib.mapAttrs' (
      name: gate:
      lib.nameValuePair "provable-gate-${name}" {
        description = "A turn of the gate of ${gate.path}";
        inherit (gate) interval;
      }
    ) cfg.gate
    // lib.optionalAttrs collects {
      provable-gc = {
        description = "The collection of this machine's store and of the binary cache it collects";
        inherit (cfg.gc) interval;
      };
    };
  deployProgram =
    name: _:
    import ./deploy_program.nix { inherit pkgs lib; } {
      inherit name;
      inherit (cfg) package;
    };
  # What each deployment wants, recorded as the user: after a switch and at login.
  want = pkgs.writeShellScriptBin "provable-deploy-want" (
    lib.concatStrings (
      lib.mapAttrsToList (name: deployment: ''
        ${
          lib.escapeShellArgs (
            [
              "${cfg.package}/bin/provable"
              "deploy"
              "want"
              name
              "--target"
              deployment.target
              "--path"
              deployment.deploy.path
              "--command"
              deployment.deploy.command
              "--timeout"
              (toString deployment.deploy.timeout)
              "--retry-interval"
              (toString deployment.deploy.retryInterval)
            ]
            ++ [
              "--repository"
              deployment.repository
            ]
            ++ lib.optionals (deployment.deploy.verify != null) [
              "--verify"
              deployment.deploy.verify
            ]
            ++ lib.optionals (deployment.deploy.approveAuthority != null && cfg.routes != null) [
              "--routes"
              cfg.routes
            ]
            ++ lib.concatMap (key: [
              "--approved-by"
              key
            ]) deployment.deploy.approvedBy
            ++ lib.optionals (deployment.deploy.approveAuthority != null) [
              "--approve-authority"
              deployment.deploy.approveAuthority
            ]
          )
        } --commit ${own.wantedBy deployment}
      '') deployments
    )
  );
  # A unit of the machine's one user, with `nix` and what a deploy command may call. A switch
  # leaves one that is running alone though it changed, and its next start is of the new unit.
  # The unit that deploys the system is what runs the switch: started again by it, the unit
  # would wait for the turn that the switch's own deployment has, and the switch for the
  # unit, for ever. One that gates or proves would hold the switch up until its checks had
  # ended.
  unit = {
    unitConfig.ConditionUser = cfg.user;
    restartIfChanged = false;
    path = [
      config.nix.package
      pkgs.gitMinimal
    ];
  };
in
{
  options.provable = {
    package = lib.mkOption {
      type = lib.types.package;
      description = "The provable command the deployments run; provable's flake sets it.";
    };
    user = lib.mkOption {
      type = lib.types.str;
      description = "The machine's user for all of this: runs each look and the deployments, and may run `provable-switch` as root.";
    };
    flake = {
      path = lib.mkOption {
        type = lib.types.str;
        description = "The checkout of the flake holding this machine's configuration: the repository its own deployments (`provable.deployments`) are recorded as being of.";
      };
    };
    routes = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "The machine's routes file (`provable.routes.v1`): how it has each authority. A background service has no login shell to name it, so the programs this module installs are told here.";
    };
    observe = lib.mkOption {
      type = lib.types.bool;
      default =
        let
          collector = config.provable.collector or { enable = false; };
        in
        collector.enable && builtins.elem cfg.user collector.users;
      defaultText = lib.literalMD "whether the machine has a collector that `provable.user` may ask";
      description = "Have the machine's collector (`provable.collector`, whose `users` must name `provable.user`) watch what this machine runs of itself: the checks of each repository it gates or proves for, and the commands of its deployments. Each step then records what its processes read and used, or why that was not seen. It takes a little processor time, and changes no result. A run a person starts is watched whatever this says, unless it is told `--no-observe`.";
    };
    deployments = own.option;
    deploy = import ./deploy_channel_options.nix { inherit lib; };
    capacity = lib.mkOption {
      type = lib.types.ints.positive;
      default = 2;
      description = "How many of the machine's jobs that run a repository's checks (proving for a gate elsewhere, a turn of a gate here) run at a time: more at once is more of the machine taken from whoever is at it. What a gate elsewhere waits for goes before the others whatever the count.";
    };
    hint.listen = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "100.64.0.7:7411";
      description = "Where this machine listens to be told to look (`HOST:PORT`, an address of its own that only machines it trusts to make it look can reach, such as a private network's): a gate elsewhere that asks for a build or moves a channel says so (`provable admit --hint`), and the machine looks at once and not at its next interval. A hint carries nothing and decides nothing. `null`: the interval alone.";
    };
    gate = import ./gate_options.nix { inherit lib; };
    prove = import ./prove_options.nix { inherit lib; };
    gc = import ./gc_options.nix { inherit lib; };
  };

  config =
    lib.mkIf
      (cfg.gate != { } || cfg.prove != { } || cfg.deployments != { } || cfg.deploy != { } || collects)
      {
        assertions = [
          (own.clash deployments cfg.deploy)
        ]
        # A declared service is a launch agent: not built for systemd units.
        ++ lib.mapAttrsToList (name: deployment: {
          assertion = deployment.deploy.service == null;
          message = "provable: the deployment ${name} declares a service, which is a launch agent; a deployment's service is for the home-manager module on macOS";
        }) (deployments // asking)
        # A detached verify is a job of launchd's.
        ++ lib.mapAttrsToList (name: deployment: {
          assertion = !deployment.deploy.verifyDetached;
          message = "provable: the deployment ${name} declares verifyDetached, which makes its verify a job of launchd's; it is for the home-manager module on macOS";
        }) (deployments // asking);
        environment.systemPackages = [
          switch
          want
        ]
        ++ lib.optional looks look
        ++ lib.mapAttrsToList proveProgram cfg.prove
        ++ lib.mapAttrsToList gateProgram cfg.gate
        ++ lib.optional collects gcProgram
        ++ lib.mapAttrsToList deployProgram deployments
        ++ lib.mapAttrsToList askingProgram cfg.deploy;

        # The whole of what the user may do as root for this: switch to a built system.
        security.sudo.extraRules = [
          {
            users = [ cfg.user ];
            commands = [
              {
                command = "${current}/provable-switch";
                options = [ "NOPASSWD" ];
              }
            ];
          }
        ];

        # The units start the programs through the current system. The looks and the deployments are
        # started by their timers and path units only, never as part of the user's
        # `default.target`: a switch waits for that target to be reached again, and a unit
        # that the target waited for would wait for its own switch.
        systemd.user.services =
          lib.optionalAttrs looks {
            provable-look = unit // {
              description = "Ask each channel this machine deploys from, and start what proves for a gate elsewhere";
              # The socket that starts this unit cannot itself be started while the unit runs
              # (systemd refuses it: "already active"). So each run ends by starting it, when
              # the unit is no longer active: a socket that is listening is left as it is.
              unitConfig =
                unit.unitConfig
                // lib.optionalAttrs (cfg.hint.listen != null) {
                  OnSuccess = [ "provable-look.socket" ];
                  OnFailure = [ "provable-look.socket" ];
                };
              serviceConfig = {
                Type = "oneshot";
                ExecStart = "${current}/provable-look";
                # Behind whoever is at the machine, as the macOS agent is.
                Nice = 10;
                IOSchedulingClass = "idle";
              };
            };
          }
          // lib.mapAttrs (
            name: job:
            unit
            // {
              inherit (job) description;
              serviceConfig = {
                Type = "oneshot";
                ExecStart = "${current}/${name}";
                # Behind whoever is at the machine, as the macOS agent is: the takes and
                # checks a channel's move sets off yield the processor and the disk.
                Nice = 10;
                IOSchedulingClass = "idle";
              };
            }
          ) (jobs // proving)
          // lib.mapAttrs' (
            name: _:
            lib.nameValuePair "provable-deploy-${name}" (
              unit
              // {
                description = "Deploy ${name}";
                # It starts again for as long as the deployment is pending, and paces itself.
                unitConfig = unit.unitConfig // {
                  StartLimitIntervalSec = 0;
                };
                serviceConfig = {
                  Type = "oneshot";
                  ExecStart = "${current}/provable-deploy-${name} run --agent ${
                    if cfg.observe then "--observe" else "--no-observe"
                  }";
                };
              }
            )
          ) (deployments // asking)

          // lib.optionalAttrs (deployments != { }) {
            provable-deploy-want = unit // {
              description = "Record what this configuration's provable deployments want";
              wantedBy = [ "default.target" ];
              serviceConfig = {
                Type = "oneshot";
                ExecStart = "${current}/provable-deploy-want";
              };
            };
          };

        systemd.user.paths = lib.mapAttrs' (
          name: _:
          lib.nameValuePair "provable-deploy-${name}" {
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            pathConfig.PathExists = "%h/.local/state/provable-deploy/${name}/pending";
          }
        ) (deployments // asking);

        # Told to look, the same unit runs now: the user's service manager owns the
        # socket, listens while nothing of provable's runs, and starts the unit of the socket's
        # name on a connection, handing it the listening socket. A connection that comes while
        # the unit runs starts it once more when it ends. The address may be one that is not
        # there yet (a private network still coming up): the socket is bound all the same.
        systemd.user.sockets = lib.optionalAttrs (looks && cfg.hint.listen != null) {
          provable-look = {
            description = "Look when another machine says to";
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            listenStreams = [ cfg.hint.listen ];
            socketConfig.FreeBind = true;
          };
        };

        systemd.user.timers =
          lib.optionalAttrs looks {
            provable-look = {
              unitConfig.ConditionUser = cfg.user;
              wantedBy = [ "default.target" ];
              timerConfig = {
                OnStartupSec = 5;
                OnUnitActiveSec = smallest (
                  lib.mapAttrsToList (_: deployment: deployment.interval) cfg.deploy
                  ++ lib.mapAttrsToList (_: prove: prove.interval) cfg.prove
                );
              };
            };
          }
          // lib.mapAttrs (_: job: {
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            timerConfig = {
              OnStartupSec = 5;
              OnUnitActiveSec = job.interval;
            };
          }) jobs

          // lib.mapAttrs' (
            name: deployment:
            lib.nameValuePair "provable-deploy-${name}" {
              unitConfig.ConditionUser = cfg.user;
              wantedBy = [ "default.target" ];
              timerConfig = {
                OnStartupSec = 5;
              }
              // lib.optionalAttrs (deployment.deploy.verify != null) {
                OnUnitActiveSec = deployment.deploy.verifyInterval;
              };
            }
          ) (deployments // asking);
      };
}
