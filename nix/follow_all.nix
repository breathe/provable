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
  # Each program that keeps a repository at the newest admitted commit of an input
  # (`taker.nix`).
  takers ? [ ],
  # Each program that runs a repository's checks that are due (`due.nix`).
  dues ? [ ],
  # Each program of a deployment that asks a channel what it wants (`deploy_channel.nix`).
  deploys ? [ ],
  # The provable command, when this follower may be started by a hint: by a connection to
  # a socket the service manager owns and hands it (`provable.hint.listen`).
  hinted ? null,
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
  ${lib.optionalString (hinted != null) ''
    # Told to look: the hints that are waiting are taken before anything is looked at, so
    # this run answers them all, and one that comes from here on starts the follower once
    # more when this run ends. The socket is the service manager's, which listens while
    # nothing of provable's runs: launchd hands it over as the standard input, systemd as
    # the first descriptor after the standard ones. Started any other way (the interval, a
    # watched folder, by hand) there is none, or none is waiting.
    if [[ -n "''${LISTEN_FDS:-}" ]]; then
      ${lib.escapeShellArg "${hinted}/bin/provable"} machine hint drain <&3 || true
      exec 3<&-
    else
      ${lib.escapeShellArg "${hinted}/bin/provable"} machine hint drain || true
    fi
    exec < /dev/null
  ''}
  # One follower at a time on this machine; the programs run under this lock.
  exec 9>"$state/lock"
  flock 9
  together=$(mktemp -d)
  trap 'rm -rf "$together"' EXIT
  ${lib.concatMapStrings (program: ''
    ${lib.escapeShellArg program.program} --together "$together" || true
  '') programs}
  # With no channel followed there is nothing to switch to.
  ${lib.optionalString (programs != [ ]) ''
    # What any of them came to a switch for is switched to now, once.
    if [[ -d "$together/next" ]]; then
      if ! ${lib.escapeShellArg (builtins.head programs).program} --switch "$together"; then
        for next in "$together"/next/*; do
          echo "the switch failed; see the follower's log" > "$state/$(basename "$next").refused"
        done
        exit 1
      fi
    fi
  ''}
  # The rest runs after the followers and without their lock, so that nothing long holds a
  # follower back. The machine's one follower is one run at a time, so each of these is too.
  exec 9>&-
  # Each deployment that asks a channel what it wants does: one question of the channel,
  # and what it then wants is put into place by the deployment's own agent.
  ${lib.concatMapStrings (deploy: ''
    ${lib.escapeShellArg deploy} want || true
  '') deploys}
  # Then what is asked of this machine is built.
  ${lib.concatMapStrings (builder: ''
    ${lib.escapeShellArg builder} || true
  '') builders}
  # Then each repository that takes an input's newest admitted commit does: last, since
  # it runs a repository's checks and its gate.
  ${lib.concatMapStrings (taker: ''
    ${lib.escapeShellArg taker} || true
  '') takers}
  # Then each repository's checks that run of themselves and are due (`provable prove --due`):
  # whether one is due is read from its records, so a run with nothing due runs nothing.
  ${lib.concatMapStrings (due: ''
    ${lib.escapeShellArg due} || true
  '') dues}
''
