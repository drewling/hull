# Rust and GPUI rules

Each rule names its check. "ratchet" means a `scripts/check` count that may only go down;
"deny" means a workspace lint that fails CI now.

## Size
- Production file: at most 600 lines, counted before a trailing inline `#[cfg(test)] mod tests {`.
  Check: `files_over_600` ratchet.
- An inline test module over 150 lines moves to `<module>/tests.rs`. Test-only files are named
  `tests.rs`, `tests/*.rs` or `test_support.rs` so size counts skip them.
- Function: at most 60 lines, at most 5 arguments, at most 1 bool parameter; structs at most 2 bool fields.
  Check: `clippy:too_many_lines` / `too_many_arguments` / `fn_params_excessive_bools` /
  `struct_excessive_bools` ratchet (strict config in `scripts/ratchet/clippy.toml`); Clippy
  thresholds match the ratchet targets.
- Split a large file by feature (`inbox/{model,view,detail}.rs`), not by technical layer.
- Crate README: at most 15 lines (review).

## Modules
- `name.rs` plus `name/`. No new `mod.rs` (lint `mod_module_files`), never `#[path]` (ratchet `path_attr`).
- Code goes in an existing file unless it is a new logical component. `pub(crate)` by default.
- A `pub fn` needs a production caller somewhere besides its own definition (ratchet `dead_pub_fn`).

## Errors
- Library crates (core, store, providers, mcp, voice, runtime): one `thiserror` enum per crate
  boundary, at most 15 variants, each constructed in production code. Callers match on a `kind()`
  (NotFound, Conflict, Unauthorized, Unavailable, Invalid), not on dozens of variants.
  Check: `store_error_variants` ratchet; review for others.
- `anyhow` only in binaries (`hull-app` main, `hull-cli`). Check: `scripts/check-deps`.
- Errors carry the failing thing (server name, path, provider) and reach the UI. Provider error
  text is shown to users after truncating to 300 chars and scrubbing `sk-`/`Bearer`/`key=`, never
  replaced by an allowlist summary.
- No `Result<_, String>` across a crate boundary.

## Panics and ignored results
- No `unwrap`, `expect`, `panic!`, or indexing that can panic in production. Tests may.
  Check: `unwrap_used|expect_used` deny; `clippy:panic|indexing_slicing` ratchet.
- Never `let _ =` on a `Result` or future. Use `.log_err()` (one 15-line `ResultExt` per crate that
  needs it), `if let Err(error) = ... { tracing::warn!(...) }`, or `.ok()` with a comment for a
  gpui `update` on a released entity. Best-effort process kills go through one
  `kill_group_best_effort` that ignores ESRCH and warns on anything else.
  Check: `let_underscore_must_use` deny; `clippy:let_underscore_future` ratchet.
- Suppress a lint only with `#[expect(lint, reason = "...")]`. Check: `allow_attributes` deny,
  `allow_attributes_without_reason` ratchet.

## Async and threads
- One tokio host per surface binary (app: a gpui_tokio-style host thread; CLI: `main`). Libraries
  take a `Handle`; they never build runtimes. Check: `tokio_runtime_builder` ratchet.
- Store is synchronous, one `Mutex<Connection>`, called from runtime via `spawn_blocking`.
  A read-modify-write happens inside one Store transaction, not across two calls.
- Never hold a std `Mutex`/`RefCell` guard across `.await` (deny `await_holding_lock`,
  `await_holding_refcell_ref`). Never hold any shared lock across a network or child-process await.
- Cancellation: a `CancellationToken` per run, a `TaskTracker` for shutdown drain, or dropping the
  owning gpui `Task`. No generation/epoch counters (ratchet `generation_counter`), no admission
  semaphores in front of one connection, no operation counters.
- No UI-thread blocking: no `block_on`, no sync Store calls, no file IO in `render`.
- Events: one `RuntimeEvent` broadcast for coarse invalidation; on `RecvError::Lagged` re-read the
  snapshot. Per-run streams come from the method that starts the run. No cursor-paged polling of
  the event table for in-process consumers.
