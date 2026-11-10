---
id: OPR.99.0.17.14
slice: 14-deletion-pass
mission: hull-v1
status: active
stage: wip
created: 2026-11-03
intent: "Delete 50k+ of ~289k lines of alpha over-building with no change to GOAL capabilities."
---

# Slice 14: Deletion pass

Tayo's direction (2026-11-03): 50 to 100k lines can go without changing function. Deletion beats new work. No PR size cap (#1209). Merge bar is green checks and no leaked secret.

## Keep

GOAL and GOAL-V2 capabilities. Preserve send, draft, persistence and data-loss safety, and secret redaction with only the tests needed to protect them. Hull runs long-lived agent teams. Keep a swarm running: restart, handoff and many seats must just work. Anything that gets in the way of that is cut.

Tayo's 6 Nov send-path goal remains: keep caller-created work and seat messages on the existing Runtime/Store Generate admission seams without adding a public API or persistence machinery. App seat chat uses `Runtime::deliver_seat_message`; work generation uses the existing Generate path. Store admission persists an admitted initial user turn directly as a transcript message; the obsolete test-only transcript-file reader and its error variants are removed. Messages sent while a seat is running wait in Runtime memory and are delivered on the next turn while the process remains running. This in-memory queue is accepted alpha behavior, not a deletion target or a promise of restart durability. Preserve seat-control actor, holder, request, and revision authorization, the durable paused-admission guard, Store and local quiescence checks, send, draft, restart, and secret safety. The opaque process-local seat-control capability and its persisted digest are not required.

## Delete bias

State machines, fences, leases, lineage, hash and receipt machinery on non-send paths, error taxonomies, duplicated logic, capture and fixture code in production files, wrappers and one-impl traits, never-called `pub` items, and tests that mirror the code they test. Do not move code aside. Git history is the backup.

## Measured baseline (`wc -l` on staging `f57d9d66`, 2026-11-03)

Rust total about 289k: runtime 106.5k, app 84.5k, store 70.8k, providers 13.3k, core 8.2k, voice 2.0k, mcp 1.7k.
Tests are about 123k of that: `crates/*/tests` 37.6k, `runtime/src/tests` 15.1k, inline `#[cfg(test)]` modules 69.8k (approx).
Examples are 4.0k. Mentions: receipt 2051, fence 2630, lease 1319, payload_hash 488.

## Ranked areas, batch 1

Estimates are measured size times a judgment ratio. Owners report real removed lines per PR. Order is by lines at stake.

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 1 | Mirror-the-code tests, runtime and providers (`runtime/src/tests.rs` 4818, `runtime/src/tests/*` 15.1k, `runtime/tests`, provider `*_tests.rs` 5.2k) | ~35k | 12k | core-impl-3 |
| 2 | Mirror-the-code tests, store (`store/tests/transactions.rs` 2587, `away.rs` 2027, `user_model.rs` 1773, `transaction_replay.rs` 1754, inline modules) | ~30k | 9k | core-impl-2 |
| 3 | Mirror-the-code tests, app (`shell/tests.rs` 2914, `decisions_view/tests.rs` 2051, `recovery_focus_tests.rs` 1435, inline modules) | ~25k | 8k | ui-impl |
| 4 | Command receipts and payload hashes on non-send commands (`replay_receipt`, `save_receipt`, `payload_hash` in 58 files) | 2051 + 488 refs | 6k with tests | core-store-split |
| 5 | Crash-recovery coordination (reviewed; no safe deletion candidate that preserves the current GOAL proof contract) | ~9.1k | 0 | core-impl |
| 6 | Compaction checkpoint lineage (`context_compaction` store 2379 and runtime 2025, `manual_context_compaction` 1168, runtime tests 2300) | ~7.9k | 4.5k | core-runtime-split |
| 7 | Routine send stages and routine editor (`routine_send` 2476, `routine` 1225 and tests 1459, runtime `routines` 1156, app `routines_view` 2418 and `presentation` 1473) | ~10.2k | 4.5k | core-store-split then core-lint-and-panics |
| 8 | Capture, proof and footprint scaffolding (`examples/capture_seed` 1662, `f6_footprint` 1067, `user_model_capture_seed` 678, `launch_perf_fixture_seed` 135, app `fixtures` 512 and `bootstrap/fixtures` 242, `footprint_proof` 456, `away_capture` 181, routines capture fixtures ~400) | ~5.3k | 4k | core-lint-and-panics |
| 9 | Seat state, start eligibility, `WorkStartError` (see [deletion plan](../../../../docs/design/deletion-plan.md)) | ~3.5k | 3k | core-store-split |
| 10 | Runtime tool modules and config (`todo` 2071, `host_config` 2055, `ask_user` 1155, `web_fetch` 1587, `transcript_artifacts` 1134) | ~8k | 3k | core-impl |

