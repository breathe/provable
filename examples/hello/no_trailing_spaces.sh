#!/bin/sh
# Passes when no line in any input file ends with a space. Shell builtins only: a check gets
# no PATH, so anything else it runs is named by its store path.
status=0
for file in "$PROVABLE_INPUTS"/*; do
  number=0
  while IFS= read -r line; do
    number=$((number + 1))
    case $line in
      *' ') echo "${file##*/}:$number ends with a space"; status=1 ;;
    esac
  done < "$file"
done
exit $status
