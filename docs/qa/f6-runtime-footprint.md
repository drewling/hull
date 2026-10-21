# F6 Runtime-only footprint baseline

## Scope and method

This is a Runtime-only measurement, not an installed-app or desktop baseline. It includes one benchmark process, its two-thread Tokio executor, the real `hull-runtime` facade and SQLite-backed `hull-store`, plus an in-process fixture provider. It excludes Hull UI, launcher, MCP servers, and external provider services.

The harness is `crates/runtime/examples/f6_footprint.rs`. Run `cargo run --locked -p hull-runtime --example f6_footprint -- --plan` to print the matrix and `cargo run --locked -p hull-runtime --example f6_footprint -- --measure` to measure it. It emits CSV to stdout. The checked-in raw run is `docs/qa/f6-runtime-footprint.csv`.

Each of 0, 1, 5, and 20 seats has idle and active cells, with three separate temporary SQLite projects per cell. Each sample records a 20-second window. Idle seats are persisted as `Dormant` through the public Runtime idle-reconciliation API after two seconds without activity under a one-second test idle threshold. Active seats are persisted as `Awake`, each has a real task obligation, and the public Generate command is submitted for each seat. The fixture provider streams one text delta, remains active for at least 27 seconds, then completes. The harness waits until every expected provider call has started before beginning the 20-second active measurement window. For zero seats there are no provider calls, so the active-labelled coordinator reference is intentionally equivalent to an idle window.

Startup time is measured on a reopened persisted project, from `Store::open` through `Runtime::new` and one bounded `Runtime::startup_snapshot` read. Project/seat/task provisioning is outside this startup interval. RSS is the benchmark process RSS at the window start and end, in KiB, obtained from macOS `ps`. CPU percentage is the delta in the process's cumulative `ps` CPU time divided by 20 seconds, times 100. This is process-level CPU, not system-wide CPU. The OS CPU-time display is quantized, and three samples are a small descriptive baseline, not a performance guarantee.

## Raw samples

See [`f6-runtime-footprint.csv`](f6-runtime-footprint.csv) for every cell's startup milliseconds, start/end RSS, and CPU percentage. The 0-seat active cell has no active request by definition.

## Summary

_Replace this section with measured medians and observed ranges after the complete matrix run. No values are inferred or estimated._
