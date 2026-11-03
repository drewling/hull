# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Area 3 net: 153 source lines removed across #1219/#1220; continue recording focused cuts below.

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

## Batch 2 (to scope)

- [ ] Conversation and decisions views, app
- [ ] User model bulk and recovery-focus tests
- [ ] Briefing, away, startup snapshot
- [ ] Never-called `pub` items and one-impl traits, all crates
- [ ] Error taxonomies and wrappers, all crates

## Merged PRs

- #1219 removed 226 lines from the red seat-detail focus-order mirror test. #1220 restored the shared fixture and normalized a portable source path, for a net 153 source lines removed across the pair.

## Current cut

- Remove the 87-line inbox shortcut-mapping mirror test from `decisions_view/tests.rs`. Retain the mounted keyboard path and protected user-facing behavior tests.
