# What a check may declare, and the check that it does: `said: attrs: attrs`, or an error that
# begins with `said`. provable applies it to every check it reads from a flake
# (crates/provable_cli/src/nix.rs), so a misspelt attribute is an error whoever wrote the
# check, and `provable.lib.check` (lib.nix) applies it where a check is declared. It uses
# nothing but Nix's own functions, since a flake provable reads may have no nixpkgs.
said: attrs:
let
  # Every attribute a check may have: see docs/reference.md, Flake attributes.
  known = [
    "command"
    "inputs"
    "shell"
    "env"
    "cache"
    "cacheSlot"
    "outputs"
    "consumes"
    "each"
    "members"
    "copies"
    "needs"
    "always"
    "generates"
    "host"
    "network"
    "gpu"
    "exclusive"
    "borrows"
    "timeout"
    "on"
    "quiet"
    "detached"
    "silent"
    "notNow"
    "summary"
    "testFiles"
    "selectTests"
  ];
  list = builtins.concatStringsSep ", ";
  without = names: builtins.filter (name: !builtins.elem name names);
  unknown = without known (builtins.attrNames attrs);
  missing = without (builtins.attrNames attrs) [
    "command"
    "inputs"
  ];
  members = builtins.attrValues (attrs.members or { });
  # Each rule in turn: what breaks it, and what is then said. The first broken one is the error.
  rules = [
    {
      broken = unknown != [ ];
      says = "unknown attribute ${list unknown}; a check has ${list known}";
    }
    {
      broken = missing != [ ];
      says = "a check needs ${list missing}";
    }
    # A check runs in a copy of its inputs, so they are a folder: a file given here would fail
    # only when the check starts. Only a path is looked at; a derivation is not built for it.
    {
      broken = builtins.isPath attrs.inputs && builtins.readFileType attrs.inputs != "directory";
      says = "`inputs` is a folder the check runs in a copy of, not a file";
    }
    # A detached check runs on the machine as launchd starts it, so it is a host check.
    {
      broken = attrs.detached or false && !(attrs.host or false);
      says = "a `detached` check is a host check: give it `host = true`";
    }
    # A detached check's output is written by the service manager, so provable cannot tell
    # its standard error from its standard output.
    {
      broken = attrs.silent or false && attrs.detached or false;
      says = "a `detached` check cannot be `silent`: its output is written by the machine's service manager";
    }
    {
      broken = attrs ? exclusive && attrs.exclusive != true && !builtins.isList attrs.exclusive;
      says = "`exclusive` is true, for the whole machine, or a list of lock names";
    }
    {
      broken =
        attrs ? on
        && attrs.on != { named = true; }
        && !(
          builtins.attrNames attrs.on == [ "every" ] && builtins.isInt attrs.on.every && attrs.on.every > 0
        );
      says = "`on` is { every = SECONDS; }, a whole number above 0, or { named = true; }";
    }
    # The exit code by which the command says it could not observe now: not 0, which is a
    # pass, and one a process can exit with.
    {
      broken = attrs ? notNow && !(builtins.isInt attrs.notNow && attrs.notNow > 0 && attrs.notNow < 256);
      says = "`notNow` is an exit code from 1 to 255";
    }
    # Which of the repository's files are tests: patterns relative to its root, as Git
    # matches them (`tests/**`, `**/test_*.py`).
    {
      broken =
        attrs ? testFiles
        && !(builtins.isList attrs.testFiles && builtins.all builtins.isString attrs.testFiles);
      says = "`testFiles` is a list of patterns, such as [ \"tests/**\" ]";
    }
    # A member of a family has variables of its own and nothing else.
    {
      broken = !builtins.all (member: without [ "env" ] (builtins.attrNames member) == [ ]) members;
      says = "`members` is { <item>.env = { VARIABLE = VALUE; }; }; a member declares nothing else";
    }
  ];
in
assert builtins.all (rule: !rule.broken || throw "${said}: ${rule.says}") rules;
attrs