- No `std::thread::sleep`/`tokio::time::sleep` in tests (ratchet `clippy:disallowed_methods`).
  Production waits use `sleep_until` a computed deadline with `#[expect(..., reason)]`.
- Child processes Hull spawns for the user (shell, hooks, MCP) get their environment from
  `project_shell_environment`, built from the login-shell env captured once at startup. Never
  `env_clear()` anywhere else; never `std::env::set_var`.

## Ownership
- Take `&T`/`&str`/`&[T]`; take ownership only when you store it. Clone an `Arc`, not the data.
- No `.clone()` to quiet the borrow checker in a loop; restructure. No `Rc<RefCell<..>>` in props.
- Shared mutable state is `Arc<Mutex<T>>` owned by one subsystem, never a field on a god struct.

## Layering
```
hull-core  <-  hull-store, hull-providers, hull-mcp, hull-voice  <-  hull-runtime  <-  hull-app, hull-cli
(hull-voice is also used directly by hull-app, behind its `voice` feature, and by hull-cli for the model install)
```
- Edges are enforced by `scripts/check-deps` (cargo metadata). gpui, tracing-subscriber, dotenvy,
  clap and anyhow are surface-only.
- `hull-core`: ids, messages, domain records, pure validation. No IO, UI formatting, audio or provider code.
- `hull-store`: tables and queries. No project-filesystem IO outside `persistence.rs`
  (ratchet `store_fs_io`). Queried or constrained data is a real column, never `json_extract`
  (ratchet `store_json_extract`). Every `CREATE TABLE` is preceded by `-- GOAL <n>: <why>`
  (ratchet `schema_tables_without_goal`); the table count only goes down (`schema_tables`).
- `hull-runtime`: the only API the app and CLI use. It exposes intent methods (send_to_seat,
  start_work, answer_decision, set_away) and DTOs; it picks run ids. It never `pub use`s store
  types (ratchet `runtime_reexports_store`, `app_store_types`).
- `hull-cli`: the `hull` binary (clap grammar, tracing init), on the runtime public API only
  (plus `hull-voice` for `hull voice install`).
- `hull-app`: views and entity models only. No orchestration loops, wake dispatch or retry policy.

## Naming
- Full words. Names say what a thing is, not where it came from (`settings_view`, not `shortcuts_view`
  for the Settings screen). No `hull_` prefixes on modules inside Hull.
- No slice, mission or work-package codes (`F5c`, `Slice04`, `SLICE06`, `WP2`) anywhere in code,
  test names, env vars or fixtures. Check: `process_code` ratchet.
- No `legacy` paths or `serde(default)` on persisted-only types while there are no migrations.
  Check: `legacy` ratchet.

## Tools and tests
- A tool is one file implementing `RuntimeTool { name, schema, scope, execute }` plus one
  registration line. No closed tool enum, no per-tool `else if` arm in dispatch.
- One fake provider in `hull_providers::testing` behind a `test-support` feature, re-exported as
  `hull_runtime::testing`. Check: `fake_provider` ratchet.
- One integration test binary per crate (`tests/integration.rs` with `mod`s), no `autotests = false`.
  Check: `test_targets` ratchet.
- `#[cfg(test)]` only on `mod` and `use` items. No `*_for_test` functions (ratchet `for_test_fn`).
- Never write a transcript record that the prompt builder must filter back out; use a typed entry kind.

## Machinery
Off by default: idempotency keys (`CommandId`), revision CAS, event sourcing and fat event
payloads, outboxes and effect ledgers, leases and fences, reconciliation passes, receipts, replay
hashes and source-revision pins, generation counters, admission gates and semaphores, retry and
backoff state machines, per-field byte or count caps on local files, capability negotiation,
extra broadcast channels, many-state enums (`State|Phase|Stage|Disposition`).

Allowed only when all three hold:
1. The PR body names the GOAL item and links an observed failure (issue or log). Checked in review.
2. The definition has a `// why: <race or failure it prevents>` comment.
3. A behaviour test fails without it.

