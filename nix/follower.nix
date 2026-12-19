# The program that follows one provable channel for a home-manager configuration: when the
# channel names a commit this machine has not switched to, it moves the consumer flake's
# input to it, commits the lock file, and activates the committed configuration.
#
# A function, so that `follow.nix` (the home-manager module) and provable's tests build the
# same program.
{ pkgs, lib }:
{
  # Names the program (`provable-follow-<name>`) and its state file.
  name,
  # The consumer: the checkout of the flake that holds the home configuration, the branch
  # it must be on to be moved, and the configuration under `homeConfigurations`.
  flake,
  branch ? "main",
  homeConfiguration ? null,
  # What of the flake's committed configuration is built, and the command that switches to
  # it, called with the built path. By default the home configuration's activation package
  # and its own `activate`; a NixOS machine builds its system and hands it to the one
  # program it may run as root.
  build ? "homeConfigurations.\"${homeConfiguration}\".activationPackage",
  activate ? null,
  # A command run after a switch, when it is there to run: what the new configuration wants
  # done as this user.
  afterwards ? null,
  # Where the program's output goes, for the message a failure leaves.
  log ? "~/Library/Logs/provable-follow-${name}.log",
  # The publisher: the repository on this machine whose gate publishes the channel, and the
  # target. Without a repository, the channel's commit is asked of wherever the consumer's
  # input fetches it from.
  repository ? null,
  target ? "main",
  # The consumer flake's input that names the channel.
  input ? name,
  # SSH public keys, one of which must have signed the channel's commit for it to be
  # followed; none: any commit the ref names is.
  signedBy ? [ ],
  # A deployment's name: follow what that deployment qualified, not all the gate admitted.
  qualifiedBy ? null,
  # The read authority of the binary cache offered builds are fetched from, by name, as the
  # machine's routes file has it, with the provable command that has it for the one copy;
  # none: the cache is asked with no credentials.
  cacheAuthority ? null,
  # The binary cache offered builds are fetched from, as this machine reaches it. None: the
  # address the channel's record gives, which is the publisher's own and may be one this
  # machine cannot reach.
  binaryCache ? null,
  routes ? null,
  provable ? null,
  # The Git remote, by name or URL, that the flake's branch is brought up to before a move
  # and that lock moves are pushed to: one configuration that several machines follow into.
  remote ? null,
}:
let
  # A key in signedBy is an SSH key, which must have signed the channel's commit, or a
  # co-signing key (`mldsa65 …`), which must have co-signed the channel: with both kinds
  # named, both signatures are required.
  cosigning = key: lib.hasPrefix "mldsa65 " key;
  sshKeys = lib.filter (key: !cosigning key) signedBy;
  cosigners = lib.filter cosigning signedBy;
