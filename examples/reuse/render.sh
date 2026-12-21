#!/bin/sh
# Only the first line is published. Notes below it stay in the source.
set -eu
for name in a b; do
  IFS= read -r value < "$name"
  printf '%s\n' "$value" > "$OUT/$name"
done
