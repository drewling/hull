#!/usr/bin/env bash
# The one shared dev build for UI screenshots, so seats stop building their own release binaries.
#
#   dev.sh build                       rebuild ~/.hull-target-dev release binaries from the checkout's HEAD (-j4, signed with
#                                      scripts/sign-dev, offscreen-capture on) and record its SHA.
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
  CARGO_TARGET_DIR="$TARGET" CARGO_BUILD_JOBS=4 \
    cargo build -j4 --release -p hull-cli -p hull-app \
      --features hull-app/offscreen-capture
  CARGO_TARGET_DIR="$TARGET" cargo build -p hull-runtime --example capture_seed
  "$ROOT/scripts/sign-dev" "$BIN" "$CLI_BIN"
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
  if [[ ${HULL_VOICE_CAPTURE:-} == recording && " $* " == *" --capture-fixture populated "* ]]; then
    # Recording needs the real New Work composer and its Runtime, not a static shell snapshot.
    DATA=$(mktemp -d "${TMPDIR:-/tmp}/hull-recording.XXXXXX")
    python3 - "$DATA" <<'PYTHON'
import os
import sys
from pathlib import Path
scratch = Path(sys.argv[1]).resolve()
owner = (Path(os.environ["HOME"]) / "Library/Application Support/Hull").resolve()
if scratch == owner or owner in scratch.parents or scratch in owner.parents:
    sys.exit("recording scratch directory must not overlap Application Support/Hull")
PYTHON
    "$TARGET/debug/examples/capture_seed" "$DATA"
    LIVE_ARGS=()
    HAS_LIVE_ARGS=0
    while (($#)); do
      case "$1" in
        --capture-fixture|--data-dir) shift 2 ;;
        *) LIVE_ARGS+=("$1"); HAS_LIVE_ARGS=1; shift ;;
      esac
    done
    if [[ $HAS_LIVE_ARGS == 1 ]]; then
      set -- --data-dir "$DATA" "${LIVE_ARGS[@]}"
    else
      set -- --data-dir "$DATA"
    fi
    [[ -f $SCEN ]] || SCEN="$HERE/$SCEN"
    {
      # Scenarios that open New Work own that action; do not toggle their composer twice.
      if ! grep -Eq '^[[:space:]]*cmd\+n[[:space:]]*$' "$SCEN"; then
        printf 'cmd+n\n'
      fi
      cat "$SCEN"
    } > "$DATA/recording.scn"
    SCEN="$DATA/recording.scn"
  fi
  ENV_ARGS=()
  for name in HULL_CAPTURE_PROJECT_HOME_STATE HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE HULL_AWAY_CAPTURE HULL_USER_MODEL_CAPTURE_ERROR HULL_USER_MODEL_CAPTURE_UPDATE_ERROR HULL_VOICE_CAPTURE HULL_VOICE_CAPTURE_ELAPSED_SECONDS HULL_INCREASE_CONTRAST; do
    if [[ ${!name+x} ]]; then
      ENV_ARGS+=("$name=${!name}")
    fi
  done
  HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN="$BIN" "$HERE/capture.sh" "$OUT" "$THEME" "$SIZE" "$SCEN" "${ENV_ARGS[@]}" -- "$@"
  ls "$OUT"/*.png
  ;;
*)
  echo "usage: dev.sh build | dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]" >&2
  exit 2
  ;;
esac
