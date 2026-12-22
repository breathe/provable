# What a machine follows without saying whose it is: a warning for each deployment that asks
# a channel, each repository proven for and each input taken that names no `project`. A
# machine signs for every project with one pair of keys, so a signature alone does not say
# which project a channel or a request is of; the home-manager and NixOS modules both warn.
{ lib }:
cfg:
let
  unnamed = lib.filterAttrs (_: of: of.project == null);
  options =
    map (name: "provable.deploy.${name}") (lib.attrNames (unnamed cfg.deploy))
    ++ map (name: "provable.prove.${name}") (lib.attrNames (unnamed cfg.prove))
    ++ lib.concatLists (
      lib.mapAttrsToList (
        name: gate:
        map (input: "provable.gate.${name}.inputs.${input}") (lib.attrNames (unnamed gate.inputs))
      ) cfg.gate
    );
in
map (
  option:
  "${option}.project is not set: what it follows is believed whichever project it is of. Set it to the name that project's flake declares (provable.project)."
) options
