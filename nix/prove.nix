# The program that proves for a gate elsewhere: a machine of a system that gate is not
# makes the builds and runs the checks the target requires of its system, when asked, and
# shares them as itself.
#
# A gate that finds a required build of another system missing asks for it where its
# channel is published: `refs/provable/wanted/<target>`, a commit signed as the channel's
# are, whose parent is the commit to build (`provable admit --wait`). This program asks that
# ref what it names; when that is a request it has not answered, signed by a key this
# configuration names, it checks the commit out by itself (no checkout anyone pushed to)
# and runs `provable prove --builds` there, with this machine's routes, then the checks the target
# requires of this machine's system, whose passes it shares. Nothing reaches into this
# machine: it asks, as a deployment asks its channel, and what it builds is only what a signer of the
# channel asked for.
#
# The newest request is the only one: commits asked for and replaced before this machine
# looked are never built, since no gate waits for them, and whatever an abandoned build
# finished is in the store for the next. A request whose build failed is not tried again
# until another is made.
#
# Run each time the machine looks (`look.nix`).
{ pkgs, lib }:
{
  # Names the program (`provable-prove-<name>`) and its state.
  name,
  # The repository the requests are published in: where the target's channel is pushed.
  url,
  target ? "main",
  # SSH public keys, one of which must have signed a request for it to be built.
  signedBy,
  # The provable command that builds, and this machine's routes file and binary cache.
  provable,
  routes ? null,
  binaryCache ? null,
  # A checkout of the repository here, when it has checks that run of themselves for this
  # machine's system: they are run when due.
  path ? null,
  # How many jobs the machine runs at a time, and the seconds until this one is started again.
  capacity ? 2,
  interval ? 30,
}:
assert lib.assertMsg (
  lib.filter (key: !lib.hasPrefix "mldsa65 " key) signedBy != [ ]
) "provable.prove.${name}.signedBy names no SSH key: a request nobody signed is not built";
pkgs.writeShellScriptBin "provable-prove-${name}" ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.flock
      pkgs.gitMinimal
      # What is shared in an object store, and what a vault keeps, is asked for with curl.
      pkgs.curl
      pkgs.jq
      # Git checks a commit's SSH signature with ssh-keygen.
      pkgs.openssh
    ]
  }:$PATH:/nix/var/nix/profiles/default/bin"
  url=${lib.escapeShellArg url}
  ref=${lib.escapeShellArg "refs/provable/wanted/${target}"}
  state="$HOME/.local/state/provable-prove"
  mkdir -p "$state"
  say() { echo "$(date '+%F %T') provable-prove-${name}: $*"; }
  ${lib.optionalString (path != null) ''
    # The repository's checks that run of themselves for this machine's system, when they
    # are due: what this machine observes of itself, whoever gates the repository. It takes
    # its turn among the machine's jobs as nobody waits for it, holding the checkout.
    # 1: a check that was due did not pass, which its records say. 75: not its turn.
    if [[ "''${1:-}" != --in-turn ]]; then
      ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
      ${lib.optionalString (
        binaryCache != null
      ) "export PROVABLE_BINARY_CACHE=${lib.escapeShellArg binaryCache}"}
      status=0
      ${
        lib.escapeShellArgs [
          "${provable}/bin/provable"
          "machine"
          "turn"
          "prove-${name}-due"
          "--holds"
          path
          "--capacity"
          (toString capacity)
          "--interval"
          (toString interval)
          "--"
          "${provable}/bin/provable"
          "prove"
          "--due"
          "--brief"
          "--flake"
          path
        ]
      } || status=$?
      if ((status > 1 && status != 75)); then say "what is due could not be run (exit $status)"; fi
    fi
  ''}
  # Why a request was not built, for whoever waits on it; gone once one is.
  refuse() {
    say "$1"
    echo "$1" > "$state/${name}.refused"
    echo "$wanted" > "$state/${name}.failed"
    exit 0
  }

  wanted=$(git ls-remote "$url" "$ref" 2> /dev/null | cut -f1) || {
    say "$url could not be asked what it wants built"
    exit 0
  }
  if [[ -z "$wanted" ]]; then exit 0; fi
  # Answered already, one way or the other.
  if [[ "$(cat "$state/${name}.built" 2> /dev/null || true)" == "$wanted" ]]; then exit 0; fi
  if [[ "$(cat "$state/${name}.failed" 2> /dev/null || true)" == "$wanted" ]]; then exit 0; fi

  # There is something to build. It is built in the machine's one schedule, before what
  # nobody waits for: a gate elsewhere waits for this.
  ${import ./turn.nix { inherit lib; } {
    inherit provable capacity interval;
    job = "prove-${name}";
    asked = true;
  }}
  # One build of a repository at a time on this machine.
  exec 8> "$state/${name}.lock"
  flock --nonblock 8 || exit 0

  holding="$state/${name}.git"
  [[ -d "$holding" ]] || git init --quiet --bare "$holding"
  git -C "$holding" fetch --quiet "$url" "+$ref:$ref"
  if [[ "$(git -C "$holding" rev-parse "$ref")" != "$wanted" ]]; then
    say "$ref moved while it was being read; next time"
    exit 0
  fi
  # Only what a key this configuration names asked for is built, whoever can write the ref.
  signers=${
    pkgs.writeText "provable-prove-${name}-signers" (
      lib.concatMapStrings (key: "provable ${key}\n") (
        lib.filter (key: !lib.hasPrefix "mldsa65 " key) signedBy
      )
    )
  }
  if ! git -C "$holding" -c gpg.format=ssh -c gpg.ssh.allowedSignersFile="$signers" verify-commit "$wanted" 2> /dev/null; then
    refuse "$ref names $wanted, which is not signed by a key this configuration names (signedBy); not building"
  fi
  commit=$(git -C "$holding" rev-parse "$wanted^")
  if [[ "$(git -C "$holding" show "$wanted:wanted.json" | jq -r .commit)" != "$commit" ]]; then
    refuse "$ref names $wanted, whose record does not name its parent $commit; not building"
  fi

  # The commit, checked out by this program for this build and removed after it: one
  # checkout for each name, never one a person works in.
  checkout="$state/${name}.checkout"
  rm -rf "$checkout"
  git -C "$holding" worktree prune
  git -C "$holding" worktree add --quiet --detach --force "$checkout" "$commit"
  say "building $commit, which $ref asks for"
  ${lib.optionalString (routes != null) "export PROVABLE_AUTHORITIES=${lib.escapeShellArg routes}"}
  ${lib.optionalString (
    binaryCache != null
  ) "export PROVABLE_BINARY_CACHE=${lib.escapeShellArg binaryCache}"}
  # First, that this machine has taken the request: the gate that asked then knows a machine
  # is working on it, where a request nobody takes and one still being built both said
  # nothing. Not being able to say so is no reason not to build.
  ${lib.escapeShellArg "${provable}/bin/provable"} admit --only-judge --flake "$checkout" --state "$state/${name}.records" \
    --rev "$commit" --taking ${lib.escapeShellArg target} || say "it could not say that it took the request"
  status=0
  ${lib.escapeShellArg "${provable}/bin/provable"} prove --builds --flake "$checkout" --state "$state/${name}.records" || status=$?
  # The checks the target requires of this system, which no machine of another system can
  # run. Then the commit is judged here, publishing nothing: a gate shares the passes it
  # read from its own folder beside the builds, signed as this machine, whatever it
  # judges, and the gate that asked takes them from there. Not admitted here (1) is what
  # is expected while the asking machine's own passes are not shared yet.
  checked=0
  shared=0
  # The provable that checks and judges the commit. A repository may say it is checked by a
  # provable it builds itself (`provable.checkedBy`, a build entry's name): the one just
  # built, at this commit. That is so for provable's own repository, where the gate that
  # asked runs the commit's provable too: a key is computed by the provable that runs the
  # check, and two machines that computed it with different ones would never find each
  # other's passes. Any other repository is checked by the provable this machine has.
  judge=${lib.escapeShellArg "${provable}/bin/provable"}
  flakes=(--extra-experimental-features "nix-command flakes")
  if ((status == 0)); then
    own=$(nix "''${flakes[@]}" eval --raw "$checkout#provable.checkedBy" 2> /dev/null || true)
    if [[ -n "$own" ]]; then
      system=$(nix "''${flakes[@]}" eval --impure --raw --expr builtins.currentSystem)
      if built=$(nix "''${flakes[@]}" build --no-link --print-out-paths "$checkout#provable.builds.$system.$own"); then
        judge="$built/bin/provable"
        say "checked by the provable this commit builds ($own): $judge"
      else
        status=1
      fi
    fi
  fi
  if ((status == 0)); then
    "$judge" prove --flake "$checkout" --state "$state/${name}.records" --target ${lib.escapeShellArg target} || checked=$?
  fi
  # Judged whatever came before: the gate also answers the one that asked, which then
  # learns of a build or a check that failed here from this machine, and stops waiting.
  # The judge may be the provable a commit builds: a commit from before `admit` could be
  # told to only judge cannot be judged by this program.
  "$judge" admit --only-judge --flake "$checkout" --state "$state/${name}.records" --rev "$commit" --no-channel ${lib.escapeShellArg target} > "$state/${name}.judged" 2>&1 || shared=$?
  rm -rf "$checkout"
  git -C "$holding" worktree prune
  if ((status != 0)); then
    refuse "provable prove --builds of $commit ended with $status; its records are in $state/${name}.records. Not tried again until another commit is asked for"
  fi
  if ((checked != 0)); then
    refuse "provable prove of $commit, for what ${target} requires of this system, ended with $checked; its records are in $state/${name}.records. Not tried again until another commit is asked for"
  fi
  if ((shared > 1)); then
    refuse "the passes of $commit could not be judged and shared (provable admit --only-judge ended with $shared); what it said is in $state/${name}.judged. Not tried again until another commit is asked for"
  fi
  rm -f "$state/${name}.refused" "$state/${name}.failed"
  echo "$wanted" > "$state/${name}.built"
  say "built $commit"
''
