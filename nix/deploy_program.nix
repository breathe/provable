# `provable-deploy-<name> [run|verify|status|wait|approve|bless|confirm|revoke] [OPTION …]`:
# provable deploy for one deployment of the configuration's own content
# (`provable.deployments.<name>`), as the home-manager and NixOS modules both install it.
{ pkgs, lib }:
{
  name,
  # The provable command.
  package,
}:
pkgs.writeShellScriptBin "provable-deploy-${name}" ''
  # launchd starts it with a bare PATH: a deployment that fetches its path calls Nix.
  export PATH="$PATH:/nix/var/nix/profiles/default/bin"
  case "''${1:-}" in
    run | verify | status | wait | approve | bless | confirm | revoke) sub=$1; shift ;;
    undo)
      echo "provable-deploy-${name}: this deploys the configuration's own content, so there is no channel to go back on: revert the configuration's commit" >&2
      exit 2
      ;;
    *) sub=run ;;
  esac
  exec ${package}/bin/provable deploy "$sub" ${lib.escapeShellArg name} "$@"
''
