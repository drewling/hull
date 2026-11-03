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

Batch 1 total about 59k. Batch 2 (conversation and decisions views, user model bulk, briefing, away, never-called `pub` sweep with `cargo udeps` or unused-pub grep, error taxonomies) follows in this file.

## Proof

Each PR states lines removed (`git diff --shortstat`) and what it deleted. Merge bar is fmt, strict Clippy and existing tests on the PR head. Each owner keeps one test each for send, save-draft, restart persistence and redaction in the area it touches.
