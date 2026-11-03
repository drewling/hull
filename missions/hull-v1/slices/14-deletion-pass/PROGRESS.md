# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Area 3 net: 153 source lines removed across #1219/#1220; continue recording focused cuts below.

## Dependency audit (2026-11-03)

- `cargo tree -d` on `origin/staging` reported 77 package headings across 39 crate names; 22 names have multiple distinct versions. Examples: `base64` 0.22/0.23, `bzip2` 0.4/0.6, `getrandom` 0.2/0.3/0.4, `itertools` 0.11/0.13/0.14, and `objc2` 0.5/0.6. Most are upstream-selected; no safe version unification was identified.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source imports manually. Removed the unused direct `jiff-tzdb` and `sherpa-onnx-sys` entries, both still required transitively, and the duplicate provider `tokio` dev-dependency.
- Removed the direct `tokio-util` `codec` feature request because Hull source does not use its codec API. `h2`/Reqwest still enable it transitively, so the resolved feature set is unchanged. No other safe feature reduction was identified.
- This batch cleans manifest declarations, not resolved packages; no package or compiled feature was removed from the graph.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- [ ] 2. Store mirror tests, core-impl-2 (9k)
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

## Batch 3 (scope after batch 1 lands and real removal ratios are known)

- [ ] Conversation view recovery and find, app
- [ ] Remaining inline test modules not covered above
- [ ] Never-called `pub` items and one-impl traits, all crates
- [ ] Error taxonomies and wrappers, all crates

## Merged PRs

- #1219 removed 226 lines from the red seat-detail focus-order mirror test. #1220 restored the shared fixture and normalized a portable source path, for a net 153 source lines removed across the pair.

## Current cut

- Remove the 87-line inbox shortcut-mapping mirror test from `decisions_view/tests.rs`. Retain the mounted keyboard path and protected user-facing behavior tests.
