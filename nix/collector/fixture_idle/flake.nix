{
  description = "A flake with one check that mostly waits, which the collector's test has provable run beside a known load";

  outputs =
    { self }:
    {
      provable.checks.x86_64-linux.idle = {
        command = [ ./step/idle.sh ];
        inputs = ./step;
      };
    };
}
