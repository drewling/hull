# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 0 (nothing merged). Record lines removed per PR below.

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

## Batch 2 (to scope)

- [ ] Conversation and decisions views, app
- [ ] User model bulk and recovery-focus tests
- [ ] Briefing, away, startup snapshot
- [ ] Never-called `pub` items and one-impl traits, all crates
- [ ] Error taxonomies and wrappers, all crates

## Open PRs

- #1219 removes 226 lines from the red seat-detail focus-order mirror test and its private helpers. This is a partial Area 3 cut; the broader app mirror-test batch remains open.
- Pending Store routine-send ledger deletion: 3,073 net lines removed. The Store-specific stage ledger and tables are gone; scheduled sends continue through ordinary admission/replay and receipts, and schema v54 removes the ledger tables from existing databases.
