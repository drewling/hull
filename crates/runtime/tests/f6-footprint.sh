#!/bin/sh
# F6 GOAL 13 runner scaffold. It emits a cell plan only; it never invents measurements.
# The real Runtime launch, ready barrier, instrumentation, and teardown contract is not merged.
set -eu

if [ "${1:-}" = "--plan" ]; then
    printf 'seat_count,state,samples\n'
    printf '0,coordinator_reference,5\n'
    for seats in 1 5 20; do
        printf '%s,idle,5\n' "$seats"
        printf '%s,active,5\n' "$seats"
    done
    exit 0
fi

cat >&2 <<'EOF'
F6 footprint measurement was not run. The merged production Runtime launch/ready/teardown and
instrumentation contract is not available yet. This scaffold will not substitute a mock Runtime,
create placeholder zeros, or label missing instrumentation as a passing measurement.
Use --plan to print the required zero-seat reference and six cells with five samples each.
EOF
exit 2
