# A NixOS module: what a machine does of provable's, with the machine's own configuration.
# What `home_manager.nix` does for a home configuration on macOS, for a NixOS system.
#
#   imports = [ provable.nixosModules.machine ];
#   provable.user = "me";
#   provable.projects.configuration = {   # the name its flake declares (`provable.project`)
#     url = "https://host/owner/configuration";
#     signedBy = [ "ssh-ed25519 AAAA…" ];
#   };
#   provable.deploy.system = {
#     project = "configuration";
#     target = "this-machine";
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
# A timer starts the look and each gate again and again (`every.nix`), and the look runs
# at once when the machine is told to (`provable.hint.listen`, a socket). Each look starts
# what proves for a gate elsewhere, and does not wait for it. Proving for a gate
# elsewhere and a turn of a gate here each ask for a turn before their work (`turn.nix`):
# at most `provable.capacity` run at a time, and what a gate elsewhere waits for goes first.
# Deployments are as in `home_manager.nix`: one of the configuration's own content is told
# what it wants after each switch and at login, a unit runs while one is pending, and
# `verify` on its interval.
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
  machine = import ./machine.nix { inherit pkgs lib cfg; };
  # The machine's look, over each part's program in the current system (`look.nix`), when
  # it deploys from a channel or proves for a gate elsewhere.
  look = import ./look.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    deploys = lib.mapAttrsToList (name: _: "${current}/provable-deploy-${name}") machine.asking;
    provers = lib.mapAttrsToList (name: _: [
      "${pkgs.systemd}/bin/systemctl"
      "--user"
      "start"
      "--no-block"
      "provable-prove-${name}.service"
    ]) cfg.prove;
  };
  every = import ./every.nix;
  # Each repository proven for, as a job of its own that a look starts.
  proving = lib.mapAttrs' (
    name: prove:
    lib.nameValuePair "provable-prove-${name}" {
      description = "Prove what the gate of ${prove.project} asks for";
    }
  ) cfg.prove;
  # Each repository gated, as a job of its own: its program's name, what it is, and its
  # interval.
  jobs =
    lib.mapAttrs' (
      name: gate:
      lib.nameValuePair "provable-gate-${name}" {
        description = "A turn of the gate of ${gate.path}";
        interval = every.gate;
      }
    ) cfg.gate
    // lib.optionalAttrs machine.collects {
      provable-gc = {
        description = "The collection of this machine's store and of the binary cache it collects";
        interval = every.gc;
      };
    };
  # What each deployment of the configuration's own content wants, recorded as the user:
  # after a switch and at login.
  want = pkgs.writeShellScriptBin "provable-deploy-want" (
    lib.concatStrings (
      lib.mapAttrsToList (name: _: ''
        ${machine.deployPrograms.${name}}/bin/provable-deploy-${name} want
      '') machine.told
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
  options.provable = import ./machine_options.nix { inherit lib; } // {
    user = lib.mkOption {
      type = lib.types.str;
      description = "The machine's user for all of this: runs each look and the deployments, and may run `provable-switch` as root.";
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
  };

  config = lib.mkMerge [
    {
      # What a command typed by hand is told of this machine.
      environment.etc = lib.mkIf machine.says { "provable/machine.json".text = machine.file; };
    }
    (lib.mkIf machine.works {
      # A declared service is a launch agent: not built for systemd units.
      assertions =
        lib.mapAttrsToList (name: deployment: {
          assertion = deployment.service == null;
          message = "provable: the deployment ${name} declares a service, which is a launch agent; a deployment's service is for the home-manager module on macOS";
        }) machine.deploy
        # A detached verify is a job of launchd's.
        ++ lib.mapAttrsToList (name: deployment: {
          assertion = !deployment.verifyDetached;
          message = "provable: the deployment ${name} declares verifyDetached, which makes its verify a job of launchd's; it is for the home-manager module on macOS";
        }) machine.deploy;
      environment.systemPackages = [
        switch
        want
      ]
      ++ lib.optional machine.looks look
      ++ lib.attrValues machine.provePrograms
      ++ lib.attrValues machine.gatePrograms
      ++ lib.optional machine.collects machine.gcProgram
      ++ lib.attrValues machine.deployPrograms;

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
        lib.optionalAttrs machine.looks {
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
        ) machine.deploy

        // lib.optionalAttrs (machine.told != { }) {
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
      ) machine.deploy;

      # Told to look, the same unit runs now: the user's service manager owns the
      # socket, listens while nothing of provable's runs, and starts the unit of the socket's
      # name on a connection, handing it the listening socket. A connection that comes while
      # the unit runs starts it once more when it ends. The address may be one that is not
      # there yet (a private network still coming up): the socket is bound all the same.
      systemd.user.sockets = lib.optionalAttrs (machine.looks && cfg.hint.listen != null) {
        provable-look = {
          description = "Look when another machine says to";
          unitConfig.ConditionUser = cfg.user;
          wantedBy = [ "default.target" ];
          listenStreams = [ cfg.hint.listen ];
          socketConfig.FreeBind = true;
        };
      };

      systemd.user.timers =
        lib.optionalAttrs machine.looks {
          provable-look = {
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            timerConfig = {
              OnStartupSec = 5;
              OnUnitActiveSec = every.look;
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
            // lib.optionalAttrs (deployment.verify != null) {
              OnUnitActiveSec = deployment.verifyInterval;
            };
          }
        ) machine.deploy;
    })
  ];
}
