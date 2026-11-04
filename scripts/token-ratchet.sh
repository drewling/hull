#!/usr/bin/env bash
# Counts raw colours, text sizes, radii and spacing in crates/app outside theme.rs.
# Fails only if a count goes up. Lower a count? Run with --update and commit scripts/token-ratchet.baseline.
set -eu
cd "$(dirname "$0")/.."
count() { { rg -n --glob '!theme.rs' --glob '!**/tests/**' -e "$1" crates/app/src || true; } | wc -l | tr -d ' '; }
now="colour $(count '\b(rgba?|hsla?)\(0x|\b(rgba|hsla)\(')
text_size $(count '\.text_size\((px|rems?)\([0-9]')
radius $(count '\.rounded(_[a-z]+)?\((px|rems?)\([0-9]')
spacing $(count '\.(gap|gap_x|gap_y|p|px|py|pt|pb|pl|pr|m|mx|my|mt|mb|ml|mr)\((px|rems?)\([0-9]')"
base=scripts/token-ratchet.baseline
if [ "${1:-}" = "--update" ]; then echo "$now" > "$base"; echo "$now"; exit 0; fi
status=0
while read -r k n; do
  b=$(awk -v k="$k" '$1==k{print $2}' "$base")
  if [ "$n" -gt "${b:-0}" ]; then echo "FAIL $k: $n > baseline $b. Use a theme.rs token."; status=1
  else echo "ok   $k: $n (baseline $b)"; fi
done <<< "$now"
exit $status
