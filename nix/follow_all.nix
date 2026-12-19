# The one program of a machine that looks: at each channel a deployment asks, at what is
# asked of the machine to build, at each input a repository here takes, and at what is due.
#
# The machine's service manager runs it on an interval, and at once when the machine is told
# to look (`provable.hint.listen`), one run at a time, so each of these is one at a time too.
# A part that fails says so in its own records and does not hold the others back.
{ pkgs, lib }:
{
  # Each program that builds what a gate elsewhere asked for (`builder.nix`).
  builders ? [ ],
  # Each program that keeps a repository at the newest admitted commit of an input
  # (`taker.nix`).
  takers ? [ ],
  # Each program that runs a repository's checks that are due (`due.nix`).
  dues ? [ ],
  # Each program of a deployment that asks a channel what it wants (`deploy_channel.nix`).
  deploys ? [ ],
  # The provable command, when this program may be started by a hint: by a connection to
  # a socket the service manager owns and hands it (`provable.hint.listen`).
  hinted ? null,
}:
pkgs.writeShellScriptBin "provable-follow" ''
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
    # nothing of provable's runs: launchd hands it over as the standard input, systemd as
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
  # Each deployment that asks a channel what it wants does: one question of the channel,
  # and what it then wants is put into place by the deployment's own agent.
  ${lib.concatMapStrings (deploy: ''
    ${lib.escapeShellArg deploy} want || true
  '') deploys}
  # Then what is asked of this machine is built.
  ${lib.concatMapStrings (builder: ''
    ${lib.escapeShellArg builder} || true
  '') builders}
  # Then each repository that takes an input's newest admitted commit does: after the
  # builds, since it runs a repository's checks and its gate.
  ${lib.concatMapStrings (taker: ''
    ${lib.escapeShellArg taker} || true
  '') takers}
  # Then each repository's checks that run of themselves and are due (`provable prove --due`):
  # whether one is due is read from its records, so a run with nothing due runs nothing.
  ${lib.concatMapStrings (due: ''
    ${lib.escapeShellArg due} || true
  '') dues}
''
