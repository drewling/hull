# Architecture

How Hull fits together. Rules for writing the code live in [RUST.md](RUST.md), which owns them.
Product intent lives in [GOAL.md](../GOAL.md).

## Crates

```
hull-core  <-  hull-store, hull-providers, hull-mcp, hull-voice  <-  hull-runtime  <-  hull-app
```

The graph and the edge rules are in [RUST.md#layering](RUST.md#layering), enforced by
`scripts/check-deps`. The headless `hull` CLI is a binary inside `hull-runtime`
(`crates/runtime/src/bin/hull.rs`). Each crate README says what it owns and where to start.

## One store, one process

- All operational state is one SQLite file per data dir, owned by `hull-store`. Store is
  synchronous; `hull-runtime` reaches it through `spawn_blocking`.
- One process owns a data dir. A second opener fails on the store lock instead of sharing it.
  Test: `database_symlink_cannot_bypass_an_active_store` (store/tests/coordinator.rs) and
  `concurrent_pipe_reports_lock_before_opening_store` (runtime/tests/pipe_process.rs).
- The schema is fresh data in alpha. `Store::open` resets only a database it can identify as
  Hull's and rejects anything else; see invariant 9.
- Every conversation (Hull chat, project leads, seats, the CLI) runs the one harness in
  `hull-runtime`. A crash loses at most the in-flight turn.

## GPUI is a viewport

`hull-app` renders projections from `Runtime` and submits intent methods back. It holds no
queue, retry policy or orchestration, and never names `hull_store` types. Selection, scroll and
focus are presentation state and never wake a seat. View rules: [RUST.md#gpui](RUST.md#gpui).
Screens and references: [design/ia.md](design/ia.md).

## Safety invariants

Owned by [RUST.md#invariants](RUST.md#invariants); removing one needs the owner. Each row names
the behaviour test that fails if it breaks.

| # | Invariant | Test |
|---|---|---|
| 1 | Writes in one project are serialized | `project_writes_wait_for_each_other_but_not_for_other_projects` (runtime/src/tests/project_file_tools.rs) |
| 2 | File writes are atomic | `failed_write_leaves_the_original_file_untouched` (store/tests/project_mutation.rs) |
| 3 | An unsettled tool call is never re-dispatched | `unsettled_effect_survives_reopen_and_blocks_retry` (store/tests/restart_recovery.rs), `public_runtime_does_not_fallback_after_committing_a_tool_effect` (runtime/tests/route_fallback/stopping.rs) |
| 4 | Secrets stay out of logs, Debug and fetched URLs | `route_debug_redacts_configured_secrets` (providers/src/lib.rs), `fetch_returns_readable_content_without_exposing_query_secrets` (runtime/src/web_fetch/tests.rs) |
| 5 | Project-root and symlink escapes are rejected | `project_file_reads_reject_symlink_targets` (runtime/src/project_apply_patch/tests.rs), `pinned_seat_instruction_cannot_escape_project_root_through_symlink` (runtime/src/prompt_context/tests.rs) |
| 6 | web_fetch pins DNS and blocks local redirects | `fetch_pins_connections_to_the_validated_dns_addresses`, `fetch_stops_a_public_to_loopback_redirect_before_the_second_request` (runtime/src/web_fetch/tests.rs) |
| 7 | Agent-supplied URLs and paths are confirmed and shown without control or bidi characters | `review_link_display_formats_destinations_and_removes_display_controls`, `changed_review_file_identity_suppresses_finder_dispatch` (app/src/decisions_view/detail/review_links.rs) |
| 8 | MCP never reinitializes and replays a call after an expired session | `expired_http_session_fails_the_call_without_reinitializing_or_replaying_it` (mcp/tests/protocol.rs) |
| 9 | Store open never deletes a database it cannot identify as Hull's | `open_does_not_remove_an_unrecognized_database_with_hull_table_names`, `opening_unrecognized_v56_database_preserves_its_contents` (store/src/persistence.rs) |

## Performance budgets

Targets, not measurements. Measure the release app on a recorded host with a real Runtime;
a missing measurement is not a pass, and a miss means investigate, not relabel.

| Metric | Target |
|---|---|
| Cold launch to usable shell | median 500 ms, p95 1,000 ms |
| Main-thread work per demanded frame | p95 5 ms, p99 8.3 ms |
| Scroll at 60 Hz | at most 1% missed frames, no stall over 100 ms |
| Scroll input to visible update | p95 50 ms, p99 100 ms |
| Local command and selection feedback | p95 100 ms, p99 200 ms |
| Extra UI RSS over Runtime | median 64 MiB at 1 idle seat, 128 MiB at 20 active; peak 256 MiB at 100-seat render stress |

Startup and idle RSS at 1 and 10 seats: `crates/runtime/examples/footprint.rs` (the command is in
its doc comment).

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
| 11 Restart, idle shutdown | `runtime/startup_reconciliation.rs`, `runtime/lifecycle.rs`, `store/startup_snapshot/` |
| 12 Voice | `voice`, `app/voice_capture/`, `core/voice.rs` |
| 13 Light footprint | `runtime/examples/footprint.rs`, `mcp` session keys |
| 14 Harness and tools | `runtime/generation_*.rs`, `runtime/tool_dispatch/`, `runtime/project_*.rs`, `runtime/cli/`, `runtime/todo/` |
