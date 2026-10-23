#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP_BIN="${HULL_APP_BIN:-$ROOT/target/release/hull-app}"
OUT_DIR="${HULL_MEASURE_DIR:-$ROOT/target/u0-measurements}"
mkdir -p "$OUT_DIR"

usage() {
    cat <<'EOF'
Usage:
  measure-u0-fixtures.sh launch [csv]
  measure-u0-fixtures.sh rss <pid> [seconds] [csv]
  measure-u0-fixtures.sh scroll <pid> [seconds] [trace-path]

`launch` starts Hull in explicit 1,000-seat capture-fixture mode using a scratch
data directory, then asks the operator to mark when the useful shell is visible.
`rss` samples one process's resident set size once per second. `scroll` attaches
Instruments' Metal System Trace template while the operator scrolls the roster.
EOF
}

monotonic_ns() {
    python3 -c 'import time; print(time.monotonic_ns())'
}

case "${1:-}" in
    launch)
        csv="${2:-$OUT_DIR/launch.csv}"
        if [[ ! -x "$APP_BIN" ]]; then
            echo "Missing executable: $APP_BIN" >&2
            echo "Build first: cargo build --release -p hull-app" >&2
            exit 1
        fi
        capture_data="$OUT_DIR/capture-data"
        mkdir -p "$capture_data"
        start_ns="$(monotonic_ns)"
        "$APP_BIN" --capture-fixture populated --seat-count 1000 --data-dir "$capture_data" \
            >"$OUT_DIR/hull-app.log" 2>&1 &
        pid=$!
        spawn_ns="$(monotonic_ns)"
        printf 'Launched fixture app pid=%s. Press Return as soon as the populated shell is visible and usable.\n' "$pid"
        IFS= read -r _
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "Launch failed: process $pid exited before the visible-shell marker; no success row recorded." >&2
            exit 1
        fi
        visible_ns="$(monotonic_ns)"
        since_spawn_ms=$(( (visible_ns - spawn_ns) / 1000000 ))
        if (( since_spawn_ms < 100 )); then
            echo "Launch marker rejected: only ${since_spawn_ms} ms elapsed after spawn (minimum 100 ms); no success row recorded." >&2
            exit 1
        fi
        elapsed_ms=$(( (visible_ns - start_ns) / 1000000 ))
        if [[ ! -e "$csv" ]]; then
            printf 'launch_monotonic_ns,pid,visible_marker_elapsed_ms,marker_kind\n' >"$csv"
        fi
        printf '%s,%s,%s,operator-visible-shell\n' "$start_ns" "$pid" "$elapsed_ms" >>"$csv"
        printf 'Recorded %s ms operator-marked launch-to-useful-shell proxy in %s\n' "$elapsed_ms" "$csv"
        printf 'Process remains open. Use its pid for rss and scroll modes.\n'
        ;;
    rss)
        pid="${2:?Usage: $0 rss <pid> [seconds] [csv]}"
        seconds="${3:-60}"
        csv="${4:-$OUT_DIR/rss-$pid.csv}"
        [[ "$seconds" =~ ^[1-9][0-9]*$ ]] || { echo 'seconds must be a positive integer' >&2; exit 2; }
        kill -0 "$pid" 2>/dev/null || { echo "No process with pid $pid" >&2; exit 1; }
        printf 'sample_monotonic_ns,pid,rss_kib\n' >"$csv"
        for ((sample = 0; sample < seconds; sample++)); do
            rss_kib="$(ps -o rss= -p "$pid" | tr -d ' ')"
            [[ -n "$rss_kib" ]] || { echo "Process $pid exited during sampling" >&2; exit 1; }
            printf '%s,%s,%s\n' "$(monotonic_ns)" "$pid" "$rss_kib" >>"$csv"
            sleep 1
        done
        echo "Recorded $seconds RSS samples in $csv (RSS is total process RSS, not UI-incremental RSS)."
        ;;
    scroll)
        pid="${2:?Usage: $0 scroll <pid> [seconds] [trace-path]}"
        seconds="${3:-60}"
        trace="${4:-$OUT_DIR/scroll-$pid.trace}"
        [[ "$seconds" =~ ^[1-9][0-9]*$ ]] || { echo 'seconds must be a positive integer' >&2; exit 2; }
        kill -0 "$pid" 2>/dev/null || { echo "No process with pid $pid" >&2; exit 1; }
        command -v xcrun >/dev/null || { echo 'xcrun is required for Instruments capture' >&2; exit 1; }
        echo "Recording Metal System Trace for $seconds seconds. Scroll the full 1,000-seat roster in alternating directions."
        xcrun xctrace record --template 'Metal System Trace' --attach "$pid" \
            --time-limit "${seconds}s" --output "$trace"
        echo "Trace saved to $trace. Analyze per-frame hitch/deadline evidence in Instruments; do not report average FPS as frame-time proof."
        ;;
    -h|--help|help)
        usage
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
