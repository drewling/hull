# Progress: User model

State 2026-10-23: in progress. Design: [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

## Built

- Core values and Store persistence for episodes, model revisions and proposals.
- Runtime import primitives (`.txt`, `.md`, JSONL) and the proposal/response matcher.
- Runtime facade reads persisted model snapshots and bounded evidence/source pages, and updates learn/use controls through Store CAS and receipts. Facade acceptance covers disabled defaults, empty bounded pages, a successful control update, and stale-state rejection.
- Evaluation rubric and holdout extractor. Current holdout: 38 scorable lineages.

## Decision (Tayo)

Keep the 50 scorable-lineage bar. Score the current 38 now. Grow the holdout from Hull's own journal only. Accept the slice when it reaches 50, then re-score. No further labelling.

## Next, in order

1. Runtime facade: warm-start preview and adopt, behaviour ingestion, bounded rewrite under the size cap, correct and forget. Snapshot/pages/controls are exposed; these remaining write paths are not yet built.
2. Proposed answers with confidence in the inbox. Self-answer stays off until the holdout bar passes.
3. App: inspect and correct the model, import preview, proposals in inbox detail.
4. Score at 38 now, re-score at 50.
