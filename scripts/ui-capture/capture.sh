#!/usr/bin/env bash
# Offscreen renderer used by scripts/ui-capture/dev.sh shot.
set -euo pipefail

if [[ ${HULL_CAPTURE_OFFSCREEN:-} != 1 ]]; then
  echo "capture.sh: window captures are unsupported; use scripts/ui-capture/dev.sh shot" >&2
  exit 2
fi
if (($# < 4)); then
  echo "usage: capture.sh <out-dir> <light|dark> <width>x<height> <scenario-file> [ENV=VALUE ...] [-- APP_ARGS ...]" >&2
  exit 2
fi

TMPDIR=${TMPDIR:-/tmp}
export TMPDIR
KEYCHAIN_SUFFIX=${HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX:-capture-$$}
OUT=$1 THEME=$2 SIZE=$3 SCEN=$4
shift 4
ENV_ARGS=()
APP_ARGS=()
HAS_ENV_ARGS=0
HAS_APP_ARGS=0
while (($#)); do
  if [[ $1 == -- ]]; then
    shift
    if (($#)); then
      APP_ARGS=("$@")
      HAS_APP_ARGS=1
    fi
    break
  fi
  ENV_ARGS+=("$1")
  HAS_ENV_ARGS=1
  shift
done
BIN=${HULL_APP_BIN:-$HOME/.hull-target-dev/signed/hull-app}

python3 - "${APP_ARGS[@]}" <<'PYTHON'
import os
import sys
from pathlib import Path
args = sys.argv[1:]
try:
    indexes = [i for i, value in enumerate(args) if value == "--data-dir"]
    if len(indexes) != 1:
        raise ValueError("one --data-dir is required")
    index = indexes[0]
    data = Path(args[index + 1]).resolve(strict=True)
except (ValueError, IndexError, OSError):
    sys.exit("capture.sh: one valid --data-dir scratch path is required")
temporary = Path(os.environ.get("TMPDIR", "/tmp")).resolve()
owner = (Path.home() / "Library/Application Support/Hull").resolve()
if temporary not in data.parents or data == temporary or data == owner or owner in data.parents or data in owner.parents:
    sys.exit("capture.sh: --data-dir must be inside TMPDIR and outside Application Support/Hull")
if data.name.split(".", 1)[0] not in {"hull-shot", "hull-recording"} or not (data / ".hull-capture-scratch").is_file():
    sys.exit("capture.sh: --data-dir must be created by dev.sh for this capture")
PYTHON

if [[ $HAS_ENV_ARGS == 1 ]]; then
  for arg in "${ENV_ARGS[@]}"; do
    case "$arg" in
      HULL_KEYCHAIN_SERVICE_SUFFIX=*)
        echo "capture.sh: HULL_KEYCHAIN_SERVICE_SUFFIX is fixed for capture runs" >&2
        exit 2
        ;;
      TMPDIR=*)
        echo "capture.sh: TMPDIR is fixed for capture runs" >&2
        exit 2
        ;;
      HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX=*)
        echo "capture.sh: the capture Keychain suffix is internal" >&2
        exit 2
        ;;
    esac
  done
fi

# Any validly signed com.hull.desktop.app build may be captured, including an ad-hoc candidate build: the
# per-run scratch TMPDIR and Keychain suffix keep the run away from real data and logins.
# Read codesign's whole output before matching: grep -q would close the pipe early and pipefail would
# then fail a correct signature.
SIGNATURE_DETAILS=$(codesign -dv "$BIN" 2>&1 || true)
if ! command -v codesign >/dev/null 2>&1 || ! codesign --verify --strict "$BIN" >/dev/null 2>&1 ||
   ! grep -Fxq 'Identifier=com.hull.desktop.app' <<<"$SIGNATURE_DETAILS"; then
  echo "capture.sh: refusing to launch $BIN: expected a validly signed com.hull.desktop.app" >&2
  exit 7
fi

mkdir -p "$OUT"
# The launchd job is a new process, so reading the scenario from the repo (under ~/Documents) would
# raise a macOS "access files in your Documents folder" prompt. Hand it a copy in the out dir.
[[ -f $SCEN ]] || SCEN="$(dirname "$0")/$SCEN"
cp "$SCEN" "$OUT/scenario.scn"
SCEN=$(cd "$OUT" && pwd)/scenario.scn
APP_ENV_ARGS=(-u HULL_DATA_DIR -u HULL_CAPTURE_CODE_BLOCK -u HULL_CAPTURE_TOOL_ROWS -u HULL_CAPTURE_VIEWER -u HULL_CAPTURE_FAILED_IMAGE -u HULL_CAPTURE_WORK_PLAN -u HULL_CAPTURE_ATTACHMENT_READ_ERROR -u HULL_CAPTURE_ATTACHMENT_PICKER_ERROR -u HULL_CAPTURE_DELEGATION -u HULL_CAPTURE_HOST_DELEGATION -u HULL_CAPTURE_PROJECT_HOME_STATE -u HULL_CAPTURE_PROJECT_OPEN_BUSY_NOTICE
  -u HULL_AWAY_CAPTURE -u HULL_USER_MODEL_CAPTURE_ERROR -u HULL_USER_MODEL_CAPTURE_UPDATE_ERROR -u HULL_INBOX_CAPTURE_STALE
  -u HULL_CAPTURE_AWAY_PAGE_ERROR
  -u HULL_VOICE_CAPTURE -u HULL_VOICE_CAPTURE_ELAPSED_SECONDS -u HULL_INCREASE_CONTRAST
  -u HULL_CAPTURE_RUN_KEYCHAIN_SUFFIX -u TMPDIR
  -u HULL_CAPTURE_SIWC_SETTINGS
  "HULL_APPEARANCE=$THEME" "HULL_OFFSCREEN_SCENARIO=$SCEN" "HULL_OFFSCREEN_OUT=$OUT"
  "HULL_OFFSCREEN_SIZE=$SIZE" "TMPDIR=$TMPDIR" "HULL_KEYCHAIN_SERVICE_SUFFIX=$KEYCHAIN_SUFFIX")
if [[ $HAS_ENV_ARGS == 1 ]]; then
  APP_ENV_ARGS+=("${ENV_ARGS[@]}")
fi
APP_ENV_ARGS+=("$BIN")
if [[ $HAS_APP_ARGS == 1 ]]; then
  APP_ENV_ARGS+=("${APP_ARGS[@]}")
fi
# Run the app as a launchd job. Started from an agent's terminal tree it is sent SIGTERM at launch
# (exit 143, empty app.log); a launchd job is outside that tree. launchd restarts a submitted job
# whenever it exits (at once if it ran 10 s or more), which replayed the scenario, so the job runs the
# app once, records its exit status, then idles until this script removes it.
LABEL="hull.capture.$$"
DONE="$OUT/.exit-status"
rm -f "$DONE"
cleanup_job() {
  # Signal only this invocation's launchd job. Its wrapper forwards termination to the app child.
  launchctl kill SIGTERM "$LABEL" 2>/dev/null || true
  launchctl remove "$LABEL" 2>/dev/null || true
}
trap cleanup_job EXIT
launchctl submit -l "$LABEL" -o "$OUT/app.out" -e "$OUT/app.log" -- /bin/sh -c \
  'done=$1; shift; "$@" & app_pid=$!; trap '\''kill "$app_pid" 2>/dev/null || true; wait "$app_pid" 2>/dev/null || true; exit 143'\'' TERM INT; wait "$app_pid"; status=$?; trap - TERM INT; echo "$status" > "$done"; exec sleep 3600' sh "$DONE" /usr/bin/env "${APP_ENV_ARGS[@]}"
for _ in $(seq $((${HULL_CAPTURE_TIMEOUT:-300} * 5))); do
  [[ -s $DONE ]] && break
  sleep 0.2
done
if [[ ! -s $DONE ]]; then
  echo "app still running: is hull-app built with --features offscreen-capture?" >&2
  exit 6
fi
STATUS=$(<"$DONE")
if [[ $STATUS -ne 0 ]]; then
  tail -n 5 "$OUT/app.log" >&2
fi
exit "$STATUS"