Batch 1 total about 54k. Do production items 4, 6, 7 and 9 first, because they remove the code the mirror tests (1 to 3) cover.

## Ranked areas, batch 2

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 11 | Decisions view (`decisions` 1555, `decisions_view` 1715, `detail` 1810, `voice` 1140, `keyboard` 472, `proposal` 418, tests 2051) | ~9.2k | 3k | ui-impl-2 |
| 12 | User model (audited 2026-11-07; no safe code deletion found. Preserve current privacy, provenance, persistence, learning, correction/forget, and keyboard behavior) | ~10.5k | 0 | core-app-split |
| 13 | Briefing, away, startup snapshot (`briefing` 1978, `startup_snapshot` 1488, `away` 600, app `shell/away` 1439, store `tests/away` 2027) | ~7.5k | 4k | core-impl-2 |
| 14 | Project home and events (`project_home` 2315, `shell/project_events` 1836, `project_home_rendering` 1151, `widgets` 1390) | ~6.7k | 2k | ui-impl |
| 15 | Store project and team plumbing (`project_definition` 1131, `team_composition` 1105, `seat_working_directory` 852, `project_mutation` 822) | ~3.9k | 1.5k | core-impl-3 |
| 16 | Provider auth adapters and tests (`openai_siwc` 1073 + tests 1401, `anthropic_oauth` 817 + tests 860, `adapters/tests` 1866) | ~6k | 2k | core-impl-3 |

Batches 1 and 2 total about 66k est. Findings not worth a slice line: only one `pub fn` in store and runtime is never referenced (`host_provider_route_settings`), and 49 error enums total a few hundred lines, so an unused-pub or error-taxonomy sweep yields little. The weight is tests (~123k lines), recovery and receipt machinery, and capture scaffolding. V2 skills, hooks, web search and commands (~5.3k) serve GOAL-V2 and stay, except mirror tests.

## Ranked areas, batch 3 (no GOAL line)

Dead-code scan: only 2 traits have one impl (`Transcriber`, `TranscriptionSession`, tens of lines), so over-generic traits are not a lever. These areas have no matching line in GOAL.md or GOAL-V2.md (grep count 0 unless noted). Each owner confirms by deleting and checking the app still builds, and keeps anything GOAL needs.

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 17 | Recently Done (approved for deletion 2026-11-04; remove Project Home list/detail and its projection APIs, retaining shared accepted-work persistence/replay and return briefing) | ~2.2k | ~2.2k | core-impl |
| 18 | Schema migrations (audited 2026-11-08: the named migration modules are already absent on current staging; `current_schema.sql` is the sole schema definition, with the current one-version initializer and mismatch reset path retained) | already absent | 0 | core-impl-2 (audit complete) |
| 19 | Generation admission and activation (store 1167, runtime 1017, `generation_activation` 528, `generation_commands` 563). V2 names it once, check | ~3.4k | 2k | core-runtime-split |
| 20 | Staged write, blocked run, completed outcome landing, effect outbox (1448, 1342, 765, 350), unless item 5 removed them | ~3.9k | 2.5k | core-impl |
| 21 | Proof scaffolding in production code: `web_search/acceptance.rs` 926, app `fixtures.rs` 512, acceptance branches in `project_work`, `work_validation` | ~1.6k | 1.2k | core-lint-and-panics |
| 22 | Cancelled by Tayo: Settings keeps the editable shortcuts panel and provider profiles. About (version), usage, provider sign in/out/reconnect, voice settings and Copy seat ID also stay. Only dead UI is cut. | 0 | 0 | none |
| 23 | Workflows and terminal modules (`workflows` 593, `terminal` 1257). V2 names each once, check | ~1.9k | 1k | core-impl-3 |

Batches 1 to 3 total about 75k est. The remaining 25k comes from a measured pass after batch 1 lands and real ratios are known.

## Ranked areas, batch 4 (app and runtime, 01:05Z 11-04, rg and wc only)

