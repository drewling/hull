# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 1,448 deleted lines (merged PRs #1219, #1222, and #1223). Record deleted lines per PR below.

## Dependency audit (2026-11-03)

- `cargo tree -d` on `origin/staging` reported 77 package headings across 39 crate names; 22 names have multiple distinct versions. Examples: `base64` 0.22/0.23, `bzip2` 0.4/0.6, `getrandom` 0.2/0.3/0.4, `itertools` 0.11/0.13/0.14, and `objc2` 0.5/0.6. Most are upstream-selected; no safe version unification was identified.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source imports manually. Removed the unused direct `jiff-tzdb` and `sherpa-onnx-sys` entries, both still required transitively, and the duplicate provider `tokio` dev-dependency.
- Removed the direct `tokio-util` `codec` feature request because Hull source does not use its codec API. `h2`/Reqwest still enable it transitively, so the resolved feature set is unchanged. No other safe feature reduction was identified.
- This batch cleans manifest declarations, not resolved packages; no package or compiled feature was removed from the graph.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- [ ] 2. Store mirror tests, core-impl-2 (9k target; 811 lines removed in this PR)
- [ ] 3. App mirror tests, ui-impl and ui-impl-2 (8k; active, shell cuts and decisions/bootstrap cuts in progress)
- [ ] 4. Non-send receipts and payload hashes, core-store-split (6k)
- [ ] 5. Crash-recovery coordination, core-impl (5k)
- [ ] 6. Compaction checkpoint lineage, core-runtime-split (4.5k)
- [ ] 7. Routine send stages then routine editor, core-store-split then core-lint-and-panics (4.5k)
- [ ] 8. Capture, proof and footprint scaffolding, core-lint-and-panics (4k)
- [ ] 9. Seat start eligibility and `WorkStartError`, core-store-split (3k)
- [ ] 10. Runtime tool modules and config, core-impl (3k)

## Batch 2 (est. lines)

- [ ] 11. Decisions view, ui-impl-2 (3k)
- [ ] 12. User model, core-app-split (4k)
- [ ] 13. Briefing, away, startup snapshot, core-impl-2 (4k)
- [ ] 14. Project home and events, ui-impl (2k)
- [ ] 15. Store project and team plumbing, core-impl-3 (1.5k)
- [ ] 16. Provider auth adapters and tests, core-impl-3 (2k)

## Batch 3 (est. lines)

- [ ] 17. Recently done, ui-impl-2 (1.8k)
- [ ] 18. Schema migrations, core-impl-2 (0.9k)
- [ ] 19. Generation admission and activation, core-runtime-split (2k)
- [ ] 20. Staged write, blocked run, landing, outbox, core-impl (2.5k)
- [ ] 21. Proof scaffolding in production code, core-lint-and-panics (1.2k)
- [ ] 22. Shortcuts editor and provider profiles views, ui-impl (1.2k)
- [ ] 23. Workflows and terminal modules, core-impl-3 (1k)

## Merged PRs

- #1219 removed 226 lines from the red seat-detail focus-order mirror test and its private helpers. #1220 restored the shared fixture and normalized a portable source path, for a net 153 source lines removed across the pair. This was a partial Area 3 cut; the broader app mirror-test batch remains open.
- #1222 deleted 411 lines and added 135 while removing worker-permit plumbing and inlining four single-caller gate checks. This is a partial Area 5 cut; the broader recovery-coordination item remains open.
- #1223 deleted 811 lines from `crates/store/tests/away.rs`; the presence, briefing facts, and declared-outcome tests were trimmed, while Slice 06-protected briefing cursor/page and send/replay protections remain.
- #1227 deleted 3,096 lines and added 23, for 3,073 net lines removed. Scheduled sends continue through ordinary admission/replay and receipts, and schema v54 removes legacy ledger tables from existing databases.
- #1232 deleted 34 lines and added 12, for 22 net lines removed, by inlining usage checks and dropping the redundant boxed-snapshot serialization assertion. All 14 decision tests remain.
- #1237 deletes the v52 pending-wake and v46 human-control revision upgrade tests from `crates/store/tests/transaction_replay.rs`, net 100 lines. Current-schema replay and transaction behavior tests remain.
- #1224 changed 25 files against staging `2ee3e735`: 1,482 deletions and 63 additions (net 1,419 fewer lines; PTY removal contributed 1,477 deletions and 56 additions). It deleted Runtime's unused PTY/session subsystem, its public facade and input gate, the dependency, and its architecture contract. Run terminal-state settlement and shell-task behavior remain. Final head `0edd13e` passed Rust CI.

## Open PRs

- #1225 removes the 87-line `inbox_shortcut_mapping_preserves_native_tab_handling` mirror test from `crates/app/src/decisions_view/tests.rs` (91 deletions and 8 additions across two files). The mounted inbox Tab-order test remains and preserves the user-facing keyboard path.
- #1226 removes the fixed-corpus voice benchmark harness, corpus, runner, and test while retaining production capture and transcription. Recalculate exact totals against staging after #1225 lands.
- #1247 removes 104 test lines: the 28-line failed-pending private-helper mirror test, two coordinator-focused tests from `runtime/src/tests.rs`, and a private stale-cursor assertion duplicated by `legacy_cursor_returns_actionable_restart_error`. The public failed-pending route and actionable cursor error remain, along with directory pagination, path binding, symlink, send, draft, restart/replay, redaction, and data-loss protections. Expanded-head `cargo fmt --all -- --check`, strict Runtime Clippy, and `cargo test -p hull-runtime --lib project_list_dir::tests::` passed (18 tests). The original PR head's Runtime unit/acceptance tests also passed; its full workspace run had an unrelated voice archive temporary-directory collision.
