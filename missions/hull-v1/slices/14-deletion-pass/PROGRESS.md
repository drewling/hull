# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Measured 10:00Z from `gh`: 41 merged refactor/test/perf PRs since 00:00Z on 2026-11-03, +2,144 −20,583, net −18,439. Rust lines on staging: 273,023 (`git show` sum, 10:00Z), from about 289k at start. Biggest: #1227 −3,073, #1224 −1,419, #1263 −1,414, #1277 −1,437, #1226 −1,389, #1251 −1,523. Record deleted lines per PR below.

## Dependency audit (2026-11-03)

- `cargo tree -d` on `origin/staging` reported 77 package headings across 39 crate names; 22 names have multiple distinct versions. Examples: `base64` 0.22/0.23, `bzip2` 0.4/0.6, `getrandom` 0.2/0.3/0.4, `itertools` 0.11/0.13/0.14, and `objc2` 0.5/0.6. Most are upstream-selected; no safe version unification was identified.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source imports manually. Removed the unused direct `jiff-tzdb` and `sherpa-onnx-sys` entries, both still required transitively, and the duplicate provider `tokio` dev-dependency.
- Removed the direct `tokio-util` `codec` feature request because Hull source does not use its codec API. `h2`/Reqwest still enable it transitively, so the resolved feature set is unchanged. No other safe feature reduction was identified.
- This batch cleans manifest declarations, not resolved packages; no package or compiled feature was removed from the graph.

## Runtime API audit (2026-11-03)

