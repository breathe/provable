# The lines by which a job's program asks for its turn before its work (`provable machine
# turn`): the machine runs so many jobs at a time (`provable.capacity`), and what another
# machine waits for goes before what nobody does. The program starts itself again inside
# its turn, so what it does there is the rest of its own text. Not its turn: that was said
# with why, and it asks again at its next interval (one that starts less often than each
# minute stays, and asks each minute).
{ lib }:
{
  # The provable command.
  provable,
  # The job's name among the machine's: `take-<name>`, `build-<name>`, `due-<name>`.
  job,
  # It does what another machine was told is taken.
  asked ? false,
  # What it holds alone while it runs: a checkout two jobs must not work in at once.
  holds ? [ ],
  capacity,
  # Seconds until the job is started again.
  interval,
}:
''
  if [[ "''${1:-}" != --in-turn ]]; then
    status=0
    ${
      lib.escapeShellArgs (
        [
          "${provable}/bin/provable"
          "machine"
          "turn"
          job
        ]
        ++ lib.optional asked "--asked"
        ++ lib.concatMap (held: [
          "--holds"
          held
        ]) holds
        ++ [
          "--capacity"
          (toString capacity)
          "--interval"
          (toString interval)
        ]
      )
    } -- "$0" --in-turn || status=$?

    if ((status != 0 && status != 75)); then
      echo "$(date '+%F %T') ${job}: could not take its turn (exit $status)"
    fi
    exit 0
  fi
''