`CommandId` survives only on user commands the UI holds across a pending state and a retry.
`expected_revision` survives only where a user edit races an agent edit (drafts, routine edit,
profile text). Ratchets: `command_id_new`, `source_revision_new`.

## Invariants
These are load-bearing. A PR that removes one says why. Each names the behaviour test that
fails if it breaks (paths under `crates/`):
1. File edits and patches reject files changed since the authorized read. Test: `project_edit_rejects_a_file_changed_after_the_authorized_read` (runtime/src/tests/project_file_tools.rs). Mutation serialization uses a shared synchronous mutex only inside blocking work; no mutex spans `.await`.
2. File writes are atomic (temp file + rename).
   Test: `failed_write_leaves_original_and_removes_temporary_file` (runtime/src/project_file_write.rs).
3. A tool call from an interrupted run is never re-dispatched automatically; on restart an
   unmatched `tool_use` gets a synthetic "interrupted, outcome unknown" result. Provider fallback
   never retries an attempt that already dispatched a tool.
   Test: `restart_mid_tool_appends_interrupted_result_and_never_reruns_tool` (store/tests/restart_recovery.rs).
   The fallback test returns with the fallback wiring (agent loop unit); fallback is unreachable until then.
4. Secrets never enter transcripts, logs, Debug output or web_fetch headers.
   Tests: `route_debug_redacts_configured_secrets` (providers/src/lib.rs),
   `fetch_returns_readable_content_without_exposing_query_secrets` (runtime/src/web_fetch/tests.rs).
5. File-tool paths default to OS-user access. The planned optional project-folder limit, once implemented, must reject paths outside the selected canonical root, including symlink escapes; other path contexts stay independent.
   Test: `project_file_tools_accept_parent_absolute_and_symlink_paths` covers current default behavior; the optional limit (#3283) is outside alpha.
6. web_fetch pins DNS and blocks local redirects.
   Tests: `fetch_pins_connections_to_the_validated_dns_addresses`,
   `fetch_stops_a_public_to_loopback_redirect_before_the_second_request` (runtime/src/web_fetch/tests.rs).
7. Never open agent-supplied URLs or paths automatically. Confirm the destination and strip control/bidi characters before display. The in-app viewer may open explicitly confirmed local file links without broadening access; other Inbox references remain non-opening.
   Test: `inbox_does_not_open_or_offer_agent_review_references` (app/src/decisions_view/tests/references.rs).
8. MCP sessions never reinitialize and replay a call after an expired session.
   Test: `expired_http_session_fails_the_call_without_reinitializing_or_replaying_it` (mcp/tests/protocol.rs).
9. Store open never deletes a file it cannot identify as Hull's (schema identity check in `persistence.rs`).
   Tests: `open_does_not_remove_an_unrecognized_database_with_hull_table_names`,
   `opening_unrecognized_v56_database_preserves_its_contents` (store/src/persistence.rs).

## GPUI
- `render` reads state. No `cx.new`, `set_global`, theme application, title setting, counter bumps
  or env reads in `render`; do them in the handler that changed the state.
- The app root is a thin workspace holding one `Entity` per destination. Each view owns its tasks,
  focus handles and loading state, and emits events (`EventEmitter`) instead of holding a
  `WeakEntity` of the shell.
- Commands are `actions!` with `KeyBinding::new(.., Some(context))`, handled with `.on_action` under
  a `.key_context`. No raw keystroke matching outside text inputs. Check: `app_key_down` ratchet.
- Theme is a gpui `Global` read via `cx.hull_theme()`; no `theme: &Theme` parameters.
- Use the gpui-component widget when 0.8.0 ships one (tab, dialog, notification, empty, skeleton,
  setting, list, diff, questionnaire, title_bar, spinner). Hand-rolling needs a `ponytail:` comment
  naming the gap.
- No `px(` literals or raw colours outside `theme.rs` and `components/`. Check: `ui_px`, `ui_colour` ratchets.
- Env and argv are read once in `main.rs` (and the capture module behind `offscreen-capture`).
  Check: `app_env_read` ratchet.
- One chat renderer: Hull chat and seat chat both render through the transcript view.
