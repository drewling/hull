# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ Rust lines removed.

Latest quick count (2026-11-04 02:35Z, `git ls-files 'crates/*.rs' | xargs cat | wc -l` at `origin/staging` a341d15a0): 256,423 lines, about 30.8k below the 287,218 start. Refactor, test and perf PRs merged since 01:00Z net -5,741 (provider, app and store test cuts). The per-bucket table below is from 01:57Z.

## Current Rust line measurement (2026-11-04 01:57Z)

Slice 14's start commit is `f57d9d66` (reachable from `main`). Counting `.rs` blobs under `crates/` with `git ls-tree -r` and per-blob `wc -l` gives 287,218 lines at start and 257,924 at `origin/staging` `8a9ffaf2`, a net reduction of 29,294 lines. `git diff --numstat` independently reports 40,141 deletions and 10,847 additions, also net 29,294. No builds or tests were run.

| Bucket | Start | Current | Net change |
|---|---:|---:|---:|
| App | 71,953 | 65,365 | 6,588 fewer |
| Runtime | 69,478 | 62,857 | 6,621 fewer |
| Store | 48,239 | 39,956 | 8,283 fewer |
| Providers | 8,033 | 8,211 | 178 more |
| Test-only files | 78,785 | 71,540 | 7,245 fewer |
| Other crates | 10,730 | 9,995 | 735 fewer |

Buckets are non-overlapping and sum to the total. The tests bucket includes files under `tests/`, files named `tests.rs` or `*_tests.rs`, and the two `#[cfg(test)]`-only helpers `focus_test_support.rs` and `runtime_data/bootstrap/test_support.rs`. Inline test modules in other source files remain in their owning crate bucket.

## Dependency audit (2026-11-03)

- `cargo tree -d` on `origin/staging` reported 77 package headings across 39 crate names; 22 names have multiple distinct versions. Examples: `base64` 0.22/0.23, `bzip2` 0.4/0.6, `getrandom` 0.2/0.3/0.4, `itertools` 0.11/0.13/0.14, and `objc2` 0.5/0.6. Most are upstream-selected; no safe version unification was identified.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source imports manually. Removed the unused direct `jiff-tzdb` and `sherpa-onnx-sys` entries, both still required transitively, and the duplicate provider `tokio` dev-dependency.
- Removed the direct `tokio-util` `codec` feature request because Hull source does not use its codec API. `h2`/Reqwest still enable it transitively, so the resolved feature set is unchanged. No other safe feature reduction was identified.
- This batch cleans manifest declarations, not resolved packages; no package or compiled feature was removed from the graph.

## Runtime API audit (2026-11-03)

