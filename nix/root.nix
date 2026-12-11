# A NixOS module: root on this machine, approved by its owner's presence (docs/design.md,
# Root on a machine). A service of the system's holds root and runs one command for each
# request that a key pinned here signed for: an approval of that request, whose prompt on
# the owner's machine names the command, or a grant of one of the scopes declared here, for
# at most `grantLimit` seconds. Asking is open to the members of `users`, through the
# service's socket; asking authorizes nothing.
#
#   imports = [ provable.nixosModules.root ];
#   provable.root = {
#     enable = true;
#     approvedBy = [ "mldsa65 AAAA…" ];   # provable authority make-key --algorithm mldsa65 --presence
#     users = [ "me" ];
#     scopes.services = [ "/run/current-system/sw/bin/systemctl restart *" ];
#   };
#
# Then `provable root ask -- COMMAND` here, and `provable root approve HOST ID`, `grant`,
# `revoke` or `pending HOST` from the owner's machine. Each request, what authorized it and
# how its command ended are records under /var/lib/provable-root. What is declared is in
# /etc/provable/root.json, which the service reads when it starts.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.provable.root;
in
{
  options.provable.root = {
    enable = lib.mkEnableOption "root on this machine through provable's root service, approved by its owner";
    package = lib.mkOption {
      type = lib.types.package;
      description = "The provable that serves.";
    };
    machine = lib.mkOption {
      type = lib.types.str;
      default = config.networking.hostName;
      description = "This machine's name, as a request for it names it.";
    };
    approvedBy = lib.mkOption {
      type = lib.types.listOf (lib.types.strMatching "mldsa65 [A-Za-z0-9+/=]+");
      description = "The public keys (`mldsa65 <base64>`) whose signatures authorize root here: keys made to ask for their holder's presence.";
    };
    scopes = lib.mkOption {
      type = lib.types.attrsOf (lib.types.listOf lib.types.str);
      default = { };
      description = "What a grant may cover, by name: command patterns, word by word, `*` any one word and a last `**` any number. Name no shell and no tool that runs what it is given.";
    };
    grantLimit = lib.mkOption {
      type = lib.types.ints.between 1 86400;
      default = 86400;
      description = "The longest a grant lasts here, in seconds.";
    };
    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Who may ask: members of the group that may reach the service's socket.";
    };
  };

  config = lib.mkIf cfg.enable {
    # What is declared, where anyone here may read it: the keys and scopes are no secret.
    environment.etc."provable/root.json".text = builtins.toJSON {
      inherit (cfg) machine approvedBy scopes;
      grantLimit = cfg.grantLimit;
    };
    users.groups.provable-root.members = cfg.users;
    systemd.services.provable-root = {
      description = "provable's root service: runs what its owner approved";
      wantedBy = [ "multi-user.target" ];
      # A command's own programs, as root finds them.
      path = [
        "/run/wrappers"
        "/run/current-system/sw"
      ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/provable root serve --config /etc/provable/root.json --state /var/lib/provable-root --socket /run/provable/root.sock";
        StateDirectory = "provable-root";
        StateDirectoryMode = "0700";
        RuntimeDirectory = "provable";
        RuntimeDirectoryMode = "0755";
        # The socket, once it is there, to the group that may ask.
        ExecStartPost = "${pkgs.bash}/bin/bash -c 'for _ in $(seq 50); do [ -S /run/provable/root.sock ] && break; sleep 0.1; done; ${pkgs.coreutils}/bin/chgrp provable-root /run/provable/root.sock && ${pkgs.coreutils}/bin/chmod 0660 /run/provable/root.sock'";
        Restart = "always";
      };
    };
  };
}
