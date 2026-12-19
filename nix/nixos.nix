# A NixOS module: follow provable channels with the machine's own configuration. What
# `follow.nix` does for a home configuration on macOS, for a NixOS system: when a followed
# channel moves, the flake holding this machine's configuration has its input moved to it,
# the lock file committed, and the committed system built and switched to.
#
#   imports = [ provable.nixosModules.follow ];
#   provable.user = "me";
#   provable.flake = { path = "/home/me/configuration"; };
#   provable.follow.app = { signedBy = [ "ssh-ed25519 AAAA…" ]; };
#
# with the flake input `app.url = "git+https://host/owner/app?ref=refs/provable/channel/main"`.
#
# Everything runs as `provable.user`, in that user's systemd units: the follower asks the
# channel, commits the lock file in the user's checkout, and builds the system, none of
# which needs root. Switching does. The user is allowed, without a password, exactly one
# command as root: `provable-switch <built system>` (`switch.nix`), which is given a store
# path and switches to it. That user can therefore make the machine any system they can
# build; nothing narrower follows a configuration unattended, and the rule names no other
# command.
#
# A followed channel with a `repository` on this machine is followed when that repository's
# ref moves (a path unit); one without is asked for every `interval` seconds (a timer).
# Deployments are as in `follow.nix`: `provable deploy want` after each switch and at login,
# an agent while one is pending, and `verify` on its interval.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.provable;
  # A deployment's path as `deploy want` is told it: see offered_path.nix.
  offered = import ./offered_path.nix { inherit lib; } pkgs.stdenv.hostPlatform.system;
  follower = import ./follower.nix { inherit pkgs lib; };
  switch = import ./switch.nix { inherit pkgs; };
  # As the user finds them after a switch, whatever was built before it.
  current = "/run/current-system/sw/bin";
  own = import ./deployment_options.nix { inherit lib; };
  # Every deployment: of what a followed channel offers, and of the configuration's own content.
  deployments =
    lib.filterAttrs (_: follow: follow.deploy != null) cfg.follow
    // own.shaped cfg.flake cfg.deployments;
  # Each deployment that asks a channel what it wants (`provable.deploy`), in the shape the
  # units are made from: no switch tells it anything.
  asking = lib.mapAttrs (_: deployment: { deploy = deployment; }) cfg.deploy;
  askingProgram =
    name: deployment:
    import ./deploy_channel.nix { inherit pkgs lib; } {
      inherit name deployment;
      inherit (cfg) package routes;
    };
  watched =
    follow:
    if follow.qualifiedBy == null then
      "${follow.repository}/.git/refs/provable/channel"
    else
      "${follow.repository}/.git/refs/provable/qualified/${follow.target}";
  # Each repository whose checks that run of themselves this machine runs when due (`due.nix`).
  dueProgram =
    name: due:
    import ./due.nix { inherit pkgs lib; } {
      inherit name;
      inherit (due)
        flake
        branch
        remote
        binaryCache
        wait
        ;
      inherit (cfg) routes;
      provable = cfg.package;
    };
  # Each repository this machine builds for when asked (`builder.nix`).
  buildProgram =
    name: build:
    import ./builder.nix { inherit pkgs lib; } {
      inherit name;
      inherit (build)
        url
        target
        signedBy
        binaryCache
        ;
      inherit (cfg) routes;
      provable = cfg.package;
    };
  # Each repository this machine keeps at the newest admitted commit of an input
  # (`taker.nix`), as the home-manager module has them.
  takeProgram =
    name: take:
    import ./taker.nix { inherit pkgs lib; } {
      inherit name;
      inherit (take)
        flake
        input
        target
        channel
        branch
        remote
        signedBy
        binaryCache
        wait
        ;
      inherit (cfg) routes;
      provable = cfg.package;
    };
  # The machine's one follower, over each channel's program in the current system.
  all = import ./follow_all.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    builders = lib.mapAttrsToList (name: _: "${current}/provable-build-${name}") cfg.build;
    takers = lib.mapAttrsToList (name: _: "${current}/provable-take-${name}") cfg.take;
    dues = lib.mapAttrsToList (name: _: "${current}/provable-due-${name}") cfg.due;
    deploys = lib.mapAttrsToList (name: _: "${current}/provable-deploy-${name}") cfg.deploy;
    programs = lib.mapAttrsToList (name: _: {
      inherit name;
      program = "${current}/provable-follow-${name}";
    }) cfg.follow;
  };
  program =
    name: follow:
    follower {
      inherit name;
      flake = cfg.flake.path;
      inherit (cfg.flake) branch remote;
      build = "nixosConfigurations.\"${cfg.flake.nixosConfiguration}\".config.system.build.toplevel";
      activate = [
        "/run/wrappers/bin/sudo"
        "${current}/provable-switch"
      ];
      afterwards = "${current}/provable-deploy-want";
      log = "journalctl --user --unit provable-follow";
      inherit (cfg) routes;
      provable = cfg.package;
      inherit (follow)
        repository
        target
        input
        signedBy
        qualifiedBy
        cacheAuthority
        binaryCache
        ;
    };
  deployProgram =
    name: follow:
    import ./deploy_program.nix { inherit pkgs lib; } {
      inherit name follow;
      inherit (cfg) package flake;
      follower = "${current}/provable-follow-${name}";
    };
  # What each deployment wants, recorded as the user: after a switch and at login.
  want = pkgs.writeShellScriptBin "provable-deploy-want" (
    lib.concatStrings (
      lib.mapAttrsToList (name: follow: ''
        ${
          lib.escapeShellArgs (
            [
              "${cfg.package}/bin/provable"
              "deploy"
              "want"
              name
              "--target"
              follow.target
              "--path"
              (offered follow.binaryCache follow.deploy).path
              "--command"
              follow.deploy.command
              "--timeout"
              (toString follow.deploy.timeout)
              "--retry-interval"
              (toString follow.deploy.retryInterval)
            ]
            ++ (offered follow.binaryCache follow.deploy).from
            ++ lib.optionals (follow.repository != null) [
              "--repository"
              follow.repository
            ]

            ++ lib.optionals (follow.deploy.verify != null) [
              "--verify"
              follow.deploy.verify
            ]
            ++ lib.optionals (follow.deploy.qualifiedAuthority != null) [
              "--qualified-authority"
              follow.deploy.qualifiedAuthority
            ]
            ++
              lib.optionals
                (
                  (follow.deploy.qualifiedAuthority != null || follow.deploy.approveAuthority != null)
                  && cfg.routes != null
                )
                [
                  "--routes"
                  cfg.routes
                ]
            ++ lib.optionals (follow.deploy.qualifiedRemote != null) [
              "--qualified-remote"
              follow.deploy.qualifiedRemote
            ]
            ++ lib.concatMap (key: [
              "--approved-by"
              key
            ]) follow.deploy.approvedBy
            ++ lib.optionals (follow.deploy.approveAuthority != null) [
              "--approve-authority"
              follow.deploy.approveAuthority
            ]
          )
        } --commit ${own.wantedBy follow}
      '') deployments
    )
  );
  # A unit of the one user who follows, with `nix` and what a deploy command may call.
  unit = {
    unitConfig.ConditionUser = cfg.user;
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
      description = "The user who follows: owns the flake's checkout, runs the follower and the deployments, and may run `provable-switch` as root.";
    };
    flake = {
      path = lib.mkOption {
        type = lib.types.str;
        description = "The checkout of the flake holding this machine's configuration, where lock commits go.";
      };
      branch = lib.mkOption {
        type = lib.types.str;
        default = "main";
        description = "Follow only while that checkout is on this branch.";
      };
      remote = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = "A Git remote of that checkout, by name or URL, shared by every machine that follows into this configuration. The follower brings the branch up to it (forward only) before a move, pushes its lock moves to it, and switches when another machine's move arrives; it then also runs every `interval` seconds. `null`: lock moves stay in this checkout.";
      };
      nixosConfiguration = lib.mkOption {
        type = lib.types.str;
        default = config.networking.hostName;
        defaultText = lib.literalExpression "config.networking.hostName";
        description = "The name under nixosConfigurations to switch to.";
      };
    };
    routes = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "The machine's routes file (`provable.routes.v1`): how it has each authority. A background service has no login shell to name it, so the followers are told here.";
    };
    follow = import ./follow_options.nix { inherit lib; };
    deployments = own.option;
    deploy = import ./deploy_channel_options.nix { inherit lib; };
    hint.listen = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "100.64.0.7:7411";
      description = "Where this machine listens to be told to look (`HOST:PORT`, an address of its own that only machines it trusts to make it look can reach, such as a private network's): a gate elsewhere that asks for a build or moves a channel says so (`provable admit --hint`), and the machine's one follower runs at once and not at its next interval. A hint carries nothing and decides nothing. `null`: the interval alone.";
    };
    build = import ./build_options.nix { inherit lib; };
    due = import ./due_options.nix { inherit lib; };
    take = import ./take_options.nix { inherit lib; };
  };

  config =
    lib.mkIf
      (
        cfg.follow != { }
        || cfg.build != { }
        || cfg.take != { }
        || cfg.due != { }
        || cfg.deployments != { }
        || cfg.deploy != { }
      )
      {
        assertions = [
          (own.clash cfg.follow cfg.deployments)
          (own.clashAsking deployments cfg.deploy)
        ]
        # A declared service is a launch agent: not built for systemd units.
        ++ lib.mapAttrsToList (name: follow: {
          assertion = follow.deploy.service == null;
          message = "provable: the deployment ${name} declares a service, which is a launch agent; a deployment's service is for the home-manager module on macOS";
        }) (deployments // asking);
        environment.systemPackages = [
          switch
          want
          all
        ]
        ++ lib.mapAttrsToList program cfg.follow
        ++ lib.mapAttrsToList buildProgram cfg.build
        ++ lib.mapAttrsToList takeProgram cfg.take
        ++ lib.mapAttrsToList dueProgram cfg.due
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

        # The units start the programs through the current system, so a switch the follower
        # itself runs does not change the unit it is running under. The follower and the
        # deployments are started by their timers and path units only, never as part of the
        # user's `default.target`: a switch waits for that target to be reached again, and a
        # follower that the target waited for would wait for its own switch.
        systemd.user.services = {
          provable-follow = unit // {
            description = "Follow the provable channels of this configuration";
            # The socket that starts this unit cannot itself be started while the unit runs
            # (systemd refuses it: "already active"), and a switch this unit makes is where a
            # new or changed socket would be started. So each run ends by starting it, when
            # the unit is no longer active: a socket that is listening is left as it is.
            unitConfig =
              unit.unitConfig
              // lib.optionalAttrs (cfg.hint.listen != null) {
                OnSuccess = [ "provable-follow.socket" ];
                OnFailure = [ "provable-follow.socket" ];
              };
            serviceConfig = {
              Type = "oneshot";
              ExecStart = "${current}/provable-follow";
              # Behind whoever is at the machine, as the macOS agent is: the takes and
              # checks a channel's move sets off yield the processor and the disk.
              Nice = 10;
              IOSchedulingClass = "idle";
            };
          };
        }
        // lib.mapAttrs' (
          name: _:
          lib.nameValuePair "provable-deploy-${name}" (
            unit
            // {
              description = "Deploy what the provable channel ${name} offers";
              # It starts again for as long as the deployment is pending, and paces itself.
              unitConfig = unit.unitConfig // {
                StartLimitIntervalSec = 0;
              };
              serviceConfig = {
                Type = "oneshot";
                ExecStart = "${current}/provable-deploy-${name} run --agent";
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

        systemd.user.paths =
          lib.optionalAttrs (lib.any (follow: follow.repository != null) (lib.attrValues cfg.follow)) {
            provable-follow = {
              unitConfig.ConditionUser = cfg.user;
              wantedBy = [ "default.target" ];
              pathConfig.PathChanged = lib.unique (
                map watched (lib.filter (follow: follow.repository != null) (lib.attrValues cfg.follow))
              );
            };
          }
          // lib.mapAttrs' (
            name: _:
            lib.nameValuePair "provable-deploy-${name}" {
              unitConfig.ConditionUser = cfg.user;
              wantedBy = [ "default.target" ];
              pathConfig.PathExists = "%h/.local/state/provable-deploy/${name}/pending";
            }
          ) (deployments // asking);

        # Told to look, the follower's own unit runs now: the user's service manager owns the
        # socket, listens while nothing of provable's runs, and starts the unit of the socket's
        # name on a connection, handing it the listening socket. A connection that comes while
        # the unit runs starts it once more when it ends. The address may be one that is not
        # there yet (a private network still coming up): the socket is bound all the same.
        systemd.user.sockets = lib.optionalAttrs (cfg.hint.listen != null) {
          provable-follow = {
            description = "Start the provable follower when another machine says to look";
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            listenStreams = [ cfg.hint.listen ];
            socketConfig.FreeBind = true;
          };
        };

        systemd.user.timers = {
          provable-follow = {
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            timerConfig = {
              OnStartupSec = 5;
              OnUnitActiveSec = lib.foldl' lib.min 86400 (
                lib.mapAttrsToList (_: follow: follow.interval) cfg.follow
                ++ lib.mapAttrsToList (_: build: build.interval) cfg.build
                ++ lib.mapAttrsToList (_: take: take.interval) cfg.take
                ++ lib.mapAttrsToList (_: due: due.interval) cfg.due
                ++ lib.mapAttrsToList (_: deployment: deployment.interval) cfg.deploy
              );
            };
          };
        }
        // lib.mapAttrs' (
          name: follow:
          lib.nameValuePair "provable-deploy-${name}" {
            unitConfig.ConditionUser = cfg.user;
            wantedBy = [ "default.target" ];
            timerConfig = {
              OnStartupSec = 5;
            }
            // lib.optionalAttrs (follow.deploy.verify != null) {
              OnUnitActiveSec = follow.deploy.verifyInterval;
            };
          }
        ) (deployments // asking);

        # The watched folder exists before the first publish, so there is something to watch.
        systemd.user.tmpfiles.users.${cfg.user}.rules = lib.mapAttrsToList (
          _: follow: "d ${watched follow} - - - -"
        ) (lib.filterAttrs (_: follow: follow.repository != null) cfg.follow);
      };
}
