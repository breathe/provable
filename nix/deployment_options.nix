# Deployments of the configuration's own content, as `provable.deployments`: the option the
# home-manager module (`follow.nix`) and the NixOS module (`nixos.nix`) both declare, and
# each one in the shape a followed channel's deployment has, which the modules read.
#
# A followed channel's deployment puts into place what another repository's gate admitted.
# One of these puts into place something the configuration itself holds (a folder of it,
# a package it builds), wanted by the configuration's own commit: no channel is underneath
# and no gate has judged it. What decides whether it acts is its command, which may hold
# until what it would do is approved (`approvedBy`).
{ lib }:
{
  option = lib.mkOption {
    default = { };
    description = "Deployments of this configuration's own content, by name: each runs `command` with `path` until it succeeds, after every switch that changes either.";
    type = lib.types.attrsOf (
      lib.types.submodule {
        options = {
          path = lib.mkOption {
            type = lib.types.str;
            description = "The store path to deploy: something of this configuration's flake, such as `\"\${./stacks/dns}\"` or a package it builds.";
          };
          commit = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = null;
            description = "The configuration's own commit, which wants the path. `null`: the commit whose switch records the want, as whatever switches is told it (`PROVABLE_DEPLOY_COMMIT`: by the deployment whose command switches to this configuration, or by the follower), and `unknown` for a switch made by hand. A configuration that names its own commit here (`self.rev`) is a different build at every commit, which a target that requires its build refuses.";
          };
          target = lib.mkOption {
            type = lib.types.str;
            default = "main";
            description = "What the deployment's records and approvals name as its target; the configuration's branch, by custom.";
          };
        }
        // import ./deploy_options.nix { inherit lib; };
      }
    );
  };
  # Each as `provable.follow.<name>` with a `deploy`: its repository is the configuration's
  # checkout, and it publishes nothing it proved, having no channel to publish under.
  shaped =
    flake: deployments:
    lib.mapAttrs (_: deployment: {
      inherit (deployment) target;
      repository = flake.path;
      own = true;
      deploy = {
        inherit (deployment)
          path
          command
          timeout
          retryInterval
          verify
          verifyInterval
          approvedBy
          approveAuthority
          service
          ;
        channel.commit = deployment.commit;
        qualifiedAuthority = null;
        qualifiedRemote = null;
      };
    }) deployments;
  # The commit a switch says wants a deployment's path, as a word of the shell: the one the
  # configuration names, or, with none, the one whatever switches was told.
  wantedBy =
    follow:
    if follow.deploy.channel.commit == null then
      ''"''${PROVABLE_DEPLOY_COMMIT:-unknown}"''
    else
      lib.escapeShellArg follow.deploy.channel.commit;
  # Nor both one a switch tells and one that asks a channel (`provable.deploy`).
  clashAsking =
    told: asking:
    let
      both = lib.attrNames (lib.filterAttrs (name: _: told ? ${name}) asking);
    in
    {
      assertion = both == [ ];
      message = "provable: ${lib.concatStringsSep ", " both} is declared both as provable.deploy and as another deployment (provable.deployments, or provable.follow with a deploy); a deployment has one name on a machine.";
    };
  # Why a name cannot be both.
  clash =
    follow: deployments:
    let
      both = lib.attrNames (
        lib.filterAttrs (name: followed: followed.deploy != null && deployments ? ${name}) follow
      );
    in
    {
      assertion = both == [ ];
      message = "provable: ${lib.concatStringsSep ", " both} is declared both as provable.deployments and as provable.follow with a deploy; a deployment has one name on a machine.";
    };
}
