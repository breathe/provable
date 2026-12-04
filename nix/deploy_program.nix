# `provable-deploy-<name> [run|qualify|status|wait|back|approve|bless|confirm|revoke] [OPTION …]`:
# provable deploy for one deployment of a followed channel, as the home-manager and NixOS
# modules both install it.
#
# `back` goes back to the last commit the deployment qualified: it locks the channel's input
# to it in the configuration's flake (`provable deploy back`, which knows the flake, the
# input and where the channel's commits are from here), then runs the follower, which
# switches to that and holds there until the channel names another commit.
{ pkgs, lib }:
{
  name,
  # The provable command.
  package,
  # The followed channel's options, and the configuration's flake options.
  follow,
  flake,
  # The follower's program, as the machine finds it.
  follower,
}:
pkgs.writeShellScriptBin "provable-deploy-${name}" ''
  ${
    # What checks an approval's signature, where the deployment pins who may approve.
    lib.optionalString (follow.deploy.approvedBy != [ ]) ''export PATH="${pkgs.openssl}/bin:$PATH"''
  }
  case "''${1:-}" in
    run | qualify | status | wait | approve | bless | confirm | revoke) sub=$1; shift ;;
    back)
      ${
        if follow.own or false then
          ''
            echo "provable-deploy-${name}: this deploys the configuration's own content, so there is no channel to go back on: revert the configuration's commit" >&2
            exit 2
          ''
        else
          ''
            shift
            state="$HOME/.local/state/provable-follow"
            ${package}/bin/provable deploy back ${lib.escapeShellArg name} \
              --flake ${lib.escapeShellArg flake.path} --branch ${lib.escapeShellArg flake.branch} \
              --input ${lib.escapeShellArg follow.input} \
              --channel-repository ${
                if follow.repository == null then ''"$state/${name}.git"'' else lib.escapeShellArg follow.repository
              } \
              ${
                lib.optionalString (flake.remote != null) "--remote ${lib.escapeShellArg flake.remote}"
              } "$@"
            # The follower looks again, though the channel has not moved.
            rm -f "$state/${name}"
            exec ${lib.escapeShellArg follower}
          ''
      }
      ;;
    *) sub=run ;;
  esac
  exec ${package}/bin/provable deploy "$sub" ${lib.escapeShellArg name} "$@"
''