- `hull-runtime` is workspace version 0.1.0, unpublished on crates.io, with no release or documented API deprecation policy found. This permits narrow removal of wrappers whose behavior is fully represented by a canonical API; it does not justify deleting distinct semantics.
- Retain `Runtime::host_provider_route_settings` despite no workspace callers: it reads and parses persisted route configuration without refreshing the active registry, unlike `active_host_provider_route_settings`, which returns the in-memory snapshot currently used for new admissions. This is a separate read contract, not a compatibility-only hold.
- Retain `Runtime::latest_project_undo_file_count` despite no workspace callers: it reports the number of retained undo snapshots before performing an undo; `undo_latest_project_turn` reports restored paths only after performing the action, so it is not an equivalent replacement.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- [ ] 2. Store mirror tests, core-impl-2 (9k target; #1223 removed 811 lines from `away.rs`; #1280 merged, #1284 open)
- [ ] 3. App mirror tests, ui-impl and ui-impl-2 (8k; active, shell cuts and decisions/bootstrap cuts in progress; ui-impl-2 removed the internal seat-view refresh-backoff assertion, keeping the send-guard and held-delivery replay tests)
- [ ] 4. Non-send receipts and payload hashes, core-store-split (6k)
- [ ] 5. Crash-recovery coordination, core-impl (5k estimate. B1 removes 13 net lines of stale identity and recovery-lease-token checks. Generation binding and the release transaction guard remain. Broader work remains open.)
- [x] 6. Compaction checkpoint lineage, #1230, #1231, #1241 (-839 net; Store keeps expected_parent and CAS)
- [ ] 7. Routine send ledger done (#1227, -3,073); 7b leftovers audited, 0 lines left. Routine editor remains, core-lint-and-panics
- [x] 8. Capture, proof and footprint scaffolding, core-lint-and-panics (4,147 net lines removed. Deleted the obsolete F6 matrix, feature-gated proof socket, and unused standalone seeders while preserving `capture_seed`, active UI capture routes, and protected store paths. Five release samples each at 1 and 10 seats verified; median idle RSS 114,480/116,880 KiB, or 266.7 KiB per added seat. Full data and raw CSV hash are in `docs/qa/footprint-baseline.md`. `cargo fmt --all -- --check`, strict workspace Clippy, workspace all-target tests, and doc tests pass.)
- [ ] 9. Seat start eligibility and `WorkStartError`, core-store-split (3k)
- [ ] 10. Runtime tool modules and config, core-impl (3k)

## Batch 2 (est. lines)

- [ ] 11. Decisions view, ui-impl-2 (3k)
- [ ] 12. User model, core-app-split (4k)
- [x] 13. Briefing, away, startup snapshot: closed at 0 production lines (code is live); away test trims in #1223
  (core-qa reviewed the away change: redundant full-journal duplicate-interval pre-scan removed)
- [ ] 14. Project home and events, ui-impl (2k)
- [x] 15. Store project and team plumbing, core-impl-3 (partial cut: removed unused project-mutation eviction-history tracking, 81 deletions, 3 additions, 78 net)
- [x] 16. Provider auth adapters and tests, core-impl-3 (46 test-fixture lines removed in PRs #1267 and #1270; reviewed `adapters/tests.rs` and both auth modules, retaining behavior, refresh/rotation, cross-process locking, redaction, and failure coverage)

## Batch 3 (est. lines)

- [ ] 17. Recently done, ui-impl-2 (1.8k)
- [x] 18. Schema migrations: #1266 (-599) initializes fresh databases from the current schema; this follow-through removes 1,107 net Store lines of migration-only code and tests while retaining current-schema initialization and the immediate prior-version mission-field migration.
- [x] 19. Generation admission and activation reviewed, core-runtime-split: consolidated duplicate interrupted-retry dispatch (37 deletions, 11 additions, net -26). Retained admission, replay, exact-retry, and V2-03b route-pinning paths; no larger safe deletion was evidenced.
- [ ] 20. Staged write, blocked run, landing, outbox, core-impl (2.5k)
- [x] 21. Proof scaffolding in production code, core-lint-and-panics: capture-only app fixtures are now compiled for tests and `offscreen-capture`, not normal builds; persisted `AcceptWork` behavior remains live.
- [x] 22. Cancelled by Tayo: Settings shortcuts editor and provider profiles stay (0)
- [x] 23. Workflows and terminal modules, core-impl-3 (audited, 0 lines, terminal.rs gone in #1224)

## Merged PRs

- #1219 removed 226 lines from the red seat-detail focus-order mirror test and its private helpers. #1220 restored the shared fixture and normalized a portable source path, for a net 153 source lines removed across the pair. This was a partial Area 3 cut; the broader app mirror-test batch remains open.
- #1222 deleted 411 lines and added 135 while removing worker-permit plumbing and inlining four single-caller gate checks. This is a partial Area 5 cut; the broader recovery-coordination item remains open.
- #1223 deleted 811 lines from `crates/store/tests/away.rs`; the presence, briefing facts, and declared-outcome tests were trimmed, while Slice 06-protected briefing cursor/page and send/replay protections remain.
- #1227 deleted 3,096 lines and added 23, for 3,073 net lines removed. Scheduled sends continue through ordinary admission/replay and receipts, and schema v54 removes legacy ledger tables from existing databases.
- #1232 deleted 34 lines and added 12, for 22 net lines removed, by inlining usage checks and dropping the redundant boxed-snapshot serialization assertion. All 14 decision tests remain.
- #1237 deleted 103 lines and added 3, for 100 net lines removed, by dropping the v52 pending-wake and v46 human-control revision upgrade tests from `crates/store/tests/transaction_replay.rs`. Current-schema replay and transaction behavior tests remain.
- #1224 changed 25 files against staging `2ee3e735`: 1,482 deletions and 63 additions (net 1,419 fewer lines; PTY removal contributed 1,477 deletions and 56 additions). It deleted Runtime's unused PTY/session subsystem, its public facade and input gate, the dependency, and its architecture contract. Run terminal-state settlement and shell-task behavior remain. Final head `0edd13e` passed Rust CI.
- #1225 deleted the 87-line `inbox_shortcut_mapping_preserves_native_tab_handling` mirror test from `crates/app/src/decisions_view/tests.rs`. The mounted inbox Tab-order test remains and preserves the user-facing keyboard path.
- #1229 removes 94 lines and adds 20 in Area 21: production capture sizing and its 1,000-seat-only fixture scaffolding are gone, and the web-search proof suite now lives under tests. Item 21 remains unchecked. Store acceptance guards were kept because they back persisted `AcceptWork` state and its readers; removing them alone would leave live acceptance behavior inconsistent.
- Shortcuts editor simplified (design-designer): the swap-on-conflict flow, undo, spoken-label helper and two conflict tests are gone. A chord another action already uses is refused with "Already used by X". The editable keymap, Reset, Restore defaults and recording stay. 76 added, 768 deleted (net -692).
- #1243 deleted 197 lines from `crates/store/tests/user_model.rs` by removing schema 17, 37, and 42 migration-only tests. Schema 43 cursor-preservation coverage remains.
- #1240 removes 81 lines and adds 3 from Store project-mutation eviction-history tracking. Snapshot retention, undo, persistence, and path-safety behavior remain.
- #1263 completed Item 24: removed the App-only transcript Undo path and retired capture scenarios (1,489 deletions and 75 additions, 1,414 net lines removed). Runtime and Store undo remain. Kept `message_and_code_copy_keep_the_latest_feedback`, `stop_stays_pending_until_runtime_send_completion`, `draft_survives_reopen_and_older_saves_cannot_replace_it`, `interrupted_run_persists_and_only_explicit_new_attempt_restarts_it`, `search_result_copy_redacts_untrusted_urls_and_keeps_status_details`, `fetch_result_copy_uses_redacted_final_url_and_inert_bounded_preview`, and `tool_error_copy_redacts_embedded_web_urls`. A review of the remaining transcript tests found they protect visible projection, streaming freshness, or redaction; no further safe cuts remain.
- #1280 deleted 24 lines from `crates/store/tests/transactions.rs`, removing linked-SQLite setup assertions while retaining coordinator behavior, restart/replay, and atomicity proof.
- #1321 removes the unused review-link URL projection from `runtime_read.rs` and 13 duplicate assertions, routing external URL, stale-link, unauthorized, and unsafe cases through `authorized_review_link_activation`. Net code reduction: 43 lines; 7 progress lines added. Formatting, strict Runtime Clippy, the focused acceptance test (1 passed), and PR CI pass.
- #1323 removes the no-caller `fire_routine_if_due` composition wrapper (26 implementation lines). Its exhausted one-off test now exercises prepare/admit directly and confirms skipped disposition, enabled routine state, and no wake. Formatting, strict Runtime Clippy, the focused scheduler test (1 passed), and PR CI pass.

- #1259 removed 123 lines of duplicate work-routing coverage in core-qa's work routing tests (8 added).

## Open PRs

- User-model cursor wrapper (this PR): removes `ingest_user_behavior_from_cursor`, an exact delegation to `ingest_user_behavior_from_cursor_through(..., None)`. The durable cursor acceptance test now calls the through API with no high-water bound and retains its recorded-answer, next-cursor, checkpoint-revision, and evidence assertions. Formatting, strict Runtime Clippy, and the focused acceptance test pass (1 test).

- Separate Hull chat composer draft fix (this PR, core-app-split): leaves the composer editable during startup history loading, preserves and saves edits made before loading finishes, and adds one GPUI restart regression. This remains separate from the Item 12 User Model deletion. The focused regression, formatting, and strict app Clippy pass.

- User-model import flow deletion (this PR, core-runtime-split): removes the obsolete file-import parser, preview, and adoption APIs plus import-only tests across Runtime, Store, and App; code diff: 11 files, 75 insertions, 1,767 deletions (net 1,692 removed). Manual-answer learning is retained, and a core regression checks `ImportedAttributed` serialized compatibility. The user-model area remains open as a partial Item 12 cut.
  After refreshing to staging `4c28e1d`, fmt and strict workspace Clippy passed. Core/Store/App tests passed (185/261/532, with 3 App tests ignored); Runtime unit tests passed (583), and CLI acceptance passed (17). `hooks_cli_acceptance` had 2 passes and 1 failure because `pipe_cli_dispatches_pre_tool_use_replacement_input` did not create its expected output file; the same failure reproduces on staging `4c28e1d`. No hook or safety-test files changed.
- Store mirror-test cut (this PR) removes 117 lines from `crates/store/tests/transactions.rs`: the run-bound permit-shape test and the named no-active-attempt implementation-path test. Kept effect/send-safety coverage in `cancelled_run_cannot_dispatch_an_admitted_effect` and `no_dispatch_activity_replays_once_and_prevents_later_effect_admission`. Kept reopen/replay coverage in `staged_write_install_is_recorded_once_across_store_reopen`, `transcript_commit_persists_artifact_event_and_replays_after_reopen`, `handoff_is_atomic_ordered_and_replayable_after_source_closes`, and `wake_delivery_state_survives_store_reopen`. This file has no save-draft or secret-redaction tests. `cargo fmt --all -- --check`, strict Store Clippy, and `cargo test -p hull-store` passed. This is one file-specific cut, not completion of Item 2.
- Item 20 staged-write follow-through (current change) removes the unused public all-writes reconciler and its obsolete settled-write replay assertions from `crates/store/src/staged_write.rs` and `crates/store/tests/wake_and_write_recovery.rs` (10 additions, 62 deletions, net 52 lines removed). Startup recovery still reconciles pending intents with each run's recorded owner; `startup_reconciles_pending_staged_writes_using_recorded_owner` retains owner-takeover, reopen, and settled-file protection. The broader Item 20 area remains open. Formatting, strict workspace Clippy, and locked workspace all-target and doc tests pass.
- Item 11 follow-through (this PR): 112 deletions, 33 additions, 79 net lines removed. Deletes the Decisions view's capture-only retry-proposal failure injection and `--capture-retry-proposal` launch plumbing. This is a partial cut, not completion of the 3k-line area. No test definitions or send, draft, restart/replay, or redaction paths were deleted. `rejected_run_retry_preserves_exact_request_and_unanswered_draft` and `routed_question_answer_and_replay_use_public_runtime_and_sqlite` remain. `cargo fmt --all --check`, strict app Clippy, and `cargo test -p hull-app` passed. The app suite reports 536 passed, 0 failed, 3 ignored.

- Current App mirror-test follow-up removes `enter_and_command_enter_save_while_shift_enter_remains_unhandled`; `correction_key_actions_preserve_escape_and_focus_behavior` still covers plain and platform Enter saves, modified Enter ignore behavior, inactive forms, Escape, and focus behavior. No user-facing coverage is removed.
- PR #1277 (recovery-focus test cut): removed the whole 1,435-line `user_model_view/recovery_focus_tests.rs` file and its module declaration. Kept user-facing user-model coverage in `user_model_view/tests.rs`, including tab-order, correction focus restoration, selected-belief actions, evidence expansion, and failed-page retry behavior. The deleted file did not contain send, save/load draft, restart-persistence, or secret-redaction tests; those protected paths remain elsewhere in the app suite. The PR has one file-specific app test cut; bootstrap tests remain a separate follow-up.
- #1247 removes 92 test lines: the 28-line failed-pending private-helper mirror test, the redundant 200-cycle Runtime shutdown/reopen stress loop, and a private stale-cursor assertion duplicated by `legacy_cursor_returns_actionable_restart_error`. The representative Runtime coordinator-exclusivity/shutdown/reopen test remains, as do the public failed-pending route and actionable cursor error, directory pagination, path binding, symlink, send, draft, restart/replay, redaction, and data-loss protections. Fresh validation on the final head is pending.
- #1249 removes 45 lines from `crates/providers/src/adapters/openai_tests.rs`. The deleted test duplicated the non-alias check covered by `openai_tool_wire_names_round_trip_without_aliasing`, which also verifies response mapping from `hull_612e62` back to `a.b`.
- #1284 removes 163 lines from `crates/store/tests/transaction_replay.rs`: three direct-SQL/internal receipt-validation mirrors. Public-path replay, atomicity, transcript, staged-write and persistence proof remain. Local fmt, strict Store Clippy, and the focused 15-test acceptance module passed; CI is pending.
- #1226 removes the fixed-corpus voice benchmark harness, corpus, runner, and test while retaining production capture and transcription. The refreshed diff changes 10 files with 1,392 deletions and 3 additions (net 1,389 fewer lines; all 1,389 benchmark-cleanup deletions are in code).
- Runtime hooks follow-through (this PR) removes 105 lines from `crates/runtime/src/tests/hooks.rs`. Exit-code-2 parser mappings remain covered by unit tests; retained JSON-veto Runtime tests verify provider blocking, transcript reason, no write, and no effect dispatch.
- Item 18 schema follow-through (this PR) removes 1,107 net Store lines of upgrade-only helpers and migration tests after #1266 established fresh-database initialization from `current_schema.sql`. The current-schema initializer and immediately previous-version mission-field upgrade remain. `cargo fmt --all -- --check`, `cargo test -p hull-store`, and `cargo clippy -p hull-store --all-targets -- -D warnings` pass.
- Runtime host-config acceptance cut (#1314) removed the duplicate invalid project MCP startup test; the public stdio acceptance test still checks the `RuntimeError::McpSetup` contract. The configured OpenRouter route/tool proof and missing OAuth profile security/error tests remain. Inline `host_config.rs` tests were not part of #1314 while file ownership was being resolved.
- Runtime host-config inline cut (this PR) removes 91 lines of mirrors: the no-file empty-route result, ordered host-tool registration list, OpenRouter route-loading-only check now covered by the end-to-end route/tool acceptance proof, and inline missing-OAuth check now covered by `host_config/missing_oauth_profile/tests.rs`. It retains project-context failure and concurrency behavior, startup error propagation, fallback-root selection, generated-config no-clobber behavior, a representative configured-route load, tool registration without a user home, OpenRouter validation, timeout boundaries, oversized/malformed config and secret-redaction checks, and OAuth metadata handling. This file contains no send, draft, restart/replay, or redaction-path tests; none were removed. The separate missing-OAuth test file was audited and retained because both tests protect distinct failure/security contracts.
- Item 21 (current change) moves the static screenshot roster and provider-usage fixtures out of normal app builds while retaining the `scripts/ui-capture` route. `cargo test -p hull-app`: 547 passed, 3 ignored; default and all-feature checks plus strict app Clippy passed. #1229 already moved the web-search proof suite; persisted `AcceptWork` code remains because it backs live behavior.
- Shell mirror-test cut (this PR) removes 66 lines from `crates/app/src/shell/tests.rs`: `project_first_sidebar_rows_keep_their_fixture_seat_indices`, `longest_populated_fixture_name_remains_intact_for_cell_ellipsis`, `palette_selected_row_scroll_index_counts_section_headers`, and `no_match_scroll_index_skips_the_unrendered_section_header`. These only reconstruct fixture indices, confirm fixture text, or assert a private child-index helper. Visible name truncation and ID-suffix tests remain, as do the protected chat-draft, reconnect replay, and diagnostics-redaction tests. `cargo fmt --all -- --check`, strict app Clippy, and `cargo test -p hull-app` passed (528 passed, 3 ignored). This is a narrow app mirror-test cut, not completion of Item 3.

## Read-only store audit (2026-11-03)

- Retain migration coverage for schema 8 run/attempt/transcript continuity and foreign-key integrity; schema 9 unknown project creation time; schema 10 roster/event cursor continuity; schema 13 event-row and sequence conversion; schema 31 lifecycle backfill; schema 43 behavior cursor; schema 47 pending staged-write identity and hashes; schema 49 work obligations; and schema 51 delivery policy and cursor. Each protects distinct persisted-state behavior.
- Low-risk deletion candidate for a later single-file change: `project_mutation.rs::schema_36_migrates_staged_writes_with_undo_marker` builds an empty current-schema database, removes the marker column, sets version 36, then checks only that migration restores the column. It contains no historical staged-write rows; current-schema tests cover the marker's behavior. No test source was changed in this audit.
- The `transactions.rs` “usage upgrades” match is current behavior, not schema migration coverage. Next: review schema-36 removal as its own focused change, preserving the current-schema undo behavior tests.

- #1260 trimmed unused ZIP defaults and the app objc2 pin (199 deleted, 40 added).

- #1253 removed the About release check, 320 deleted and 16 added, keeping the installed-version display.

- #1305 removed Shortcuts swap-on-conflict and undo (-692). #1310 replaced Loader 2 with a plain spinner and merged the truncate helpers (-416 net).
- Shortcuts conflicts-only filter chip removed (this PR): recording already refuses a taken chord, so a conflict only comes from a hand-edited keymap file, and rows still flag it. Net -42 lines.
