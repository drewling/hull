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

GOAL and GOAL-V2 capabilities. Basic send, save-draft, persist-across-restart and secret redaction, each with one test. Everything else is a candidate.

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
| 5 | Crash-recovery coordination (`recovery_gate` 1894, `startup_snapshot` 1488, `blocked_run` 1342, `generation_admission` store 1167 and runtime 1017, `staged_write` 1448, `completed_outcome_landing` 765, quiesce, lease, fence) | ~9.1k | 5k | core-impl |
| 6 | Compaction checkpoint lineage (`context_compaction` store 2379 and runtime 2025, `manual_context_compaction` 1168, runtime tests 2300) | ~7.9k | 4.5k | core-runtime-split |
| 7 | Routine send stages and routine editor (`routine_send` 2476, `routine` 1225 and tests 1459, runtime `routines` 1156, app `routines_view` 2418 and `presentation` 1473) | ~10.2k | 4.5k | core-store-split then core-lint-and-panics |
| 8 | Capture, proof and footprint scaffolding (`examples/capture_seed` 1662, `f6_footprint` 1067, `user_model_capture_seed` 678, `launch_perf_fixture_seed` 135, app `fixtures` 512 and `bootstrap/fixtures` 242, `footprint_proof` 456, `away_capture` 181, routines capture fixtures ~400) | ~5.3k | 4k | core-lint-and-panics |
| 9 | Seat state, start eligibility, `WorkStartError` (see [deletion plan](../../../../docs/design/deletion-plan.md)) | ~3.5k | 3k | core-store-split |
| 10 | Runtime tool modules and config (`todo` 2071, `host_config` 2055, `ask_user` 1155, `web_fetch` 1587, `transcript_artifacts` 1134) | ~8k | 3k | core-impl |

Batch 1 total about 59k. Do production items 4, 5, 6, 7 and 9 first, because they remove the code the mirror tests (1 to 3) cover.

## Ranked areas, batch 2

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 11 | Decisions view (`decisions` 1555, `decisions_view` 1715, `detail` 1810, `voice` 1140, `keyboard` 472, `proposal` 418, tests 2051) | ~9.2k | 3k | ui-impl-2 |
| 12 | User model (store 990, core 381, app `user_model_view` ~5.1k incl. `recovery_focus_tests` 1435, runtime `user_model_facade` tests 2128, store `user_model` tests 1773) | ~10.5k | 4k | core-app-split |
| 13 | Briefing, away, startup snapshot (`briefing` 1978, `startup_snapshot` 1488, `away` 600, app `shell/away` 1439, store `tests/away` 2027) | ~7.5k | 4k | core-impl-2 |
| 14 | Project home and events (`project_home` 2315, `shell/project_events` 1836, `project_home_rendering` 1151, `widgets` 1390) | ~6.7k | 2k | ui-impl |
| 15 | Store project and team plumbing (`project_definition` 1131, `team_composition` 1105, `seat_working_directory` 852, `project_mutation` 822) | ~3.9k | 1.5k | core-impl-3 |
| 16 | Provider auth adapters and tests (`openai_siwc` 1073 + tests 1401, `anthropic_oauth` 817 + tests 860, `adapters/tests` 1866) | ~6k | 2k | core-impl-3 |

Batches 1 and 2 total about 71k est. Findings not worth a slice line: only one `pub fn` in store and runtime is never referenced (`host_provider_route_settings`), and 49 error enums total a few hundred lines, so an unused-pub or error-taxonomy sweep yields little. The weight is tests (~123k lines), recovery and receipt machinery, and capture scaffolding. V2 skills, hooks, web search and commands (~5.3k) serve GOAL-V2 and stay, except mirror tests.

## Ranked areas, batch 3 (no GOAL line)

Dead-code scan: only 2 traits have one impl (`Transcriber`, `TranscriptionSession`, tens of lines), so over-generic traits are not a lever. These areas have no matching line in GOAL.md or GOAL-V2.md (grep count 0 unless noted). Each owner confirms by deleting and checking the app still builds, and keeps anything GOAL needs.

| # | Area | Measured | Est. removed | Owner |
|---|------|----------|--------------|-------|
| 17 | Recently done (store `project_recently_done`, app `project_recently_done_*` rendering and detail) | ~2.2k | 1.8k | ui-impl-2 |
| 18 | Schema migrations (`schema_migration` 892, `migration` 53, `work_outcome/migration` 26). Alpha, no user data to protect: keep one current schema | ~1k | 0.9k | core-impl-2 |
| 19 | Generation admission and activation (store 1167, runtime 1017, `generation_activation` 528, `generation_commands` 563). V2 names it once, check | ~3.4k | 2k | core-runtime-split |
| 20 | Staged write, blocked run, completed outcome landing, effect outbox (1448, 1342, 765, 350), unless item 5 removed them | ~3.9k | 2.5k | core-impl |
| 21 | Proof scaffolding in production code: `web_search/acceptance.rs` 926, app `fixtures.rs` 512, acceptance branches in `project_work`, `work_validation` | ~1.6k | 1.2k | core-lint-and-panics |
| 22 | Cancelled by Tayo: Settings keeps the editable shortcuts panel and provider profiles. About (version), usage, provider sign in/out/reconnect, voice settings and Copy seat ID also stay. Only dead UI is cut. | 0 | 0 | none |
| 23 | Workflows and terminal modules (`workflows` 593, `terminal` 1257). V2 names each once, check | ~1.9k | 1k | core-impl-3 |

Batches 1 to 3 total about 82k est. The remaining 18k comes from a measured pass after batch 1 lands and real ratios are known.

## Test-cut guard (items 1 to 3 and any test removal)

Delete a test only when its code is deleted or it asserts internal structure (ranking, stages, hashes, private helpers). Keep any test that sends a message, saves or loads a draft, replays after restart, or checks secret redaction. For each file you cut, list the kept tests of those kinds in the PR. Name-based cuts lost about 50 such tests before.

## Proof

Each PR states lines removed (`git diff --shortstat`) and what it deleted. Merge bar is fmt, strict Clippy and existing tests on the PR head. Each owner keeps one test each for send, save-draft, restart persistence and redaction in the area it touches.
