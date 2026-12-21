{
  description = "Reuse across rewritten commits and unchanged outputs";

  outputs =
    { self }:
    let
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forSystems = value: builtins.listToAttrs (map (name: { inherit name value; }) systems);
    in
    {
      provable.checks = forSystems {
        render = {
          inputs = ./src;
          command = [ ./render.sh ];
          outputs = "OUT";
        };
        verify = {
          inputs = ./checks;
          command = [ ./checks/verify.sh ];
          each.ITEM = "render";
          members.a.env.EXPECTED = ./expected/a;
          members.b.env.EXPECTED = ./expected/b;
        };
      };
      # Each target asks only the machine that runs the example.
      provable.targets = builtins.listToAttrs (
        map (system: {
          name = system;
          value.checks.${system} = [
            "render"
            "verify"
          ];
        }) systems
      );
    };
}
