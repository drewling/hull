# F6 Runtime-only footprint baseline

## Scope and method

This is a Runtime-only measurement, not an installed-app or desktop baseline. It includes one benchmark process, its two-thread Tokio executor, the real `hull-runtime` facade and SQLite-backed `hull-store`, plus an in-process fixture provider. It excludes Hull UI, launcher, MCP servers, and external provider services.

The harness is `crates/runtime/examples/f6_footprint.rs`. Run `cargo run --locked -p hull-runtime --example f6_footprint -- --plan` to print the matrix and `cargo run --locked -p hull-runtime --example f6_footprint -- --measure` to measure it. It emits CSV to stdout. The checked-in raw run is `docs/qa/f6-runtime-footprint.csv`.

Each of 0, 1, 5, and 20 seats has idle and active cells, with three separate temporary SQLite projects per cell. Each sample records a 20-second window. Samples run sequentially in one harness process, but each creates and drops a fresh `Store` and `Runtime`; this is not a cold executable-start measurement, and the process RSS may retain allocator pages between samples. Idle seats are persisted as `Dormant` through the public Runtime idle-reconciliation API after two seconds without activity under a one-second test idle threshold. Active seats are persisted as `Awake`, each has a real task obligation, and the public Generate command is submitted for each seat. The fixture provider streams one text delta, remains active for at least 27 seconds, then completes. The harness waits until every expected provider call has started before beginning the 20-second active measurement window. For zero seats there are no provider calls, so the active-labelled coordinator reference is intentionally equivalent to an idle window.

Startup time is measured on a reopened persisted project, from `Store::open` through `Runtime::new` and one bounded `Runtime::startup_snapshot` read. Project/seat/task provisioning is outside this startup interval. RSS is the benchmark process RSS at the window start and end, in KiB, obtained from macOS `ps`. CPU percentage is the delta in the process's cumulative `ps` CPU time divided by 20 seconds, times 100. This is process-level CPU, not system-wide CPU. The OS CPU-time display is quantized, and three samples are a small descriptive baseline, not a performance guarantee.

## Raw samples

See [`f6-runtime-footprint.csv`](f6-runtime-footprint.csv) for all 24 cell samples. The 0-seat active cell has no active request by definition.

## Summary

Each cell below reports the mean of three samples and the observed minimum-to-maximum range. RSS is mean start-to-end KiB for the 20-second window. CPU is process CPU percent, rounded to three decimals.

| Seats | State | Startup ms, mean (range) | RSS start → end, KiB mean | CPU %, mean (range) |
|---:|---|---:|---:|---:|
| 0 | idle | 1.892 (1.562–2.358) | 11,941 → 11,893 | 0.000 (0.000–0.000) |
| 0 | active-labelled reference | 1.404 (0.946–2.291) | 12,155 → 12,091 | 0.000 (0.000–0.000) |
| 1 | idle | 1.504 (1.275–1.744) | 12,613 → 12,549 | 0.000 (0.000–0.000) |
| 1 | active | 1.560 (1.265–1.868) | 13,205 → 13,141 | 0.033 (0.000–0.050) |
| 5 | idle | 1.444 (1.132–1.988) | 13,264 → 13,200 | 0.017 (0.000–0.050) |
| 5 | active | 1.448 (1.327–1.660) | 13,659 → 13,392 | 0.017 (0.000–0.050) |
| 20 | idle | 1.432 (1.368–1.489) | 13,525 → 13,392 | 0.033 (0.000–0.050) |
| 20 | active | 0.904 (0.897–0.907) | 14,544 → 13,717 | 0.000 (0.000–0.000) |

These timings cover Store open, Runtime construction, and one startup snapshot only. They are not OS process launch times. The low/quantized CPU readings reflect a fixture provider that spends the active window awaiting a timer, not a CPU-intensive generation workload. Treat RSS as a sequential same-process Runtime-only reading, not an isolated-process or UI footprint. The benchmark completed all 24 windows in 568.9 seconds (9 minutes 28.9 seconds), within the 15-minute budget.
