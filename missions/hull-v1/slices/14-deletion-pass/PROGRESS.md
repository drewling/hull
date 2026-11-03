# Progress: Slice 14 Deletion pass

Status: active. Target: 50k+ net lines removed. At 14:00Z, 69 merged refactor/test/performance PRs had removed about 25.7k net lines from the 289k Rust-line baseline; staging had 263,923 Rust lines. Current work ownership and pickup are tracked in the OpenRig queue.

## Dependency audit (2026-11-03)

- `cargo tree -d` on `origin/staging` reported 77 package headings across 39 crate names; 22 names have multiple distinct versions. Most are upstream-selected; no safe version unification was identified.
- `cargo-machete` and `cargo-udeps` were unavailable, so manifests were checked against source imports manually. Unused direct entries and the duplicate provider `tokio` dev-dependency were removed. No resolved package or compiled feature was removed.

## Runtime API audit (2026-11-03)

- `hull-runtime` is workspace version 0.1.0, unpublished on crates.io, with no release or documented API deprecation policy found. This permits narrow removal of wrappers whose behavior is fully represented by a canonical API; it does not justify deleting distinct semantics.

## Batch 1 (est. lines)

- [ ] 1. Runtime and provider mirror tests, core-impl-3 (12k)
- Provider sub-audit (2026-11-03): removed `provider_trait_is_object_safe` from `crates/providers/src/lib.rs`. Runtime already compiles multiple `dyn Provider` uses, so the compile-time mirror added no coverage. No send, draft-persistence, restart-replay, or redaction tests were removed; provider routing, auth, streaming, and concurrency coverage remains. Item 1's Runtime audit remains with core-impl-3.
- [ ] 2. Store mirror tests, core-impl-2 (9k target; #1223 removed 811 lines from `away.rs`; #1280 and #1284 merged)
- [ ] 3. App mirror tests, ui-impl and ui-impl-2 (8k; active, shell cuts and decisions/bootstrap cuts in progress; ui-impl-2 removed the internal seat-view refresh-backoff assertion, keeping the send-guard and held-delivery replay tests)
- [ ] 4. Non-send receipts and payload hashes, core-store-split (6k)
- [ ] 5. Crash-recovery coordination, core-impl (open only for evidence-backed cuts; the Area 5 PR B review found no safe deletion candidate that preserves the current GOAL proof contract)
- [x] 6. Compaction checkpoint lineage: #1230 Runtime context compaction +23/-227; #1231 Store context compaction +65/-258; #1241 Runtime tests +29/-471; combined +117/-956, net -839. Seven supported Runtime journeys and two checkpoint-path-swap security regressions remain. No further lineage-enforcement removal was evidenced.
- [x] 7. Routine send ledger done (#1227, -3,073); 7b leftovers audited, 0 lines left. Keep `mounted_stale_edit_refreshes_and_preserves_the_draft`: concurrent revisions cannot discard unsaved text, target, or recurrence. No safe conflict-flow deletion is evidenced.
- [x] 8. Capture, proof and footprint scaffolding, core-lint-and-panics (4,147 net lines removed. Five release samples each at 1 and 10 seats verified; median idle RSS 114,480/116,880 KiB, or 266.7 KiB per added seat. Full data and raw CSV hash are in `docs/qa/footprint-baseline.md`. Formatting, strict workspace Clippy, all-target tests, and doc tests passed.)
- [ ] 9. Seat start eligibility and `WorkStartError`, core-store-split (3k)
- [ ] 10. Runtime tool modules and config, core-impl (3k)

## Batch 2 (est. lines)

- [ ] 11. Decisions view, ui-impl-2 (3k)
- [ ] 12. User model, core-app-split (4k; #1371 removed four unused Runtime API entry points while retaining cursor-based ingestion, project undo, proposal generation, and held-delivery behavior; broader item remains open)
- [x] 13. Briefing, away, startup snapshot: closed at 0 production lines (code is live); away test trims in #1223. Core QA reviewed the change and removed a redundant full-journal duplicate-interval pre-scan.
- [ ] 14. Project home and events, ui-impl (2k; seat-plans and seats-list sections removed, header counts retained; the remaining legacy rootless fallback belongs to core-app-split)
- [x] 15. Store project and team plumbing, core-impl-3 (partial cut: 78 net lines). Runtime retains portable project import/export and root validation, team/pod workflows, and project undo. No further dead path is evidenced.
- [x] 16. Provider auth adapters and tests, core-impl-3 (46 test-fixture lines removed in #1267 and #1270. Refresh/rotation, cross-process serialization, and secret-safe diagnostics remain covered.)

## Batch 3 (no GOAL line)

- [x] 17. Recently Done reviewed: #1325's removal was reversed by #1370, which restored the plain always-open Project Home list and detail. Retain it and exclude it from the current deletion count.
- [x] 18. Schema migrations: #1266 and follow-through removed 1,706 net Store lines of upgrade-only code and tests while retaining current-schema initialization and the immediate prior-version mission-field migration.
- [x] 19. Generation admission and activation reviewed, core-runtime-split: consolidated duplicate interrupted-retry dispatch (37 deletions, 11 additions, net -26). Admission, replay, exact-retry, and V2-03b route-pinning paths remain; no larger safe deletion was evidenced.
- [ ] 20. Staged write, blocked run, landing, outbox, core-impl (2.5k)
- [x] 21. Proof scaffolding in production code, core-lint-and-panics: capture-only app fixtures are compiled for tests and `offscreen-capture`, not normal builds; persisted `AcceptWork` behavior remains live.
- [x] 22. Cancelled by Tayo: Settings shortcuts editor and provider profiles stay (0)
- [x] 23. Workflows and terminal modules, core-impl-3 (audited, 0 lines; `terminal.rs` is gone in #1224)

## Test-cut guard (items 1 to 3 and any test removal)

Delete a test only when its code is deleted or it asserts internal structure (ranking, stages, hashes, private helpers). Keep tests that send a message, save or load a draft, replay after restart, or check secret redaction. For each file cut, list the protected tests retained in the PR.

## Proof

Each PR states lines removed (`git diff --shortstat`) and what it deleted. Merge bar is fmt, strict Clippy, and existing tests on the PR head. Each owner keeps one test each for send, save-draft, restart persistence, and redaction in the area it touches.

## Read-only Store audit (2026-11-03)

- Retain migration coverage for schema 8 run/attempt/transcript continuity and foreign-key integrity; schema 9 unknown project creation time; schema 10 roster/event cursor continuity; schema 13 event-row and sequence conversion; schema 31 lifecycle backfill; schema 43 behavior cursor; schema 47 pending staged-write identity and hashes; schema 49 work obligations; and schema 51 delivery policy and cursor. Each protects distinct persisted-state behavior.
- Low-risk deletion candidate for a later single-file change: `project_mutation.rs::schema_36_migrates_staged_writes_with_undo_marker` builds an empty current-schema database, removes the marker column, sets version 36, then checks only that migration restores the column. It contains no historical staged-write rows; current-schema tests cover the marker's behavior. No test source was changed in this audit.
- The `transactions.rs` “usage upgrades” match is current behavior, not schema migration coverage. Next: review schema-36 removal as its own focused change, preserving current-schema undo behavior tests.
