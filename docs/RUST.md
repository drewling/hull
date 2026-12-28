# Rust and GPUI rules

Build the simplest thing through existing seams. CI runs formatting, workspace Clippy, signed tests and `scripts/check` for dependency boundaries, links and tooling. Review complexity where it affects a change. Avoid file or function size quotas.

## Shape

- Keep files and functions small enough to read in one sitting. Split where a step has its own name, inputs and result, even with one caller. Do not split to meet a number, or into helpers that only pass the same state along. When you change a function that is already too long to follow, take the step you are changing out of it. Prefer few arguments and enums over bool flags. Test-only files use `tests.rs`, `tests/*.rs` or `test_support.rs`. Split large files by feature, not technical layer; crate READMEs are at most 15 lines.
- Use `name.rs` plus `name/`, no new `mod.rs` or `#[path]`. Prefer existing files, default to `pub(crate)`, and require another production caller for a `pub fn`.
- Full-word names say what a thing is; no `hull_` module prefixes, process codes or `legacy` paths. Put `serde(default)` on a persisted field only when stored data written before the field existed must still load, and add a migration step when the stored shape changes.
- Borrow unless storing; clone an `Arc`, not its data. Restructure rather than clone in loops. No `Rc<RefCell<..>>` in props. Shared mutable state is `Arc<Mutex<T>>` owned by one subsystem, not a god struct field.

## Errors and async

- Libraries have one `thiserror` enum per crate boundary with every variant constructed in production; callers match `kind()`, not dozens of variants. `anyhow` is for binaries only. No `Result<_, String>` across crate boundaries. Errors identify the failing provider, server or path and reach the UI; scrub secrets and truncate provider errors to 300 characters, not an allowlist summary.
- No production `unwrap`, `expect`, `panic!` or indexing that can panic. Never ignore a `Result` or future: log it, or explain `.ok()` for an update on a released gpui entity. Best-effort process kills ignore ESRCH and warn otherwise. Suppress lints only with `#[expect(lint, reason = "...")]`.
- One Tokio host per surface binary; libraries receive a `Handle`, never construct runtimes. Store is synchronous, one `Mutex<Connection>`; Runtime uses `spawn_blocking`, with read-modify-write in one transaction. Never hold a lock or `RefCell` guard across `.await`, or block the UI thread with sync Store/file IO or `block_on`.
- Cancel through a run's `CancellationToken`, shutdown `TaskTracker` or owning gpui `Task`. No generation counters, redundant admission semaphores or operation counters.
- One coarse `RuntimeEvent` broadcast; re-read snapshots on lag. Per-run streams come from the start method, not polling an event table. Tests use deterministic waits, not sleeps; production waits use a computed deadline and a reasoned lint expectation.
- Child shell, hook and MCP processes use `project_shell_environment`, captured from an interactive login shell (`-l -i`, as VS Code does) so PATH matches the user's terminal. A failed capture runs again only when something next needs it (`Runtime::shell_environment`). No `env_clear()` elsewhere or `std::env::set_var`.

## Layers and tests

Dependencies flow `core <- store/providers/mcp/voice <- runtime <- app/cli`; `voice` is also used directly by app behind its feature and by CLI for model install; app also uses the `hull-cli` library to serve CLI commands in the running app (`serve_cli`). On Windows, providers and MCP use the leaf `hull-dpapi` crate for current-user secret encryption. `scripts/check-deps` enforces edges. gpui, tracing-subscriber, dotenvy, clap and anyhow are surface-only.

- Core owns domain records and pure validation; no IO, UI formatting, audio or provider code. Store owns tables/queries, with project filesystem IO only in `persistence.rs`. Queried/constrained data is a column, not `json_extract`; each table names its GOAL item.
- Runtime is the app/CLI API: intent methods and DTOs, run IDs assigned there, no store type re-exports. App owns views/entity models, not orchestration, delivery or retry policy. CLI uses Runtime, plus voice for model installation.
- Tools use one `RuntimeTool` implementation and registration, not a closed enum or a separate dispatch chain. Project tools that only forward one call share one `ProjectTool` that matches on the name. One fake provider is re-exported as `hull_runtime::testing`; one integration binary per crate. No `*_for_test` methods or test-only production fields. Extend an existing behavior test when possible. Add a case only for a distinct user-visible regression or costly silent failure. Skip assertions about internal wiring. `#[cfg(test)]` is for `mod` and `use` items.
- Transcript records use typed entry kinds, not records the prompt builder must later filter out.

## Machinery

Idempotency keys, revision CAS, ledgers, leases, reconciliation, replay hashes, generation counters, admission gates, retry state machines, local file caps, extra channels and many-state enums are off by default. Introduce one only when the PR identifies a GOAL item and observed failure, the definition explains the prevented race, and a behavior test fails without it. `CommandId` is for user commands held across pending/retry; `expected_revision` is for edits racing agents.

## Invariants

A PR removing one says why. Tests below are under `crates/`.

1. File edits/patches reject changes since authorized read; mutation serialization is synchronous inside blocking work, never across `.await`. `project_edit_rejects_a_file_changed_after_the_authorized_read`.
2. Writes are atomic (temp file and rename). `failed_write_leaves_original_and_removes_temporary_file`.
3. Restart marks the run Interrupted and preserves its transcript. Never replay a tool call automatically. `restart_mid_tool_marks_run_interrupted_without_changing_transcript` and `restart_does_not_replay_unconfirmed_rename_over_a_newer_edit`.
4. Secrets never enter transcripts, logs, Debug or web-fetch headers. `route_debug_redacts_configured_secrets`; `fetch_returns_readable_content_without_exposing_query_secrets`.
5. File tools default to OS-user access; any future optional project-folder limit rejects canonical-root and symlink escapes. `project_file_tools_accept_parent_absolute_and_symlink_paths` protects the current default.
6. `web_fetch` pins DNS and blocks local redirects. `fetch_pins_connections_to_the_validated_dns_addresses`; `fetch_stops_a_public_to_loopback_redirect_before_the_second_request`.
7. Open agent-supplied paths/URLs only on user action; reject control/bidi characters, allow HTTP(S) browser links and refuse executable files. `local_link_rejects_controls_and_decodes_relative_paths`; `system_open_refuses_executables_and_symlinks_to_them`.
8. MCP never reinitializes and replays a call after session expiry. `expired_http_session_fails_the_call_without_reinitializing_or_replaying_it`.
9. Store open never deletes an unrecognized file. `opening_an_unrecognized_database_keeps_its_contents`.

## GPUI

- `render` reads state; do not create entities, mutate globals/theme/title, increment counters or read env there. Views own tasks, focus and loading state, emitting events instead of holding a shell `WeakEntity`; the app root is a thin workspace with one entity per destination.
- Use contextual `actions!` and `KeyBinding`, not raw key matching outside inputs. Theme is a gpui `Global` via `cx.hull_theme()`. Env/argv are read once in `main.rs` (and the offscreen capture module).
- Reuse gpui-component widgets when available; document a real gap for hand-rolled replacements. Use theme/components tokens, not raw colours or `px` in views. Hull and seat chat share the transcript renderer.
