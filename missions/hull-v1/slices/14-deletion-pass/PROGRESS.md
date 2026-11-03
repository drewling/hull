# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ lines removed. Removed so far: 0 (nothing merged). Record lines removed per PR below.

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

## Batch 2 (to scope)

- [ ] Conversation and decisions views, app
- [ ] User model bulk and recovery-focus tests
- [ ] Briefing, away, startup snapshot
- [ ] Never-called `pub` items and one-impl traits, all crates
- [ ] Error taxonomies and wrappers, all crates

## Open PRs

- #1219 removes 226 lines from the red seat-detail focus-order mirror test and its private helpers. This is a partial Area 3 cut; the broader app mirror-test batch remains open.
- Store mirror-test cut, core-impl-2: removes 811 lines from `crates/store/tests/away.rs`; the presence, briefing facts, and declared-outcome tests are trimmed, while Slice 06-protected briefing cursor/page and send/replay protections remain.