Staging `origin/staging` at 01:05Z. Pools: app prod 54.0k, inline tests 14.1k, test files 9.7k. Runtime prod 44.5k, inline tests 17.6k, test files 39.5k. Tests are 58% of both crates, so most of the lever is tests. Still open from earlier: recovery gate (`store/recovery_gate.rs` 1,486, Area 5 B), item 20, CLI cuts, Chat Find, routine editor 7b. Estimates are judgment, owners report real lines. Each PR is one area, no size cap, lists kept send, draft, restart-replay, redaction and traversal tests.

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 21 | Runtime acceptance files: `tests/user_model_facade` 1,647, `seat_view_facade` 1,435, `work_routing_acceptance` 1,214, `route_fallback` 1,172, `mcp_stdio_acceptance` 1,079, `cli_acceptance` 983, `process_tool_acceptance` 963. Keep one case per behavior | ~8.5k | 3k | core-impl-3 |
| 22 | Runtime `src/tests.rs` 4,709 plus `tests/hooks` 939, `team_composition` 913, `control_replay` 809, `wake_scheduling` 788, `prompt_context` 736, `portable_instruction_retry` 718 | ~9.6k | 3k | core-impl-2 |
| 23 | Compaction runtime: `tests/context_compaction_runtime` 2,005, inline `context_compaction` tests 625, `compact_caller_recovery` 280, `manual_compaction` | ~3.3k | 2k | core-runtime-split |
| 24 | App inline tests: `project_home` 1,285, `shell/project_events` 1,285, `seat_view` 1,157, `hull_conversation` 1,135, `palette` 988, `routines_view` 812 | ~6.7k | 2.5k | ui-impl |
| 25 | App test files: `shell/tests.rs` 2,414, `decisions_view/tests.rs` 1,968, `runtime_data/bootstrap/tests.rs` 1,277 | ~5.7k | 2k | ui-impl-2 |
| 26 | Runtime `lib.rs` inline tests 2,587 (shutdown, admission, mirror checks) | 2.6k | 1.5k | core-runtime-split |
| 27 | Runtime `todo.rs` 2,155 (1,580 inline tests) and `web_fetch.rs` inline 773, `ask_user` inline 733 | ~3.1k tests | 1.5k | core-impl |
| 28 | App transcript research result parser/renderer (audited 2026-11-07 after the split; no safe deletion. Retain result recognition, URL redaction, statuses, and bounded previews; assistant-answer source links remain unchanged) | ~0.8k | 0 | core-app-split |
| 29 | App scaffolding: `fixtures` 329, `capture_fixtures` 116, `offscreen_capture` 448, `bootstrap/fixtures` 240. Keep what `scripts/ui-capture` calls | ~1.1k | 0.6k | core-qa |
| 30 | App loader animation: `loader_two` 168, `loader_motion` 154, `waiting_mark` 87. Replace with the existing gpui-component spinner | ~0.4k | 0.3k | ui-impl-2 |
| 31 | Runtime small modules audit: `lifecycle.rs` 355 (idle and wake policy), `runtime_lifecycle` 352, `portable_instruction_update` 338, `startup_reconciliation` 320 (goes with the recovery gate), `voice_model_install` 550 and `voice.rs` 502 overlap with `crates/voice` | ~2.8k | 0.8k | core-runtime-split |

Batch 4 total about 17.2k est. Production-first order still applies, so do 31 before the tests that cover it.

## Ranked areas, batch 5 (store, providers, core, mcp, voice, 01:10Z 11-04, rg and wc only)

