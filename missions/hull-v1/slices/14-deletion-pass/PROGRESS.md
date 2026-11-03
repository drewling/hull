# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 8,701 deleted lines across merged PRs #1219, #1220, #1222, #1223, #1230, #1227, #1231, #1232, #1224, #1237, #1225, #1226, #1241, and #1229. Record deleted lines per PR below.

## Dependency audit (2026-11-03)

- Before this follow-through, `cargo tree -d --workspace` reported 123 duplicate package/version headings across 57 crate names on the host, and 252 headings across 114 names with `--target all`. Most duplicate versions are upstream- or target-selected; no safe version unification was found.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source use manually. PR #1221 removed direct `jiff-tzdb` and `sherpa-onnx-sys` declarations, the duplicate provider `tokio` dev-dependency, and Hull's direct `tokio-util` codec feature request. Those changes alone did not remove resolved packages or features.
- This follow-through removes the app's unused direct `objc2` pin. `objc2-app-kit` still enables `objc2/std`, and the resolved `objc2 v0.6.5` remains in `Cargo.lock`; only the direct manifest edge is removed.
- Sherpa's vendored `zip` build dependency now disables defaults and enables only `deflate-flate2-zlib-rs`. The pinned iOS archive uses Stored or Deflate entries, so extraction and iOS support remain. The resolved graph drops 17 package versions previously pulled by ZIP defaults, including `zstd`, `zopfli`, `deflate64`, and alternate crypto versions.
- Before the later PTY deletion, `cargo tree -d --workspace` reported 118 duplicate package/version headings across 55 crate names on the host; `--target all` reported 230 headings across 103 names. Core-impl-3 PR #1224 has now deleted Runtime's `terminal.rs` subsystem and its `portable_pty` dependency. Duplicate counts will be refreshed on the reconciled head.
- On the earlier head `7e5532cd`, formatting, locked workspace all-target check, and strict Clippy passed. Its full test run was stopped when staging advanced; final-head validation is being rerun after reconciliation.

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

- #1219 deleted 226 lines from the red seat-detail focus-order mirror test and its private helpers. This was a partial Area 3 cut; the broader app mirror-test batch remains open.
- #1220 added 74 lines and deleted 1 while restoring the shared shell-test fixture and normalizing a portable source path; combined with #1219, the app mirror-test change removes 153 source lines. Merged into `staging` at 2026-11-03 04:25 UTC; GitHub records no independent review.
- #1222 deleted 413 lines and added 141 while removing worker-permit plumbing and inlining four single-caller gate checks. Merged into `staging` at 2026-11-03 05:25 UTC; GitHub records no independent review.
- #1223 removed 812 lines from `crates/store/tests/away.rs`. It trimmed presence, briefing-facts, and declared-outcome tests while retaining Slice 06-protected briefing cursor/page and send/replay protections. Merged into `staging` at 2026-11-03 05:38 UTC; GitHub records no independent review.
- #1221 removed redundant manifest declarations and a direct feature request. Merged into `staging` at 2026-11-03 04:45 UTC; GitHub records no independent review.
- #1230 removed 227 net lines from runtime compaction checkpoint lineage gates. Merged into `staging` at 2026-11-03 05:49 UTC; GitHub records no independent review.
- #1227 removed 3,073 net lines by deleting the Store routine-send ledger. Scheduled sends continue through ordinary admission/replay and receipts, and schema v54 removes legacy ledger tables from existing databases. Merged into `staging` at 2026-11-03 05:58 UTC; GitHub records no independent review.
- #1231 removed 258 lines by deleting Store compaction lineage enforcement. Merged into `staging` at 2026-11-03 06:07 UTC; GitHub records no independent review.
- #1232 removed 23 net code lines by inlining usage checks and dropping the redundant boxed-snapshot serialization assertion. All 14 decision tests remain. Merged into `staging` at 2026-11-03 06:14 UTC; GitHub records no independent review.
- #1224 deleted 1,482 lines and added 63 while removing Runtime's unused PTY/session subsystem, public facade, input gate, dependency, and architecture contract. Run terminal-state settlement and shell-task behavior remain. Merged into `staging` at 2026-11-03 06:27 UTC; GitHub records no independent review.
- #1237 deleted 103 lines and added 4 by removing obsolete pending-wake and human-control revision upgrade tests from `crates/store/tests/transaction_replay.rs`; current-schema replay and transaction behavior tests remain. Merged into `staging` at 2026-11-03 06:34 UTC; GitHub records no independent review.
- #1225 deleted 92 lines and added 6 while removing the inbox shortcut mapping mirror test. The mounted inbox Tab-order test remains and preserves the user-facing keyboard path. Merged into `staging` at 2026-11-03 06:39 UTC; GitHub records no independent review.
- #1241 deleted 471 lines and added 29 while trimming obsolete Runtime compaction-lineage coverage. Merged into `staging` at 2026-11-03 06:45 UTC; GitHub records no independent review.
- #1226 deleted 1,392 lines and added 3 while removing the fixed-corpus voice benchmark harness, corpus, runner, and test; production capture and transcription remain. Merged into `staging` at 2026-11-03 06:46 UTC; GitHub records no independent review.
- #1229 deleted 94 lines and added 21 in Area 21 by removing unused capture-sizing and proof-fixture scaffolding; the web-search proof suite now lives under tests. Item 21 remains unchecked. Store acceptance guards were retained because they back persisted `AcceptWork` state. Merged into `staging` at 2026-11-03 06:52 UTC; GitHub records no independent review.
