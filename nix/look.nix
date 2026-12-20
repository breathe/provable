# A program of a machine that runs each of its parts in turn, of which a machine has two.
#
# `provable-look` answers what someone waits for: it asks the channel of each deployment, and
# builds what a gate elsewhere asked this machine for. `provable-upkeep` does the machine's
# own longer work: it takes each input a repository here takes, which runs that repository's
# gate, and runs what is due.
#
# They are two so that neither waits for the other: a gate elsewhere that asks for a build
# waits minutes at most for it, and a take runs a repository's checks for as long as they
# take. The machine's service manager runs each on an interval, one run of each at a time,
# so the parts of one are one at a time too; the look is also started at once when the
# machine is told to look (`provable.hint.listen`). A part that fails says so in its own
# records and does not hold the others back.
{ pkgs, lib }:
{
  # `provable-look` or `provable-upkeep`.
  name,
  # Each program of a deployment that asks a channel what it wants (`deploy_channel.nix`).
  deploys ? [ ],
  # Each program that builds what a gate elsewhere asked for (`builder.nix`).
  builders ? [ ],
  # Each program that keeps a repository at the newest admitted commit of an input
  # (`taker.nix`).
  takers ? [ ],
  # Each program that runs a repository's checks that are due (`due.nix`).
  dues ? [ ],
  # The provable command, when this program may be started by a hint: by a connection to
  # a socket the service manager owns and hands it (`provable.hint.listen`).
  hinted ? null,
}:
pkgs.writeShellScriptBin name ''
  set -euo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
    ]
  }:$PATH"
  ${lib.optionalString (hinted != null) ''
    # Told to look: the hints that are waiting are taken before anything is looked at, so
    # this run answers them all, and one that comes from here on starts the program once
    # more when this run ends. The socket is the service manager's, which listens while
    # this program does not run: launchd hands it over as the standard input, systemd as
    # the first descriptor after the standard ones. Started any other way (the interval,
    # by hand) there is none, or none is waiting.
    if [[ -n "''${LISTEN_FDS:-}" ]]; then
      ${lib.escapeShellArg "${hinted}/bin/provable"} machine hint drain <&3 || true
      exec 3<&-
    else
      ${lib.escapeShellArg "${hinted}/bin/provable"} machine hint drain || true
    fi
    exec < /dev/null
  ''}
  ${lib.optionalString (deploys != [ ]) ''
    # Each deployment that asks a channel what it wants does: one question of the channel,
    # and what it then wants is put into place by the deployment's own agent.
    ${lib.concatMapStrings (deploy: ''
      ${lib.escapeShellArg deploy} want || true
    '') deploys}
  ''}
  ${lib.optionalString (builders != [ ]) ''
    # What is asked of this machine is built.
    ${lib.concatMapStrings (builder: ''
      ${lib.escapeShellArg builder} || true
    '') builders}
  ''}
  ${lib.optionalString (takers != [ ]) ''
    # Each repository that takes an input's newest admitted commit does: it runs the
    # repository's checks and its gate.
    ${lib.concatMapStrings (taker: ''
      ${lib.escapeShellArg taker} || true
    '') takers}
  ''}
  ${lib.optionalString (dues != [ ]) ''
    # Each repository's checks that run of themselves and are due (`provable prove --due`):
    # whether one is due is read from its records, so a run with nothing due runs nothing.
    ${lib.concatMapStrings (due: ''
      ${lib.escapeShellArg due} || true
    '') dues}
  ''}
''
