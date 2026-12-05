# Launch agents that macOS shows under their own names.
#
# macOS names a background item (the "Background Activity" notice, System Settings' Login
# Items) after the file its agent starts. A home-manager without `waitForNixStore` starts
# every agent through `/bin/sh`, waiting for the Nix store, and each is then shown as "sh":
# a person cannot tell what it is, or which of several it is. Here an agent starts a small
# file named after itself, kept outside the store so that it is there before the store is,
# which waits for the store and then runs the agent's program.
#
# What the follow module uses (`provable.namedAgents`) in place of home-manager's own
# agents where those would be shown as "sh". The agents are installed and loaded by the
# activation below: only what changed is loaded again, since each load is a notice to the
# person, and what is no longer declared is unloaded and removed.
{ pkgs, lib }:
{
  # Each agent by name, with its launchd configuration (`ProgramArguments` and the rest).
  agents,
  home,
}:
let
  folder = "${home}/Library/Application Support/provable";
  label = name: "provable.${name}";
  entry =
    name: config:
    pkgs.writeScript name ''
      #!/bin/sh
      /bin/wait4path /nix/store && exec ${lib.escapeShellArgs config.ProgramArguments}
    '';
  plist =
    name: config:
    pkgs.writeText "${label name}.plist" (
      lib.generators.toPlist { escape = true; } (
        config
        // {
          Label = label name;
          ProgramArguments = [ "${folder}/agents/${name}" ];
        }
      )
    );
  declared = pkgs.runCommand "provable-agents" { } (
    ''
      mkdir -p $out/entries $out/plists
    ''
    + lib.concatStrings (
      lib.mapAttrsToList (name: config: ''
        ln -s ${entry name config} $out/entries/${name}
        ln -s ${plist name config} $out/plists/${label name}.plist
      '') agents
    )
  );
in
{
  inherit declared;
  # Run at activation, after home-manager has dealt with its own agents.
  activation = ''
    declared=${declared}
    folder=${lib.escapeShellArg folder}
    loaded="$HOME/Library/LaunchAgents"
    domain="gui/$UID"
    mkdir -p "$folder/agents" "$loaded"
    # Unload an agent and wait until launchd no longer has it. `bootout` returns while the
    # job is still ending (a program that saves before it quits takes a moment), and loading
    # it again before it has gone fails ("Bootstrap failed: 5: Input/output error"), which
    # left the agent unloaded with nothing to say so.
    unloaded() {
      /bin/launchctl bootout "$1" 2> /dev/null || true
      tries=0
      while /bin/launchctl print "$1" > /dev/null 2>&1; do
        tries=$((tries + 1))
        if [ "$tries" -gt 100 ]; then
          echo "provable: the agent ''${1##*/} is still loaded 10 seconds after it was told to go" >&2
          return 1
        fi
        /bin/sleep 0.1
      done
    }
    # What an earlier activation installed and this one does not declare goes, before
    # anything is loaded: an agent that is loaded below may listen where one that goes did.
    if [ -e "$folder/installed" ]; then
      while read -r name; do
        [ -n "$name" ] || continue
        if [ ! -e "$declared/entries/$name" ]; then
          unloaded "$domain/provable.$name" || true
          rm -f "$loaded/provable.$name.plist" "$folder/agents/$name"
        fi
      done < "$folder/installed"
    fi
    # The programs first: an agent loaded below starts the current one.
    for entry in "$declared"/entries/*; do
      [ -e "$entry" ] || continue
      name=''${entry##*/}
      if ! cmp -s "$entry" "$folder/agents/$name"; then
        install -m 555 "$entry" "$folder/agents/$name.new" && mv -f "$folder/agents/$name.new" "$folder/agents/$name"
        # One that is running keeps the program it started with: start it again on this one,
        # unless its property list changed too, which loads it again below.
        if cmp -s "$declared/plists/provable.$name.plist" "$loaded/provable.$name.plist" \
          && /bin/launchctl print "$domain/provable.$name" 2> /dev/null | /usr/bin/grep -q "pid = "; then
          /bin/launchctl kickstart -k "$domain/provable.$name" || true
        fi
      fi
    done
    for plist in "$declared"/plists/*.plist; do
      [ -e "$plist" ] || continue
      file=''${plist##*/}
      if cmp -s "$plist" "$loaded/$file"; then continue; fi
      if [ -e "$loaded/$file" ]; then unloaded "$domain/''${file%.plist}" || true; fi
      install -m 444 "$plist" "$loaded/$file.new" && mv -f "$loaded/$file.new" "$loaded/$file"
      /bin/launchctl bootstrap "$domain" "$loaded/$file" \
        || echo "provable: the agent ''${file%.plist} could not be loaded" >&2
    done
    ls "$declared/entries" > "$folder/installed"
  '';
}
