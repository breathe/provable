# A binary cache this machine collects, as `provable.gc`: the option the home-manager
# module (`home_manager.nix`) and the NixOS module (`nixos.nix`) both declare.
{ lib }:
{
  binaryCache = lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    description = "A binary cache this machine collects (docs/design.md, What the binary cache keeps): a job of its own (`provable-gc`) runs `provable machine gc --binary-cache` on its interval, which collects this machine's store and, once a day, deletes from the cache what no gate's holds file holds and has been there longer than the grace. It deletes nothing until holds files have been seen there for as long as one lapses, and says meanwhile what it would delete. One machine collects a cache. `null`: none.";
  };
  cacheAuthority = lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    description = "The authority the cache is collected as, by the name this machine's routes file has it under (`provable.routes`): one the cache lets delete. `null`: no credentials (a folder).";
  };
  interval = lib.mkOption {
    type = lib.types.ints.positive;
    default = 3600;
    description = "Seconds between runs of the collection's job.";
  };
}
