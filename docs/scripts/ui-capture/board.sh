#!/bin/bash
# Build a grade board: one row per run, frames left to right, each frame labeled.
# Usage: board.sh <out.png> <scale%> <frame-names comma list> <run-dir> [run-dir ...]
#   Example: board.sh proof/pr/detail.png 20% launch,open,terminal target/shots/t1 target/shots/t2
# Needs ImageMagick 7 (`magick`). No `set -e`: magick returns nonzero on harmless iCCP warnings.
set -u
OUT=$1 SC=$2 FRAMES=$3
shift 3
FONT=/System/Library/Fonts/Helvetica.ttc
TMP=$(mktemp -d)
trap 'rm -r "$TMP"' EXIT
rows=()
n=0
for dir in "$@"; do
  n=$((n + 1))
  cells=()
  for f in ${FRAMES//,/ }; do
    magick "$dir/$f.png" -resize "$SC" -gravity north -background white -splice 0x28 \
      -font $FONT -pointsize 20 -fill black -annotate +0+4 "$f" "$TMP/$n-$f.png" 2>/dev/null
    cells+=("$TMP/$n-$f.png")
  done
  magick "${cells[@]}" -bordercolor '#888' -border 1 +append "$TMP/row$n.png" 2>/dev/null
  magick "$TMP/row$n.png" -gravity west -background '#eee' -splice 70x0 \
    -font $FONT -pointsize 22 -annotate +6+0 "run $n" "$TMP/row$n.png" 2>/dev/null
  rows+=("$TMP/row$n.png")
done
mkdir -p "$(dirname "$OUT")"
magick "${rows[@]}" -append -quality 92 "$OUT" 2>/dev/null
ls -la "$OUT"