There is no `crates/cli`. The CLI is in `runtime/src/cli*`, covered by the CLI cuts. Pools on staging: store prod 31.8k, inline tests 8.4k, test files 19.8k. Providers prod 6.2k, inline 2.0k, test files 5.3k. Core prod 6.0k, tests 2.3k. mcp 1.7k and voice 1.3k are small. Core `workflows` exports are live (checked by caller grep), so no core prod cut, only core tests. Tests are 47% of store and 54% of providers.

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 32 | Store tests, transactions and replay: `tests/transactions` 2,157, `transaction_replay` 1,375, `wake_and_write_recovery` 826, `restart_recovery` 673, `coordinator` 511 (recovery-gate tests go with Area 5 B). Keep restart_recovery core case | ~5.5k | 2.5k | core-impl-2 |
| 33 | Store tests, features: `tests/user_model` 1,537, `decisions` 1,272, `away` 1,212, `seat_view_acceptance` 1,131, `store_acceptance` 789, `seat_lifecycle_races` 753, `project_mutation` 710, `portable_source_write` 531, `seat_todo` 526, `seat_start` 511, `seat_lifecycle` 478 | ~9.4k | 3.5k | core-store-split |
| 34 | Store inline tests: `briefing` 1,569, `manual_context_compaction` 1,173, `context_compaction` 977, `blocked_run` 727 (item 20), `team_composition` 717, `seat_model` 500, `startup_snapshot` 393, `seat_working_directory` 366, `routine/tests.rs` 1,388 | ~7.8k | 3k | core-store-split |
| 35 | Provider test files: `adapters/tests.rs` 1,889, `openai_siwc_tests` 1,379, `openai_tests` 1,079, `anthropic_oauth_tests` 838, inline `lib.rs` 607 and `openai.rs` 604. Keep one stream, one tool call, one rate-limit fallback, one auth refresh and one redaction case per adapter | ~6.4k | 2.5k | core-impl-3 |
| 36 | Provider production: `anthropic.rs` 1,343, `openai.rs` 1,233, `openai_siwc.rs` 1,073, `anthropic_oauth.rs` 817, `provider.rs` 876. Look for duplicate request builders and idle-timeout variants (`with_*` constructors already queued) | ~5.3k | 0.8k | core-impl-3 |
| 37 | Store `routine` and `routine/occurrence_*` (1,137 + 658 + 415) after the routine editor cut 7b: delete send stages not reachable from run-now and scheduled runs | ~2.2k | 0.8k | core-store-split |
| 38 | Core tests: `core/tests/public_contract.rs` 461, inline `workflows/decision` 320 and `occurrence` tests, 1,680 inline total. Keep serialization round-trip and redaction cases | ~2.3k | 0.8k | core-lint-and-panics |
| 39 | mcp and voice: `mcp/tests/protocol.rs` 573 and inline 375, `voice/capture.rs` inline 389. Keep one stdio connect, one tool call, one capture start/stop | ~1.3k | 0.5k | core-lint-and-panics |

Batch 5 total about 14.7k est. Batches 4 and 5 together about 32k est. Store and provider tests overlap items 2, 6, 7, 13, 16 and 20, so owners dedupe against those PRs before cutting.

## Ranked areas, batch 6: speculative machinery audit (02:50Z 11-04, rg, wc and design-researcher's scan)

Test for each module: what does the user lose if it goes, or is there a plain version of about 200 lines. Sizes are production plus tests at staging `ab74c813`. "Lines out" is a rough estimate, to be replaced by `git diff --shortstat` in the PR. Ranked by lines out per effort. Keep: routines, user model, web, hooks, file undo, shortcuts, Cmd+F, Settings, send and persistence safety.

