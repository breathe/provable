# The repositories a machine proves for when asked, as `provable.prove`
# (`machine_options.nix`).
{ lib }:
lib.mkOption {
  default = { };
  example = {
    app = { };
  };
  description = "Repositories whose gates this machine builds and checks for: each asks, where its target's channel is published, for a commit's builds and passes (`provable admit --wait`), and this machine makes the builds for its system, pushes them to the binary cache, runs the checks the target requires of its system and shares their passes. A request is answered only when the project's keys signed it, and one of them must be an SSH key.";
  type = lib.types.attrsOf (
    lib.types.submodule (
      { name, ... }:
      {
        options = {
          project = lib.mkOption {
            type = lib.types.str;
            default = name;
            defaultText = lib.literalMD "the entry's own name";
            description = "The project it proves for, one of `provable.projects`.";
          };
          target = lib.mkOption {
            type = lib.types.str;
            default = "main";
            description = "The target whose requests are answered: `refs/provable/requests/<target>/`.";
          };
        };
      }
    )
  );
}
