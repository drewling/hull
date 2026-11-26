#!/bin/bash
# Run a signed native app with a caller-owned evidence directory.
set -euo pipefail
if [ "$#" -ne 2 ]; then
  echo "usage: scripts/native-smoke.sh <signed-hull-app> <evidence-directory>" >&2
  exit 2
fi
app=$1
evidence=$2
mkdir "$evidence"
mkdir "$evidence/data"
child=
cleanup() {
  if [ -n "$child" ] && kill -0 "$child" 2>/dev/null; then
    kill "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true
  fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
"$app" --data-dir "$evidence/data" >"$evidence/app.log" 2>&1 &
child=$!
status=0
wait "$child" || status=$?
child=
exit "$status"
