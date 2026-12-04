# What every deployment declares, whether of what a followed channel offers
# (`provable.follow.<name>.deploy`) or of the configuration's own content
# (`provable.deployments.<name>`).
{ lib }:
{
  command = lib.mkOption {
    type = lib.types.str;
    description = "An executable called with the path: exit 0 deployed everywhere, 75 not yet, 77 held until what it names is approved, anything else failed.";
  };
  timeout = lib.mkOption {
    type = lib.types.ints.positive;
    default = 3600;
    description = "Seconds the command may run before its processes are stopped (and the attempt failed).";
  };
  retryInterval = lib.mkOption {
    type = lib.types.ints.positive;
    default = 60;
    description = "Seconds between runs while the deployment is pending.";
  };
  verify = lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    description = "An executable called with the path once it is deployed, to prove it: exit 0 every place runs it, 75 it cannot tell now, anything else one does not. It has the same time limit as `command`.";
  };
  verifyInterval = lib.mkOption {
    type = lib.types.ints.positive;
    default = 3600;
    description = "Seconds between runs of `verify` once the path is deployed.";
  };
  approvedBy = lib.mkOption {
    type = lib.types.listOf lib.types.str;
    default = [ ];
    description = "The public keys that may approve what `command` holds (it exits 77 and names what it would do), each as `mldsa65 <base64>`. A held deployment is not acted on until one of them signed an approval of exactly that (`provable-deploy-<name> approve --id ID`), or a blessing of the scope the command judged it within, which someone then confirmed. With none, nothing can authorize a hold.";
  };
  approveAuthority = lib.mkOption {
    type = lib.types.nullOr lib.types.str;
    default = null;
    description = "The name of the authority whose key signs an approval or a blessing made on this machine, as the machine's routes file (`provable.routes`) has it: an `mldsa65` key the hardware holds, one of `approvedBy`. Without it, `approve` and `bless` are given `--authority`.";
  };
}
