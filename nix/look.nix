# The program a machine looks with, `provable-look`: it asks the channel of each deployment,
# and starts what proves for each gate elsewhere (`prove.nix`).
#
# The machine's service manager runs it on an interval, and at once when the machine is
# told to look (`provable.hint.listen`), one run at a time. So it does no long work itself:
# what it finds to do is a job of its own, and a repository that takes an hour to prove
# holds back neither another's request nor a deployment. The jobs share the machine by
# asking for their turns (`turn.nix`), where proving for a gate elsewhere goes first. A
# part that fails says so in its own records and does not hold the others back.
{ pkgs, lib }:
{
  # Each program of a deployment that asks a channel what it wants (`deploy_channel.nix`).
  deploys ? [ ],
  # The command, as a list, that starts each job that proves for a gate elsewhere and
  # returns at once. One that is already running is left to run.
  provers ? [ ],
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
  ${lib.optionalString (provers != [ ]) ''
    # What a gate elsewhere asked of this machine is proved, each repository in its own job.
    ${lib.concatMapStrings (start: ''
      ${lib.escapeShellArgs start} || true
    '') provers}
  ''}
''
