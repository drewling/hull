#!/usr/bin/env bash
# Rank test-bearing files in crates/store and crates/runtime by test-body lines.
# Columns: body lines, tests, avg lines/test, asserts/test, raw SQL hits, file.
cd "$(dirname "$0")/.." && python3 - <<'EOF'
import re, glob
rows = []
for crate in ("store", "runtime"):
    for f in glob.glob(f"crates/{crate}/**/*.rs", recursive=True):
        s = open(f, errors="ignore").read()
        ts = list(re.finditer(r"#\[(?:tokio::)?test\]\s*(?:async\s+)?fn\s+\w+", s))
        if len(ts) < 3:
            continue
        starts = [m.start() for m in ts] + [len(s)]
        body = sum(s[starts[i]:starts[i + 1]].count("\n") for i in range(len(ts)))
        asserts = len(re.findall(r"assert(?:_eq|_ne)?!", s))
        tail = s[s.find("#[cfg(test)]"):] if "#[cfg(test)]" in s and "/tests" not in f else s
        sql = len(re.findall(r"SELECT |INSERT INTO|UPDATE \w+ SET|\.execute\(", tail))
        rows.append((body, len(ts), round(body / len(ts)), round(asserts / len(ts), 1), sql, f))
for r in sorted(rows, reverse=True)[:10]:
    print(*r)
EOF
