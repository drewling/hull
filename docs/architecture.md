# Architecture

How Hull fits together. Rules for writing the code live in [RUST.md](RUST.md), which owns them.
Product intent lives in [GOAL.md](../GOAL.md).

## Crates

```
hull-core  <-  hull-store, hull-providers, hull-mcp, hull-voice  <-  hull-runtime  <-  hull-cli  <-  hull-app (library edge only)
```

The graph and the edge rules are in [RUST.md#layering](RUST.md#layering), enforced by
`scripts/check-deps`. The headless `hull` CLI is the `hull-cli` crate
(`crates/cli/src/main.rs`). With the app open, the app serves CLI commands on `hull.sock` in the data dir (`crates/cli/src/remote.rs`) and the CLI forwards to it, so both run one `execute` path on one Runtime. Each crate README says what it owns and where to start.

## One store, one process

- All operational state is one SQLite file per data dir, owned by `hull-store`. Store is
  synchronous; `hull-runtime` reaches it through `spawn_blocking`.
- One process owns a data dir. A second opener fails on the store lock instead of sharing it.
  Test: `second_process_cannot_open_an_active_store` (store/tests/integration/coordinator.rs).
- The schema is fresh data in alpha. `Store::open` resets only a database it can identify as
  Hull's and rejects anything else; see RUST.md invariant 9.
- Every conversation (Hull chat, project leads, seats, the CLI) runs the one harness in
  `hull-runtime`. A crash loses at most the in-flight turn.

## GPUI is a viewport

`hull-app` renders projections from `Runtime` and submits intent methods back. It holds no
queue, retry policy or orchestration, and never names `hull_store` types. Selection, scroll and
focus are presentation state and never wake a seat. View rules: [RUST.md#gpui](RUST.md#gpui).
Screens and references: [design/ia.md](design/ia.md). Hull keeps its branded spinner animated by default, static for reduced motion and increased contrast; use toolkit widgets elsewhere.

## Safety invariants

The nine invariants and the test guarding each are in [RUST.md#invariants](RUST.md#invariants).

## Performance budgets

Targets, not measurements. Measure the release app on a recorded host with a real Runtime;
a missing measurement is not a pass, and a miss means investigate, not relabel.

| Metric | Target |
|---|---|
| Cold launch to usable shell (alpha) | median under 2 s, no observed startup stall |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Scroll at 60 Hz | at most 1% missed frames, no stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Extra UI RSS over Runtime | median 64 MiB at 1 idle seat, 128 MiB at 20 active; peak 256 MiB at 100-seat render stress |

Startup, idle RSS and idle CPU at 1, 5 and 20 seats: `crates/cli/examples/footprint.rs` (the
command is in its doc comment).

Memory while working: `scripts/measure-seats --periods 3` repeats work and idle periods in one
Runtime process and reports peak and settled RSS beside live heap bytes per period, so retained
allocations are told apart from allocator high-water marks; growth that keeps climbing across
periods in both columns is the thing to investigate before calling it a leak. Adding
`--app --app-rounds 200` opens a scratch store, never Application Support, in the signed Dev
`hull-app` (build it with `scripts/ui-capture/dev.sh build`) with each seat holding a finished run
of that many tool replies, and reports the app's peak from launch, its settled median and its child
processes apart. Compare the app's settled figure minus the Runtime's idle figure at the same seat
count with the "Extra UI RSS over Runtime" row, in like units (`ps` reports KiB). `--app-stream N` streams one reply of N deltas through the app's default seat from a loopback
chat-completions server (loopback `http://127.0.0.1:<port>` is accepted for `chat_completions` routes),
sent with the `hull` CLI over `hull.sock`, and reports idle, peak and settled app RSS. The script does
not drive the windowed app's UI. `--app-ui N` instead plays N cycles of seat switching and opening and closing the file preview
(`UI_CYCLE` in the script) through the Dev app's offscreen scenario driver (`scripts/ui-capture/dev.sh shot`, scratch store) and
reports idle, peak and settled app RSS; the app there has no native window, so it is the same Runtime, store and views without
the window server's share.

App rows also report the app's private physical footprint when macOS supplies it. It is diagnostic
context for clean shared mappings; it does not replace the RSS release budget.

On 2026-12-13, we ran `scripts/measure-seats --app --idle 5 --app-settle 5 --app-seconds 10 --app-stream 300 --app-ui 20 --json`
on an Apple M5 (24 GB, macOS 27.2) with signed Dev binary faa8b250b. Idle RSS medians exclude child processes. The app's
physical footprint was 47 MiB at each seat count.
All figures below are in MiB.

| Idle seats | Runtime RSS | Windowed app RSS | Extra UI RSS |
|---|---:|---:|---:|
| 1 | 14.6 | 113.4 | 98.8 |
| 5 | 14.7 | 113.5 | 98.8 |
| 20 | 14.8 | 113.2 | 98.4 |

Two scratch windows still showed “Starting Hull…” after the runtime attached. Treat the table and the single-stream
readings (113.3 idle, 120.1 during streaming, 120.2 settled) as provisional. The script does not check for a rendered frame.

We repeated the windowed checks on a 1440×960 virtual display at 1×, moving the 1280×800 window there after launch
and checking screenshots after four seconds for a loaded home screen. With 1 and 20 idle seats, median app RSS was
116.8 and 117.0 MiB respectively, or 102.2 MiB above Runtime in both cases. One idle seat exceeded the 64 MiB target
by 38.2 MiB (#7049). A single 300-delta stream measured 116.5 idle, 123.6 peak during streaming and 123.7 settled.
In a separate run, 20 seeded workers each streamed 300 deltas from the loopback fixture via concurrent
`hull seat … send` calls. Median RSS across 72 samples with all streams active was 134.3 MiB, or 119.5 MiB above
the 20-seat idle Runtime, within the 128 MiB target. Display scale affects surface sizes, so compare like displays.

Offscreen preview RSS was 115.4, 128.2 and 128.2 MiB at 20 cycles for idle, peak and settled RSS respectively.
The earlier 60-cycle run measured 115.8, 130.2 and 130.2 MiB.

For attribution (#7049), `vmmap -summary` and `footprint` on signed Dev build 237b50043 measured an idle, windowed app with
an empty store at 113.3 MiB RSS and 47.0 MiB physical footprint. The footprint is a whole-process measurement, while RSS
also includes clean shared mappings. `vmmap` reported major dirty categories including 15.9 MiB of window IOSurface, 15 MiB
of malloc allocations, 4 MiB of GPU buffers and 6 MiB of static data. These categories guide further investigation but do
not establish an exact UI-only allocation or replace the RSS-over-Runtime budget.

On signed Dev build 5a02e7ec6, the idle app with an empty store measured 116 MiB RSS and 47 MiB physical footprint.
`vmmap -v` showed 25 MiB of clean resident app code (`__TEXT`) and 11 MiB of clean mapped files, including 4.3 MiB
for the system SF Symbols catalog. Building the GPUI crates with `opt-level = "s"` saved 1.8 MiB RSS in that test.
We reverted the experiment. #7049 remains open to reduce retained memory and repeat the idle, streaming and preview checks.

On signed Dev build f6b382838, `footprint` and `heap` on an idle app with an empty store showed 16 MB of IOSurface, 15 MB of
small malloc blocks (13.1 MB over about 70,000 allocations, none dominant) and 4 MB of GPU buffers. Setting the window's
`CAMetalLayer` `maximumDrawableCount` to 2 (GPUI uses 3) left RSS at 116 MiB, kept IOSurface at 16 MB and raised the footprint
to 51 MB, so we dropped it. The large shares are window surfaces, system mappings and GPUI internals, so the RSS-over-Runtime row
likely needs a physical-footprint basis; #7049 stays open for that decision.

Separately, the signed 59dfe062d build settled at 139.5 MiB RSS and 74 MiB physical footprint after opening Settings, Inbox
and Hull in an empty scratch window. `footprint -s` attributed 32 MiB to IOSurface. A single run cannot establish a leak.

Long tool-heavy runs (#6921), `measure_seats` release example, one seat, 100 `project.read_file` rounds, tool results of
128 KiB (13.1 MB of results) and 2 KiB: peak live heap bytes 14.3 MB and 1.2 MB, so the loop holds each result once plus about
10% overhead and nothing is dropped; the model still sees every result until compaction. A run with four 1 MiB screenshots
attached to the first message, before the shipped attachment reuse (alpha.29) and after: peak live 8.27 MB and 7.86 MB, wall
about 0.51 s and 0.18 to 0.28 s for the 100 rounds, so attachments are read once per run instead of once per round. The text
runs were unchanged in wall time (0.23 to 0.27 s). The post-tool hook borrows the result from the shared message (no clone of the
owned outcome); `run_post_tool_use_hooks` now also skips encoding the result when no handler matches. `MEASURE_RESULT_BYTES`,
`MEASURE_IMAGES` and `MEASURE_IMAGE_BYTES` size these runs. With the project host context registered in both runs, 100 reads of 128 KiB peaked
at 14.73 MB live without a hook (`MEASURE_HOOK=0`) and 15.00 MB with a command consuming each result (`MEASURE_HOOK=1`).
The latter transcript recorded 100 completed PostToolUse invocations. Use a fresh scratch directory for each run.

## GOAL item to modules

Numbers are the requirement numbers in GOAL.md.

| GOAL | Modules |
|---|---|
| 2 MCP | `mcp`, `runtime/project_mcp_config.rs`, `runtime/tool_dispatch/` |
| 3 Providers, fallback, cost | `providers`, `runtime/provider_*.rs`, `store/usage.rs` |
| 4, 5 UI, seats, chat | `app/shell/`, `app/seat_view/`, `app/transcript/`, `runtime/seat_view/` |
| 6, 9 Work, Hull chat, inbox | `runtime/host_conversation/`, `runtime/project_lead.rs`, `store/decision/`, `app/decisions_view/` |
| 7 Routines | `runtime/routines/`, `runtime/routine_scheduler.rs`, `store/routine/` |
| 8 User model | `core/user_model/`, `store/user_model/`, `app/user_model_view/` |
| 10 Away, briefing | `core/away.rs`, `store/away.rs`, `store/briefing/` |
| 11 Restart, idle shutdown | `store/restart_interrupt.rs`, `runtime/lifecycle.rs` |
| 12 Voice | `voice`, `app/voice_capture/`, `core/voice.rs` |
| 13 Light footprint | `cli/examples/footprint.rs`, `mcp` session keys |
| 14 Harness and tools | `runtime/generation_*.rs`, `runtime/tool_dispatch/`, `runtime/project_*.rs`, `runtime/cli/`, `runtime/todo/` |
