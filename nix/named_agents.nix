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
# agents where those would be shown as "sh". The agents are installed by the activation
# below and loaded by `provable service`, which waits for a job to be gone before it loads
# it again and confirms that it is loaded: only what changed is loaded again, since each
# load is a notice to the person, and what is no longer declared is unloaded and removed.
{ pkgs, lib }:
{
  # Each agent by name, with its launchd configuration (`ProgramArguments` and the rest).
  agents,
  home,
  # The provable command, which restarts an agent in stages that are each confirmed
  # (`provable service`).
  provable,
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
    service=${lib.escapeShellArg "${provable}/bin/provable"}
    # What an earlier activation installed and this one does not declare goes, before
    # anything is loaded: an agent that is loaded below may listen where one that goes did.
    if [ -e "$folder/installed" ]; then
      while read -r name; do
        [ -n "$name" ] || continue
        if [ ! -e "$declared/entries/$name" ]; then
          "$service" service remove launchd "provable.$name" --installed "$loaded/provable.$name.plist" >&2 || true
          rm -f "$folder/agents/$name"
        fi
      done < "$folder/installed"
    fi
    for entry in "$declared"/entries/*; do
      [ -e "$entry" ] || continue
      name=''${entry##*/}
      plist="$declared/plists/provable.$name.plist"
      # The program first: an agent started below starts the current one.
      program=same
      if ! cmp -s "$entry" "$folder/agents/$name"; then
        install -m 555 "$entry" "$folder/agents/$name.new" && mv -f "$folder/agents/$name.new" "$folder/agents/$name"
        program=changed
      fi
      # Left alone when nothing of it changed and launchd has it, and when only its program
      # changed and it is not running: it starts the current one when it next starts.
      # Otherwise brought to what is declared: unloaded, waited out and loaded again when its
      # property list changed; restarted in place when only its program did; loaded when it
      # was found unloaded.
      if cmp -s "$plist" "$loaded/provable.$name.plist" \
        && said=$(/bin/launchctl print "$domain/provable.$name" 2> /dev/null); then
        if [ "$program" = same ]; then continue; fi
        case "$said" in *"pid = "*) ;; *) continue ;; esac
      fi
      "$service" service restart launchd "provable.$name" --plist "$plist" \
        --installed "$loaded/provable.$name.plist" >&2 \
        || echo "provable: the agent provable.$name is not as declared; see the line above" >&2
    done
    ls "$declared/entries" > "$folder/installed"
  '';
}
