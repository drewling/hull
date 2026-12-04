#!/usr/bin/env python3
"""Reject quality counts above their committed baseline."""

import argparse
import sys
from pathlib import Path


def parse_counts(text: str, source: str) -> dict[str, int]:
    counts = {}
    for number, line in enumerate(text.splitlines(), 1):
        if not line or line.startswith("#"):
            continue
        fields = line.split()
        if len(fields) != 2:
            raise ValueError(f"{source}:{number}: expected '<metric> <count>'")
        key, raw_count = fields
        count = int(raw_count)
        if count < 0 or key in counts:
            raise ValueError(f"{source}:{number}: invalid or duplicate metric {key}")
        counts[key] = count
    return counts


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, default=Path(__file__).with_name("baseline.txt"))
    arguments = parser.parse_args()
    try:
        baseline = parse_counts(arguments.baseline.read_text(), str(arguments.baseline))
        observed = parse_counts(sys.stdin.read(), "stdin")
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 2

    regressions = [
        (key, count, baseline.get(key, 0))
        for key, count in observed.items()
        if count > baseline.get(key, 0)
    ]
    missing = sorted(
        key
        for key in baseline
        if key not in observed and not key.startswith(("file:", "footprint_"))
    )
    for key, count, limit in sorted(regressions):
        print(f"FAIL {key}: {count} > baseline {limit}", file=sys.stderr)
    for key in missing:
        print(f"FAIL missing metric: {key}", file=sys.stderr)
    return bool(regressions or missing)


if __name__ == "__main__":
    raise SystemExit(main())
