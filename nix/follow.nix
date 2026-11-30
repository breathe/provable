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
# One launchd agent for each followed channel watches the repository's
# `refs/provable/channel` folder: Git rewrites a ref by renaming a lock file and may pack it
# away, and a folder watch sees both; a run that finds nothing new does nothing. The agent
# never switches from the working tree: it commits only the lock file, only when the lock
# file and the index are clean and the checkout is on `provable.flake.branch`, then builds
# that commit. Going back is pinning the input to an earlier commit of the channel.
#
# One follower runs at a time on a machine (a lock in `~/.local/state/provable-follow`), so
# channels that move together are followed one after the other. macOS only: there is no
# systemd unit yet.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.provable;
  follower = import ./follower.nix { inherit pkgs lib; };
  program =
    name: follow:
    follower {
      inherit name;
      flake = cfg.flake.path;
      inherit (cfg.flake) branch homeConfiguration;
      inherit (follow) repository target input;
    };
in
{
  options.provable = {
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
      homeConfiguration = lib.mkOption {
        type = lib.types.str;
        description = "The name under homeConfigurations to activate.";
      };
    };

    follow = lib.mkOption {
      default = { };
      description = "provable channels to follow, by the name of the flake input that names each.";
      type = lib.types.attrsOf (
        lib.types.submodule (
          { name, ... }:
          {
            options = {
              repository = lib.mkOption {
                type = lib.types.str;
                description = "The repository whose gate publishes the channel: its main checkout, not a worktree.";
              };
              target = lib.mkOption {
                type = lib.types.str;
                default = "main";
                description = "The provable target whose channel to follow.";
              };
              input = lib.mkOption {
                type = lib.types.str;
                default = name;
                description = "The flake input naming the channel.";
              };
            };
          }
        )
      );
    };
  };

  config = lib.mkIf (cfg.follow != { }) {
    home.packages = lib.mapAttrsToList program cfg.follow;

    # The agents run the programs through the profile, so their property lists hold no store
    # path and stay the same across switches: a switch the agent itself runs then never
    # reloads, and so stops, the agent running it.
    launchd.agents = lib.mapAttrs' (
      name: follow:
      lib.nameValuePair "provable-follow-${name}" {
        enable = true;
        config = {
          ProgramArguments = [ "${config.home.homeDirectory}/.nix-profile/bin/provable-follow-${name}" ];
          WatchPaths = [ "${follow.repository}/.git/refs/provable/channel" ];
          RunAtLoad = true;
          ProcessType = "Background";
          StandardOutPath = "${config.home.homeDirectory}/Library/Logs/provable-follow-${name}.log";
          StandardErrorPath = "${config.home.homeDirectory}/Library/Logs/provable-follow-${name}.log";
        };
      }
    ) cfg.follow;

    # The watched folder exists before the first publish, so launchd has something to watch.
    home.activation.provableFollowWatchPaths = lib.hm.dag.entryBefore [ "setupLaunchAgents" ] (
      lib.concatStrings (
        lib.mapAttrsToList (_: follow: ''
          run mkdir -p ${lib.escapeShellArg "${follow.repository}/.git/refs/provable/channel"}
        '') cfg.follow
      )
    );
  };
}
