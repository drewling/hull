# F6 Runtime-only footprint baseline

## Scope and method

This is a Runtime-only measurement, not an installed-app or desktop baseline. It includes one benchmark process, its two-thread Tokio executor, the real `hull-runtime` facade and SQLite-backed `hull-store`, plus an in-process fixture provider. It excludes Hull UI, launcher, MCP servers, and external provider services.

The harness is `crates/runtime/examples/f6_footprint.rs`. Run `cargo run --locked -p hull-runtime --example f6_footprint -- --plan` to print the matrix and `cargo run --release --locked -p hull-runtime --example f6_footprint -- --measure` to measure it in the required release profile. It emits CSV to stdout. The checked-in raw run is `docs/qa/f6-runtime-footprint.csv`.

Each of 0, 1, 5, and 20 seats has idle and active cells, with three separate temporary SQLite projects per cell. Each sample targets a 20-second window and records the actual elapsed wall time used for CPU normalization. Samples run sequentially in fixed order (seat counts 0, 1, 5, 20; idle before active) in one harness process, but each creates and drops a fresh `Store` and `Runtime`; this is not a cold executable-start measurement, and the process RSS may retain allocator pages between samples. The fixed order and retained allocator pages are a run-order confound; the reported three-sample ranges are descriptive, not an isolated per-cell causal comparison. Idle seats are persisted as `Dormant` through the public Runtime idle-reconciliation API after two seconds without activity under a one-second test idle threshold. Active seats are persisted as `Awake`, each has a real task obligation, and the public Generate command is submitted for each seat. The fixture provider streams one text delta, remains active for at least 27 seconds, then completes. The harness waits until every expected provider call has started before beginning the 20-second active measurement window, then verifies no Generate task has finished before the window ends. For zero seats there are no provider calls, so the active-labelled coordinator reference is intentionally equivalent to an idle window.

Startup time is measured on a reopened persisted project, from `Store::open` through `Runtime::new` and one bounded `Runtime::startup_snapshot` read. Project/seat/task provisioning is outside this startup interval. RSS is the benchmark process RSS at the window start and end, in KiB, obtained from macOS `ps`. CPU percentage is the delta in the process's cumulative `ps` CPU time divided by the measured wall-clock time between CPU samples, times 100. This is process-level CPU, not system-wide CPU. The OS CPU-time display is quantized, and three samples are a small descriptive baseline, not a performance guarantee.

## Raw samples

See [`f6-runtime-footprint.csv`](f6-runtime-footprint.csv) for all 24 cell samples. The 0-seat active cell has no active request by definition.

## Summary

Each cell below reports the mean of three samples and the observed minimum-to-maximum range. RSS is mean start-to-end KiB for the 20-second window. CPU is process CPU percent, rounded to three decimals.

| Seats | State | Startup ms, mean (range) | RSS start → end, KiB mean | CPU %, mean (range) |
|---:|---|---:|---:|---:|
| 0 | idle | 1.201 (0.621–2.152) | 9,851 → 9,835 | 0.000 (0.000–0.000) |
| 0 | active-labelled reference | 1.298 (1.011–1.786) | 10,096 → 10,064 | 0.017 (0.000–0.050) |
| 1 | idle | 1.511 (1.289–1.726) | 10,395 → 10,363 | 0.017 (0.000–0.050) |
| 1 | active | 0.970 (0.859–1.099) | 10,859 → 10,827 | 0.000 (0.000–0.000) |
| 5 | idle | 0.872 (0.563–1.042) | 10,923 → 10,891 | 0.017 (0.000–0.050) |
| 5 | active | 0.940 (0.707–1.180) | 11,221 → 11,093 | 0.017 (0.000–0.050) |
| 20 | idle | 0.979 (0.783–1.243) | 11,211 → 11,152 | 0.017 (0.000–0.050) |
| 20 | active | 0.722 (0.522–1.074) | 11,867 → 11,536 | 0.017 (0.000–0.050) |

These are release-profile timings covering Store open, Runtime construction, and one startup snapshot only. They are not OS process launch times. The low/quantized CPU readings reflect a fixture provider that spends the active window awaiting a timer, not a CPU-intensive generation workload. Treat RSS as a sequential same-process Runtime-only reading, not an isolated-process or UI footprint.

Amortized RSS is shown as mean total process RSS divided by seat count. Incremental per-seat RSS is the difference from the same-state zero-seat reference divided by seat count. Values are KiB, start → end of the sample window.

| Seats | State | Mean total RSS per seat, KiB | Increment over zero-seat reference per seat, KiB |
|---:|---|---:|---:|
| 1 | idle | 10,395 → 10,363 | 544 → 528 |
| 5 | idle | 2,185 → 2,178 | 214 → 211 |
| 20 | idle | 561 → 558 | 68 → 66 |
| 1 | active | 10,859 → 10,827 | 763 → 763 |
| 5 | active | 2,244 → 2,219 | 225 → 206 |
| 20 | active | 593 → 577 | 89 → 74 |

## GOAL 13 target coverage

GOAL 13 sets the broad design constraint: adding seats should cost little, memory/process/connection costs should not multiply with every agent, idle seats should be cheap, and footprint should be measured. The specific measurement list and amortized accounting used here (RSS, process count, MCP connections, file descriptors, total and per-seat values at 1/5/20 seats) come from `docs/qa/footprint-baseline.md`, not GOAL 13 itself. GOAL 13 does not define numeric startup-time, idle-RSS, or per-seat-RSS pass/fail thresholds. Therefore these results do not pass or fail a numeric GOAL 13 budget.

| Metric | What these measurements establish | GOAL 13 target status |
|---|---|---|
| Startup | The table reports Store open + Runtime construction + one startup snapshot. It excludes process launch and UI readiness. | No numeric startup target is defined by GOAL 13. Process-cold launch-to-usable-shell is a separate UI target in ADR 0007 and is not measured here. |
| Idle RSS | RSS is sampled for persisted `Dormant` seat workloads and the zero-seat reference. | GOAL 13 defines no absolute idle-RSS cap. This is a Runtime-only baseline candidate, not a pass/fail result, and does not measure released MCP/process resources. |
| Amortized per-seat RSS | The table reports mean total/N and incremental-over-zero-seat/N for idle and active-labelled cells at 1/5/20 seats. | The `footprint-baseline.md` protocol calls for total and amortized per-seat RSS; this report supplies those values. GOAL 13 sets no numeric per-seat budget. Because of fixed sample order and retained allocator pages, they are descriptive only. Process count, MCP reuse, and file descriptors are not measured, so the broader no-multiplication requirement is not established. |

ADR 0007's initial UI-incremental RSS budgets (64 MiB at one idle seat and 128 MiB at 20 active seats) are not comparable to these Runtime-only total-process RSS numbers. The provisional 20% regression trigger in `docs/qa/footprint-baseline.md` is for later comparisons against an accepted same-cell baseline; it is not an absolute GOAL 13 target and this initial run cannot pass or miss it.
