#!/bin/sh
# Checks every proof here, in an order in which a file may import an earlier one. A Lean
# file this does not name fails it, so none goes unchecked.
set -eu
order="reuse rebuild admission channel hold service evidence"
for file in *.lean; do
  case " $order " in
    *" ${file%.lean} "*) ;;
    *)
      echo "prove.sh: $file is not in its order, so nothing would check it" >&2
      exit 1
      ;;
  esac
done
built=$(mktemp -d)
trap 'rm -rf "$built"' EXIT
for name in $order; do
  LEAN_PATH="$built" lean -o "$built/$name.olean" "$name.lean"
done