| # | Machinery | Measured | Plain version | Lines out | Effort | Owner |
|---|-----------|----------|---------------|-----------|--------|-------|
| 40 | Startup recovery snapshots: `store/startup_snapshot.rs`, `runtime/startup_reconciliation.rs` | Recovery and retry use bounded, consistent reads | Keep snapshots and recovery ordering, including long-history, retry-selection, and concurrent consistency coverage. Revisit only after the owner-generation, cancel, and receipt cuts | No cut established | S | core-impl-2 (R6) |
| 41 | Compaction stack: store `context_compaction` 1,602, `manual_context_compaction` 1,118, `manual_compact_caller` 198, runtime `context_compaction` 1,804, `manual_compaction` 488, `compact_caller_recovery` 320, tests `context_compaction_runtime` 2,273, `compact_recovery` 390, app and CLI `compact` 220, 2 tables (39 schema lines) | GOAL 14 says "compaction as a plain summarize" | One summarize call over the older transcript. Store the summary as a transcript message with a covered-up-to marker (about 400 lines). Drop content-addressed checkpoints, invalidations, compare-and-admit, caller-retry identities and private-artifact recovery. Keep `/compact`, auto compaction and the PreCompact hook | ~6.5k | M | core-runtime-split, one owner end to end, message core-store-split before touching store files |
| 42 | `runtime/src/tests.rs` 4,513 and `app/shell/tests.rs` 2,373 | Largest test files, mostly internal structure | Keep send, draft, restart, redaction and one traversal case per file | ~3.5k | S | core-runtime-split, ui-impl |
| 43 | Owner generations, leases and fences across shared Store clients: `OwnerFence`, `owner_leases`, transactional `validate_fence`, `LeaseHeartbeat`; 18 production modules use the check | The Store's OS coordinator file lock excludes another process opening the same database; Runtime's cancellation token and attempt ID prevent cancelled work from landing late | Remove execution-owner generations, leases and transactional fences, plus persistent wake-claim rows, holder/expiry/per-wake generation and claim receipts. Runtime tracks awake seats in memory and starts with none after restart. Preserve the Store coordinator lock, in-process cancellation and exact attempt-ID guards, restart/lost-result behavior, completed-outcome no-double-completion and startup recovery. Remove takeover and held-delivery paths under the send-path decision | Approved cut; measure in PR | S | core-impl, Store first then Runtime; coordinate overlapping Store files with core-store-split |
| 44 | Send replay variants: `generate_replay.rs` 311 (8 near-identical `admit` and `replay` functions: `_for_decision`, `_with_dispatch_tracking`), `generation_admission` 833, `blocked_run` 1,219 | Callers use one or two variants each | One direct `admit_generate` and one `replay_generate`; remove command-ID replay and uncertain-dispatch blocking. On crash, mark the in-flight run interrupted and let the user resend; retain visible failure messages | ~0.9k | M | core-store-split |
| 45 | `runtime/host_config.rs` 1,934 (1,198 prod: route loading, OAuth profiles, tool registration, defaults) | Settings provider profiles and sign-in stay | Read one routes file into a plain struct. Move tool registration next to the tools. Keep profile edit | ~1.0k | M | core-runtime-split |
| 46 | `runtime/todo.rs` 1,970 (552 prod) and `store/todo.rs` 383 | Durable todos stay | Cut tests to nudge, one-active-item, restart read | ~1.2k | S | core-runtime-split |
| 47 | `store/briefing.rs` 1,932 (394 prod) | **Deferred by main-lead.** Keep the existing interval-specific bounded pages, snapshot cursor, recorded order (newest first unless Runtime order says otherwise), and truthful partial-load errors/retry required by the Away contract. Do not simplify to one query or remove the cursor. | 0; cut deferred | Deferred | core-store-split (overlaps item 34) |
| 48 | `staged_write.rs` 1,040 and `project_mutation.rs` 733 | File undo and startup recovery remain required | A temp-file rename is not a safe replacement while pending-write recovery and undo are required; preserve the current intent, settlement, and reconciliation path | No cut in this batch | M | core-store-split; revisit only if core-runtime-split proves recovery and undo are no longer required |
| 49 | Unused schema: `project_mutation_history` (no live references), `routine_revisions` (its two write-only append calls are removed by the current Store audit; `routines.revision` CAS remains), `human_control_leases` and `human_control_state` are part of the pending send-path cut | Verified by design-researcher; startup snapshot control projection reads `human_control_state` | Remove `project_mutation_history` and the human-control tables from the fresh schema; the separate `routine_revisions` audit is complete | ~0.1k, 2 tables | XS | core-store-split |
| 50 | Potential duplicates: `team_composition.rs` create/set plain and lead variants; `seat_working_directory` replay and run-scoped variants | Team composition variants have distinct callers: Runtime uses lead APIs, while `capture_seed` uses plain create/assignment with `Actor::User`; the unscoped rename methods were removed in PR #2368 | Check remaining pairs for safe consolidation. Keep completed-outcome landing's atomic transaction and replay protection; revisit it only after the owner-generation, cancel, and receipt cuts | Measure in PR | S | core-store-split for pairs; core-impl-2 for landing (R6) |
| 51 | Routine send: no `routine_send.rs`. `store/routine.rs` 1,137, `occurrence_admission` 658, `occurrence_input` 415, `routine/tests.rs` 1,305, app `send_routine_intent_to_lead` | Routines stay | Same as item 37. Run now and a scheduled run share one admit | ~2.2k | M | core-store-split |

Item 43 is approved to remove execution-owner and persistent wake-claim machinery. Runtime owns the in-memory awake-seat set and starts empty after restart. Defer completed-outcome and startup simplification until after this and the receipt cuts. Item 41 still needs before/after `wc` and the kept send, restart-replay, and redaction tests named in its PR.

### Keeping speculative machinery out

Add one line under Rules in AGENTS.md. No gate, no review step, no polish reduction:

> Write the plain version first. Add a lease, fence, journal, replay, cursor, hash, retry identity or second variant of an existing function only in the PR that fixes a failure you saw, and name that failure in the PR.

Reviewers already read the diff, so they apply it by asking "what failed?" when they see such a name.

## Test-cut guard (items 1 to 3 and any test removal)

Delete a test only when its code is deleted or it asserts internal structure (ranking, stages, hashes, private helpers). Keep any test that sends a message, saves or loads a draft, replays after restart, or checks secret redaction. For each file you cut, list the kept tests of those kinds in the PR. Name-based cuts lost about 50 such tests before.

Pruning rule for the big test files: tests assert behaviour and data, not markup, classes, layout or snapshots. Cut the ones that do.

## Proof

Each PR states lines removed (`git diff --shortstat`) and what it deleted. Merge bar is fmt, strict Clippy and existing tests on the PR head. Each owner keeps one test each for send, save-draft, restart persistence and redaction in the area it touches.
