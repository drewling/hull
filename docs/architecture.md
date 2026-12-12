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
not drive seat switching or closing previews: those need UI input, so measure them by hand in the Dev
build and record the machine, commit and load next to the numbers.

Measured 2026-12-12 on the signed Dev app at one seat, 300 deltas over about 6 s: idle 94 to 114 MB
(two launches), peak while streaming 105 to 121 MB, settled 102 to 122 MB. Against the Runtime's
13.5 MB idle (`scripts/measure-seats.baseline.json`) that is roughly 80 to 108 MB extra, over the
64 MiB median target; streaming itself added about 7 to 11 MB and settled back near the peak. Seat
switching, preview closing and 20 seats were not measured.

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
