# The one follower of a machine: every followed channel in one run, and one switch.
#
# Each channel has its own program (`follower.nix`), which followed and switched by itself
# when each had its own agent: channels that moved together, or a configuration that moved
# under all of them, were then switched to once for each. Here each program follows its
# channel up to the switch (`--together`): it asks what the channel names, checks it, fetches
# what it offers, and moves and pushes the lock. Then the configuration is switched to once
# (`--switch`), if any of them came to a switch. A channel that will not follow says so in
# its own refusal file and does not hold the others back.
{ pkgs, lib }:
{
  # Each channel's name and its program, as the machine finds it.
  programs,
  # Each program that builds what a gate elsewhere asked for (`builder.nix`).
  builders ? [ ],
}:
pkgs.writeShellScriptBin "provable-follow" ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.flock
    ]
  }:$PATH"
  state="$HOME/.local/state/provable-follow"
  mkdir -p "$state"
  # One follower at a time on this machine; the programs run under this lock.
  exec 9>"$state/lock"
  flock 9
  together=$(mktemp -d)
  trap 'rm -rf "$together"' EXIT
  ${lib.concatMapStrings (program: ''
    ${lib.escapeShellArg program.program} --together "$together" || true
  '') programs}
  # What any of them came to a switch for is switched to now, once.
  if [[ -d "$together/next" ]]; then
    if ! ${lib.escapeShellArg (builtins.head programs).program} --switch "$together"; then
      for next in "$together"/next/*; do
        echo "the switch failed; see the follower's log" > "$state/$(basename "$next").refused"
      done
      exit 1
    fi
  fi
  # Then what is asked of this machine is built: after the followers and without their
  # lock, so that a long build holds no follower back. The machine's one follower is one
  # run at a time, so builds are too.
  exec 9>&-
  ${lib.concatMapStrings (builder: ''
    ${lib.escapeShellArg builder} || true
  '') builders}
''
