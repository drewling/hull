#!/usr/bin/env bash
# The one shared dev build for UI screenshots, so seats stop building their own release binaries.
#
#   dev.sh build                       rebuild ~/.hull-target-dev release binaries from the checkout's HEAD (-j4, signed by the
#                                      workspace compiler wrapper, offscreen-capture on) and record its SHA.
#   dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]
#                                      play a scenario against the dev binary and write PNGs to <out-dir>.
#                                      Prints the binary SHA and mtime first. Default store: a fresh scratch dir.
#
# Example: scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/settings scripts/ui-capture/workbench.scn dark
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
TARGET=${HULL_DEV_TARGET:-$HOME/.hull-target-dev}
BIN="$TARGET/release/hull-app"
CLI_BIN="$TARGET/release/hull"
STAMP="$TARGET/release/hull-app.sha"

case "${1:-}" in
build)
  cd "$ROOT"
  # The launchd disk sweep deletes deps files older than 30 to 90 minutes, even mid-build. Refresh them first.
  # It leaves fingerprints behind, so a swept dep fails the build. Keep deps fresh while building.
  (while sleep 300; do find "$TARGET/release/deps" -type f -mmin +5 -exec touch {} + 2>/dev/null; done) &
  KEEP=$!
  trap 'kill $KEEP 2>/dev/null || true' EXIT
  find "$TARGET/release/deps" -type f -exec touch {} + 2>/dev/null || true
  CARGO_TARGET_DIR="$TARGET" CARGO_BUILD_JOBS=4 \
    cargo build -j4 --release -p hull-runtime -p hull-app \
      --features hull-app/offscreen-capture
  CARGO_TARGET_DIR="$TARGET" cargo build -p hull-runtime --example capture_seed
  git rev-parse --short HEAD >"$STAMP"
  echo "built $(cat "$STAMP") app $(stat -f %Sm "$BIN") CLI $(stat -f %Sm "$CLI_BIN")"
  ;;
shot)
  OUT=${2:?out dir} SCEN=${3:?scenario file}
  THEME=${4:-light} SIZE=${5:-1280x900}
  shift $(($# < 5 ? $# : 5))
  [ "${1:-}" = -- ] && shift
  echo "binary $(cat "$STAMP" 2>/dev/null || echo unknown-sha) $(stat -f %Sm "$BIN")"
  if [ $# -eq 0 ]; then
    DATA=$(mktemp -d "${TMPDIR:-/tmp}/hull-shot.XXXXXX")
    set -- --data-dir "$DATA"
  fi
  HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN="$BIN" "$HERE/capture.sh" "$OUT" "$THEME" "$SIZE" "$SCEN" -- "$@"
  ls "$OUT"/*.png
  ;;
*)
  echo "usage: dev.sh build | dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]" >&2
  exit 2
  ;;
esac
