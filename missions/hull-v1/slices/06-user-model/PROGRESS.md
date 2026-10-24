# Progress: User model

State 2026-10-23: in progress. Design: [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

## Built

- Core values and Store persistence for episodes, model revisions and proposals.
- Runtime import preview stays local. Explicit adoption accepts selected versioned JSONL decisions only, rechecks the previewed content hash and parsed candidates, requires learning permission, preserves `ImportedAttributed` provenance separately from the user's adoption event, and commits the batch atomically with replay-safe IDs. Plain-text candidates remain preview-only. Acceptance tests cover changed files, non-adoptable text, repeated commands, duplicate re-import and all-or-nothing rollback after a late identity conflict.
- Runtime facade resolves a stable default model identity for owner-global and project scopes, initializes it on first access, reads persisted model snapshots and bounded evidence/source pages, updates learn/use controls through Store CAS and receipts, supports local import preview plus explicit selected adoption, and ingests explicitly answered manual text choices from the project journal with event-identity deduplication. Store rejects model replacement if learning was disabled after generation admission. Acceptance covers disabled defaults, bounded reads, CAS conflicts, import safety, manual-only ingestion, and the learning-disable race.
- Owners can correct an observed choice with explicitly attributed evidence that supersedes, but does not rewrite, the original episode. Runtime exposes source forgetting; forgetting immediately removes its episodes and purges dependent retained model revisions in the same SQLite transaction, so a clean replacement can be built after restart. The original external file is not touched.
- Explicit project-scoped model rewrite through the Runtime provider/run/attempt path. It pins selected active sources, evidence cursor, state and disclosure policy, sends a bounded low-effort text-only request, validates the complete typed response and evidence references, then commits through Store CAS. API-key routes use exact provider token counting; signed-in SIWC routes use a conservative local estimate (serialized request bytes / 3 plus 256 tokens) because the input-token endpoint rejects SIWC authentication. Fake-provider acceptance covers the end-to-end rewrite. A real Luna low smoke passed on October 24, 2026 at 06:42Z using synthetic disposable evidence; one tentative belief was produced and no secrets were printed.
- Evaluation rubric and holdout extractor. Current holdout: 38 scorable lineages.

## Acceptance gaps

- Proposed answers with calibrated confidence and inbox review are not implemented; self-answer remains off.
- The evaluation holdout has 38 scorable lineages, below Tayo's 50-lineage bar. Score at 38 and grow only from Hull's journal, then re-score at 50.
- App inspection/correction, import preview and proposal-inbox detail have not been built or accepted.
- Independent review/merge and DECISIONS.md acceptance proof remain outstanding for the slice.

## Decision (Tayo)

Keep the 50 scorable-lineage bar. Score the current 38 now. Grow the holdout from Hull's own journal only. Accept the slice when it reaches 50, then re-score. No further labelling.

## Next, in order

1. Proposed answers with confidence in the inbox. Self-answer stays off until the holdout bar passes.
2. App: inspect and correct the model, import preview, proposals in inbox detail.
3. Score at 38 now, re-score at 50.
