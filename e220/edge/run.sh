#!/bin/bash
# Attacks `e220 net` with a modem and stations made up by harness.py: each case
# in a network of its own, all at the same time. Needs no dongle, no root, and
# about a minute.
#   edge/run.sh [CASE...]        E220=PATH for another program
cd "$(dirname "$0")" || exit 1
program=$(realpath "${E220:-../target/release/e220}")
[ -x "$program" ] || { echo "$program is missing: cargo build --release"; exit 1; }
export PYTHONDONTWRITEBYTECODE=1
out=$(mktemp -d); trap 'rm -rf "$out"' EXIT
for t in ${*:-listen listen6 flood many starve cache size fuzz spoof mute restart burst ipflood unplug pair pair6}; do
  (timeout 70 unshare -Urnm --pid --fork --kill-child --mount-proc python3 attacks.py "$program" "$t" "$out" > "$out/$t.txt" 2>&1
   grep -qE '^(ok|BAD)' "$out/$t.txt" || echo "BAD  $t: no result" >> "$out/$t.txt"
   cat "$out/$t.txt") &
done | tee "$out/all"
! grep -q '^BAD' "$out/all"
