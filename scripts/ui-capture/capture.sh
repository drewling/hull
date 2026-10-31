#!/usr/bin/env bash
# Capture native Hull screenshots. The ordinary path does not steal focus; the explicit isolated-proof
# path verifies and activates only its pinned disposable app before guarded PID-targeted input.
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
#   HULL_CAPTURE_ORIGIN=x,y keeps the window visible for pointer-hover evidence. Without it,
#   the existing off-screen behavior is unchanged.
#   HULL_CAPTURE_ACTIVATE_PID=1 enables the isolated native-proof path. It requires a pinned SHA-256,
#   a fresh regular-file --data-dir under ~/.jcode/scratch, HULL_CAPTURE_ORIGIN, and an explicit hold.
#   `hold` in a scenario pauses after the screenshot until SIGUSR1 is sent to this script's PID.
#   `click-image-from-output` reads one measured click-image token from OUT/retry-click.scn after the hold.
#   `click-image:x,y:rx,ry,rw,rh` uses screenshot-pixel coordinates and measured button bounds; its
#   click is sent only after live PID/argv/window/bounds/frontmost/focus checks pass again.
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
W=${SIZE%x*} H=${SIZE#*x}
BIN=${HULL_APP_BIN:-/Users/light/.hull-target/debug/hull-app}

if [ -n "${HULL_CAPTURE_ACTIVATE_PID:-}" ] && [ "${HULL_CAPTURE_ACTIVATE_PID}" != 1 ]; then
  echo "HULL_CAPTURE_ACTIVATE_PID must be unset or exactly 1" >&2; exit 3
fi
if [ "${HULL_CAPTURE_ACTIVATE_PID:-}" = 1 ] && [ "${HULL_CAPTURE_OFFSCREEN:-}" = 1 ]; then
  echo "isolated proof mode cannot be combined with offscreen capture" >&2; exit 3
fi

if [ "${HULL_CAPTURE_OFFSCREEN:-}" = 1 ]; then
  mkdir -p "$OUT"
  LAUNCH_ARGS=("HULL_APPEARANCE=$THEME" "HULL_OFFSCREEN_SCENARIO=$SCEN" "HULL_OFFSCREEN_OUT=$OUT"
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
mkdir -p "$TOOLS"
for t in keys wid park preflight; do
  [ "$TOOLS/$t" -nt "$HERE/$t.swift" ] || swiftc -O -o "$TOOLS/$t" "$HERE/$t.swift"
done

FOCUSED_PROOF=0
if [ "${HULL_CAPTURE_ACTIVATE_PID:-}" = 1 ]; then
  FOCUSED_PROOF=1
  [ -n "${HULL_CAPTURE_ORIGIN:-}" ] || { echo "focused proof mode requires HULL_CAPTURE_ORIGIN=x,y" >&2; exit 3; }
  [[ "$HULL_CAPTURE_ORIGIN" =~ ^-?[0-9]+,-?[0-9]+$ ]] || { echo "HULL_CAPTURE_ORIGIN must be integer screen points x,y" >&2; exit 3; }
  [ "${#ENV_ARGS[@]}" -eq 0 ] || { echo "focused proof mode does not accept extra launch environment overrides" >&2; exit 3; }
  [ -n "${HULL_APP_BIN:-}" ] || { echo "focused proof mode requires an explicit HULL_APP_BIN" >&2; exit 3; }
  [ "${#APP_ARGS[@]}" -eq 2 ] && [ "${APP_ARGS[0]}" = "--data-dir" ] || {
    echo "focused proof mode requires exactly --data-dir <fresh scratch file>" >&2; exit 3;
  }
  DATA_DIR=${APP_ARGS[1]}
  case "$BIN" in /*) ;; *) echo "HULL_APP_BIN must be an absolute path" >&2; exit 3 ;; esac
  case "$DATA_DIR" in /*) ;; *) echo "--data-dir must be an absolute path" >&2; exit 3 ;; esac
  [ -f "$DATA_DIR" ] && [ ! -L "$DATA_DIR" ] || { echo "--data-dir must be a regular, non-symlink fault file" >&2; exit 3; }
  [ -n "${HULL_CAPTURE_EXPECTED_SHA256:-}" ] || { echo "focused proof mode requires HULL_CAPTURE_EXPECTED_SHA256" >&2; exit 3; }
  [[ "$HULL_CAPTURE_EXPECTED_SHA256" =~ ^[0-9a-fA-F]{64}$ ]] || { echo "invalid expected SHA-256" >&2; exit 3; }
  SCRATCH_ROOT="$HOME/.jcode/scratch"
  SCRATCH_ROOT_REAL=$(cd "$SCRATCH_ROOT" 2>/dev/null && pwd -P) || { echo "scratch root is unavailable" >&2; exit 3; }
  DATA_PARENT_REAL=$(cd "$(dirname "$DATA_DIR")" 2>/dev/null && pwd -P) || { echo "data-dir parent is unavailable" >&2; exit 3; }
  [ ! -e "$OUT" ] && [ ! -L "$OUT" ] || { echo "focused proof output directory must be new and unused" >&2; exit 3; }
  OUT_PARENT_REAL=$(cd "$(dirname "$OUT")" 2>/dev/null && pwd -P) || { echo "output parent is unavailable" >&2; exit 3; }
  case "$DATA_PARENT_REAL/" in
    "$SCRATCH_ROOT_REAL/"*) ;;
    *) echo "--data-dir must be inside ~/.jcode/scratch" >&2; exit 3 ;;
  esac
  [ "$DATA_PARENT_REAL" != "$SCRATCH_ROOT_REAL" ] || { echo "--data-dir must be inside a unique scratch subdirectory" >&2; exit 3; }
  case "$OUT_PARENT_REAL/" in
    "$SCRATCH_ROOT_REAL/"*) ;;
    *) echo "focused proof output must be inside ~/.jcode/scratch" >&2; exit 3 ;;
  esac
  [ "$OUT_PARENT_REAL" = "$DATA_PARENT_REAL" ] || { echo "output and fault fixture must share one unique scratch run directory" >&2; exit 3; }
  [[ "$BIN" != *[[:space:]]* && "$DATA_DIR" != *[[:space:]]* ]] || { echo "focused proof paths must not contain whitespace" >&2; exit 3; }
  for arg in "${APP_ARGS[@]}"; do
    [[ "$arg" != *[[:space:]]* ]] || { echo "focused proof argv must not contain whitespace" >&2; exit 3; }
  done
  ACTUAL_SHA256=$(shasum -a 256 "$BIN" | awk '{print $1}') || { echo "could not hash proof binary" >&2; exit 3; }
  [ "$ACTUAL_SHA256" = "$HULL_CAPTURE_EXPECTED_SHA256" ] || { echo "proof binary SHA-256 does not match the pin" >&2; exit 3; }
  codesign --verify --strict "$BIN" >/dev/null 2>&1 || { echo "proof binary signature verification failed" >&2; exit 3; }
  EXPECTED_ARGV="$BIN --data-dir $DATA_DIR"
  export HULL_CAPTURE_ACTIVATE_PID=1 HULL_CAPTURE_EXPECTED_COMMAND="$EXPECTED_ARGV"
fi

if ! FRONT_ASN=$(lsappinfo front 2>/dev/null); then
  echo "could not determine the front application; refusing to launch" >&2; exit 3
fi
if ! printf '%s\n' "$FRONT_ASN" | awk '
  NR != 1 { exit 1 }
  /^ASN:0x[[:xdigit:]]+-0x[[:xdigit:]]+:$/ { valid = 1 }
  END {
    if (NR != 1 || valid != 1) exit 1
  }
'; then
  echo "front application identifier is malformed; refusing to launch" >&2; exit 3
fi
if ! FRONT_INFO=$(lsappinfo info -only name "$FRONT_ASN" 2>/dev/null); then
  echo "could not read front application state; refusing to launch" >&2; exit 3
fi
if ! FRONT_NAME=$(printf '%s\n' "$FRONT_INFO" | awk -v expected_asn="$FRONT_ASN" '
  function reject() {
    invalid = 1
    exit 1
  }
  NR == 1 {
    header = $0
    sub(/[ \t]+$/, "", header)
    if (substr(header, 1, 1) != "\"") reject()
    close_quote = index(substr(header, 2), "\" ASN:")
    if (close_quote <= 1) reject()
    close_quote++
    name = substr(header, 2, close_quote - 2)
    if (name == "" || index(name, "\"") || name ~ /[[:cntrl:]]/) reject()
    remainder = substr(header, close_quote + 2)
    marker = " (in front)"
    if (length(remainder) <= length(marker) ||
        substr(remainder, length(remainder) - length(marker) + 1) != marker) reject()
    reported_asn = substr(remainder, 1, length(remainder) - length(marker))
    if (reported_asn != expected_asn) reject()
    valid = 1
    next
  }
  {
    line = $0
    sub(/[ \t]+$/, "", line)
    if (line ~ /^"[^"]+" ASN:/) reject()
  }
  END {
    if (invalid || NR < 1 || valid != 1 || name == "") exit 1
    print name
  }
'); then
  echo "front application name is missing or malformed; refusing to launch" >&2; exit 3
fi
if ! FRONT_NAME_LOWER=$(printf '%s' "$FRONT_NAME" | tr '[:upper:]' '[:lower:]'); then
  echo "could not normalize front application state; refusing to launch" >&2; exit 3
fi
case "$FRONT_NAME_LOWER" in
  *loginwindow*|*screensaverengine*|*securityagent*|*lockscreen*|*"lock screen"*|*"screen saver"*)
    echo "screen is locked or at the login screen: window buffers may be blank; refusing to launch" >&2; exit 3 ;;
esac

if [ "$FOCUSED_PROOF" -eq 1 ]; then
  mkdir "$OUT"
else
  mkdir -p "$OUT"
fi

LAUNCH_ARGS=("HULL_APPEARANCE=$THEME")
if [ "${#ENV_ARGS[@]}" -gt 0 ]; then
  LAUNCH_ARGS+=("${ENV_ARGS[@]}")
fi
LAUNCH_ARGS+=("$BIN")
if [ "${#APP_ARGS[@]}" -gt 0 ]; then
  LAUNCH_ARGS+=("${APP_ARGS[@]}")
fi
env "${LAUNCH_ARGS[@]}" </dev/null >"$OUT/app.log" 2>&1 &
PID=$!
cleanup() {
  if [ -z "${PID:-}" ]; then return; fi
  if [ "$FOCUSED_PROOF" -eq 1 ]; then
    PROCESS_STATE=$(/bin/ps -p "$PID" -o stat= 2>/dev/null | tr -d '[:space:]' || true)
    CURRENT_COMMAND=$(/bin/ps -p "$PID" -o command= -ww 2>/dev/null | tr -d '\n' || true)
    if [ -z "$PROCESS_STATE" ] || [[ "$PROCESS_STATE" == Z* ]]; then
      wait "$PID" 2>/dev/null || true
      echo "verified shutdown: proof pid=$PID was already exited"
      return
    fi
    if [ "$CURRENT_COMMAND" != "$EXPECTED_ARGV" ]; then
      echo "shutdown skipped: pid=$PID no longer has the verified proof argv" >&2
      return
    fi
    kill "$PID" 2>/dev/null || true
    for _ in $(seq 50); do
      PROCESS_STATE=$(/bin/ps -p "$PID" -o stat= 2>/dev/null | tr -d '[:space:]' || true)
      if [ -z "$PROCESS_STATE" ] || [[ "$PROCESS_STATE" == Z* ]]; then
        wait "$PID" 2>/dev/null || true
        echo "verified shutdown: proof pid=$PID exited after SIGTERM"
        return
      fi
      sleep 0.1
    done
    echo "shutdown unconfirmed: proof pid=$PID is still running; no other process was signaled" >&2
  elif kill -0 "$PID" 2>/dev/null; then
    kill "$PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT
RESUME_CAPTURE=0
trap 'RESUME_CAPTURE=1' USR1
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

if [ "$FOCUSED_PROOF" -eq 1 ]; then
  WINDOW_ROWS=$("$TOOLS/wid" "$PID")
  [ "$(printf '%s\n' "$WINDOW_ROWS" | awk 'NF { count++ } END { print count+0 }')" -eq 1 ] || {
    echo "focused proof requires exactly one layer-0 window" >&2; exit 4;
  }
  read -r WIN WINDOW_X WINDOW_Y WINDOW_W WINDOW_H <<<"$WINDOW_ROWS"
  printf 'verified launch: pid=%s argv=%s data-dir=%s sha256=%s\n' "$PID" "$EXPECTED_ARGV" "$DATA_DIR" "$ACTUAL_SHA256"
  export HULL_CAPTURE_WINDOW_ID="$WIN"
  "$TOOLS/preflight" "$PID" "$WIN" "$EXPECTED_ARGV" identity || exit 4
  "$TOOLS/preflight" "$PID" "$WIN" "$EXPECTED_ARGV" activate || exit 4
  export HULL_CAPTURE_LAST_BOUNDS="$WINDOW_X,$WINDOW_Y,$WINDOW_W,$WINDOW_H"
  echo "capture hold controller pid=$$ window=$WIN bounds=$HULL_CAPTURE_LAST_BOUNDS"
fi

capture_shot() {
  local name="$1"
  local path="$OUT/$name.png"
  if [ "$FOCUSED_PROOF" -eq 1 ]; then
    "$TOOLS/preflight" "$PID" "$WIN" "$EXPECTED_ARGV" focused || exit 7
    local before after
    before=$("$TOOLS/wid" "$PID" | awk -v id="$WIN" '$1 == id { print; found++ } END { if (found != 1) exit 1 }') || {
      echo "could not read the target window bounds before capture" >&2; exit 7;
    }
    sleep 0.4
    screencapture -o -x -l "$WIN" "$path"
    after=$("$TOOLS/wid" "$PID" | awk -v id="$WIN" '$1 == id { print; found++ } END { if (found != 1) exit 1 }') || {
      echo "could not read the target window bounds after capture" >&2; exit 7;
    }
    [ "$before" = "$after" ] || { echo "window bounds changed during screenshot; discard it" >&2; exit 7; }
    read -r _ WINDOW_X WINDOW_Y WINDOW_W WINDOW_H <<<"$after"
    export HULL_CAPTURE_LAST_SHOT="$path"
    export HULL_CAPTURE_LAST_BOUNDS="$WINDOW_X,$WINDOW_Y,$WINDOW_W,$WINDOW_H"
    echo "shot=$path window=$WIN bounds=$HULL_CAPTURE_LAST_BOUNDS"
  else
    sleep 0.4
    screencapture -o -x -l "$WIN" "$path"
    echo "$path"
  fi
}

while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    ''|'#'*) ;;
    shot\ *) capture_shot "${line#shot }" ;;
    hold)
      [ "$FOCUSED_PROOF" -eq 1 ] || { echo "hold requires HULL_CAPTURE_ACTIVATE_PID=1" >&2; exit 3; }
      echo "held pid=$$ app-pid=$PID window=$WIN; inspect the fresh shot, repair only its scratch data-dir, then send SIGUSR1 to pid $$"
      while [ "$RESUME_CAPTURE" -eq 0 ]; do
        CURRENT_COMMAND=$(/bin/ps -p "$PID" -o command= -ww 2>/dev/null | tr -d '\n' || true)
        [ "$CURRENT_COMMAND" = "$EXPECTED_ARGV" ] || { echo "verified proof process exited or changed argv while held" >&2; exit 7; }
        sleep 0.2 || true
      done
      RESUME_CAPTURE=0
      "$TOOLS/preflight" "$PID" "$WIN" "$EXPECTED_ARGV" focused || exit 7
      ;;
    click-image-from-output)
      [ "$FOCUSED_PROOF" -eq 1 ] || { echo "click-image-from-output requires HULL_CAPTURE_ACTIVATE_PID=1" >&2; exit 3; }
      CLICK_FILE="$OUT/retry-click.scn"
      [ -f "$CLICK_FILE" ] && [ ! -L "$CLICK_FILE" ] || { echo "write one measured click-image token to $CLICK_FILE while held" >&2; exit 7; }
      [ "$(awk 'END { print NR+0 }' "$CLICK_FILE")" -eq 1 ] || { echo "retry-click.scn must contain exactly one line" >&2; exit 7; }
      IFS= read -r CLICK_TOKEN < "$CLICK_FILE" || true
      [[ "$CLICK_TOKEN" == click-image:* ]] || { echo "retry-click.scn must contain one click-image token" >&2; exit 7; }
      "$TOOLS/keys" "$PID" "$CLICK_TOKEN"
      ;;
    *) # shellcheck disable=SC2086
       "$TOOLS/keys" "$PID" $line ;;
  esac
done <"$SCEN"
