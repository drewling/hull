# Deletion-first plan (2026-11-03)

Basis: staging `ab00819e`, line counts from `wc -l` and the first `#[cfg(test)]` line. Net lines are estimates. Deletion PRs have no size cap (#1209). Keep every send, persistence, data-loss and secret-redaction test. Cut only tests that cover code being deleted.

## Ranking

| # | Area | Lines (prod / test) | User needs (GOAL) | Owner |
|---|------|---------------------|-------------------|-------|
| 1 | Seat start eligibility | store `seat_view/start.rs` 215/212, runtime `auto_seat.rs` ~150/50, `cli/work.rs` copy ~25, app `work_start_error.rs` 167/103, app eligibility checks ~40 | Starting work uses a free seat or makes one (6) | core-store-split |
| 2 | Context compaction checkpoints | store 1175/1204, runtime 421/1604 | Long chats keep working after compaction, manual and automatic (14) | core-runtime-split, then core-store-split |
| 3 | Routine send stages | store `routine_send.rs` 1076/1400 | A due routine sends once, wakes a dormant seat, survives restart (7, 11) | core-store-split |
| 4 | Routines view capture fixtures and conflict UI | app `routines_view.rs` ~1650/~770 | Create, edit, pause, run now, see last result (7) | core-lint-and-panics |
| 5 | Conversation stream reconcile and recovery | app `hull_conversation.rs` 1875/1025 | Send, see the stream, never lose a draft (14) | core-app-split |

Not ranked: `runtime/src/lib.rs` `generate_inner` is one 1519-line function. That is a split, not a deletion, and is already core-runtime-split's lane.

## 1. Seat start (do first)

Rule: start the first seat with no active run, else create one. A human-control hold still blocks start (send safety).

Evidence: Store's `ensure_native_seat_for_start` already selects the first seat without a running run. The remaining duplicate is `auto_seat.rs` `eligible_priority` plus App roster-availability gates in `new_work.rs`, `new_work/command.rs`, and `bootstrap.rs`. The `cli/work.rs` delivery-policy guard is separate send safety and stays.

Already in staging: `StartRoster`, `StartSeat`, `project_start_seat`, the policy and lifecycle rank, the attention filter, `can_provision_native_seat`, and the Store ranking test `paused_idle_seat_can_be_selected_for_new_work` are gone. Store start now uses the single seat query.

Remove in this PR:
- `auto_seat.rs`, `eligible_seat_ids`, and the App availability gates. Keep `RosterAuthority` where it supplies progress wording. Callers use the Store result.
- Remove the Runtime ranking test `eligible_seats_prioritize_active_then_dormant_then_unknown_and_exclude_busy_seats` with `auto_seat.rs`.

Keep: the Immediate transaction, receipt replay, `ensure_no_project_human_control`, `store/tests/seat_start.rs` candidate-selection tests such as `start_ignores_delivery_policy_and_explicit_paused_selection_is_allowed` and `missing_or_null_delivery_policy_does_not_block_start`, and the CLI delivery-policy guard that leaves work queued for paused or unavailable policy. Keep the roster-committed-while-waiting test, the human-control block test, and applicable redaction tests too. Store selection does not authorize a later CLI dispatch to a paused seat.

After this PR merges, a separate PR removes `WorkStartError` cause classes (`Cause`, `cause_class`, `classify`, `source` chain). Keep one error type with a redacted message, so secrets stay out of Display and Debug.

Store query: `SELECT seat WHERE project AND no running run ORDER BY created_at LIMIT 1`.

Change in behavior: a seat with a failed or waiting attention flag but no run can now be picked. Accepted, since a waiting seat has no run to disturb.

PR sequence (no cap):
1. Remove the cached Runtime eligibility helper and App availability gates. Keep Store candidate-policy tests and the CLI delivery-policy guard. This focused PR.
2. After step 1 merges, collapse `WorkStartError` to one redacted error in a separate PR. Estimate -150 prod, -70 test.
3. Optional after measuring: collapse `ViewAvailability` (583 refs, 45 files; `Unsupported` and `Unavailable` are rarely told apart by the UI) to `Option` where the UI shows the same text. Estimate -300. Only if step 1 leaves it cheap.

Total about -850 to -1150.

## 2. Context compaction

Evidence: store and runtime model a checkpoint lineage (parent, descendants, dominance, divergent children, tombstones, authority fences) plus three schema migrations (25 to 28).

Needed: summarize the old prefix, save it, load it on the next turn, show a divider, survive restart, honor PreCompact hooks and `/compact`.

Delete: lineage dominance and divergent-child rejection, descendant tombstones, invalidation authority checks, and their tests. Keep migrations (data) and the admit/replay tests.

Risk: high. A bad cut loses context after restart. Do runtime selection first, then store rows. Estimate -1000 prod, -900 test.

## 3. Routine send stages

Evidence: `RoutineSendStage` with transition table, per-stage binding hashes, held-resolution reconcile, and retirement fixtures.

Needed: one intent per due fire (idempotent), held while a human drives the seat, retried after restart.

Delete: stage transition guard, per-stage binding validation, reconcile and retirement paths, fixtures for them. Keep exact-retry and project-scope tests. Risk: high (send path). Estimate -450 prod, -500 test.

## 4. Routines view

Evidence: PR #1218 removed 465 production lines of debug capture selectors, synthetic fixtures, and fixture-only retry/editor paths, while preserving normal Runtime loading. The revision-conflict flow is not capture scaffolding. Mounted regression `mounted_stale_edit_refreshes_and_preserves_the_draft` drives a stale save, a refresh, another concurrent routine revision, and Review draft. It asserts the latest revision is restored alongside the user's unsaved text, selected target, and recurrence. Other proposed trims are active user paths, not fixtures: `docs/design/ia.md` requires last-run, next-run, and result-destination context. `crates/app/src/runtime_data/routines.rs` loads routine previews, and `declared_result_requires_matching_project_task_and_source_run` protects result provenance. The editor Tab-order regression `routine_editor_tab_moves_out_of_instruction_and_wraps_within_dialog` protects keyboard use. The Item 7 follow-up removes only manual App pagination: the adapter collects all bounded Runtime pages before applying the complete list. This keeps routines beyond the first page visible and retains Runtime/Store limits. Project/request stale-result checks, conflict-draft preservation, next-run previews and retry, result provenance, keyboard traversal, and compact/wide rows remain.

Status: the pagination-only App deletion is in PR #1358 from `deletes/s14-routines-editor-20261103`. Current Rust diff: 77 additions and 167 deletions, net -90. It removes the manual Load more UI and offset-aware view state while keeping the full list visible through one adapter load. It retains duplicate suppression because `updated_at` is part of the Store's mutable offset ordering. `project_switch_discards_a_late_routine_load`, `routine_list_skips_deleted_and_duplicate_rows_and_keeps_last_run_metadata`, `failed_routine_list_load_can_be_retried`, `mounted_stale_edit_refreshes_and_preserves_the_draft`, and `routine_editor_tab_moves_out_of_instruction_and_wraps_within_dialog` remain. No send, persisted-draft, restart/replay, secret-redaction, or traversal test was removed. This does not delete Runtime/Store routine capabilities. Area 21 PR #1286 moved app-wide screenshot/provider fixtures out of normal builds while keeping `scripts/ui-capture`. That work is separate evidence and does not make the Routines conflict path obsolete.

## 5. Conversation view

Evidence: stream reconcile (`reconcile_stream`, `mark_stream_reconciling`) and unadmitted recovery sit beside draft-clear logic guarded by about 12 send tests.

Delete only after checking each against `ia.md`: chat find (about 250 lines) if no screen job needs it, and duplicate recovery text paths. Keep every draft and send test. Risk: medium. Estimate -300 prod.

## Order and handoff

1 now (Tayo's pain, lowest risk, no new machinery). 4 in parallel (different crate). 3, then 2, then 5.
