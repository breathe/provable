# A home-manager module: follow provable channels. When a repository's gate admits a newer
# commit, the flake holding this home configuration has its input moved to it, the lock file
# committed, and the committed configuration activated.
#
#   imports = [ provable.homeManagerModules.follow ];
#   provable.flake = { path = "/path/to/this/flake"; homeConfiguration = "me@host"; };
#   provable.follow.app.repository = "/path/to/the/app";
#
# with the flake input `app.url = "git+file:///path/to/the/app?ref=refs/provable/channel/main"`,
# whose `packages.<system>.<offer>` is what the configuration installs. provable publishes the
# ref on admission, forward only, so the input names the newest admitted commit and the lock
# file records what is deployed: each move is one lock commit.
#
# The input may fetch the ref from anywhere the publisher's gate pushes it
# (`provable.targets.<name>.channelRemote`), for example
# `git+https://host/owner/app?ref=refs/provable/channel/main`: the gate pushes before it moves
# the repository's own ref, so a follower woken by that ref finds the same commit there.
#
# One launchd agent for the machine (`provable-follow`, `follow_all.nix`) watches each
# followed repository's `refs/provable/channel` folder: Git rewrites a ref by renaming a lock
# file and may pack it away, and a folder watch sees both. It also runs every `interval`
# seconds, when it asks the source of each channel that has no `repository` here and the
# configuration's remote; a run that finds nothing new does nothing. It runs each channel's
# program up to the switch and switches once. The follower
# never switches from the working tree: it commits only the lock file, only when the lock
# file and the index are clean and the checkout is on `provable.flake.branch`, then builds
# that commit. Going back is pinning the input to an earlier commit of the channel.
#
# One follower runs at a time on a machine (a lock in `~/.local/state/provable-follow`), so
# channels that move together are followed one after the other. macOS only: `nixos.nix` is the same for a
# NixOS machine.
#
# Following moves the configuration; putting what it offers into place is a deployment
# (`provable deploy`, the first, machine-local slice of the design's Deploy).
# `provable.follow.<name>.deploy` declares one: the store path the configuration wants (from
# the input's `packages`), the input's `channel` record (which commit offered it), and a
# command that puts it into place everywhere it runs (its places):
#
#   provable.follow.app.deploy = {
#     path = "${app.packages.${system}.app}";
#     channel = app.channel;
#     command = lib.getExe install;   # `install <path>`: exit 0 deployed, 75 not yet, else failed
#   };
#
# Each switch records what is wanted (`provable deploy want`); when the path or the command
# changed the deployment is pending, and the agent `provable-deploy-<name>` runs
# `provable-deploy-<name> run --agent` until the command exits 0, again every `retryInterval`
# seconds while it does not. The profile gets that one-line program per deployment, not
# provable itself (which the consumer may install too); it runs `provable.package` (which
# provable's flake sets) as `provable deploy <run|verify|status|wait|undo> <name> …`, for an operator or a
# script as much as for the agent.
#
# A deployment may also say how it is proven (the design's Qualify): `deploy.verify`, a command
# called with the path as `command` is, that looks at each place and exits 0 when all run it,
# 75 when it cannot tell now, anything else when one does not. It runs after each deployment,
# then every `verifyInterval` seconds, since a place can change after it was proven, and when
# asked (`provable-deploy-<name> verify`). Its answer is recorded; nothing is undone on a
# failure.
{
  config,
  lib,
  options,
  pkgs,
  ...
}:
let
  cfg = config.provable;
  # A deployment's path as `deploy want` is told it: see offered_path.nix.
  offered = import ./offered_path.nix { inherit lib; } pkgs.stdenv.hostPlatform.system;
  # Whether this home-manager can start an agent through a launcher named after it, where
  # older ones always start it through `/bin/sh`.
  named = (options.launchd.agents.type.getSubOptions [ ]) ? waitForNixStore;
  follower = import ./follower.nix { inherit pkgs lib; };
  home = config.home.homeDirectory;
  # The folder of the repository whose change starts the follower: where the ref it follows is.
  watched =
    follow:
    if follow.qualifiedBy == null then
      "${follow.repository}/.git/refs/provable/channel"
    else
      "${follow.repository}/.git/refs/provable/qualified/${follow.target}";
  own = import ./deployment_options.nix { inherit lib; };
  # Every deployment: of what a followed channel offers, and of the configuration's own content.
  deployments =
    lib.filterAttrs (_: follow: follow.deploy != null) cfg.follow
    // own.shaped cfg.flake cfg.deployments;
  # Each deployment that asks a channel what it wants (`provable.deploy`), in the shape the
  # agents are made from: no switch tells it anything.
  asking = lib.mapAttrs (_: deployment: { deploy = deployment; }) cfg.deploy;
  askingProgram =
    name: deployment:
    import ./deploy_channel.nix { inherit pkgs lib; } {
      inherit name deployment;
      inherit (cfg) package routes;
      log = deployLog name;
    };
  deployState = name: "${home}/.local/state/provable-deploy/${name}";
  deployLog = name: "${home}/Library/Logs/provable-deploy-${name}.log";
  # `provable-deploy-<name> [run|verify|status|wait] [OPTION …]`: provable deploy for this one deployment.
  deployProgram =
    name: follow:
    import ./deploy_program.nix { inherit pkgs lib; } {
      inherit name follow;
      inherit (cfg) package flake;
      follower = "${home}/.nix-profile/bin/provable-follow-${name}";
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
  # Each repository this machine keeps at the newest admitted commit of an input (`taker.nix`).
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
  # Where the repositories this machine keeps at an input are with it: `provable show taken`
  # over the checkouts `take` names, so the list is declared once. With one input among
  # them it needs no argument.
  takenInputs = lib.unique (lib.mapAttrsToList (_: take: take.input) cfg.take);
  takenProgram = pkgs.writeShellScriptBin "provable-taken" ''
    set -euo pipefail
    input="''${1:-${lib.optionalString (lib.length takenInputs == 1) (lib.head takenInputs)}}"
    case "$input" in
    ${lib.concatMapStrings (input: ''
      ${lib.escapeShellArg input})
        exec ${lib.escapeShellArg "${cfg.package}/bin/provable"} show taken ${lib.escapeShellArg input} ${
          lib.escapeShellArgs (
            lib.mapAttrsToList (_: take: take.flake) (lib.filterAttrs (_: take: take.input == input) cfg.take)
          )
        } ;;
    '') takenInputs}
    "") echo "provable-taken: name an input: ${lib.concatStringsSep ", " takenInputs}" >&2; exit 2 ;;
    *) echo "provable-taken: no repository here takes $input; those taken are: ${lib.concatStringsSep ", " takenInputs}" >&2; exit 2 ;;
    esac
  '';
  # The agents shown under their own names where home-manager would show them as "sh".
  ownAgents = cfg.namedAgents && !named;
  namedAgents = import ./named_agents.nix { inherit pkgs lib; } {
    agents = lib.mapAttrs (_: agent: agent.config) cfg.agents;
    inherit home;
    provable = cfg.package;
  };
  # `HOST:PORT`, apart: the port is what follows the last colon.
  hintAt =
    let
      parts = lib.splitString ":" cfg.hint.listen;
    in
    {
      host = lib.removeSuffix "]" (lib.removePrefix "[" (lib.concatStringsSep ":" (lib.init parts)));
      port = lib.last parts;
    };
  # The machine's one follower, over each channel's program in the profile.
  all = import ./follow_all.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    builders = lib.mapAttrsToList (
      name: _: "${home}/.nix-profile/bin/provable-build-${name}"
    ) cfg.build;
    takers = lib.mapAttrsToList (name: _: "${home}/.nix-profile/bin/provable-take-${name}") cfg.take;
    dues = lib.mapAttrsToList (name: _: "${home}/.nix-profile/bin/provable-due-${name}") cfg.due;
    deploys = lib.mapAttrsToList (
      name: _: "${home}/.nix-profile/bin/provable-deploy-${name}"
    ) cfg.deploy;
    programs = lib.mapAttrsToList (name: _: {
      inherit name;
      program = "${home}/.nix-profile/bin/provable-follow-${name}";
    }) cfg.follow;
  };
  program =
    name: follow:
    follower {
      inherit name;
      log = "~/Library/Logs/provable-follow.log";
      flake = cfg.flake.path;
      inherit (cfg.flake) branch homeConfiguration remote;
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
in
{
  options.provable = {
    package = lib.mkOption {
      type = lib.types.package;
      description = "The provable command the deployments' agents and switch run; provable's flake sets it.";
    };

    flake = {
      path = lib.mkOption {
        type = lib.types.str;
        description = "The checkout of the flake holding this home configuration, where lock commits go.";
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
      homeConfiguration = lib.mkOption {
        type = lib.types.str;
        description = "The name under homeConfigurations to activate.";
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
    namedAgents = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether provable installs its background agents itself where this home-manager would start them through `/bin/sh`, so that macOS shows each under its own name (`provable-follow`, `provable-follow-hint`, `provable-deploy-<name>`) and not as \"sh\". They are then `provable.<name>` in `~/Library/LaunchAgents`, and no `launchd.agents.provable-*` is declared. With a home-manager that can name an agent itself it changes nothing.";
    };
    agents = lib.mkOption {
      type = lib.types.attrsOf lib.types.attrs;
      default = { };
      internal = true;
      description = "The module's background agents, as `launchd.agents` takes them.";
    };
    hint.listen = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "100.64.0.7:7411";
      description = "Where this machine listens to be told to look (`HOST:PORT`, an address of its own that only machines it trusts to make it look can reach, such as a private network's): a gate elsewhere that asks for a build or moves a channel says so (`provable admit --hint`), and the machine's one follower runs at once and not at its next interval. A hint carries nothing and decides nothing. `null`: the interval alone.";
    };
    build = import ./build_options.nix { inherit lib; };
    take = import ./take_options.nix { inherit lib; };
    due = import ./due_options.nix { inherit lib; };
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
        ];
        home.packages = [
          all
        ]
        ++ lib.mapAttrsToList program cfg.follow
        ++ lib.mapAttrsToList buildProgram cfg.build
        ++ lib.mapAttrsToList takeProgram cfg.take
        ++ lib.optional (cfg.take != { }) takenProgram
        ++ lib.mapAttrsToList dueProgram cfg.due
        ++ lib.mapAttrsToList deployProgram deployments
        ++ lib.mapAttrsToList askingProgram cfg.deploy;

        # The agents run the programs through the profile, so their property lists do not change
        # when the program does: a switch the agent itself runs then does not reload, and so
        # stop, the agent running it.
        #
        # macOS names a background item by the file its agent starts. home-manager starts an
        # agent through `/bin/sh` by default, waiting for the Nix store, and every such agent
        # is then shown as "sh". Where home-manager can, the agent starts through its launcher,
        # a store file named after the agent, and is shown as `provable-follow-<name>`. Started
        # at login before the store is there, the agent then fails once; nothing is lost, since
        # it runs again when the channel next moves. The launcher's path changes only with what
        # builds it (a newer nixpkgs). A switch the agent runs may still change its own property
        # list (a channel added or removed changes what it watches), and what loads agents then
        # stops this one: the follower runs its switch in a process group of its own, which
        # that does not reach, so the switch is finished and the agent started again
        # (`follower.nix`).
        provable.agents = {
          # One follower for the machine: started when any followed repository's ref folder
          # changes, at login, and every `interval` seconds (the smallest any channel names).
          provable-follow = {
            enable = true;
            ${if named then "waitForNixStore" else null} = false;
            config = {
              ProgramArguments = [ "${home}/.nix-profile/bin/provable-follow" ];
              WatchPaths = lib.unique (
                map watched (lib.filter (follow: follow.repository != null) (lib.attrValues cfg.follow))
              );
              StartInterval = lib.foldl' lib.min 86400 (
                lib.mapAttrsToList (_: follow: follow.interval) cfg.follow
                ++ lib.mapAttrsToList (_: build: build.interval) cfg.build
                ++ lib.mapAttrsToList (_: take: take.interval) cfg.take
                ++ lib.mapAttrsToList (_: due: due.interval) cfg.due
                ++ lib.mapAttrsToList (_: deployment: deployment.interval) cfg.deploy
              );
              RunAtLoad = true;
              # The follower works behind whoever is at the machine: a channel that moves
              # makes every repository that follows it take the move and run its checks, and
              # none of that is to be felt by work a person started. Background is the
              # system's own word for it; the two below say the same of the processor and
              # the disk to anything that asks them and not the type.
              ProcessType = "Background";
              LowPriorityIO = true;
              Nice = 10;
              StandardOutPath = "${home}/Library/Logs/provable-follow.log";
              StandardErrorPath = "${home}/Library/Logs/provable-follow.log";
            }
            # Told to look, the same agent runs now: launchd owns the socket, listens while
            # nothing of provable's runs, and starts the agent on a connection, handing it the
            # listening socket as its standard input (its output still goes to the log). So
            # there is one background item, and no process that only waits. A connection that
            # comes while the agent runs starts it once more when it ends. An address this
            # machine does not have when the agent is loaded (a private network still coming
            # up at login) leaves the agent loaded and its interval running: give it one that
            # is always there.
            // lib.optionalAttrs (cfg.hint.listen != null) {
              Sockets.hint = {
                SockNodeName = hintAt.host;
                SockServiceName = hintAt.port;
                SockType = "stream";
              };
              inetdCompatibility.Wait = true;
            };
          };
        }
        # Each deployment's agent runs its program at login and whenever the pending mark exists.
        # The program itself waits `retryInterval` seconds between attempts at the same path and
        # command, and not at all for a new one: launchd's `ThrottleInterval` would hold back
        # every start, the first attempt after a switch and each verify included. With a `verify`
        # command the agent also runs every `verifyInterval`
        # seconds, when a run finds the path deployed and only verifies it.
        // lib.mapAttrs' (
          name: follow:
          lib.nameValuePair "provable-deploy-${name}" {
            enable = true;
            ${if named then "waitForNixStore" else null} = false;
            config = {
              ProgramArguments = [
                "${home}/.nix-profile/bin/provable-deploy-${name}"
                "run"
                "--agent"
              ];
              RunAtLoad = true;
              KeepAlive.PathState."${deployState name}/pending" = true;
              ${if follow.deploy.verify != null then "StartInterval" else null} = follow.deploy.verifyInterval;
              ProcessType = "Background";
              StandardOutPath = deployLog name;
              StandardErrorPath = deployLog name;
            };
          }
        ) (deployments // asking);

        # Where home-manager would start them through `/bin/sh` and the configuration asks for
        # their own names (`provable.namedAgents`), provable installs them itself.
        launchd.agents = lib.mkIf (!ownAgents) cfg.agents;
        home.activation.provableAgents = lib.mkIf ownAgents (
          lib.hm.dag.entryAfter [ "setupLaunchAgents" ] namedAgents.activation
        );

        # A deployment that replaces a service declares the service to the machine: how it is
        # stopped, started and asked its health, by its name, for the deployment's own
        # transition and for a check that borrows it (`<state>/provable-service/<name>.json`).
        # The agent is provable's to load: the deployment's start installs its property list and
        # loads it. A property list that changed with no new path to deploy is loaded again
        # here, once the service has been deployed at all.
        home.activation.provableServices =
          lib.hm.dag.entryBetween [ "provableDeploy" ] [ "writeBoundary" ]
            (
              lib.concatStrings (
                lib.mapAttrsToList (
                  name: follow:
                  let
                    service = follow.deploy.service;
                    provable = "${cfg.package}/bin/provable";
                    plist = pkgs.writeText "${service.label}.plist" (
                      lib.generators.toPlist { escape = true; } (service.agent // { Label = service.label; })
                    );
                    place = lib.optionals (service.program != null) [
                      "--program"
                      service.program
                    ];
                    declared = pkgs.writeText "provable-service-${name}.json" (
                      builtins.toJSON {
                        schema = "provable.service.v1";
                        inherit name;
                        inherit (service) label health;
                        stop = [
                          provable
                          "machine"
                          "service"
                          "stop"
                          "launchd"
                          service.label
                          "--holding"
                        ]
                        ++ place;
                        start = [
                          provable
                          "machine"
                          "service"
                          "restart"
                          "launchd"
                          service.label
                          "--plist"
                          "${plist}"
                          "--holding"
                        ]
                        ++ lib.optionals service.running [
                          "--running"
                          "--settle"
                          (toString service.settle)
                        ]
                        ++ place;
                        health_delay = service.healthDelay;
                        health_within = service.healthWithin;
                        may_stop = service.mayStop;
                      }
                    );
                  in
                  ''
                    services="''${XDG_STATE_HOME:-$HOME/.local/state}/provable-service"
                    run mkdir -p "$services"
                    run install -m 444 ${declared} "$services/${name}.json"
                    installed="$HOME/Library/LaunchAgents/${service.label}.plist"
                    if [ -e "$installed" ] && ! cmp -s ${plist} "$installed"; then
                      run ${provable} machine service restart launchd ${lib.escapeShellArg service.label} --plist ${plist} \
                        ${lib.optionalString service.running "--running --settle ${toString service.settle}"} \
                        ${lib.escapeShellArgs place} >&2 \
                        || echo "provable: the service ${name} is not as declared; see the line above" >&2
                    fi
                  ''
                ) (lib.filterAttrs (_: follow: follow.deploy.service != null) deployments)
              )
            );

        # Each switch records what each deployment wants; `provable deploy want` marks it pending
        # when the path or the command changed, and records a newer commit offering the same path
        # without deploying anything.
        home.activation.provableDeploy =
          lib.hm.dag.entryBetween [ "setupLaunchAgents" ] [ "writeBoundary" ]
            (
              lib.concatStrings (
                lib.mapAttrsToList (name: follow: ''
                  run ${
                    lib.escapeShellArgs (
                      [
                        "${cfg.package}/bin/provable"
                        "deploy"
                        "want"
                        name
                        "--target"
                        follow.target
                        "--commit"
                        follow.deploy.channel.commit
                        "--path"
                        (offered follow.binaryCache follow.deploy).path
                        "--command"
                        follow.deploy.command
                        "--log"
                        (deployLog name)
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
                      # The service it replaces is declared to the machine under its name.
                      ++ lib.optionals (follow.deploy.service != null) [
                        "--service"
                        name
                      ]
                    )
                  }
                '') deployments
              )
            );

        # The watched folder exists before the first publish, so launchd has something to watch.
        home.activation.provableFollowWatchPaths = lib.hm.dag.entryBefore [ "setupLaunchAgents" ] (
          lib.concatStrings (
            lib.mapAttrsToList (_: follow: ''
              run mkdir -p ${lib.escapeShellArg (watched follow)}
            '') (lib.filterAttrs (_: follow: follow.repository != null) cfg.follow)
          )
        );
      };
}
