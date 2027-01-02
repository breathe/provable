# What a machine's declarations (`machine_options.nix`) come to, for both modules: each
# entry with the facts of the project it names, the program of each of the machine's jobs,
# and the file that tells a command typed by hand the same (`provable/machine.json`).
#
# An entry that names a project the machine does not declare, or a deployment that does not
# have exactly one source, is an error that says so.
{
  lib,
  pkgs,
  # The module's `config.provable`.
  cfg,
  # Where the agent of the deployment of a name logs, when it has a log of its own.
  deployLog ? _: null,
}:
let
  inherit (cfg) package routes capacity;
  observe = cfg.observe or null;
  projectOf =
    said: name:
    cfg.projects.${name}
      or (throw "${said} names the project ${name}, which provable.projects does not declare; it declares: ${lib.concatStringsSep ", " (lib.attrNames cfg.projects)}");
  # An entry that names a project, with where that project is and who signs for it.
  follows = said: entry: entry // { inherit (projectOf said entry.project) url signedBy; };
  refused = said: why: throw "provable.deploy.${said} ${why}";

  deploy = lib.mapAttrs (
    name: deployment:
    if deployment.project == null && deployment.path == null then
      refused name "says neither what project's channel it follows (project) nor what of this configuration it puts in place (path)"
    else if deployment.project != null && deployment.path != null then
      refused name "says both a project and a path: a deployment puts in place what a channel offers or something of this configuration, not both"
    else if deployment.path != null then
      if deployment.offer != null then
        refused name "says an offer and a path: a path is the whole of what is deployed"
      else
        deployment
    else if deployment.commit != null then
      refused name "says a commit and a project: its channel says which commit"
    else
      follows "provable.deploy.${name}" deployment
      // {
        offer = if deployment.offer == null then name else deployment.offer;
      }
  ) cfg.deploy;
  # Those a switch tells what they want; the others ask their channel.
  told = lib.filterAttrs (_: deployment: deployment.path != null) deploy;
  asking = lib.filterAttrs (_: deployment: deployment.path == null) deploy;
  prove = lib.mapAttrs (name: follows "provable.prove.${name}") cfg.prove;
  gate = lib.mapAttrs (
    name: gate:
    let
      said = "provable.gate.${name}";
      project =
        if gate.project != null then
          gate.project
        else if cfg.projects ? ${name} then
          name
        else
          null;
    in
    gate
    // {
      signedBy = if project == null then [ ] else (projectOf said project).signedBy;
      inputs = lib.mapAttrs (input: follows "${said}.inputs.${input}") gate.inputs;
    }
  ) cfg.gate;
  collects = (cfg.binaryCache.collectAuthority or null) != null;
  binaryCache = cfg.binaryCache.url or null;
in
{
  inherit
    deploy
    told
    asking
    prove
    gate
    collects
    ;
  # Whether the machine has any job, and whether it looks (`look.nix`).
  works = cfg.gate != { } || cfg.prove != { } || cfg.deploy != { } || collects;
  looks = cfg.prove != { } || asking != { };

  deployPrograms = lib.mapAttrs (
    name: deployment:
    import ./deploy.nix { inherit pkgs lib; } {
      inherit
        name
        deployment
        package
        routes
        ;
      inherit (cfg) binaryCache;
      # Asked for by a deployment of a path alone.
      repository = cfg.flake.path;
      log = deployLog name;
    }
  ) deploy;
  provePrograms = lib.mapAttrs (
    name: prove:
    import ./prove.nix { inherit pkgs lib; } {
      inherit
        name
        routes
        capacity
        observe
        binaryCache
        ;
      inherit (prove)
        url
        project
        target
        signedBy
        ;
      provable = package;
    }
  ) prove;
  gatePrograms = lib.mapAttrs (
    name: gate:
    import ./gate.nix { inherit pkgs lib; } {
      inherit
        name
        routes
        capacity
        observe
        binaryCache
        ;
      inherit (gate)
        path
        inputs
        target
        branch
        remote
        wait
        ;
      provable = package;
    }
  ) gate;
  gcProgram = import ./gc.nix { inherit pkgs lib; } {
    inherit routes capacity binaryCache;
    cacheAuthority = cfg.binaryCache.collectAuthority;
    provable = package;
  };

  # What a command typed by hand is told (crates/provable_cli/src/machine.rs). A repository
  # gated here follows each project it takes.
  says = binaryCache != null || routes != null || cfg.hint.tell != [ ] || cfg.gate != { };
  file = builtins.toJSON {
    schema = "provable.machine.v1";
    binary_cache = binaryCache;
    authorities = routes;
    hints = cfg.hint.tell;
    takers = lib.concatLists (
      lib.mapAttrsToList (
        _: gate:
        lib.mapAttrsToList (_: input: {
          of = input.url;
          repository = gate.path;
          signed_by = lib.filter (key: !lib.hasPrefix "mldsa65 " key) gate.signedBy;
        }) gate.inputs
      ) gate
    );
  };
}
