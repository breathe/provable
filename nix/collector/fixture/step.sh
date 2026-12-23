#!/bin/sh
# What the collector's test looks for in what was written of this step: each line here is
# one thing a step may do with a file.
set -u

# A file of the machine's that a check is shown, outside the step's own folders, read.
read -r name < /etc/group

# A file looked for by its whole name, and not there.
read -r _ < /etc/observed_absent || true

# A file looked for from the folder the step runs in, and not there.
read -r _ < below/absent || true

# A file of the step's own, read, and one written.
read -r word < word.txt
echo "$name $word" > written.txt

# A file asked about and not opened: one that is there, and one that is not.
[ -e /etc/passwd ]
[ -e /etc/observed_looked ] || true

# A file of the step's own asked about and not opened, and one asked about under a folder
# that is not there.
[ -e word.txt ]
[ -e no_folder/deeper/file ] || true

# A processor held for part of a second.
count=0
while [ "$count" -lt 200000 ]; do count=$((count + 1)); done

# A program started: one the system has for every check.
/usr/bin/env > /dev/null