in
pkgs.writeShellScriptBin "provable-follow-${name}" ''
    set -euo pipefail
    # Its own tools first; `nix` from the caller's PATH or the machine's default profile.
    export PATH="${
      lib.makeBinPath [
        pkgs.coreutils
        pkgs.flock
        pkgs.gitMinimal
        # What a vault keeps (a cache's credentials) is asked for with curl.
        pkgs.curl
        pkgs.jq
        # Git checks a commit's SSH signature with ssh-keygen.
        pkgs.openssh
        # A co-signature is ML-DSA, which OpenSSL checks from 3.5.
        pkgs.openssl
      ]
    }:$PATH:/nix/var/nix/profiles/default/bin"
    flake=${lib.escapeShellArg flake}
    branch=${lib.escapeShellArg branch}
    attribute=${lib.escapeShellArg build}
    repository=${lib.escapeShellArg (if repository == null then "" else repository)}
    input=${lib.escapeShellArg input}
    ref=${
      lib.escapeShellArg (
        if qualifiedBy == null then
          "refs/provable/channel/${target}"
        else
          "refs/provable/qualified/${target}/${qualifiedBy}"
      )
    }
    state="$HOME/.local/state/provable-follow"
    mkdir -p "$state"
    # Run alone, it follows its channel and switches. Run by the machine's one follower
    # (`follow_all.nix`) with every other channel's program, it is told a folder they share
    # for the run: `--together DIR` follows up to the switch and leaves there what it would
    # switch for, and `--switch DIR`, once for them all, switches.
    together=""
    switch_only=""
    case "''${1:-}" in
      --together) together=$2 ;;
      --switch)
        together=$2
        switch_only=yes
        ;;
    esac
    # One follower at a time on this machine: two channels that move together take turns, so
    # neither reads a lock file the other is moving nor switches under the other's switch.
    # The machine's one follower holds the lock for the programs it runs.
    if [[ -z "$together" ]]; then
      exec 9>"$state/lock"
      flock 9
    fi
    say() { echo "$(date '+%F %T') provable-follow-${name}: $*"; }
    # The admitted commit of the source that a commit of the channel names, in words for
    # the log: a reader has the source's commits, and the channel's own tell it nothing.
    admitted() {
      local commit
      commit=$(git -C "$holding" show "$1:channel.json" 2> /dev/null | jq -r '.commit // empty' 2> /dev/null || true)
      if [[ -n "$commit" ]]; then echo " (the admitted commit $commit)"; fi
    }
    # A switch an earlier follower began may still be finishing without it (see
    # `switch_to_head`): this one waits for that, and then sees what it recorded.
    (flock 7) 7> "$state/switching"
    # Why it would not follow, or failed to, for `provable deploy wait`; gone once it follows.
    refuse() {
      say "$1"
      echo "$1" > "$state/${name}.refused"
      exit 0
    }
    trap 'status=$?; if (( status != 0 )); then
      echo "following failed (exit $status); see ${log}" >"$state/${name}.refused"
    fi' EXIT
    nix() { command nix --extra-experimental-features "nix-command flakes" "$@"; }
    # No credentials but the ones this configuration names: what the caller's environment
    # or home folder holds for an object store reaches nothing started here.
    unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_PROFILE AWS_DEFAULT_PROFILE \
      AWS_ROLE_ARN AWS_WEB_IDENTITY_TOKEN_FILE AWS_CONTAINER_CREDENTIALS_RELATIVE_URI \
      AWS_CONTAINER_CREDENTIALS_FULL_URI
    export AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null AWS_EC2_METADATA_DISABLED=true

    # Activate the built configuration $1 of the commit $2 and record it, with each channel
    # followed up to it ($3 on: `<name>=<the channel's commit>`).
    finish() {
      local generation=$1 commit=$2 followed
      shift 2
      # The switch is told the commit it switches to: a configuration's own deployments
      # are wanted by it, and the configuration does not hold its own commit.
      export PROVABLE_DEPLOY_COMMIT=$commit
      # Without the locks' descriptors: whatever the activation leaves running must not hold them.
      ${
        if activate == null then
          ''"$generation/activate"''
        else
          "${lib.escapeShellArgs activate} \"$generation\""
      } 9>&- 8>&-
      ${lib.optionalString (afterwards != null) ''
        if [[ -x ${lib.escapeShellArg afterwards} ]]; then ${lib.escapeShellArg afterwards} 9>&- 8>&-; fi
      ''}
      echo "$commit" > "$state/switched.configuration"
      for followed in "$@"; do
        echo "''${followed#*=}" > "$state/''${followed%%=*}"
      done
      say "done"
    }

    # Switch to the committed configuration, never the working tree, and say so for every
    # channel that was followed up to it ($1 on, as for `finish`; with the machine's one
    # follower, what each channel's program left in the folder they share).
    #
    # The switch may change the very agent that runs this follower (a channel added, an
    # interval changed), and what loads agents then stops this one to start it again: every
    # process in the agent's process group is stopped with it, the activation among them
    # before it has started the agent again, and the machine is left with no follower and
    # nothing to say so. So the activation runs in a process group of its own, where
    # stopping the agent does not reach it, and records the switch itself. A follower
    # stopped under it loses nothing: the agent started again finds the switch being
    # finished, waits for it (the `switching` lock, below), and has nothing left to do.
    switch_to_head() {
      local commit generation next status
      local -a followed=("$@")
      commit=$(git rev-parse HEAD)
      say "switching to $commit"
      generation=$(nix build --no-link --print-out-paths "git+file://$flake?rev=$commit#$attribute")
      if [[ -n "$together" ]]; then
        for next in "$together"/next/*; do
          if [[ -e "$next" ]]; then followed+=("$(basename "$next")=$(cat "$next")"); fi
        done
      fi
      exec 8> "$state/switching"
      flock 8
      # Job control gives a background command a process group of its own.
      set -m
      (finish "$generation" "$commit" "''${followed[@]}") 9>&- &
      set +m
      status=0
      wait $! || status=$?
      exec 8>&-
      return "$status"
    }

    # The channel's commit now; nothing to do without one, or when it is the one last
    # switched to.
    cd "$flake"
    # With a remote, the branch is first brought up to it, forward only: another machine
    # that follows into the same configuration may have moved it. Nothing a person
    # committed here is rewritten, and no file is touched that the remote's commits do not
    # change.
    remote=${lib.escapeShellArg (if remote == null then "" else remote)}
    upstream=""
    # What the remote's branch is, for the programs of one run: asked once between them.
    remember() { if [[ -n "$together" ]]; then echo "$upstream" > "$together/upstream"; fi; }
    if [[ -n "$switch_only" ]]; then
      switch_to_head
      exit 0
    fi
    if [[ -n "$together" && -e "$together/upstream" ]]; then
      upstream=$(cat "$together/upstream")
    elif [[ -n "$remote" && "$(git branch --show-current)" == "$branch" ]]; then
      if git fetch --quiet "$remote" "$branch" 2> /dev/null; then
        upstream=$(git rev-parse FETCH_HEAD)
        if [[ "$(git rev-parse HEAD)" != "$upstream" ]] && git merge-base --is-ancestor HEAD "$upstream"; then
          if ! git merge --quiet --ff-only "$upstream"; then
            refuse "$branch cannot be brought up to $remote's without touching work in $flake; not following"
          fi
          say "brought $branch up to $remote's ($upstream)"
        fi
      else
        say "$remote could not be fetched; following without it"
      fi
      remember
    fi
    # The configuration itself moved when what the remote has is not what was last switched
    # to here: another machine's move is switched to as this one's own is.
    moved=""
    if [[ -n "$upstream" && "$(git rev-parse HEAD)" == "$upstream" && "$(cat "$state/switched.configuration" 2> /dev/null || true)" != "$upstream" ]]; then
      moved=yes
    fi
    # A lock file that has no such input (an earlier one in the history, before the input
    # was there) names nothing for it.
    lock() { jq -r --arg i "$input" --arg f "$1" '.nodes[.nodes.root.inputs[$i] // ""].locked[$f] // empty' flake.lock; }
    if [[ -n "$repository" ]]; then
      new=$(git -C "$repository" rev-parse --verify --quiet "$ref^{commit}") || {
        say "no $ref in $repository yet"
        exit 0
      }
    else
      # The input's own source says what the channel names: Git asks it, with Git's credentials.
      source=$(lock url)
      if [[ -z "$source" ]]; then
        refuse "the input $input is not locked to a Git source; lock it once (nix flake lock) so its channel can be asked"
      fi
      new=$(git ls-remote "$source" "$ref" | cut -f1)
      if [[ -z "$new" ]]; then
        say "no $ref in $source yet"
        exit 0
      fi
    fi
    if [[ "$(cat "$state/${name}" 2>/dev/null || true)" == "$new" && -z "$moved" ]]; then exit 0; fi

    # Where the channel's commit can be read: the publisher's repository, or, without one
    # here, a small repository of this follower's that the commit is fetched into.
    if [[ -n "$repository" ]]; then
      holding=$repository
    else
      holding="$state/${name}.git"
      [[ -d "$holding" ]] || git init --quiet --bare "$holding"
      git -C "$holding" fetch --quiet "$source" "+$ref:$ref"
      if [[ "$(git -C "$holding" rev-parse "$ref")" != "$new" ]]; then
        say "$ref moved while it was being read; next time"
        exit 0
      fi
    fi
    # Forward only, as the gate moves it: whoever can write the ref cannot lead this machine
    # back to an earlier commit of the channel, signed though it is.
    last=$(cat "$state/${name}" 2>/dev/null || true)
    if [[ -n "$last" ]] && git -C "$holding" cat-file -e "$last^{commit}" 2>/dev/null \
      && ! git -C "$holding" merge-base --is-ancestor "$last" "$new"; then
      refuse "$ref names $new, which does not come after $last, the commit last followed; not following (to follow it all the same, remove $state/${name})"
    fi
  ${lib.optionalString (sshKeys != [ ]) ''

    # Only a commit signed by a key this configuration names is followed, whoever moved the
    # ref.
    signers=${
      pkgs.writeText "provable-follow-${name}-signers" (
        lib.concatMapStrings (key: "provable ${key}\n") sshKeys
      )
    }
    if ! git -C "$holding" -c gpg.format=ssh -c gpg.ssh.allowedSignersFile="$signers" verify-commit "$new" 2>/dev/null; then
      refuse "$ref names $new, which is not signed by a key this configuration names (signedBy); not following"
    fi
  ''}
  ${lib.optionalString (cosigners != [ ]) ''

    # And only one co-signed by a post-quantum key this configuration names (an `mldsa65`
    # key in signedBy): the commit's own signature is of an algorithm a quantum computer
    # breaks, and this one is not. It is over the record, the generated flake and the count
    # of the channel's moves, so whoever could forge the first signature can neither change
    # what is offered nor offer again an earlier record that was co-signed.
    cosigners=${
      pkgs.writeText "provable-follow-${name}-cosigners" (
        lib.concatMapStrings (
          key: "${lib.concatStringsSep " " (lib.take 2 (lib.splitString " " key))}\n"
        ) cosigners
      )
    }
    cosignature=$(git -C "$holding" show "$new:channel.sig" 2> /dev/null) \
      || refuse "$ref names $new, which is not co-signed (no channel.sig), and this configuration names a co-signing key (signedBy); not following"
    if ! grep -qxF "$(jq -r '"\(.algorithm) \(.public)"' <<< "$cosignature")" "$cosigners"; then
      refuse "$ref names $new, which is co-signed by a key this configuration does not name (signedBy); not following"
    fi
    moves=$(jq -r '.moves | tonumber' <<< "$cosignature")
    checking=$(mktemp -d)
    {
      printf 'provable-channel-v1\n%s\n%s\n' ${lib.escapeShellArg target} "$moves"
      git -C "$holding" show "$new:channel.json" | sha256sum | cut -d' ' -f1
      git -C "$holding" show "$new:flake.nix" | sha256sum | cut -d' ' -f1
    } > "$checking/message"
    # The key as OpenSSL reads one: the fixed start of an ML-DSA-65 public key, then the key.
    {
      printf '\x30\x82\x07\xb2\x30\x0b\x06\x09\x60\x86\x48\x01\x65\x03\x04\x03\x12\x03\x82\x07\xa1\x00'
      jq -r .public <<< "$cosignature" | base64 -d
    } > "$checking/public.der"
    jq -r .signature <<< "$cosignature" | base64 -d > "$checking/signature"
    verified=yes
    openssl pkeyutl -verify -pubin -inkey "$checking/public.der" -keyform DER -rawin \
      -in "$checking/message" -sigfile "$checking/signature" > /dev/null 2>&1 || verified=""
    rm -rf "$checking"
    if [[ -z "$verified" ]]; then
      refuse "$ref names $new, whose co-signature does not verify; not following"
    fi
    # Forward only by the co-signed count too: the count of the last commit accepted, which
    # only that commit itself may have again.
    read -r counted_at counted < <(cat "$state/${name}.moves" 2> /dev/null || echo "none 0")
    if [[ "$counted_at" != "$new" ]] && ((moves <= counted)); then
      refuse "$ref names $new, co-signed as move $moves of the channel, and move $counted was followed already; not following (to follow it all the same, remove $state/${name}.moves)"
    fi
    echo "$new $moves" > "$state/${name}.moves"
  ''}

    # A channel that gives its source says, in its record, what each of its commits gives
    # this system: the offers, the derivation of each package, and what stands for the rest
    # of the flake's outputs. When the commit the lock names gives the same, this move has
    # nothing for this machine, and the lock stays: no fetch, no lock commit, no switch, and
    # nothing in the configuration's checks runs again for it.
    system=${lib.escapeShellArg pkgs.stdenv.hostPlatform.system}
    gives() {
      git -C "$holding" show "$1:channel.json" 2> /dev/null | jq -cS --arg system "$system" '
        select(.source != null) | {
          offers: (.systems[$system].offers // {}),
          packages: (.source.packages[$system] // {}),
          code: .source.code, outputs: .source.outputs, url: .source.url, ref: .source.ref
        }'
    }
    same=""
    # The commit the committed lock names: a switch builds the committed configuration,
    # whatever the working tree's lock file holds.
    locked=$(git show HEAD:flake.lock 2> /dev/null | jq -r --arg i "$input" '.nodes[.nodes.root.inputs[$i] // ""].locked.rev // empty' || true)
    if [[ -n "$locked" && "$locked" != "$new" ]]; then
      now=$(gives "$new" || true)
      if [[ -n "$now" && "$(gives "$locked" || true)" == "$now" ]]; then same=yes; fi
    fi
    if [[ -n "$same" ]]; then
      say "$ref names $new$(admitted "$new"), which gives $system nothing that $locked, the commit the lock names, does not; the lock stays"
      # The admitted commit this machine is thereby at, for `provable deploy wait --commit`.
      git -C "$holding" show "$new:channel.json" | jq -r .commit > "$state/${name}.same"
    else
      rm -f "$state/${name}.same"
    fi

    # A build entry the channel offers for this system is fetched from the binary cache its
    # record names when it is not here: built on another machine, it is not made again.
    while IFS=$'\t' read -r offer path from; do
      if [[ -n "$same" ]]; then break; fi
      if nix path-info "$path" > /dev/null 2>&1; then continue; fi
      # Where builds are fetched from is this machine's to say: the record's address is
      # where the publisher pushed them, as the publisher reaches it.
      ${lib.optionalString (binaryCache != null) "from=${lib.escapeShellArg binaryCache}"}
      if [[ -z "$from" ]]; then
        refuse "$path, which $ref offers as $offer, is not in this machine's store, and neither this machine's configuration (provable.follow.${name}.binaryCache) nor the channel's record says where to fetch it from"
      fi
      say "fetching $offer ($path) from $from"
      ${
        if cacheAuthority == null then
          ''
            if ! nix copy --from "$from" "$path"; then
              refuse "$path, which $ref offers as $offer, is not in this machine's store and could not be copied from $from; this machine's Nix must trust a key that signed it there (trusted-public-keys) and be able to reach it, as the authority cacheAuthority names if the cache asks for credentials"
            fi
          ''
        else
          # The cache's read authority, as the machine's routes have it: provable has it for
          # this one copy, unsealing it if it is sealed.
          ''
            if ! ${lib.escapeShellArg "${provable}/bin/provable"} authority with ${lib.escapeShellArg cacheAuthority} \
              --routes ${lib.escapeShellArg routes} -- \
              nix --extra-experimental-features "nix-command flakes" copy --from "$from" "$path"; then
              refuse "$path, which $ref offers as $offer, is not in this machine's store and could not be copied from $from as the authority ${cacheAuthority}; this machine's Nix must trust a key that signed it there (trusted-public-keys), be able to reach it, and have that authority (${routes})"
            fi
          ''
      }
    done < <(
      git -C "$holding" show "$new:channel.json" | jq -r --arg system "$system" \
        '.systems[$system].offers // {} | to_entries[] | select(.value.of == "build") | [.key, .value.path, (.value.binary_cache // "")] | @tsv'
    )

    # Whether an earlier commit of the lock file named $1 for the input.
    was_locked() {
      local earlier
      for earlier in $(git log --format=%H -n 100 -- flake.lock); do
        if git show "$earlier:flake.lock" 2> /dev/null \
          | jq -e --arg i "$input" --arg r "$1" '.nodes[.nodes.root.inputs[$i] // ""].locked.rev == $r' > /dev/null; then
          return 0
        fi
      done
      return 1
    }
    tries=0
    while :; do
      if [[ -n "$same" ]]; then break; fi
      locked=$(lock rev)
      if [[ "$locked" == "$new" ]]; then break; fi
      # A commit the lock named before and was moved back from is held back from: someone
      # went back on purpose (`provable deploy undo`, or by hand), and the configuration's
      # history says so on every machine. The next commit the channel names is followed.
      if was_locked "$new"; then
        say "$input was moved back from $new in this configuration's history; holding until the channel moves on"
        break
      fi
      # Only the lock file is committed, and only when that leaves the caller's own work
      # alone: the checkout on its branch, the lock file and the index clean.
      if [[ "$(git branch --show-current)" != "$branch" ]]; then
        refuse "$flake is not on $branch; not following"
      fi
      if ! git diff --quiet -- flake.lock || ! git diff --cached --quiet; then
        refuse "flake.lock or the index has uncommitted changes; not following"
      fi
      say "moving $input to $new$(admitted "$new")"
      # Fetched now, not from what Nix remembers of the ref.
      nix flake update --refresh "$input"
      if [[ "$(lock rev)" != "$new" ]]; then
        got=$(lock rev)
        git checkout --quiet -- flake.lock
        refuse "$ref names $new, but the input $input fetches $got from $(lock url): the channel is not pushed there (provable.targets.<name>.channelRemote)"
      fi
      git commit --quiet -m "Follow ${name}'s provable channel to ''${new:0:12}" -- flake.lock
      if [[ -z "$upstream" ]]; then break; fi
      # The move is pushed when it is the one commit the remote lacks: commits a person
      # made here and did not push are theirs to push.
      if ! git merge-base --is-ancestor HEAD~1 "$upstream"; then
        say "$flake has commits $remote has not; the lock move is not pushed"
        break
      fi
      if git push --quiet "$remote" "HEAD:refs/heads/$branch" 2> /dev/null; then
        upstream=$(git rev-parse HEAD)
        remember
        break
      fi
      # Refused: another machine pushed first. Its branch is taken and the lock moved again
      # on top, if it still needs moving.
      tries=$((tries + 1))
      if ((tries >= 3)); then
        refuse "the lock move could not be pushed to $remote in $tries tries; not following"
      fi
      say "$remote moved first; taking its $branch and moving again"
      git reset --quiet --soft HEAD~1
      git restore --quiet --staged --worktree -- flake.lock
      git fetch --quiet "$remote" "$branch"
      upstream=$(git rev-parse FETCH_HEAD)
      if ! git merge --quiet --ff-only "$upstream"; then
        refuse "$branch cannot be brought up to $remote's without touching work in $flake; not following"
      fi
    done

    # Kept where it was read, so the next move can be told to come after it.
    if [[ -z "$repository" ]]; then git -C "$holding" update-ref refs/provable/followed "$new"; fi
    rm -f "$state/${name}.refused"
    # Nothing to switch to when the lock stayed and the configuration did not move either.
    if [[ -n "$same" && -z "$moved" ]]; then
      echo "$new" > "$state/${name}"
      exit 0
    fi
    if [[ -n "$together" ]]; then
      # The switch is made once for every channel of the run.
      mkdir -p "$together/next"
      echo "$new" > "$together/next/${name}"
      exit 0
    fi
    switch_to_head "${name}=$new"
''
