# The program a machine looks with, `provable-look`: it asks the channel of each deployment,
# and builds what a gate elsewhere asked this machine for.
#
# The machine's service manager runs it on an interval, and at once when the machine is
# told to look (`provable.hint.listen`), one run at a time. Its parts are what someone waits
# for. The machine's longer jobs (a take, a run of what is due) are started apart, each on
# its own interval, so this never waits for one of them; a build asks for its turn among
# them and goes first (`turn.nix`). A part that fails says so in its own records and does
# not hold the others back.
{ pkgs, lib }:
{
  # Each program of a deployment that asks a channel what it wants (`deploy_channel.nix`).
  deploys ? [ ],
  # Each program that builds what a gate elsewhere asked for (`builder.nix`).
  builders ? [ ],
  # The provable command, when this program may be started by a hint: by a connection to
  # a socket the service manager owns and hands it (`provable.hint.listen`).
  hinted ? null,
}:
pkgs.writeShellScriptBin "provable-look" ''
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
''
