# Progress: User model

State 2026-10-23: in progress. Design: [docs/architecture/user-model.md](../../../../docs/architecture/user-model.md).

## Current state

Next: grow and score the holdout from Hull's journal only. Proposal Inbox regrade and remaining slice acceptance evidence are still pending. PR #596's designer regrade failed at 33063d66: expanded five-choice evidence and a Polish check/What changed body note are missing. Per main-lead, move to the A1 app migration after PR #603 merged; resume #596 proof afterwards.

## Built

- Core values and Store persistence for episodes, model revisions and proposals.
- Runtime import preview stays local. Explicit adoption accepts selected versioned JSONL decisions only, rechecks the previewed content hash and parsed candidates, requires learning permission, preserves `ImportedAttributed` provenance separately from the user's adoption event, and commits the batch atomically with replay-safe IDs. Plain-text candidates remain preview-only. Acceptance tests cover changed files, non-adoptable text, repeated commands, duplicate re-import and all-or-nothing rollback after a late identity conflict.
- Runtime facade resolves a stable default model identity for owner-global and project scopes, initializes it on first access, reads persisted model snapshots and bounded evidence/source pages, updates learn/use controls through Store CAS and receipts, supports local import preview plus explicit selected adoption, and ingests explicitly answered manual text choices from the project journal with event-identity deduplication. Store rejects model replacement if learning was disabled after generation admission. Acceptance covers disabled defaults, bounded reads, CAS conflicts, import safety, manual-only ingestion, and the learning-disable race.
- Owners can correct an observed choice with explicitly attributed evidence that supersedes, but does not rewrite, the original episode. Runtime exposes source forgetting; forgetting immediately removes its episodes and purges dependent retained model revisions in the same SQLite transaction, so a clean replacement can be built after restart. The original external file is not touched.
- Explicit project-scoped model rewrite through the Runtime provider/run/attempt path. It pins selected active sources, evidence cursor, state and disclosure policy, sends a bounded low-effort text-only request, validates the complete typed response and evidence references, then commits through Store CAS. API-key routes use exact provider token counting; SIWC routes report unsupported preflight rather than substituting a local estimate because the input-token endpoint rejects SIWC authentication, so Runtime leaves rewrite unavailable on those routes. Fake-provider acceptance covers the end-to-end rewrite. A real Luna low rewrite smoke passed on October 24, 2026 at 06:42Z using synthetic disposable evidence; one tentative belief was produced and no secrets were printed.
- Runtime generates one bounded, evidence-grounded answer proposal for a user-held inbox decision, pins the request/model/source/control and route disclosure inputs, and records a receipt-first lifecycle without changing the answer or enabling self-answer. Confidence is explicitly Unevaluated. Inbox reads retain stale proposals but mark them non-actionable; exact manual acceptance revalidates the proposal and uses the existing manual answer transaction. Tests cover provider-free command replay, manual acceptance, stale/free-form behavior, and terminal rejection replay. Cargo-test OAuth live paths were removed after a Keychain prompt; a no-Keychain regression test verifies missing OAuth metadata does not construct a session manager.
- Explicit OpenAI `context_length_exceeded` response codes now map to a typed, redacted provider error and stop automatic route fallback. Generic invalid-request errors, HTTP status alone, and message text do not imply context overflow. Runtime compaction recovery and its output/tool-publication guards are a separate unfinished capability, not included here.
- Existing Inbox detail now shows attributed Hull suggestions separately from manual answers, with exact-option acceptance, rejection, evidence citations, an Unevaluated confidence disclosure, and visible stale/expired states. Manual answering remains available when a proposal is absent or out of date; self-answer stays off. Acceptance and rejection use the pinned proposal lifecycle and existing manual answer transaction. This PR adds the review surface and bounded citation lookup; no real-model proposal or Keychain path is used by tests.
- A labelled `--proposal-fixture` capture seed now uses a deterministic in-process fake provider and the real Runtime/Store admission path. It creates current, invalidated, expired, abstained, accepted, rejected, and no-proposal Inbox states; capture-only `--capture-decision` opens a chosen question directly. Light/dark wide captures cover the proposal states, with narrow captures for current and invalidated proposals.
- Owners can inspect project-scoped and owner-global model revisions and supporting evidence in the app, toggle learning and answer suggestions, correct an observed choice, forget its source, and rebuild the project model through the Runtime rewrite path. Update starts and links a visible “Rebuild the user model” task only when project scope, model controls, source permissions and route credentials allow it. Corrections, forgetting and rebuilding use the Runtime/Store versioned paths. The screen has loading, retry, empty and mutation feedback states.
- Corrections can be saved from either correction field with Enter or Cmd+Enter, and forget confirmation names the affected source without implying the original file is changed. Choice counts use singular wording when appropriate. Remaining visual follow-ups that need token changes are tracked in the UI follow-ups PR.
- Capture-only Store seed for polished user-model screenshots: `cargo run -p hull-runtime --example user_model_capture_seed -- "$HOME/.jcode/scratch/hull-user-model-capture"`; append `--many` after the path for a varied 30-belief fixture. The seed is labelled in-app, refuses non-fresh/out-of-scratch targets, and writes through Runtime and Store APIs.
- Evaluation rubric and holdout extractor. Current holdout: 38 scorable lineages.

## Acceptance gaps

- The holdout has 38 scorable lineages, below the 50-lineage bar. Score at 38 and grow only from Hull's own journal, then re-score at 50.
- Import preview remains unbuilt in the app. Answer history still lacks confidence and undo data for the full “Answered for you” design.
- Proposal Inbox visual regrade remains outstanding. Add edit-state and deliberately long-proposal captures as part of that acceptance.
- No real Luna low run has yet exercised proposal generation through the signed release CLI. The previous real Luna proof covers rewrite only. Do not make a real provider call or trigger a Keychain prompt from this work; schedule it from an approved signed build with stable Keychain approval.
- Independent review/merge and DECISIONS.md acceptance proof remain outstanding for the slice.

## Decision (Tayo)

Keep the 50 scorable-lineage bar. Score the current 38 now. Grow the holdout from Hull's own journal only. Accept the slice when it reaches 50, then re-score. No further labelling.

## Next, in order

1. Grow and score the holdout from Hull's journal only, without labelling.
2. Finish app import preview and the tracked Runtime update task, then complete designer regrade for proposal Inbox states with edit and long-proposal captures.
3. Schedule the real Luna proposal smoke from an approved signed build; complete independent review and DECISIONS.md proof.
