# `provable-deploy-<name> [want|run|verify|status|wait|approve|bless|confirm|revoke] [OPTION …]`:
# provable deploy for one deployment of what a channel offers, read where the channel is
# published (`provable.deploy.<name>`), as the home-manager and NixOS modules both install
# it.
#
# `want` asks the channel and records what it offers as what is wanted: it is run each time
# the machine looks (`look.nix`), and the deployment's own agent puts what is then
# pending into place.
{ pkgs, lib }:
{
  name,
  # The provable command.
  package,
  # The deployment's options (`deploy_channel_options.nix`).
  deployment,
  # The machine's routes file, for the authority that signs an approval.
  routes ? null,
  # The agent's log, where it has one of its own.
  log ? null,
}:
let
  want = [
    "${package}/bin/provable"
    "deploy"
    "want"
    name
    "--channel"
    deployment.url
    "--target"
    deployment.target
    "--offer"
    deployment.offer
    "--system"
    pkgs.stdenv.hostPlatform.system
    "--command"
    deployment.command
    "--timeout"
    (toString deployment.timeout)
    "--retry-interval"
    (toString deployment.retryInterval)
  ]
  ++ lib.optionals (deployment.project != null) [
    "--project"
    deployment.project
  ]
  ++ lib.concatMap (key: [
    "--signed-by"
    key
  ]) deployment.signedBy
  ++ lib.optionals (deployment.binaryCache != null) [
    "--from"
    deployment.binaryCache
  ]
  ++ lib.optionals (deployment.verify != null) [
    "--verify"
    deployment.verify
  ]
  ++ lib.optional (deployment.verify != null && deployment.verifyDetached) "--verify-detached"
  ++ lib.optionals (log != null) [
    "--log"
    log
  ]
  ++ lib.concatMap (key: [
    "--approved-by"
    key
  ]) deployment.approvedBy
  ++ lib.optionals (deployment.approveAuthority != null) [
    "--approve-authority"
    deployment.approveAuthority
  ]
  ++ lib.optionals (deployment.cacheAuthority != null) [
    "--cache-authority"
    deployment.cacheAuthority
  ]
  ++
    lib.optionals
      ((deployment.approveAuthority != null || deployment.cacheAuthority != null) && routes != null)
      [
        "--routes"
        routes
      ]
  # The service it replaces is declared to the machine under its name, by the switch.
  ++ lib.optionals (deployment.service != null) [
    "--service"
    name
  ];
in
pkgs.writeShellScriptBin "provable-deploy-${name}" ''
  # A service manager starts it with a bare PATH: asking the channel calls Git, which
  # checks a signature with ssh-keygen, and fetching the path calls Nix.
  export PATH="${
    lib.makeBinPath [
      pkgs.gitMinimal
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  case "''${1:-}" in
    want)
      shift
      exec ${lib.escapeShellArgs want} "$@"
      ;;
    run | verify | status | wait | approve | bless | confirm | revoke) sub=$1; shift ;;
    undo)
      echo "provable-deploy-${name}: this deploys what its channel names, and going back to an earlier commit of the channel is not built for it" >&2
      exit 2
      ;;
    *) sub=run ;;
  esac
  exec ${package}/bin/provable deploy "$sub" ${lib.escapeShellArg name} "$@"
''
