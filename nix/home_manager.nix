# A home-manager module: what a machine does of provable's, as its user, on macOS.
# `nixos.nix` is the same for a NixOS machine.
#
#   imports = [ provable.homeManagerModules.machine ];
#   provable.projects.app = {   # the name its flake declares (`provable.project`)
#     url = "https://host/owner/app";
#     signedBy = [ "ssh-ed25519 AAAA…" ];
#   };
#   provable.deploy.app = {
#     project = "app";
#     command = lib.getExe install;   # `install <path>`: exit 0 deployed, 75 not yet, else failed
#   };
#
# The machine's jobs are launchd agents, started again on an interval (`every.nix`).
# `provable-look` (`look.nix`) also runs at once when the machine is told to look
# (`provable.hint.listen`): it asks the channel of each deployment that follows a project
# and starts what proves for a gate elsewhere (`provable.prove`, `provable-prove-<name>`),
# without waiting for it. Each repository the machine gates is a job (`provable.gate`,
# `provable-gate-<name>`): a turn of its gate takes its inputs, runs its checks that are due
# and admits what its branch brings. They are one schedule: proving for a gate elsewhere and
# a turn of a gate here each ask for a turn before their work (`turn.nix`), at most
# `provable.capacity` run at a time, what a gate elsewhere waits for goes first, and a job
# that finds nothing new does nothing.
#
# A deployment (`provable.deploy.<name>`, `deploy_options.nix`) puts a store path into place
# with a command that does so everywhere it runs (its places). One that follows a project is
# told its path by the channel, each time the machine looks; one of the configuration's own
# content is told by each switch. When the path or the command changed the deployment is
# pending, and the agent `provable-deploy-<name>` runs `provable-deploy-<name> run --agent`
# until the command exits 0, again every `retryInterval` seconds while it does not. The
# profile gets that program for each deployment (`deploy.nix`), not provable itself (which
# the configuration may install too).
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
  deployState = name: "${home}/.local/state/provable-deploy/${name}";
  deployLog = name: "${home}/Library/Logs/provable-deploy-${name}.log";
  machine = import ./machine.nix {
    inherit
      pkgs
      lib
      cfg
      deployLog
      ;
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
  look = import ./look.nix { inherit pkgs lib; } {
    hinted = if cfg.hint.listen != null then cfg.package else null;
    deploys = lib.mapAttrsToList (
      name: _: "${home}/.nix-profile/bin/provable-deploy-${name}"
    ) machine.asking;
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
  every = import ./every.nix;
in
{
  options.provable = import ./machine_options.nix { inherit lib; } // {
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
  };

  config = lib.mkMerge [
    {
      # What a command typed by hand is told of this machine.
      xdg.configFile = lib.mkIf machine.says { "provable/machine.json".text = machine.file; };
    }
    (lib.mkIf machine.works {
      # A detached verify is a job of launchd's.
      assertions = lib.mapAttrsToList (name: deployment: {
        assertion = pkgs.stdenv.hostPlatform.isDarwin || !deployment.verifyDetached;
        message = "provable: the deployment ${name} declares verifyDetached, which makes its verify a job of launchd's, which only macOS has";
      }) machine.deploy;
      home.packages =
        lib.optional machine.looks look
        ++ lib.attrValues machine.provePrograms
        ++ lib.attrValues machine.gatePrograms
        ++ lib.optional machine.collects machine.gcProgram
        ++ lib.optional (takenInputs != [ ]) takenProgram
        ++ lib.attrValues machine.deployPrograms;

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
        lib.optionalAttrs machine.looks {
          provable-look =
            let
              agent = looking "provable-look" every.look;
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
        # Each repository gated is a job of its own.
        // lib.mapAttrs' (
          name: _: lib.nameValuePair "provable-gate-${name}" (looking "provable-gate-${name}" every.gate)
        ) cfg.gate
        # The collection of a binary cache this machine collects.
        // lib.optionalAttrs machine.collects { provable-gc = looking "provable-gc" every.gc; }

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
              ${if deployment.verify != null then "StartInterval" else null} = deployment.verifyInterval;
              ProcessType = "Background";
              StandardOutPath = deployLog name;
              StandardErrorPath = deployLog name;
            };
          }
        ) machine.deploy;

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
                  service = deployment.service;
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
                  services="$HOME/.local/state/provable-service"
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
              ) (lib.filterAttrs (_: deployment: deployment.service != null) machine.deploy)
            )
          );

      # Each switch records what each deployment wants; `provable deploy want` marks it pending
      # when the path or the command changed, and records a newer commit offering the same path
      # without deploying anything.
      home.activation.provableDeploy =
        lib.hm.dag.entryBetween [ "setupLaunchAgents" ] [ "writeBoundary" ]
          (
            lib.concatStrings (
              lib.mapAttrsToList (name: _: ''
                run ${machine.deployPrograms.${name}}/bin/provable-deploy-${name} want
              '') machine.told
            )
          );
    })
  ];
}
