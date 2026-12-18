{
  description = "provable prove on the smallest flake: one check that reads its inputs";

  outputs =
    { self }:
    let
      check = {
        # The program and the inputs are copied to the store, so the key covers their bytes.
        command = [ ./no_trailing_spaces.sh ];
        inputs = ./words;
      };
    in
    {
      provable.checks = {
        aarch64-darwin.no_trailing_spaces = check;
        x86_64-linux.no_trailing_spaces = check;
        aarch64-linux.no_trailing_spaces = check;
      };
    };
}
