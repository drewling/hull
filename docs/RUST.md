# Rust and GPUI rules

Build the smallest complete change through an existing seam. Workspace lints
warn locally and CI treats warnings as errors.

## Shape

- Keep code readable without artificial size limits. Split by feature only when it
  improves navigation. Test-only files use `tests.rs`, `tests/*.rs`, or
  `test_support.rs`. Use `name.rs` with `name/`, never new `mod.rs` or `#[path]`.
- Prefer existing types and `pub(crate)`. A new public production API needs a
  second caller. Prefer enums to boolean flags and avoid test-only production APIs.
- Use full-word names. Do not add `hull_` module prefixes, process codes,
  `legacy` paths, or `serde(default)` on persisted-only alpha types.
- Borrow when possible, clone an `Arc` rather than its contents, and avoid
  cloning in loops. Do not put `Rc<RefCell<_>>` in props. Shared mutable state
  is an `Arc<Mutex<_>>` owned by one subsystem.

## Errors and async

- Each library exposes one `thiserror` error boundary. Binaries may use `anyhow`.
  Errors identify the failed provider, server, or path and never expose secrets.
  Provider errors are truncated to 300 characters. Do not pass `Result<_, String>`
  across a crate boundary.
- Production code does not `unwrap`, `expect`, panic, silently discard a Result,
  or index that can panic. Log an ignored Result or document `.ok()` on an update
  to a released GPUI entity. Lint suppressions use `#[expect(..., reason = "...")]`.
- Surface binaries own Tokio runtimes. Libraries receive a handle. Store is
  synchronous and Runtime uses `spawn_blocking`, with read-modify-write in one
  transaction. Locks and `RefCell` guards do not cross `.await`; synchronous
  Store and file I/O never block the UI thread.
- Runs cancel through their `CancellationToken`, task tracker, or owning GPUI
  task. Do not add generation counters, duplicate admission semaphores, or
  operation counters. Use one Runtime event broadcast and re-read snapshots
  after lag. Per-run streams come from their start method, never an event-table poll.
- Child processes, hooks, and MCP inherit the login-shell environment captured
  by `project_shell_environment`. Do not use `env_clear()` or `std::env::set_var`
  elsewhere.

## Layering

Dependencies flow `core <- store/providers/mcp <- runtime <- app/cli` and
`core <- voice <- app/cli`. `scripts/check-deps` permits Runtime to use Voice,
though it has no such dependency today. GPUI, tracing-subscriber, dotenvy, clap,
and anyhow are surface-only.

- Core owns domain records and validation, with no I/O, UI formatting, audio, or
  provider code. Store owns SQLite and the project filesystem work in
  `persistence.rs`. Queried or constrained data is a column, never
  `json_extract`. Runtime owns intent methods, DTOs, run IDs, orchestration, and
  tool dispatch and does not re-export Store types. App owns GPUI entities and
  views, never orchestration, wake dispatch, or retry policy. CLI calls Runtime
  and owns command-line behavior.
- Register host tools through `RuntimeTool` and `ToolRegistration`. The
  `ToolBackend` dispatch variants are deliberately exhaustive, so a new backend
  updates its validation and dispatch handling. Check `supported_host_tool_schema`
  before extending a host-tool JSON schema.
- Behavior tests use Runtime APIs or view actions and
  `hull_runtime::testing::ScriptedProvider`. GPUI tests drive a live
  `VisualTestContext`; avoid sleeps and test-only production state. Tests protect
  user behavior or costly silent failure, not wiring. `#[cfg(test)]` is for
  `mod` and `use` items.
- Transcript records use typed entry kinds, never records that the prompt builder
  later has to filter.

## Machinery

Idempotency keys, revision CAS, ledgers, leases, reconciliation, replay hashes,
generation counters, admission gates, retry state machines, local file caps,
extra channels, and many-state enums need a GOAL item, an observed failure, and
a behavior test that fails without them. `CommandId` is for user commands held
across pending/retry; `expected_revision` is for edits racing agents.

## Invariants

A PR removing one says why.

1. File edits and patches reject changes since the authorized read. Mutation
   serialization is synchronous inside blocking work, never across `.await`.
   See `project_edit_rejects_a_file_changed_after_the_authorized_read`.
2. Writes are atomic and leave the original intact on failure.
   See `failed_write_leaves_original_and_removes_temporary_file`.
3. Restart marks an in-flight run Interrupted, preserves its transcript, and
   never automatically replays a tool call. Covered by
   `restart_mid_tool_marks_run_interrupted_without_changing_transcript` and
   `restart_does_not_replay_unconfirmed_rename_over_a_newer_edit`.
4. Secrets never reach transcripts, logs, Debug output, or web-fetch headers.
   `route_debug_redacts_configured_secrets` and
   `fetch_returns_readable_content_without_exposing_query_secrets` cover this.
5. File tools use OS-user paths in alpha. Any project-root restriction must
   reject canonical-root and symlink escapes.
   `project_file_tools_accept_parent_absolute_and_symlink_paths` covers the
   current default.
6. Web fetch pins DNS and rejects local redirects.
   `fetch_pins_connections_to_the_validated_dns_addresses` and
   `fetch_stops_a_public_to_loopback_redirect_before_the_second_request` cover this.
7. Agent-supplied paths and URLs open only on user action. Links allow HTTP(S),
   reject control or bidi characters, and executable paths are refused.
   `local_link_rejects_controls_and_decodes_relative_paths` and
   `system_open_refuses_executables_and_symlinks_to_them` cover this.
8. MCP never reinitializes and replays a call after session expiry.
   `expired_http_session_fails_the_call_without_reinitializing_or_replaying_it`
   covers this.
9. Store never deletes an unrecognized database. A recognized prior schema is
   preserved as a backup before reset.
   `opening_an_unrecognized_database_keeps_its_contents` covers this.

## GPUI

- `render` only reads state. It does not create entities, mutate globals, theme,
  or title, increment counters, read the environment, or start work. Views own
  their tasks, focus, and loading state, emitting events instead of holding a
  shell `WeakEntity`. The app root is a thin workspace with one entity per destination.
- Use contextual `actions!` and `KeyBinding`, never raw key matching outside
  inputs. Theme is the `hull_theme` GPUI global. Read environment and argv once
  in `main.rs` and the offscreen capture module.
- Use shared components and theme tokens. Hand-rolled controls need a documented
  toolkit gap. Hull and seat chat share the transcript renderer.
