# Progress: User model

State 2026-10-23: in progress. Design: [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

## Built

- Core values and Store persistence for episodes, model revisions and proposals.
- Runtime import primitives (`.txt`, `.md`, JSONL) and the proposal/response matcher.
- Runtime facade reads persisted model snapshots and bounded evidence/source pages, updates learn/use controls through Store CAS and receipts, previews bounded local imports without adoption, and ingests explicitly answered manual text choices from the project journal with event-identity deduplication. Store rejects model replacement if learning was disabled after generation admission. Acceptance covers disabled defaults, bounded reads, CAS conflicts, local preview safety, and the learning-disable race.
- Explicit project-scoped model rewrite through the Runtime provider/run/attempt path. It pins selected active sources, evidence cursor, state and disclosure policy, requires provider-exact input token preflight, sends a bounded low-effort text-only request, validates the complete typed response and evidence references, then commits through Store CAS. Fake-provider acceptance covers the end-to-end rewrite. Real Luna smoke remains pending valid sign-in.
- Evaluation rubric and holdout extractor. Current holdout: 38 scorable lineages.

## Decision (Tayo)

Keep the 50 scorable-lineage bar. Score the current 38 now. Grow the holdout from Hull's own journal only. Accept the slice when it reaches 50, then re-score. No further labelling.

## Next, in order

1. Remaining Runtime facade: provenance-safe import adoption, direct corrections, and durable content purge on forget.
2. Proposed answers with confidence in the inbox. Self-answer stays off until the holdout bar passes.
3. App: inspect and correct the model, import preview, proposals in inbox detail.
4. Score at 38 now, re-score at 50.
