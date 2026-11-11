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
BIN=${HULL_APP_BIN:-$HOME/.hull-target-dev/release/hull-app}

if [[ $HAS_ENV_ARGS == 1 ]]; then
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

mkdir -p "$OUT"
# The launchd job is a new process, so reading the scenario from the repo (under ~/Documents) would
# raise a macOS "access files in your Documents folder" prompt. Hand it a copy in the out dir.
[[ -f $SCEN ]] || SCEN="$(dirname "$0")/$SCEN"
cp "$SCEN" "$OUT/scenario.scn"
SCEN=$(cd "$OUT" && pwd)/scenario.scn
APP_ENV_ARGS=("HULL_APPEARANCE=$THEME" "HULL_OFFSCREEN_SCENARIO=$SCEN" "HULL_OFFSCREEN_OUT=$OUT"
  "HULL_OFFSCREEN_SIZE=$SIZE" "HULL_DISABLE_OPENAI_SIWC_KEYCHAIN=1")
if [[ $HAS_ENV_ARGS == 1 ]]; then
  APP_ENV_ARGS+=("${ENV_ARGS[@]}")
fi
APP_ENV_ARGS+=("$BIN")
if [[ $HAS_APP_ARGS == 1 ]]; then
  APP_ENV_ARGS+=("${APP_ARGS[@]}")
fi
# Run the app as a launchd job. Started from an agent's terminal tree it is sent SIGTERM at launch
# (exit 143, empty app.log); a launchd job is outside that tree. Removing the job kills it.
LABEL="hull.capture.$$"
JOB_DIR=$(mktemp -d "${TMPDIR:-/tmp}/hull-capture.XXXXXX")
PLIST="$JOB_DIR/capture.plist"
trap 'launchctl remove "$LABEL" 2>/dev/null || true; rm -f "$PLIST"; rmdir "$JOB_DIR"' EXIT
# submit creates a KeepAlive job and can rerun a completed scenario before the poll sees it exit.
python3 - "$PLIST" "$LABEL" "$OUT" "${APP_ENV_ARGS[@]}" <<'PYTHON'
import plistlib, sys
path, label, output, *arguments = sys.argv[1:]
with open(path, "wb") as stream:
    plistlib.dump({"Label": label, "ProgramArguments": ["/usr/bin/env", *arguments],
                  "RunAtLoad": True, "KeepAlive": False,
                  "StandardOutPath": output + "/app.out",
                  "StandardErrorPath": output + "/app.log"}, stream)
PYTHON
launchctl bootstrap "gui/$(id -u)" "$PLIST"
job_state() { launchctl list | awk -v label="$LABEL" '$3 == label { print $1, $2 }'; }
for _ in $(seq $((${HULL_CAPTURE_TIMEOUT:-300} * 5))); do
  [[ $(job_state) == "- "* ]] && break
  sleep 0.2
done
read -r PID STATUS <<<"$(job_state)"
if [[ $PID != - ]]; then
  echo "app still running: is hull-app built with --features offscreen-capture?" >&2
  exit 6
fi
if [[ $STATUS -ne 0 ]]; then
  tail -n 5 "$OUT/app.log" >&2
fi
exit "$STATUS"
