# `provable-deploy-<name> [want|run|verify|status|wait|approve|bless|confirm|revoke]
# [OPTION …]`: provable deploy for one deployment (`provable.deploy.<name>`), for an
# operator or a script as much as for the deployment's own agent.
#
# `want` records what is wanted now: of a project, what its channel offers, asked each time
# the machine looks (`look.nix`); of a path, that path, said by each switch. The agent puts
# what is then pending into place.
{ pkgs, lib }:
{
  name,
  # The deployment, as `machine.nix` gives it: one of a project has its `url` and `signedBy`.
  deployment,
  # The provable command.
  package,
  # The machine's routes file and binary cache (`machine_options.nix`).
  routes,
  binaryCache,
  # The checkout of the configuration, whose own content a `path` is.
  repository,
  # The agent's log, where it has one of its own.
  log,
}:
let
  ofProject = deployment.path == null;
  readAuthority = if ofProject then binaryCache.readAuthority or null else null;
  each =
    option:
    lib.concatMap (word: [
      option
      word
    ]);
  given =
    option: word:
    lib.optionals (word != null) [
      option
      word
    ];
  source =
    if ofProject then
      [
        "--channel"
        deployment.url
        "--target"
        deployment.target
        "--offer"
        deployment.offer
        "--system"
        pkgs.stdenv.hostPlatform.system
        "--project"
        deployment.project
      ]
      ++ each "--signed-by" deployment.signedBy
      ++ given "--from" (binaryCache.url or null)
      ++ given "--cache-authority" readAuthority
    else
      [
        "--target"
        deployment.target
        "--path"
        deployment.path
        "--repository"
        repository
      ];
  want = [
    "${package}/bin/provable"
    "deploy"
    "want"
    name
  ]
  ++ source
  ++ [
    "--command"
    deployment.command
    "--timeout"
    (toString deployment.timeout)
    "--retry-interval"
    (toString deployment.retryInterval)
  ]
  ++ given "--verify" deployment.verify
  ++ lib.optional (deployment.verify != null && deployment.verifyDetached) "--verify-detached"
  ++ given "--log" log
  ++ each "--approved-by" deployment.approvedBy
  ++ given "--approve-authority" deployment.approveAuthority
  ++ lib.optionals (deployment.approveAuthority != null || readAuthority != null) (
    given "--routes" routes
  )
  # The service it replaces is declared to the machine under its name, by the switch.
  ++ lib.optionals (deployment.service != null) [
    "--service"
    name
  ];
  # The commit that wants a path: the one the configuration names, or the one whatever
  # switches was told. A channel says its own.
  commit = lib.optionalString (!ofProject) (
    if deployment.commit == null then
      " --commit \"\${PROVABLE_DEPLOY_COMMIT:-unknown}\""
    else
      " --commit ${lib.escapeShellArg deployment.commit}"
  );
  noUndo =
    if ofProject then
      "this deploys what its channel names, and going back to an earlier commit of the channel is not built for it"
    else
      "this deploys the configuration's own content, so there is no channel to go back on: revert the configuration's commit";
in
pkgs.writeShellScriptBin "provable-deploy-${name}" ''
  # A service manager starts it with a bare PATH: asking a channel calls Git, which checks a
  # signature with ssh-keygen, and fetching the path calls Nix.
  export PATH="${
    lib.makeBinPath [
      pkgs.gitMinimal
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  case "''${1:-}" in
    want)
      shift
      exec ${lib.escapeShellArgs want}${commit} "$@"
      ;;
    run | verify | status | wait | approve | bless | confirm | revoke) sub=$1; shift ;;
    undo)
      echo ${lib.escapeShellArg "provable-deploy-${name}: ${noUndo}"} >&2
      exit 2
      ;;
    *) sub=run ;;
  esac
  exec ${package}/bin/provable deploy "$sub" ${lib.escapeShellArg name} "$@"
''
