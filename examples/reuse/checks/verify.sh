#!/bin/sh
set -eu
IFS= read -r actual < "$ITEM"
IFS= read -r want < "$EXPECTED"
[ "$actual" = "$want" ]
