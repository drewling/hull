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
#   HULL_CAPTURE_OFFSCREEN=1 plays the scenario inside the app against a hidden window and reads
#   frames back from the renderer. Needs a binary built with `--features offscreen-capture`.
#   No window, Space, focus or Accessibility involved. Pointer coordinates are window points.
#   Windowed mode clears the four currently recognized offscreen control
#   variables. Those offscreen controls are managed by this script.
#   HULL_CAPTURE_ORIGIN=x,y keeps the window visible for pointer-hover evidence. Without it,
#   the existing off-screen behavior is unchanged.
#
# Requirements: the owner's screen must be unlocked (window buffers are not composited while locked)
# and the calling terminal needs Accessibility permission for System Events. No idle wait.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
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
if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
  for arg in "${ENV_ARGS[@]}"; do
    case "$arg" in
      HULL_CAPTURE_OFFSCREEN=*|HULL_OFFSCREEN_*=*)
        echo "capture mode variables are controlled by capture.sh: $arg" >&2
        exit 2
        ;;
    esac
  done
fi
W=${SIZE%x*} H=${SIZE#*x}
BIN=${HULL_APP_BIN:-/Users/light/.hull-target/debug/hull-app}

if [ "${HULL_CAPTURE_OFFSCREEN:-}" = 1 ]; then
  mkdir -p "$OUT"
  LAUNCH_ARGS=(-u HULL_CAPTURE_OFFSCREEN "HULL_APPEARANCE=$THEME" "HULL_OFFSCREEN_SCENARIO=$SCEN" "HULL_OFFSCREEN_OUT=$OUT"
    "HULL_OFFSCREEN_SIZE=$SIZE")
  if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
    LAUNCH_ARGS+=("${ENV_ARGS[@]}")
  fi
  LAUNCH_ARGS+=("$BIN")
  if [ "${#APP_ARGS[@]}" -gt 0 ]; then
    LAUNCH_ARGS+=("${APP_ARGS[@]}")
  fi
  env "${LAUNCH_ARGS[@]}" </dev/null 2>"$OUT/app.log" &
  PID=$!
  trap 'kill $PID 2>/dev/null || true' EXIT
  # The app quits after the last step. A binary built without the feature ignores the
  # scenario and keeps running, so give up after HULL_CAPTURE_TIMEOUT seconds (default 120).
  for _ in $(seq $((${HULL_CAPTURE_TIMEOUT:-120} * 5))); do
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

TOOLS=${HULL_CAPTURE_TOOLS:-$ROOT/target/ui-capture}
mkdir -p "$OUT" "$TOOLS"
for t in keys wid park; do
  [ "$TOOLS/$t" -nt "$HERE/$t.swift" ] || swiftc -O -o "$TOOLS/$t" "$HERE/$t.swift"
done

if lsappinfo info -only name "$(lsappinfo front)" | grep -q loginwindow; then
  echo "screen is locked: window buffers are blank until unlock" >&2; exit 3
fi

LAUNCH_ARGS=(-u HULL_CAPTURE_OFFSCREEN -u HULL_OFFSCREEN_SCENARIO -u HULL_OFFSCREEN_OUT -u HULL_OFFSCREEN_SIZE
  "HULL_APPEARANCE=$THEME")
if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
  LAUNCH_ARGS+=("${ENV_ARGS[@]}")
fi
LAUNCH_ARGS+=("$BIN")
if [ "${#APP_ARGS[@]}" -gt 0 ]; then
  LAUNCH_ARGS+=("${APP_ARGS[@]}")
fi
env "${LAUNCH_ARGS[@]}" </dev/null >"$OUT/app.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null || true' EXIT
# Size and position the first Accessibility window before resolving its CG window ID.
# CGWindowList order can include a menu-bar window before the actual app window.
if [ -n "${HULL_CAPTURE_ORIGIN:-}" ]; then
  IFS=, read -r CAPTURE_X CAPTURE_Y <<<"$HULL_CAPTURE_ORIGIN"
  "$TOOLS/park" "$PID" "$W" "$H" "$CAPTURE_X" "$CAPTURE_Y" || exit 5
else
  "$TOOLS/park" "$PID" "$W" "$H" || exit 5
fi
sleep 1.5

# AX and CG expose separate window lists. Use exact requested bounds to locate one
# candidate. A missing or ambiguous match is a setup failure, not a reason to guess.
WINDOWS=""
MATCHES=""
for _ in $(seq 25); do
  WINDOWS=$("$TOOLS/wid" "$PID")
  MATCHES=$(printf '%s\n' "$WINDOWS" | awk -v w="$W" -v h="$H" 'NF == 3 && ($2 + 0) == (w + 0) && ($3 + 0) == (h + 0)')
  MATCH_COUNT=$(printf '%s\n' "$MATCHES" | awk 'NF { count++ } END { print count + 0 }')
  [ "$MATCH_COUNT" -eq 1 ] && break
  sleep 0.2
done
[ "${MATCH_COUNT:-0}" -eq 1 ] || {
  echo "expected one $W x $H window for pid $PID; found $MATCH_COUNT matching candidates" >&2
  echo "PID-owned layer-0 windows (id width height):" >&2
  printf '%s\n' "$WINDOWS" >&2
  exit 4
}
read -r WIN WIN_W WIN_H <<<"$MATCHES"
echo "capture window: pid=$PID id=$WIN bounds=${WIN_W}x${WIN_H}"

while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    ''|'#'*) ;;
    shot\ *) sleep 0.4; screencapture -o -x -l "$WIN" "$OUT/${line#shot }.png"; echo "$OUT/${line#shot }.png" ;;
    *) # shellcheck disable=SC2086
       "$TOOLS/keys" "$PID" $line ;;
  esac
done <"$SCEN"
