{
  description = "A flake with one check, which the collector's test has provable run observed";

  outputs =
    { self }:
    {
      provable.checks.x86_64-linux.step = {
        command = [ ./step.sh ];
        inputs = ./words;
      };
    };
}
