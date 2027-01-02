# The seconds after which a machine's service manager starts each of its jobs again. Starting
# one that finds nothing new costs one look at the refs it follows.
{
  # Asks each deployment's channel, and what gates elsewhere want proven here.
  look = 30;
  # A turn of a repository's gate: how soon a channel or a branch that moved is seen, and how
  # much later than its `every` a check that runs of itself may run.
  gate = 60;
  # Collects the store and the binary cache, when that is due.
  gc = 3600;
}
