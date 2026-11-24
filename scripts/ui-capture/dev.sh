#!/usr/bin/env bash
# Main's dev build is shared; a local build defaults to the current worktree's isolated target.
#
#   dev.sh build                       rebuild the selected target's release binaries from the checkout's HEAD (-j4, signed with
#                                      scripts/sign-dev, offscreen-capture on) and record its SHA.
#   dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]
#                                      play a scenario against the dev binary and write PNGs to <out-dir>.
#                                      Prints the binary SHA and mtime first. Default store: a fresh scratch dir.
#
# Example: scripts/ui-capture/dev.sh shot ~/.jcode/scratch/frames/settings scripts/ui-capture/workbench.scn dark
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
if [[ -n ${HULL_DEV_TARGET:-} ]]; then
  TARGET=$HULL_DEV_TARGET
elif [[ -n ${CARGO_TARGET_DIR:-} ]]; then
  TARGET=$CARGO_TARGET_DIR
elif [[ ${1:-} == build ]]; then
  TARGET=$(cd "$ROOT" && "$ROOT/scripts/worktree-cargo-target")
else
  TARGET=$HOME/.hull-target-dev
fi
# Build and shot may run from different working directories; relative overrides belong to this worktree.
case "$TARGET" in
  /*) ;;
  *) TARGET="$ROOT/$TARGET" ;;
esac
printf 'CARGO_TARGET_DIR=%s\n' "$TARGET"
BIN="$TARGET/release/hull-app"
CLI_BIN="$TARGET/release/hull"
STAMP="$TARGET/release/hull-app.sha"

make_scratch() {
  python3 - "$1" <<'PYTHON'
import os
import sys
import tempfile
from pathlib import Path
parent = Path(os.environ.get("TMPDIR", "/tmp")).resolve()
owner = (Path.home() / "Library/Application Support/Hull").resolve()
def validate(path):
    if path == owner or owner in path.parents or path in owner.parents:
        sys.exit("capture scratch must not overlap Application Support/Hull")
validate(parent)
scratch = Path(tempfile.mkdtemp(prefix=sys.argv[1], dir=parent)).resolve()
validate(scratch)
print(scratch)
PYTHON
}

begin_capture_scratch() {
  local run_id
  run_id=$(python3 -c 'import uuid; print(uuid.uuid4().hex)')
  CAPTURE_TMPDIR=$(make_scratch "hull-tmp-$run_id.")
  CAPTURE_RUN_KEYCHAIN_SUFFIX="capture-$run_id"
  # Children receive these values explicitly; do not leak the driver variables.
  export -n CAPTURE_TMPDIR CAPTURE_RUN_KEYCHAIN_SUFFIX
  TMPDIR=$CAPTURE_TMPDIR
  export TMPDIR
}

run_capture_seed() {
  local identity requirement
  identity=$(security find-identity -v -p codesigning | python3 -c '
import os, re, sys
requested = os.environ.get("HULL_DEV_SIGN_IDENTITY")
for line in sys.stdin.read().splitlines():
    match = re.match(r"^\s*\d+\)\s+([0-9A-F]{40})\s+\"(Apple Development:[^\"]+)\"", line)
    if match and (not requested or requested in match.groups()):
        print(match.group(1))
        break
')
  [[ -n $identity ]] || { echo "capture: no matching Apple Development identity" >&2; return 1; }
  requirement="=certificate leaf = H\"$identity\""
  codesign --verify --strict -R "$requirement" "$BIN"
  SEED_DIR=$(make_scratch hull-seed.)
  cp "$TARGET/debug/examples/capture_seed" "$SEED_DIR/capture_seed"
  HULL_DEV_SIGN_IDENTITY="$identity" "$ROOT/scripts/sign-dev" "$SEED_DIR/capture_seed"
  codesign --verify --strict -R "$requirement" "$SEED_DIR/capture_seed"
  shasum -a 256 "$SEED_DIR/capture_seed"
  HOME="$HOME_DIR" TMPDIR="$TMPDIR" HULL_KEYCHAIN_SERVICE_SUFFIX="$CAPTURE_RUN_KEYCHAIN_SUFFIX" \
    "$SEED_DIR/capture_seed" "$@" "$DATA"
}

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
shot|recording)
  MODE=$1
  trap '[[ -z ${SEED_DIR:-} ]] || rm -rf -- "$SEED_DIR"; [[ -z ${HOME_DIR:-} ]] || rm -rf -- "$HOME_DIR"' EXIT
  OUT=${2:?out dir} SCEN=${3:?scenario file}
  shift 3
  THEME=light SIZE=1280x900
  if [[ ${1:-} == light || ${1:-} == dark ]]; then
    THEME=$1
    shift
  fi
  if [[ ${1:-} =~ ^[0-9]+x[0-9]+$ ]]; then
    SIZE=$1
    shift
  fi
  if [[ ${1:-} == -- ]]; then
    shift
  elif (($#)); then
    echo "expected optional light|dark, WxH, then -- before app arguments" >&2
    exit 2
  fi
  echo "binary $(cat "$STAMP" 2>/dev/null || echo unknown-sha) $(stat -f %Sm "$BIN")"
  if [[ $MODE == shot ]]; then
    APP_ARGS=("$@")
    for arg in "${APP_ARGS[@]}"; do
      case "$arg" in
        --data-dir|--data-dir=*)
          echo "shot always uses a private scratch data directory; --data-dir is unsupported" >&2
          exit 2
          ;;
      esac
    done
    begin_capture_scratch
    DATA=$(make_scratch hull-shot.)
    HOME_DIR=$(make_scratch hull-home.)
    SEED_ARGS=()
    if [[ ${HULL_CAPTURE_TOOL_ROWS:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_CODE_BLOCK:-} == 1 || ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] ||
        [[ -n ${HULL_AWAY_CAPTURE:-} && ${HULL_AWAY_CAPTURE:-} != none ]]; then
        echo "tool row capture cannot be combined with Code Block, Empty Hull, or Away fixtures" >&2
        exit 2
      fi
      SEED_ARGS=(--tool-row-fixture)
    fi
    if [[ ${HULL_CAPTURE_CODE_BLOCK:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] ||
        [[ -n ${HULL_AWAY_CAPTURE:-} && ${HULL_AWAY_CAPTURE:-} != none ]]; then
        echo "code block capture cannot be combined with Empty Hull or Away fixtures" >&2
        exit 2
      fi
      SEED_ARGS=(--code-block-fixture)
    fi
    if [[ ${HULL_CAPTURE_HOST_DELEGATION:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_DELEGATION:-} == 1 || ${HULL_CAPTURE_CODE_BLOCK:-} == 1 || ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] ||
        [[ -n ${HULL_AWAY_CAPTURE:-} && ${HULL_AWAY_CAPTURE} != none ]]; then
        echo "Hull-root delegation capture cannot be combined with other fixture switches" >&2
        exit 2
      fi
      SEED_ARGS=(--host-delegation-fixture)
    fi
    if [[ ${HULL_CAPTURE_DELEGATION:-} == 1 ]]; then
      if [[ ${HULL_CAPTURE_CODE_BLOCK:-} == 1 || ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]] ||
        [[ -n ${HULL_AWAY_CAPTURE:-} && ${HULL_AWAY_CAPTURE} != none ]]; then
        echo "delegation capture cannot be combined with code block, Empty Hull or Away fixtures" >&2
        exit 2
      fi
      SEED_ARGS=(--delegation-fixture)
    fi
    if [[ ${HULL_CAPTURE_EMPTY_HULL:-} == 1 ]]; then
      if [[ -n ${HULL_AWAY_CAPTURE:-} && ${HULL_AWAY_CAPTURE} != none ]]; then
        echo "empty Hull capture cannot use an Away fixture" >&2
        exit 2
      fi
      SEED_ARGS=(--empty-hull-fixture)
    fi
    if [[ ${HULL_CAPTURE_PROJECT_HOME_FIXTURE:-} == 1 ]]; then
      SEED_ARGS=(--project-home-fixture)
    fi
    if [[ ${HULL_CAPTURE_INBOX_HANDLING_FIXTURE:-} == 1 ]]; then
      SEED_ARGS=(--inbox-handling-fixture)
    fi
    case "${HULL_AWAY_CAPTURE:-}" in
      long) SEED_ARGS=(--away-long-fixture) ;;
      empty) SEED_ARGS=(--away-empty-fixture) ;;
      rows|partial|failed|loading) SEED_ARGS=(--away-fixture) ;;
    esac
    run_capture_seed "${SEED_ARGS[@]}"
    : > "$DATA/.hull-capture-scratch"
    set -- --data-dir "$DATA" "${APP_ARGS[@]}"
  fi
  if [[ $MODE == recording ]]; then
    if (($#)); then
      echo "recording creates its own seeded scratch; app arguments are unsupported" >&2
      exit 2
    fi
    begin_capture_scratch
    DATA=$(make_scratch hull-recording.)
    HOME_DIR=$(make_scratch hull-home.)
    run_capture_seed
    : > "$DATA/.hull-capture-scratch"
    set -- --data-dir "$DATA"
    export HULL_VOICE_CAPTURE=recording
    [[ -f $SCEN ]] || SCEN="$HERE/$SCEN"
    {
      if ! grep -Eq '^[[:space:]]*cmd\+n[[:space:]]*$' "$SCEN"; then
        printf 'cmd+n\n'
      fi
      cat "$SCEN"
    } > "$DATA/recording.scn"
    SCEN="$DATA/recording.scn"
  elif [[ ${HULL_VOICE_CAPTURE:-} == recording && " $* " == *" --capture-fixture "* ]]; then
    echo "recording needs Runtime-backed data; use dev.sh recording or seed --data-dir explicitly" >&2
    exit 2
  elif [ $# -eq 0 ]; then
    begin_capture_scratch
    DATA=$(make_scratch hull-shot.)
    HOME_DIR=$(make_scratch hull-home.)
    SEED_ARGS=()
    case "${HULL_AWAY_CAPTURE:-}" in
      long) SEED_ARGS=(--away-long-fixture) ;;
      empty) SEED_ARGS=(--away-empty-fixture) ;;
      rows|partial|failed|loading) SEED_ARGS=(--away-fixture) ;;
    esac
    run_capture_seed "${SEED_ARGS[@]}"
    set -- --data-dir "$DATA"
  fi
  ENV_ARGS=("HOME=$HOME_DIR")
  for name in HULL_CAPTURE_PROJECT_HOME_STATE HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE HULL_AWAY_CAPTURE HULL_INBOX_CAPTURE_STALE HULL_VOICE_CAPTURE HULL_VOICE_CAPTURE_ELAPSED_SECONDS HULL_INCREASE_CONTRAST; do
    if [[ $name == HULL_AWAY_CAPTURE ]]; then
      case "${HULL_AWAY_CAPTURE:-}" in
        rows|empty|none|long) continue ;;
      esac
    fi
    if [[ ${!name+x} ]]; then
      ENV_ARGS+=("$name=${!name}")
    fi
  done
  TMPDIR="$TMPDIR" HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX="$CAPTURE_RUN_KEYCHAIN_SUFFIX" \
    HULL_CAPTURE_OFFSCREEN=1 HULL_APP_BIN="$BIN" "$HERE/capture.sh" \
    "$OUT" "$THEME" "$SIZE" "$SCEN" "${ENV_ARGS[@]}" -- "$@"
  ls "$OUT"/*.png
  ;;
*)
  echo "usage: dev.sh build | dev.sh recording <out-dir> <scenario> [light|dark] [WxH] | dev.sh shot <out-dir> <scenario> [light|dark] [WxH] [-- APP_ARGS ...]" >&2
  exit 2
  ;;
esac
