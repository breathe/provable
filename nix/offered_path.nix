# How a configuration says the path a deployment wants, to `provable deploy want`.
#
# A path the channel offers as a build is a store path that a binary cache holds, and the
# channel's record says which. Written into a configuration as it is, with what Nix knows
# of it, it must be in the store of whatever machine evaluates the configuration, or in a
# store that machine fetches from: a machine of another system, or one that does not know
# the cache, cannot evaluate it at all. So such a path is said as text, with the cache it
# is fetched from, and the deployment fetches and holds it where it is deployed
# (`provable deploy run`). Any other path (a check's outputs, which any machine can name
# without having; something of the configuration's own) is said as it is, and the
# configuration brings it.
{ lib }:
# `binaryCache` is the cache this machine says it fetches a followed channel's builds from
# (`provable.follow.<name>.binaryCache`); without one, the address the channel's record
# gives, which a record names only when its flake declares one for those who follow.
system: binaryCache: deploy:
let
  text = builtins.unsafeDiscardStringContext deploy.path;
  offers = lib.attrValues ((deploy.channel.systems.${system} or { }).offers or { });
  # The build this path is, or is inside.
  built = lib.findFirst (
    offer: (offer.of or "") == "build" && (text == offer.path || lib.hasPrefix "${offer.path}/" text)
  ) null offers;
in
if built == null then
  {
    inherit (deploy) path;
    from = [ ];
  }
else
  let
    from = if binaryCache != null then binaryCache else built.binary_cache or null;
  in
  assert lib.assertMsg (from != null)
    "provable: the deployment's path ${text} is a build the channel offers (${built.build}), and neither this machine's configuration (the follow's binaryCache) nor the channel's record says which binary cache to fetch it from";
  {
    path = text;
    from = [
      "--from"
      from
    ];
  }
