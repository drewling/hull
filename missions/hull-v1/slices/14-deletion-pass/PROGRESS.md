# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 226 (PR #1219). Record lines removed per PR below.

## Dependency audit (2026-11-03)

- Before this follow-through, `cargo tree -d --workspace` reported 123 duplicate package/version headings across 57 crate names on the host, and 252 headings across 114 names with `--target all`. Most duplicate versions are upstream- or target-selected; no safe version unification was found.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source use manually. PR #1221 removed direct `jiff-tzdb` and `sherpa-onnx-sys` declarations, the duplicate provider `tokio` dev-dependency, and Hull's direct `tokio-util` codec feature request. Those changes alone did not remove resolved packages or features.
- This follow-through removes the app's unused direct `objc2` pin. `objc2-app-kit` still enables `objc2/std`, and the resolved `objc2 v0.6.5` remains in `Cargo.lock`; only the direct manifest edge is removed.
- Sherpa's vendored `zip` build dependency now disables defaults and enables only `deflate-flate2-zlib-rs`. The pinned iOS archive uses Stored or Deflate entries, so extraction and iOS support remain. The resolved graph drops 17 package versions previously pulled by ZIP defaults, including `zstd`, `zopfli`, `deflate64`, and alternate crypto versions.
- After these changes, `cargo tree -d --workspace` reports 118 duplicate package/version headings across 55 crate names on the host; `--target all` reports 230 headings across 103 names. `portable_pty` stays until core-impl-3's planned `terminal.rs` deletion.
- Validation passed: `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`, strict `cargo clippy --locked --workspace --all-targets -- -D warnings`, and `RUST_TEST_THREADS=1 cargo test --locked --workspace`.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- [ ] 2. Store mirror tests, core-impl-2 (9k)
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

## Batch 3 (scope after batch 1 lands and real removal ratios are known)

- [ ] Conversation view recovery and find, app
- [ ] Remaining inline test modules not covered above
- [ ] Never-called `pub` items and one-impl traits, all crates
- [ ] Error taxonomies and wrappers, all crates

## Recent PRs

- #1219 removes 226 lines from the red seat-detail focus-order mirror test and its private helpers. This is a partial Area 3 cut; the broader app mirror-test batch remains open. Merged into `staging` at 2026-11-03 04:17 UTC.
- #1221 removed redundant manifest declarations and a direct feature request. Merged into `staging` at 2026-11-03 04:45 UTC. GitHub records no independent review for this PR, and its reviewer queue item remains in progress.
