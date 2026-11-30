# The program that deploys what a followed channel offers: it runs the consumer's command
# with the store path the configuration last switched to, until the command says every target
# has it.
#
# A switch writes the path to `wanted` and marks the deployment pending (follow.nix). Exit 0
# from the command means deployed: the path is recorded in `deployed` and the mark removed.
# Any other exit means not yet (a target out of reach, an application that must not be
# interrupted now): the mark stays. The command must be safe to run again.
#
#   provable-deploy-<name>              converge now; exit 0 deployed, 1 still pending
#   provable-deploy-<name> --force      run the command even if `wanted` is recorded as deployed
#   provable-deploy-<name> status       one JSON line; exit 0 deployed, 1 not
#   provable-deploy-<name> wait [SECS]  until `wanted` is deployed; exit 1 on timeout
#   provable-deploy-<name> --agent      what the launchd agent runs: converge, always exit 0
#                                       (launchd runs it again while the mark exists)
#
# Every converging run, by hand or by the agent, appends to the agent's log.
#
# A function, so that `follow.nix` (the home-manager module) and provable's tests build the
# same program.
{ pkgs, lib }:
{
  # Names the program (`provable-deploy-<name>`), its state folder and its log.
  name,
  # The consumer's command: called with the wanted store path as its one argument.
  command,
}:
pkgs.writeShellScriptBin "provable-deploy-${name}" ''
  set -uo pipefail
  export PATH="${
    lib.makeBinPath [
      pkgs.coreutils
      pkgs.flock
      pkgs.jq
    ]
  }:$PATH"
  state="$HOME/.local/state/provable-deploy/${name}"
  log="$HOME/Library/Logs/provable-deploy-${name}.log"
  mkdir -p "$state"
  read_file() { cat "$state/$1" 2>/dev/null || true; }
  deployed() {
    local wanted
    wanted=$(read_file wanted)
    [[ -z "$wanted" || ( ! -e "$state/pending" && "$(read_file deployed)" == "$wanted" ) ]]
  }

  mode=converge force=0 agent=0
  case "''${1:-}" in
    status) mode=status ;;
    wait) mode=wait ;;
    --force) force=1 ;;
    --agent) agent=1 ;;
    "") ;;
    *) echo "usage: provable-deploy-${name} [--force | status | wait [SECONDS]]" >&2; exit 2 ;;
  esac

  if [[ $mode == status ]]; then
    last=$(read_file last)
    jq -cn --arg name ${lib.escapeShellArg name} --arg wanted "$(read_file wanted)" \
      --arg deployed "$(read_file deployed)" --argjson pending "$([[ -e "$state/pending" ]] && echo true || echo false)" \
      --arg last_attempt "''${last%% *}" --arg last_exit "''${last##* }" \
      '{name: $name, wanted: $wanted, deployed: $deployed, pending: $pending,
        done: ($wanted == "" or ($wanted == $deployed and ($pending | not))),
        last_attempt: $last_attempt, last_exit: (if $last_exit == "" then null else ($last_exit | tonumber) end)}'
    deployed
    exit $?
  fi

  if [[ $mode == wait ]]; then
    limit=''${2:-0}
    began=$(date +%s)
    until deployed; do
      if (( limit > 0 && $(date +%s) - began >= limit )); then
        echo "provable-deploy-${name}: not deployed after ''${limit}s" >&2
        exit 1
      fi
      sleep 2
    done
    exit 0
  fi

  # Converge. By hand, show what happens and keep it in the agent's log too.
  if [[ $agent == 0 ]]; then
    mkdir -p "$(dirname "$log")"
    exec > >(tee -a "$log") 2>&1
  fi
  # One run of this deployment at a time; other deployments and followers go on.
  exec 9>"$state/lock"
  flock 9
  say() { echo "$(date '+%F %T') provable-deploy-${name}: $*"; }

  wanted=$(read_file wanted)
  if [[ -z "$wanted" ]]; then
    rm -f "$state/pending"
    say "nothing wanted yet"
    exit 0
  fi
  if [[ $force == 0 ]] && deployed; then
    [[ $agent == 1 ]] || say "already deployed: $wanted"
    exit 0
  fi

  say "deploying $wanted"
  ${lib.escapeShellArg command} "$wanted" 9>&-
  status=$?
  echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $status" > "$state/last"
  if [[ $status -eq 0 ]]; then
    echo "$wanted" > "$state/deployed"
    rm -f "$state/pending"
    say "deployed"
    exit 0
  fi
  touch "$state/pending"
  say "not yet (exit $status); the agent tries again later"
  [[ $agent == 1 ]] && exit 0
  exit 1
''
