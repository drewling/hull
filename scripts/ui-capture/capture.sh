#!/usr/bin/env bash
# Capture native Hull screenshots any time, without stealing focus or waiting for the owner to be idle.
#
# How: the app is launched in the background (GPUI does not activate it), its window is parked off
# screen with System Events, keys go straight to the process with CGEvent.postToPid, and
# `screencapture -l <window id>` reads the window buffer. Verified 2026-10-22 on main ba81e85-era
# builds: the frontmost app stayed unchanged, Cmd-K opened the palette, and the capture was complete
# with the window 1276 pt off screen.
#
# Usage: capture.sh <out-dir> <light|dark> <width>x<height> <scenario-file> [ENV=VALUE ...] [-- APP_ARGS ...]
#   scenario-file: one step per line. `shot <name>` captures, any other line is passed to `keys`
#   (cmd+k, down, tab, shift+tab, enter, esc, text:<s>, sleep:<ms>, move:x,y). Lines starting with # are ignored.
# Env: HULL_APP_BIN (default target/debug/hull-app under the repo root).
#   HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV=1 is only for the owner-authorized proof. It reads
#   the repo key through the exec wrapper and passes it only to the app. Requires scratch --data-dir.
#   HULL_CAPTURE_OFFSCREEN=1 plays the scenario inside the app against a hidden window and reads
#   frames back from the renderer. Needs a binary built with `--features offscreen-capture`.
#   No window, Space, focus or Accessibility involved. Pointer coordinates are window points.
#   HULL_CAPTURE_ORIGIN=x,y keeps the window visible for pointer-hover evidence. Without it,
#   the existing off-screen behavior is unchanged.
#
# Requirements: the owner's screen must be unlocked (window buffers are not composited while locked)
# and the calling terminal needs Accessibility permission for System Events. No idle wait.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
OUT=$1 THEME=$2 SIZE=$3 SCEN=$4
shift 4
ENV_ARGS=()
APP_ARGS=()
while (($#)); do
  if [[ $1 == -- ]]; then
    shift
    APP_ARGS=("$@")
    break
  fi
  ENV_ARGS+=("$1")
  shift
done
W=${SIZE%x*} H=${SIZE#*x}
BIN=${HULL_APP_BIN:-/Users/light/.hull-target/debug/hull-app}
OPENROUTER_FROM_REPO_ENV=${HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV:-0}
case "$OPENROUTER_FROM_REPO_ENV" in
  0|1) ;;
  *) echo "capture.sh: HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV must be 0 or 1" >&2; exit 2 ;;
esac
unset HULL_CAPTURE_OPENROUTER_KEY_FROM_REPO_ENV

APP_COMMAND=("$BIN")
if [[ "$OPENROUTER_FROM_REPO_ENV" == 1 ]]; then
  unset OPENROUTER_API_KEY
  DATA_DIR=
  DATA_DIR_COUNT=0
  for ((i = 0; i < ${#APP_ARGS[@]}; i++)); do
    case "${APP_ARGS[$i]}" in
      --data-dir)
        ((DATA_DIR_COUNT += 1))
        if ((i + 1 < ${#APP_ARGS[@]})); then
          DATA_DIR=${APP_ARGS[$((i + 1))]}
        else
          echo "capture.sh: repo OpenRouter credentials require --data-dir PATH" >&2
          exit 2
        fi
        ((i += 1))
        ;;
      --data-dir=*)
        echo "capture.sh: use --data-dir PATH for the proof scratch directory" >&2
        exit 2
        ;;
    esac
  done
  if ((DATA_DIR_COUNT != 1)) || [[ "$DATA_DIR" != /* ]] || [[ ! -d "$DATA_DIR" ]]; then
    echo "capture.sh: repo OpenRouter credentials require one existing absolute scratch --data-dir" >&2
    exit 2
  fi
  DATA_DIR_REAL=$(cd -P -- "$DATA_DIR" && pwd -P)
  OWNER_DATA_PARENT="$HOME/Library/Application Support"
  if [[ ! -d "$OWNER_DATA_PARENT" ]]; then
    echo "capture.sh: cannot resolve the normal Hull data directory; refusing credential launch" >&2
    exit 2
  fi
  OWNER_DATA_PARENT=$(cd -P -- "$OWNER_DATA_PARENT" && pwd -P)
  OWNER_DATA_DIR="$OWNER_DATA_PARENT/Hull"
  if [[ -d "$OWNER_DATA_DIR" ]]; then
    OWNER_DATA_DIR=$(cd -P -- "$OWNER_DATA_DIR" && pwd -P)
  fi
  if [[ "$DATA_DIR_REAL" == / || "$DATA_DIR_REAL" == "$OWNER_DATA_DIR" ||
        "$DATA_DIR_REAL" == "$OWNER_DATA_DIR/"* || "$OWNER_DATA_DIR" == "$DATA_DIR_REAL/"* ]]; then
    echo "capture.sh: repo OpenRouter credentials require an isolated scratch --data-dir" >&2
    exit 2
  fi
  WORKTREE_ROOT="$(cd "$HERE/../.." && pwd)"
  COMMON_GIT_DIR="$(git -C "$WORKTREE_ROOT" rev-parse --path-format=absolute --git-common-dir)"
  REPO_ROOT="$(cd "$COMMON_GIT_DIR/.." && pwd)"
  APP_COMMAND=(/bin/sh "$HERE/with-openrouter-key.sh" "$REPO_ROOT/.env" "$BIN")
fi

if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
  for arg in "${ENV_ARGS[@]}"; do
    case "$arg" in
      HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=*)
        echo "capture.sh: HULL_DISABLE_OPENAI_SIWC_KEYCHAIN is fixed for capture runs" >&2
        exit 2
        ;;
    esac
  done
fi

if ! command -v codesign >/dev/null 2>&1 || ! codesign --verify --strict "$BIN" >/dev/null 2>&1; then
  echo "capture.sh: refusing to launch $BIN: expected a valid Apple Development signature for com.hull.desktop.app" >&2
  exit 7
fi
SIGNATURE_DETAILS=$(codesign -dv --verbose=4 "$BIN" 2>&1 || true)
if ! grep -Fxq 'Identifier=com.hull.desktop.app' <<<"$SIGNATURE_DETAILS" ||
   ! grep -Fq 'Authority=Apple Development:' <<<"$SIGNATURE_DETAILS"; then
  echo "capture.sh: refusing to launch $BIN: expected a valid Apple Development signature for com.hull.desktop.app" >&2
  exit 7
fi

if [ "${HULL_CAPTURE_OFFSCREEN:-}" = 1 ]; then
  mkdir -p "$OUT"
  APP_ENV_ARGS=("HULL_APPEARANCE=$THEME" "HULL_OFFSCREEN_SCENARIO=$SCEN" "HULL_OFFSCREEN_OUT=$OUT"
    "HULL_OFFSCREEN_SIZE=$SIZE" "HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1")
  if [[ "$OPENROUTER_FROM_REPO_ENV" == 1 ]]; then
    APP_ENV_ARGS+=("HULL_CAPTURE_SKIP_DOTENV=1")
  fi
  if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
    APP_ENV_ARGS+=("${ENV_ARGS[@]}")
  fi
  APP_ENV_ARGS+=("${APP_COMMAND[@]}")
  if [ "${#APP_ARGS[@]}" -gt 0 ]; then
    APP_ENV_ARGS+=("${APP_ARGS[@]}")
  fi
  env "${APP_ENV_ARGS[@]}" </dev/null 2>"$OUT/app.log" &
  PID=$!
  trap 'kill $PID 2>/dev/null || true' EXIT
  # The app quits after the last step. A binary built without the feature ignores the
  # scenario and keeps running, so give up after HULL_CAPTURE_TIMEOUT seconds (default 300).
  for _ in $(seq $((${HULL_CAPTURE_TIMEOUT:-300} * 5))); do
    kill -0 $PID 2>/dev/null || break
    sleep 0.2
  done
  if kill -0 $PID 2>/dev/null; then
    echo "app still running: is hull-app built with --features offscreen-capture?" >&2
    exit 6
  fi
  STATUS=0
  wait $PID || STATUS=$?
  if [ "$STATUS" -ne 0 ]; then
    tail -n 5 "$OUT/app.log" >&2
  fi
  exit "$STATUS"
fi

TOOLS=${HULL_CAPTURE_TOOLS:-$HOME/.hull-target-dev/ui-capture}
mkdir -p "$OUT" "$TOOLS"
for t in keys wid park; do
  [ "$TOOLS/$t" -nt "$HERE/$t.swift" ] || swiftc -O -o "$TOOLS/$t" "$HERE/$t.swift"
done

if lsappinfo info -only name "$(lsappinfo front)" | grep -q loginwindow; then
  echo "screen is locked: window buffers are blank until unlock" >&2; exit 3
fi

APP_ENV_ARGS=("HULL_APPEARANCE=$THEME" "HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1")
if [[ "$OPENROUTER_FROM_REPO_ENV" == 1 ]]; then
  APP_ENV_ARGS+=("HULL_CAPTURE_SKIP_DOTENV=1")
fi
if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
  APP_ENV_ARGS+=("${ENV_ARGS[@]}")
fi
APP_ENV_ARGS+=("${APP_COMMAND[@]}")
if [ "${#APP_ARGS[@]}" -gt 0 ]; then
  APP_ENV_ARGS+=("${APP_ARGS[@]}")
fi
env "${APP_ENV_ARGS[@]}" </dev/null >"$OUT/app.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null || true' EXIT
for _ in $(seq 50); do
  WIN=$("$TOOLS/wid" "$PID" | awk 'NR==1{print $1}')
  [ -n "$WIN" ] && break; sleep 0.2
done
[ -n "${WIN:-}" ] || { echo "no window for pid $PID" >&2; exit 4; }

# Size and position the window through Accessibility. It remains in the background.
if [ -n "${HULL_CAPTURE_ORIGIN:-}" ]; then
  IFS=, read -r CAPTURE_X CAPTURE_Y <<<"$HULL_CAPTURE_ORIGIN"
  "$TOOLS/park" "$PID" "$W" "$H" "$CAPTURE_X" "$CAPTURE_Y" || exit 5
else
  "$TOOLS/park" "$PID" "$W" "$H" || exit 5
fi
sleep 1.5

while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    ''|'#'*) ;;
    shot\ *) sleep 0.4; screencapture -o -x -l "$WIN" "$OUT/${line#shot }.png"; echo "$OUT/${line#shot }.png" ;;
    *) # shellcheck disable=SC2086
       "$TOOLS/keys" "$PID" $line ;;
  esac
done <"$SCEN"
