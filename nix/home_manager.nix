# A home-manager module: what a machine does of provable's, as its user, on macOS.
# `nixos.nix` is the same for a NixOS machine.
#
#   imports = [ provable.homeManagerModules.machine ];
#   provable.deploy.app = {
#     url = "https://host/owner/app";
#     project = "app";   # the name its flake declares (`provable.project`)
#     signedBy = [ "ssh-ed25519 AAAA…" ];
#     command = lib.getExe install;   # `install <path>`: exit 0 deployed, 75 not yet, else failed
#   };
#
# The machine's jobs are launchd agents. `provable-look` (`look.nix`) runs every `interval`
# seconds, and at once when the machine is told to look (`provable.hint.listen`): it asks
# the channel of each deployment (`provable.deploy`) and starts what proves for a gate
# elsewhere (`provable.prove`, `provable-prove-<name>`), without waiting for it. Each
# repository the machine gates is a job (`provable.gate`, `provable-gate-<name>`): a turn of its gate
# takes its inputs, runs its checks that are due and admits what its branch brings. They
# are one schedule: proving for a gate elsewhere and a turn of a gate here each ask for a
# turn before their work (`turn.nix`), at most `provable.capacity` run at a time, what a
# gate elsewhere waits for goes first, and a job that finds nothing new does nothing.
#
# A deployment puts a store path into place with a command that does so everywhere it runs
# (its places). One that asks a channel (`provable.deploy.<name>`) is told its path by the
# channel, each time the machine looks; one of the configuration's own content
# (`provable.deployments.<name>`) is told by each switch (`provable deploy want`). When the
# path or the command changed the deployment is pending, and the agent
# `provable-deploy-<name>` runs `provable-deploy-<name> run --agent` until the command exits
# 0, again every `retryInterval` seconds while it does not. The profile gets that one-line
# program per deployment, not provable itself (which the configuration may install too); it
# runs `provable.package` (which provable's flake sets) as
# `provable deploy <run|verify|status|wait> <name> …`, for an operator or a script as much
# as for the agent.
#
# A deployment may also say how it is verified: `verify`, a command called with the path as
# `command` is, that looks at each place and exits 0 when all run it, 75 when it cannot tell
# now, anything else when one does not. It runs after each deployment, then every
# `verifyInterval` seconds, since a place can change after it was verified, and when asked
# (`provable-deploy-<name> verify`). Its answer is recorded; nothing is undone on a failure.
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
  home = config.home.homeDirectory;
  own = import ./deployment_options.nix { inherit lib; };
  # Every deployment of the configuration's own content, which a switch tells what it wants.
  deployments = own.shaped cfg.flake cfg.deployments;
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
    name: _:
    import ./deploy_program.nix { inherit pkgs lib; } {
      inherit name;
      inherit (cfg) package;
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
      inherit (cfg) routes capacity;
      provable = cfg.package;
    };
  # The collection of a binary cache this machine collects (`gc.nix`).
  collects = cfg.gc.binaryCache != null;
  gcProgram = import ./gc.nix { inherit pkgs lib; } {
    inherit (cfg.gc) binaryCache cacheAuthority interval;
    inherit (cfg) routes capacity;
    provable = cfg.package;
  };
  # Each repository this machine gates (`gate.nix`).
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
      inherit (cfg) routes capacity;
      provable = cfg.package;
    };
  # Where the repositories this machine gates are with an input: `provable show taken` over
  # the checkouts of those that take it, so the list is declared once. With one input among
  # them it needs no argument.
  takenInputs = lib.unique (
    lib.concatLists (lib.mapAttrsToList (_: gate: lib.attrNames gate.inputs) cfg.gate)
  );
  takenProgram = pkgs.writeShellScriptBin "provable-taken" ''
    set -euo pipefail
    input="''${1:-${lib.optionalString (lib.length takenInputs == 1) (lib.head takenInputs)}}"
    case "$input" in
    ${lib.concatMapStrings (input: ''
      ${lib.escapeShellArg input})
        exec ${lib.escapeShellArg "${cfg.package}/bin/provable"} show taken ${lib.escapeShellArg input} ${
          lib.escapeShellArgs (
            lib.mapAttrsToList (_: gate: gate.path) (lib.filterAttrs (_: gate: gate.inputs ? ${input}) cfg.gate)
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
  # The machine's look, over each part's program in the profile (`look.nix`), when it
  # deploys from a channel or proves for a gate elsewhere.
  looks = cfg.deploy != { } || cfg.prove != { };
  look = import ./look.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    deploys = lib.mapAttrsToList (
      name: _: "${home}/.nix-profile/bin/provable-deploy-${name}"
    ) cfg.deploy;
    provers = lib.mapAttrsToList (name: _: [
      "${pkgs.writeShellScript "provable-start" ''exec /bin/launchctl kickstart "gui/$(/usr/bin/id -u)/$1"''}"
      (label "provable-prove-${name}")
    ]) cfg.prove;
  };
  # The name launchd has an agent of this module by.
  label = name: if ownAgents then "provable.${name}" else config.launchd.agents.${name}.config.Label;
  # One of the machine's jobs as a launchd agent: started at login and every `interval` seconds.
  #
  # It works behind whoever is at the machine: a channel that moves makes every repository
  # that takes it run its checks, and none of that is to be felt by work a person started.
  # Background is the system's own word for it; the two after it say the same of the
  # processor and the disk to anything that asks them and not the type.
  looking = name: interval: {
    enable = true;
    ${if named then "waitForNixStore" else null} = false;
    config = {
      ProgramArguments = [ "${home}/.nix-profile/bin/${name}" ];
      StartInterval = interval;
      RunAtLoad = true;
      ProcessType = "Background";
      LowPriorityIO = true;
      Nice = 10;
      StandardOutPath = "${home}/Library/Logs/${name}.log";
      StandardErrorPath = "${home}/Library/Logs/${name}.log";
    };
  };
  smallest = lib.foldl' lib.min 86400;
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
        description = "The checkout of the flake holding this home configuration: the repository its own deployments (`provable.deployments`) are recorded as being of.";
      };
    };

    routes = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "The machine's routes file (`provable.routes.v1`): how it has each authority. A background service has no login shell to name it, so the programs this module installs are told here.";
    };
    deployments = own.option;
    deploy = import ./deploy_channel_options.nix { inherit lib; };
    namedAgents = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether provable installs its background agents itself where this home-manager would start them through `/bin/sh`, so that macOS shows each under its own name (`provable-look`, `provable-gate-<name>`, `provable-deploy-<name>`) and not as \"sh\". They are then `provable.<name>` in `~/Library/LaunchAgents`, and no `launchd.agents.provable-*` is declared. With a home-manager that can name an agent itself it changes nothing.";
    };
    agents = lib.mkOption {
      type = lib.types.attrsOf lib.types.attrs;
      default = { };
      internal = true;
      description = "The module's background agents, as `launchd.agents` takes them.";
    };
    capacity = lib.mkOption {
      type = lib.types.ints.positive;
      default = 2;
      description = "How many of the machine's jobs that run a repository's checks (proving for a gate elsewhere, a turn of a gate here) run at a time: more at once is more of the machine taken from whoever is at it. What a gate elsewhere waits for goes before the others whatever the count.";
    };
    hint.listen = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "100.64.0.7:7411";
      description = "Where this machine listens to be told to look (`HOST:PORT`, an address of its own that only machines it trusts to make it look can reach, such as a private network's): a gate elsewhere that asks for a build or moves a channel says so (`provable admit --hint`), and the machine looks at once and not at its next interval. A hint carries nothing and decides nothing. launchd binds the address when the agent is loaded, so one that is not there at login gets no hints until the agent is loaded again: give a Mac one that always is (`127.0.0.1`, with whatever the machine uses to make that port reachable). `null`: the interval alone.";
    };
    gate = import ./gate_options.nix { inherit lib; };
    prove = import ./prove_options.nix { inherit lib; };
    gc = import ./gc_options.nix { inherit lib; };
  };

  config =
    lib.mkIf
      (cfg.gate != { } || cfg.prove != { } || cfg.deployments != { } || cfg.deploy != { } || collects)
      {
        warnings = import ./unnamed.nix { inherit lib; } cfg;
        assertions = [
          (own.clash deployments cfg.deploy)
        ]
        # A detached verify is a job of launchd's.
        ++ lib.mapAttrsToList (name: deployment: {
          assertion = pkgs.stdenv.hostPlatform.isDarwin || !deployment.deploy.verifyDetached;
          message = "provable: the deployment ${name} declares verifyDetached, which makes its verify a job of launchd's, which only macOS has";
        }) (deployments // asking);
        home.packages =
          lib.optional looks look
          ++ lib.mapAttrsToList proveProgram cfg.prove
          ++ lib.mapAttrsToList gateProgram cfg.gate
          ++ lib.optional collects gcProgram
          ++ lib.optional (takenInputs != [ ]) takenProgram
          ++ lib.mapAttrsToList deployProgram deployments
          ++ lib.mapAttrsToList askingProgram cfg.deploy;

        # The agents run the programs through the profile, so their property lists do not change
        # when the program does: a switch the agent itself runs then does not reload, and so
        # stop, the agent running it.
        #
        # macOS names a background item by the file its agent starts. home-manager starts an
        # agent through `/bin/sh` by default, waiting for the Nix store, and every such agent
        # is then shown as "sh". Where home-manager can, the agent starts through its launcher,
        # a store file named after the agent, and is shown under its own name. Started at login
        # before the store is there, the agent then fails once; nothing is lost, since it runs
        # again at its interval. The launcher's path changes only with what builds it (a newer
        # nixpkgs).
        provable.agents =
          lib.optionalAttrs looks {
            provable-look =
              let
                agent = looking "provable-look" (
                  smallest (
                    lib.mapAttrsToList (_: deployment: deployment.interval) cfg.deploy
                    ++ lib.mapAttrsToList (_: prove: prove.interval) cfg.prove
                  )
                );
              in
              agent
              // {
                config =
                  agent.config
                  # Told to look, the same agent runs now: launchd owns the socket, listens
                  # while the agent does not run, and starts it on a connection, handing it
                  # the listening socket as its standard input (its output still goes to the
                  # log). So no process only waits. A connection that comes while the agent
                  # runs starts it once more when it ends. An address this machine does not
                  # have when the agent is loaded (a private network still coming up at
                  # login) leaves the agent loaded and its interval running: give it one
                  # that is always there.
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
          # Each repository proven for is a job of its own, which a look starts and nothing
          # else does.
          // lib.mapAttrs' (
            name: _:
            let
              agent = looking "provable-prove-${name}" null;
            in
            lib.nameValuePair "provable-prove-${name}" (
              agent
              // {
                config = removeAttrs agent.config [ "StartInterval" ] // {
                  RunAtLoad = false;
                };
              }
            )
          ) cfg.prove
          # Each repository gated is a job of its own, at its own interval.
          // lib.mapAttrs' (
            name: gate:
            lib.nameValuePair "provable-gate-${name}" (looking "provable-gate-${name}" gate.interval)
          ) cfg.gate
          # The collection of a binary cache this machine collects, at its own interval.
          // lib.optionalAttrs collects { provable-gc = looking "provable-gc" cfg.gc.interval; }

          # Each deployment's agent runs its program at login and whenever the pending mark exists.
          # The program itself waits `retryInterval` seconds between attempts at the same path and
          # command, and not at all for a new one: launchd's `ThrottleInterval` would hold back
          # every start, the first attempt after a switch and each verify included. With a `verify`
          # command the agent also runs every `verifyInterval`
          # seconds, when a run finds the path deployed and only verifies it.
          // lib.mapAttrs' (
            name: deployment:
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
                ${if deployment.deploy.verify != null then "StartInterval" else null} =
                  deployment.deploy.verifyInterval;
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
                  name: deployment:
                  let
                    service = deployment.deploy.service;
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
                ) (lib.filterAttrs (_: deployment: deployment.deploy.service != null) (deployments // asking))
              )
            );

        # Each switch records what each deployment wants; `provable deploy want` marks it pending
        # when the path or the command changed, and records a newer commit offering the same path
        # without deploying anything.
        home.activation.provableDeploy =
          lib.hm.dag.entryBetween [ "setupLaunchAgents" ] [ "writeBoundary" ]
            (
              lib.concatStrings (
                lib.mapAttrsToList (name: deployment: ''
                  run ${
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
                        "--log"
                        (deployLog name)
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
                      ++ lib.optional (
                        deployment.deploy.verify != null && deployment.deploy.verifyDetached
                      ) "--verify-detached"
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
                      # The service it replaces is declared to the machine under its name.
                      ++ lib.optionals (deployment.deploy.service != null) [
                        "--service"
                        name
                      ]
                    )
                  } --commit ${own.wantedBy deployment}
                '') deployments
              )
            );
      };
}
