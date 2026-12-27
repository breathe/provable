#!/bin/sh
# shellcheck shell=bash
# A step that uses a processor for a moment, waits for six seconds, and uses it again. It
# waits in the shell itself, for a line that never comes, since a check is shown no program
# that sleeps.
set -u

busy() {
  local count=0
  while [ "$count" -lt 200000 ]; do count=$((count + 1)); done
}

busy
coproc quiet { read -r _; }
read -r -t 6 _ <&"${quiet[0]}"
eval "exec ${quiet[1]}>&-"
wait
busy
