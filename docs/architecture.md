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

Measured 2026-12-12 on an Apple M5, 24 GB, macOS 27.2, signed Dev build of db87df67c, one seat, a busy host (load 4 to 20):
streaming 300 deltas over about 6 s in the windowed app: idle 92 to 114 MB, peak 105 to 121 MB, settled 102 to 122 MB. Seat
switching and preview open/close, offscreen: 20 cycles idle 116.5, peak 129.3, settled 129.3 MB; 60 cycles idle 116.7, peak
131.5, settled 131.5 MB, so more cycles added about 2 MB and no growth that keeps climbing. Against the Runtime's 14.6 MB idle
that is roughly 80 to 102 MB extra, over the 64 MiB median target (a miss to investigate, not a pass); streaming itself added
7 to 15 MB, and switching and previews about 13 MB over idle.

Attribution (#7049), same host, signed Dev build of 9671567c1, windowed app idle on a scratch store (`vmmap -summary`,
`footprint <pid>`): `ps` RSS 110 MB but physical footprint 47 MB (peak 93.5 MB at launch). RSS counts about 60 MB of clean,
shared system-library and binary pages (`__AUTH_CONST` 30 MB, `__DATA_CONST` 19 MB, `__DATA` 8 MB) that the footprint does not
charge to Hull. Dirty memory: window IOSurface 16 MB (the drawable, set by window size), malloc 15 MB, GPU buffers 4 MB, static
data about 6 MB. Against the Runtime's 14.5 MB idle the footprint adds about 33 MB, under the 64 MiB target; the RSS figure
(`measure-seats --app`: 113.9 MB settled at 1, 5 and 20 seats, so seats add no measurable idle UI memory) overstates the cost by
the shared pages. Nothing retained was large enough to remove without losing behavior, so no code changed; judge the target
by physical footprint and keep RSS only to compare builds.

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
