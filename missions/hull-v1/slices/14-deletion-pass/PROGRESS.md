# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 5,066 deleted lines across merged PRs #1219, #1222, #1223, #1230, #1227, #1231, and #1232. Record deleted lines per PR below.

## Dependency audit (2026-11-03)

- Before this follow-through, `cargo tree -d --workspace` reported 123 duplicate package/version headings across 57 crate names on the host, and 252 headings across 114 names with `--target all`. Most duplicate versions are upstream- or target-selected; no safe version unification was found.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source use manually. PR #1221 removed direct `jiff-tzdb` and `sherpa-onnx-sys` declarations, the duplicate provider `tokio` dev-dependency, and Hull's direct `tokio-util` codec feature request. Those changes alone did not remove resolved packages or features.
- This follow-through removes the app's unused direct `objc2` pin. `objc2-app-kit` still enables `objc2/std`, and the resolved `objc2 v0.6.5` remains in `Cargo.lock`; only the direct manifest edge is removed.
- Sherpa's vendored `zip` build dependency now disables defaults and enables only `deflate-flate2-zlib-rs`. The pinned iOS archive uses Stored or Deflate entries, so extraction and iOS support remain. The resolved graph drops 17 package versions previously pulled by ZIP defaults, including `zstd`, `zopfli`, `deflate64`, and alternate crypto versions.
- After these changes, `cargo tree -d --workspace` reports 118 duplicate package/version headings across 55 crate names on the host; `--target all` reports 230 headings across 103 names. `portable_pty` stays until core-impl-3's planned `terminal.rs` deletion.
- Validation on this branch after integrating `origin/staging` at merge commit `b16ff828` passed: `cargo fmt --all -- --check`, `cargo check --locked --workspace --all-targets`, strict `cargo clippy --locked --workspace --all-targets -- -D warnings`, and `RUST_TEST_THREADS=1 cargo test --locked --workspace`.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- [ ] 2. Store mirror tests, core-impl-2 (9k target; 811 lines removed in this PR)
- [ ] 3. App mirror tests, ui-impl (8k)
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
<<<<<<< HEAD
- #1222 deleted 413 lines and added 141 while removing worker-permit plumbing and inlining four single-caller gate checks. Merged into `staging` at 2026-11-03 05:25 UTC; GitHub records no independent review.
- #1223 removed 812 lines from `crates/store/tests/away.rs`. It trimmed presence, briefing-facts, and declared-outcome tests while retaining Slice 06-protected briefing cursor/page and send/replay protections. Merged into `staging` at 2026-11-03 05:38 UTC; GitHub records no independent review.
- #1221 removed redundant manifest declarations and a direct feature request. Merged into `staging` at 2026-11-03 04:45 UTC; GitHub records no independent review.
- #1230 removed 227 net lines from runtime compaction checkpoint lineage gates. Merged into `staging` at 2026-11-03 05:49 UTC; GitHub records no independent review.
- #1227 removed 3,073 net lines by deleting the Store routine-send ledger. Scheduled sends continue through ordinary admission/replay and receipts, and schema v54 removes legacy ledger tables from existing databases. Merged into `staging` at 2026-11-03 05:58 UTC; GitHub records no independent review.
- #1231 removed 258 lines by deleting Store compaction lineage enforcement. Merged into `staging` at 2026-11-03 06:07 UTC; GitHub records no independent review.
- #1232 removed 23 net code lines by inlining usage checks and dropping the redundant boxed-snapshot serialization assertion. All 14 decision tests remain. Merged into `staging` at 2026-11-03 06:14 UTC; GitHub records no independent review.
