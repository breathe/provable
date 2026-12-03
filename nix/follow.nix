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
# One launchd agent for each followed channel watches the repository's
# `refs/provable/channel` folder: Git rewrites a ref by renaming a lock file and may pack it
# away, and a folder watch sees both; a run that finds nothing new does nothing. A channel
# published on another machine has no `repository` here: its agent runs every `interval`
# seconds and asks the input's source. The agent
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
# provable's flake sets) as `provable deploy <run|status|wait> <name> …`, for an operator or a
# script as much as for the agent.
#
# A deployment may also say how it is proven (the design's Qualify): `deploy.verify`, a command
# called with the path as `command` is, that looks at each place and exits 0 when all run it,
# 75 when it cannot tell now, anything else when one does not. It runs after each deployment,
# then every `verifyInterval` seconds, since a place can change after it was proven, and when
# asked (`provable-deploy-<name> qualify`). Its answer is recorded; nothing is undone on a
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
  deployments = lib.filterAttrs (_: follow: follow.deploy != null) cfg.follow;
  deployState = name: "${home}/.local/state/provable-deploy/${name}";
  deployLog = name: "${home}/Library/Logs/provable-deploy-${name}.log";
  # `provable-deploy-<name> [run|qualify|status|wait] [OPTION …]`: provable deploy for this one deployment.
  deployProgram =
    name:
    pkgs.writeShellScriptBin "provable-deploy-${name}" ''
      case "''${1:-}" in
        run | qualify | status | wait) sub=$1; shift ;;
        *) sub=run ;;
      esac
      exec ${cfg.package}/bin/provable deploy "$sub" ${lib.escapeShellArg name} "$@"
    '';
  program =
    name: follow:
    follower {
      inherit name;
      flake = cfg.flake.path;
      inherit (cfg.flake) branch homeConfiguration remote;
      inherit (follow)
        repository
        target
        input
        signedBy
        qualifiedBy
        cacheKeyFile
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

    follow = import ./follow_options.nix { inherit lib; };
  };

  config = lib.mkIf (cfg.follow != { }) {
    home.packages =
      lib.mapAttrsToList program cfg.follow
      ++ lib.mapAttrsToList (name: _: deployProgram name) deployments;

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
    # builds it (a newer nixpkgs); a switch the agent runs that changes it reloads the
    # agent, which starts again and finishes that switch.
    launchd.agents =
      lib.mapAttrs' (
        name: follow:
        lib.nameValuePair "provable-follow-${name}" {
          enable = true;
          ${if named then "waitForNixStore" else null} = false;
          config = {
            ProgramArguments = [ "${config.home.homeDirectory}/.nix-profile/bin/provable-follow-${name}" ];
            ${if follow.repository != null then "WatchPaths" else null} = [
              (watched follow)
            ];
            ${if follow.repository == null || cfg.flake.remote != null then "StartInterval" else null} =
              follow.interval;
            RunAtLoad = true;
            ProcessType = "Background";
            StandardOutPath = "${config.home.homeDirectory}/Library/Logs/provable-follow-${name}.log";
            StandardErrorPath = "${config.home.homeDirectory}/Library/Logs/provable-follow-${name}.log";
          };
        }
      ) cfg.follow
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
      ) deployments;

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
                    follow.deploy.path
                    "--command"
                    follow.deploy.command
                    "--log"
                    (deployLog name)
                    "--timeout"
                    (toString follow.deploy.timeout)
                    "--retry-interval"
                    (toString follow.deploy.retryInterval)
                  ]
                  ++ lib.optionals (follow.repository != null) [
                    "--repository"
                    follow.repository
                  ]

                  ++ lib.optionals (follow.deploy.verify != null) [
                    "--verify"
                    follow.deploy.verify
                  ]
                  ++ lib.optionals (follow.deploy.qualifiedKey != null) [
                    "--qualified-key"
                    follow.deploy.qualifiedKey
                  ]
                  ++ lib.optionals (follow.deploy.qualifiedRemote != null) [
                    "--qualified-remote"
                    follow.deploy.qualifiedRemote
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
