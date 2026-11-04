#!/bin/bash
# Runs the app as a one-shot launchctl job on a scratch data dir. Direct child launches get
# SIGTERM, so seats use this instead. The job has no KeepAlive and expires itself: after
# HULL_LAUNCH_TTL seconds (default 1800) it kills the app and removes its own job.
#
# Usage: launch.sh DATA_DIR [APP_ARGS...]      Env: HULL_APP_BIN (default shared dev build)
# Stop early: launchctl remove <label printed on stdout>
set -euo pipefail

DATA=${1:?usage: launch.sh DATA_DIR [APP_ARGS...]}
shift
case "$DATA" in
  *"/Library/Application Support/Hull"*) echo "launch.sh: use a scratch data dir" >&2; exit 2 ;;
esac
mkdir -p "$DATA"
BIN=${HULL_APP_BIN:-$HOME/.hull-target-dev/release/hull-app}
LABEL=com.hull.capture.$(basename "$DATA").$$
TTL=${HULL_LAUNCH_TTL:-1800}

launchctl submit -l "$LABEL" -o "$DATA/launch.out" -e "$DATA/launch.err" -- \
  /bin/sh -c 'ttl=$0; label=$1; shift; "$@" & pid=$!; (sleep "$ttl"; kill $pid 2>/dev/null) & wait $pid; launchctl remove "$label"' \
  "$TTL" "$LABEL" \
  /usr/bin/env HOME="$HOME" HULL_CAPTURE_SKIP_DOTENV=1 HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1 \
  "$BIN" --data-dir "$DATA" "$@"
echo "$LABEL"