- `hull-runtime` is workspace version 0.1.0, unpublished on crates.io, with no release or documented API deprecation policy found. This permits narrow removal of wrappers whose behavior is fully represented by a canonical API; it does not justify deleting distinct semantics.
- Providers audit (2026-11-03): removed the unreferenced `ProviderInputEstimate`, `InputTokenProvenance`, and `InputRequestCoverage` types and exports (88 lines). Repository search found no call sites; exact input counting remains available through `Provider::count_input_tokens`. `cargo test -p hull-providers` passed (158 tests), as did workspace formatting and strict Providers Clippy. Runtime-owned `ProviderRequest` constructor edits in `host_config` and `context_compaction` remain deferred at the owner’s request.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- Provider sub-audit (2026-11-03): removed `provider_trait_is_object_safe` from `crates/providers/src/lib.rs`. Runtime already compiles multiple `dyn Provider` uses, so the compile-time mirror added no coverage. No send, draft-persistence, restart-replay, or redaction tests were removed; provider routing, auth, streaming, and concurrency coverage remains. Item 1's Runtime audit remains with core-impl-3.
- [ ] 2. Store mirror tests, core-impl-2 (9k target; #1223 removed 811 lines from `away.rs`; #1280 merged, #1284 open)
- [ ] 3. App mirror tests, ui-impl and ui-impl-2 (8k; active, shell cuts and decisions/bootstrap cuts in progress; ui-impl-2 removed the internal seat-view refresh-backoff assertion, keeping the send-guard and held-delivery replay tests)
- [ ] 4. Non-send receipts and payload hashes, core-store-split (6k)
  Partial decision-cancellation cut (#1421, 64 net lines): removes the obsolete legacy payload-hash replay fallback and its SQL-mutating fixture. Exact current-hash replay, changed-payload conflict, and event-history assertions remain. No send/draft receipt or hash code changed; retained coverage includes `host_turn_is_durable_and_command_replay_never_admits_twice`, `draft_survives_reopen_and_older_saves_cannot_replace_it`, and `seat_message_pause_is_atomic_and_replay_returns_the_same_held_receipt`. Focused cancellation test passed; full `hull-store` suite: 355 passed, 0 failed; workspace fmt and strict Store Clippy pass. Item 4 remains open.
  Presence module cut (#1427, 35 Rust lines net): removes persisted payload-hash and command-receipt replay from `Store::set_presence`, the exact-replay/hash-conflict mirror assertions, and the Runtime replay-contract wording. The command still validates local-user authority, expected revision, interval transitions, and journals events transactionally; presence and returned-interval reconstruction remain durable. Kept tests include `presence_transitions_are_revisioned_and_survive_reopen`, `public_store_presence_is_revisioned_and_durable`, and `runtime_presence_and_briefing_facade_uses_local_user_scope`. Full Store tests passed (355), full Runtime tests passed (717, 3 ignored), workspace fmt and strict Store/Runtime Clippy passed. Item 4 remains open.
- [ ] 5. Crash-recovery coordination, core-impl (5k estimate; Area 5B recovery-gate cut in #1461: 106 files, 1,014 insertions and 5,563 deletions against staging. Removed process-local recovery permits while retaining durable startup reconciliation and project-scoped owner fencing. Compact-retry usage remains tied to the source attempt's immutable owner fence. Runtime validation passed: fmt, strict Clippy, 573 unit tests, all integration targets; broader item remains open.)
- [x] 6. Compaction checkpoint lineage: #1230 Runtime context compaction +23/-227; #1231 Store context compaction +65/-258; #1241 Runtime tests +29/-471; combined +117/-956, net -839. The seven supported Runtime journeys remain, as do two checkpoint-path-swap security regressions. Store retains `expected_parent`, revision CAS, expected-valid-tip invalidation, row-local invalidation, and the receipt/event API; no further lineage-enforcement remainder was found.
- Follow-up in this PR: remove the unused event-derived `ContextCheckpointDivider` projection and its Store/Runtime facades. Workspace search found no app, GOAL, or design caller. Admission history, checkpoint references, durable events, invalidation, and receipt replay remain. Retained restart/replay coverage includes `automatic_checkpoint_admission_emits_one_atomic_durable_event`, `invalidation_is_row_local_and_replays_its_event_receipt_once`, `manual_checkpoint_preflights_then_replays_receipt_before_rechecking_owner`, and `public_generation_compacts_prompt_without_rewriting_durable_transcript`.
- PR #1570 (core-runtime-split): Automatic summaries persist in the transcript and later prompts project the newest valid covered-prefix summary without changing durable history. Manual `/compact [guidance]` keeps its owner-fenced checkpoint flow and `PreCompact`. The restart-backed `public_generation_compacts_prompt_without_rewriting_durable_transcript` test (1 passed) and strict Runtime Clippy passed on the latest staging-merged tree. Remaining legacy checkpoint cleanup is reserved for PR 2.
- [x] 7. Routine send ledger done (#1227, -3,073); 7b leftovers audited, 0 lines left. Routines capture scaffolding was removed by #1218 (465 production lines deleted, 2 added). Keep mounted regression `mounted_stale_edit_refreshes_and_preserves_the_draft`: concurrent revisions cannot discard the unsaved text, target, or recurrence. No safe conflict-flow deletion is evidenced. Pagination-only follow-up (PR #1358): 77 Rust additions, 167 deletions, net -90. The App adapter gathers bounded Runtime pages so the complete list appears without manual Load more or offset-aware view state; stale-result guards, deleted/duplicate filtering, retry, last-run metadata, and conflict drafts remain.
- [x] 8. Capture, proof and footprint scaffolding, core-lint-and-panics (4,147 net lines removed. Deleted the obsolete F6 matrix, feature-gated proof socket, and unused standalone seeders while preserving `capture_seed`, active UI capture routes, and protected store paths. Five release samples each at 1 and 10 seats verified; median idle RSS 114,480/116,880 KiB, or 266.7 KiB per added seat. Full data and raw CSV hash are in `docs/qa/footprint-baseline.md`. `cargo fmt --all -- --check`, strict workspace Clippy, workspace all-target tests, and doc tests pass.)
- [ ] 9. Seat start eligibility and `WorkStartError`, core-store-split (3k)
- [ ] 10. Runtime tool modules and config, core-impl (3k)

## Batch 2 (est. lines)

- [ ] 11. Decisions view, ui-impl-2 (3k; #1299 +35/-112, #1332 +26/-53, #1339 +17/-23. Combined +78/-188, net -110. No behavior tests were deleted; retry, draft, replay, and navigation coverage remains. The bulk/mirror tests cut remains open.)
- [ ] 12. User model, core-app-split (4k)
- [x] 13. Briefing, away, startup snapshot: the original audit found no safe briefing/startup production cut. #1223 removed the redundant away interval pre-scan, reviewed by core-qa. Follow-up in this PR removes per-effect identity lookups from the general briefing event fold. The separate tool-activity scan still resolves effect identity for dispatch and settlement events it counts. No tests were deleted. The full Store package tests, formatting, and strict Store Clippy passed.
- [ ] 14. Project home and events, ui-impl (2k)
- [x] 15. Store project and team plumbing, core-impl-3 (partial cut: removed unused project-mutation eviction-history tracking, 81 deletions, 3 additions, 78 net). Current-tree audit: Runtime retains portable project import/export and root validation in `crates/runtime/src/project_definition.rs`, team/pod workflows in `crates/runtime/src/team_composition.rs`, and project undo in `crates/runtime/src/project_undo.rs`. No further dead path is evidenced.
- [x] 16. Provider auth adapters and tests, core-impl-3 (46 test-fixture lines removed in PRs #1267 and #1270. Current-tree review retains refresh/rotation, cross-process serialization, and secret-safe diagnostics. Coverage includes `refresh_waiter_uses_keychain_profile_rotated_by_another_process`, `separate_descriptors_serialize_on_the_same_credential_lock`, `lock_file_name_does_not_disclose_credential_reference`, and both OAuth safe-diagnostics tests. No further auth deletion is evidenced.)

## Batch 3 (est. lines)

- [ ] 17. Recently Done deletion approved 2026-11-04 by main-lead; core-impl is removing the Project Home list/detail and Store/Runtime projection while retaining shared acceptance/replay contracts and return briefing. No schema migration work is included.
- [ ] 18. Schema migrations: #1266 (-599) established fresh initialization from `current_schema.sql`. PR #1515 removes the residual immediate-prior-version migration path and migration module, retains current-schema initialization, and rejects mismatched nonzero store versions with one clear fresh-data-dir error.
- [x] 19. Generation admission and activation reviewed, core-runtime-split: consolidated duplicate interrupted-retry dispatch (37 deletions, 11 additions, net -26). Retained admission, replay, exact-retry, and V2-03b route-pinning paths; no larger safe deletion was evidenced.
- [ ] 20. Staged write, blocked run, landing, outbox, core-impl (2.5k)
- [x] 21. Proof scaffolding in production code, core-lint-and-panics: capture-only app fixtures are now compiled for tests and `offscreen-capture`, not normal builds; persisted `AcceptWork` behavior remains live.
- [x] 22. Cancelled by Tayo: Settings shortcuts editor and provider profiles stay (0)
- [x] 23. Workflows and terminal modules, core-impl-3 (audited, 0 lines, terminal.rs gone in #1224)

## Read-only store audit (2026-11-03)

- Retain migration coverage for schema 8 run/attempt/transcript continuity and foreign-key integrity; schema 9 unknown project creation time; schema 10 roster/event cursor continuity; schema 13 event-row and sequence conversion; schema 31 lifecycle backfill; schema 43 behavior cursor; schema 47 pending staged-write identity and hashes; schema 49 work obligations; and schema 51 delivery policy and cursor. Each protects distinct persisted-state behavior.
- Low-risk deletion candidate for a later single-file change: `project_mutation.rs::schema_36_migrates_staged_writes_with_undo_marker` builds an empty current-schema database, removes the marker column, sets version 36, then checks only that migration restores the column. It contains no historical staged-write rows; current-schema tests cover the marker's behavior. No test source was changed in this audit.
- The `transactions.rs` “usage upgrades” match is current behavior, not schema migration coverage. Next: review schema-36 removal as its own focused change, preserving the current-schema undo behavior tests.

- #1260 trimmed unused ZIP defaults and the app objc2 pin (199 deleted, 40 added).

- #1253 removed the About release check, 320 deleted and 16 added, keeping the installed-version display.

- #1305 removed Shortcuts swap-on-conflict and undo (-692). #1310 replaced Loader 2 with a plain spinner and merged the truncate helpers (-416 net).
- Shortcuts conflicts-only filter chip removed (this PR): recording already refuses a taken chord, so a conflict only comes from a hand-edited keymap file, and rows still flag it. Net -42 lines.

- #1320 removed the Shortcuts conflicts-only filter chip (-42 code). #1315 ticked the Providers frames in Slice 11.
- #1333 fit the Hull chat composer to the chat column. #1345 fixed the seat message box clipping its third line (+8 px height).
- Project home no longer renders the Seat plans section (ia.md Project home item 4), net -191. The seat view's own plan strip and its loader stay.
- Sidebar footer provider usage chip removed (this PR, net -523): not in ia.md, sidebar.md, GOAL or GOAL-V2. Cost stays on Project home and the seat view; the context ring is separate. Runtime provider_usage_snapshot and the CLI pipe stay.
- Dead-code allow sweep: removed 15 `#[allow(dead_code)]` in bootstrap, provider_connection and project_home, made the unread list offset test-only, net -37. Compiler finds no unused theme tokens or components. Away, Providers profiles, plan strip and Voice all map to a spec or GOAL line, so no cuts there.
- Item 14 (Project home), part 2: removed the Seats list from Project home (ia.md item 4) with its dead helpers, the seat preselect path in New work and its test, net -260. The header still shows working/idle counts. Remaining item 14: legacy rootless fallback is core-app-split's.
- Sidebar footer provider usage chip removed (#1351, net -523): not in ia.md, sidebar.md, GOAL or GOAL-V2. Cost stays on Project home and the seat view; the context ring is separate. Runtime provider_usage_snapshot and the CLI pipe stay.
- Area 13 follow-through (#1365) removed `away.rs::stale_revision_and_reusing_closed_interval_are_rejected`, whose cases are covered by `tests/away.rs::public_store_presence_is_revisioned_and_durable`. This follow-up removes the 13-line `Store::away_interval` read API after confirming no production callers. Runtime and CLI continue using the latest-returned read; briefing still resolves requested intervals internally by ID. Tests retain exact start/end cursors, reopen, latest-returned, malformed-journal, and interval-specific briefing cursor coverage. No further briefing or startup-snapshot deletion is justified: compact 129-project cursors, scope/legacy-schema checks, bounded activity and oversized-scan behavior remain; startup snapshots retain long-history, retry-selection and concurrent snapshot consistency checks. `cargo fmt --all -- --check`, `git diff --check origin/staging...HEAD`, strict Store Clippy, all-target Store tests (356 passed), and Store doc tests passed.
- Sidebar provider usage chip removed again (this PR): the app-owned snapshot fetch and footer UI are gone. Runtime provider_usage_snapshot and the CLI/pipe event remain for machine-readable output, token usage aggregation remains for seat/mission costs, and project-home/seat cost surfaces stay. This supersedes the prior restore note.
- Area 13 follow-through (this PR) removes only `away.rs::stale_revision_and_reusing_closed_interval_are_rejected`, whose stale-revision and closed-interval cases are covered by `tests/away.rs::public_store_presence_is_revisioned_and_durable`. The public briefing acceptance test still proves pinned high-water across later writes and reopen. No further deletion was justified: briefing retains compact 129-project cursors, scope/legacy-schema checks, bounded activity and oversized-scan behavior; startup snapshots retain long-history, retry-selection and concurrent snapshot consistency checks. No production behavior changed. `cargo fmt --all -- --check`, `git diff --check`, strict Store Clippy, all-target Store tests (353 passed), and Store doc tests passed.
- Slice 14 Store API audit (this PR): removed the unused non-run `replay_seat_working_directory_change` entry point after workspace search found only its declaration and one test call; Runtime calls the owner-fenced `replay_seat_working_directory_for_run` path. The standalone setter's same-command replay assertion, persistence-after-clear/reopen test, and run-bound replay/owner checks remain. `cargo fmt --all` and `git diff --check` passed. No Cargo build, test, or Clippy command was run per the user's explicit instruction; PR CI remains the validation path.
- Core dead-API audit (2026-11-04): removed the unreferenced `Scope::validate_parentage` helper and its foreign-parent error variants; Store's relational constraints enforce persisted ancestry. Kept the constructor and deserialization checks that a slice requires a mission. Removed the helper's three contract assertions. Net 43 Rust lines removed. `cargo fmt --all -- --check`, `cargo test -p hull-core --all-targets` (55 unit, 24 integration), strict `cargo clippy -p hull-core --all-targets -- -D warnings`, and `git diff --check` passed.
- Unused public API sweep (design-architect): removed pub fns with no caller outside their declaration: `OpenAiAdapter::with_siwc`, `with_siwc_and_idle_timeout`, `with_storage` (plus its always-false `store` field), `AnthropicAdapter::with_subscription_oauth` and `_and_idle_timeout`. Net about -74 Rust lines (`evidence_by_ids` is left to core-store-split's PR). Send, draft, restart-replay and redaction code untouched. Strict clippy on providers, store and runtime all-targets and 124 providers tests pass.
