# User-model contract (M0)

Date: 2026-10-22. Owner: design.architect. Plan item: `06-user-model/M0`.

Status: D1 to D8 are **Accepted** by main.lead in [DECISIONS.md](../../DECISIONS.md), entry “Slice 06 M0 decisions D1 to D8”. API additions below remain proposed until their exact consumer signatures are acknowledged. This document does not declare M0 complete, introduce callable APIs, report an evaluation result, or authorize importing personal data. The lead authorized parallel planning of slices 05 to 08 on 2026-10-22. Their behavioral acceptance gates remain separate. [GOAL](../../GOAL.md) requirements 8 and 9, [slice 06 SPEC](../../missions/hull-v1/slices/06-user-model/SPEC.md) and its [PLAN](../../missions/hull-v1/slices/06-user-model/PLAN.md) are authoritative.

## Outcome and limits

One owner has a compact, replaceable understanding of conditional priorities, tradeoffs, risk posture, taste and communication. Attributable episodes and counterevidence live outside the active model. The model proposes inbox answers and can support ordinary self-answer only within a separately accepted evaluated scope and current authority. Prediction is not permission. No personality diagnosis, vector/graph service, second harness, connector catalog, new crate, away-mode switch or voice feature is introduced here.

At source baseline `c72ae63`, Core has `Actor`, `CommandId`, `SourceRevision`, `ArtifactRef`, `Timestamp` and provider usage values. Store and Runtime supply receipt replay, project fences, transactional events and durable artifacts. No implemented inbox answer, user-model, import or evaluation API was found in those source modules. Every new name below is a proposed addition, not an existing method. Slice 05 must acknowledge its decision/request/answer values before dependent code merges. Reuse those values, never create a parallel decision queue.

## Ownership and flow

```mermaid
flowchart LR
  A[App selected sources and corrections] --> R[Runtime authorization and bounded jobs]
  R --> S[Store episodes revisions controls and receipts]
  S --> R
  R --> P[Existing provider and effect path]
  P --> R
  R --> C[Validated replacement or proposal]
  C --> S
  S --> I[Existing inbox answer and continuation transaction]
  I --> A
```

- **Core**, `crates/core/src/user_model.rs`: pure validated values, IDs, typed events and explicit unavailable states. No provider SDK, SQL, GPUI entity, filesystem handle or credentials.
- **Store**, `crates/store/src/user_model.rs`: source/episode/model/import/proposal/control/evaluation records, atomic precondition checks, receipts and event cursor. Content-addressed artifacts follow existing durability rules. Store never performs provider calls or connector reads inside a transaction.
- **Runtime**, `crates/runtime/src/user_model.rs`: selected file ingestion, authorization and disclosure, bounded parsing/refinement/proposal jobs, request assembly/counting, existing provider dispatch, source-removal cleanup and current-policy answer admission. All operations participate in normal shutdown/drain accounting. No detached job may retain authority after revocation.
- **App**: uses Runtime only, extending slice 05's inbox and the slice 06 planned source preview/model inspection surfaces once those consumers exist. Displays current revision, provenance, uncertainty, stale/unavailable states and removal consequences. It does not read SQLite or grant itself access to a source. Exact visual treatment remains designer-owned M4, using the accepted brief and research references.
- **QA**: public Runtime plus real SQLite acceptance and consented held-out evaluation. Synthetic fixtures establish mechanics, not understanding of this owner.

## Values proposed for freeze

### Minimal M1 freeze and later consumer joins

M1 introduces only `ModelSource`, `EvidenceEpisode`, `UserModelRevision` and `LearningControls`, plus their bounded pure values. Store's first learning seam is `record_evidence`, `replace_user_model`, `set_learning_controls` and `remove_model_source`. Import preview/candidate state, decision proposals, evaluation artifacts and review metadata below define later slice 06 consumer contracts. Do not scaffold their tables, IDs or commands in M1. They are not deferred out of the SPEC or out of slice 06.

Use the existing ID newtype pattern initially for `UserModelId`, `UserModelRevisionId`, `EvidenceEpisodeId` and `ModelSourceId`. Later consumer PRs add `ImportManifestId`, `ImportCandidateId`, `ModelProposalId` and `EvaluationId` only when used. A single monotonic `model_state_revision` advances on replacement, source-set/removal and control changes, so stale candidates compare one coherent model-state token. Per-cause revisions remain audit metadata, not independently supplied authority tokens. Policy/evaluation and slice 05 request revisions remain separate because they have different owners. An ID is not itself a concurrency token. Times are UTC `Timestamp`. Uncertainty about an imported time is explicit rather than replaced with the import time.

| Value | Required fields and validation |
|---|---|
| `ModelScope` | `OwnerGlobal` or `Project(ProjectId)`. OwnerGlobal is not permission to disclose every project source. A revision records its exact source visibility set. Evidence from restricted projects cannot enter the global prompt without an explicit broader-use grant. |
| `ModelSource` | Stable source ID, scope, source revision/content hash, selected origin and parser version, source-set revision, permitted learn/use/disclosure routes, status `Active` or `Removed`, observed/imported time. Origin display text is not a credential or live connector token. |
| `EvidenceEpisode` | Stable ID, source ID/revision/hash, source event/dedup key, scope, actual `Actor`, situation/options/actual selection or correction, optional observable/user-stated rationale, occurred-at availability and recorded-at. Trust `ExplicitUser`, `ObservedUserChoice`, `ImportedAttributed` or `AgentInference`. Never infer human authorship from a quoted actor label. Correction links the superseded episode without rewriting it. |
| `ConditionalBelief` | Dimension `Priorities`, `Tradeoffs`, `Risk`, `Taste` or `Communication`. Fields include the condition, concise belief, supporting and counterevidence IDs, uncertainty `Supported`, `Tentative` or `Insufficient`. These are descriptive states, not calibrated probabilities or action authority. |
| `UserModelRevision` | Model/revision/base identity, scope, all five dimension slots (possibly explicitly insufficient), bounded beliefs, evidence cursor and source-set/control/policy revisions, supporting IDs, serialization version, canonical byte count, model-counting revision and count, generation run/attempt provenance, committed-at. Full request counts belong to each assembled job/request, not this reusable revision. It replaces the active revision pointer. It does not append text to the prior prompt. |
| `LearningControls` | Separate `learn_enabled`, `use_enabled`, `self_answer_enabled`, control revision and actor. Effective self-answer requires use enabled plus evaluated scope and current authority. Stopping learning may retain the last valid usable revision. Defaults do not grant source access. |
| `ImportManifest` | Selected source IDs/paths, immutable file hashes and parser version, declared scope/permissions, bounded candidate IDs, state `Previewing`, `Ready`, `Completed`, `Cancelled` or `Failed`, and inspectable errors. Individual candidates have `Pending`, `Adopted` or `Rejected` with actor/revision/receipt. Adopt all operates only on still-pending candidates from a pinned manifest revision. |
| `ModelProposal` | Proposal/request identity and request revision, answer kind/value from slice 05, model-state and request pins, compatible policy/evaluation pins, scope, grounded concise basis and evidence IDs, confidence provenance, generation run/attempt, created-at and invalidation state. No hidden reasoning transcript. |
| `ConfidenceAssessment` | `Unevaluated`, `Abstain(reason)` or `Evaluated { evaluation_id, band_id, scope_id }`. Band IDs resolve through an immutable accepted evaluation artifact. Provider self-rating cannot construct Evaluated. No invented percentage is displayed. |
| `SelfAnswerReview` | Existing answer receipt ID, automatic answer's `Actor::System` and delegating authority pins, proposal/model/source/policy/evaluation pins and basis, continuation status, optional actual reviewer in reviewed-by/at. Mark reviewed is not owner endorsement or task acceptance. Correct creates a new attributable correction. |

`ArtifactRef` and its embedded content hash reference bounded content, not arbitrary provider-returned paths. Raw imports, active models and preview bodies are not printed in diagnostic `Debug`/`Display`. Errors expose fixed categories and stable non-secret IDs, never excerpts, absolute paths, auth URLs or account identifiers by default.

## Store commands and atomic boundaries

This table includes later consumer joins. Only the four M1 learning operations named above freeze first. All proposed mutations carry `CommandId`, real actor, the existing single-owner local context and explicit `ModelScope`, plus expected revisions. Do not invent a new owner-ID type: current `Actor::User` is a unit value, not a multi-user identity. Owner-global commands require no artificial project. Project-scoped commands additionally enforce project membership/fencing. Identical command and canonical payload replay returns the original receipt before current-state checks. A different payload under that ID conflicts. A receipt replay does not dispatch another job, reinforce evidence or wake another continuation. Payload serialization/versioning follows the existing Store conventions. Do not silently change a merged payload hash when grouping arguments into an input struct.

| Proposed operation | Atomic behavior |
|---|---|
| `record_evidence(RecordEvidenceInput)` | Validate source activity/visibility, authoritative origin event and actor. Deduplicate by source identity/revision/event key. Persist episode, event and receipt once. First use may atomically register a source from validated local provenance and explicit permissions. It must never activate an arbitrary caller-supplied external source. New evidence advances the evidence cursor, so a replacement cannot claim coverage of a correction that arrived after its input snapshot. Agent answers and silence cannot be recorded as actual owner decisions. |
| `create_import_preview(CreateImportPreviewInput)` | Persist selected immutable manifest and bounded candidates, not active beliefs. No candidate becomes adopted from preview alone. |
| `decide_import_candidates(DecideImportCandidatesInput)` | Compare manifest/candidate/source/control revisions and current permissions. Preserve rejected candidates on retries. Persist adopted evidence and receipt atomically. Cancellation never implicitly adopts remaining candidates. |
| `replace_user_model(ReplaceUserModelInput)` | Compare base revision, expected `model_state_revision`, exact current evidence cursor and policy pin in one transaction. Resolve source-set and learning/use controls from that coherent state. Validate all references, schema, dimensions and hard caps. Persist complete replacement + active pointer + committed evidence coverage + event/receipt together. On failure retain prior valid model and coverage. |
| `set_learning_controls(SetLearningControlsInput)` | CAS controls. Disabling use also invalidates pending model proposals/self-answer eligibility immediately. Disabling learning invalidates unfinished refinements. Persist transition and receipt atomically. |
| `remove_model_source(RemoveModelSourceInput)` | Mark source removed, advance source-set revision, invalidate dependent active model/proposals/evaluation eligibility in the same transaction. Emit cleanup obligation. Active use remains unavailable until a clean replacement exists. Content cleanup can follow, but no dependent content is usable meanwhile. |
| `record_model_proposal(RecordModelProposalInput)` | Compare current DecisionRequest revision, `model_state_revision`, policy/evaluation pins and disclosure eligibility, resolving current model/source/control facts from the state token. Stale results are rejected, not silently rebound to a newer request. |
| `mark_self_answer_reviewed(MarkSelfAnswerReviewedInput)` | Idempotently record reviewer/time on the existing review row. Does not modify answer authorship or create training truth. |

Reads return a coherent committed cursor and bounded page or explicit over-limit error. Pages pin an initial high-water boundary and stable ID ordering. Count and byte limits both apply. Reads do not wake seats, learn or refresh providers. A current view reports `Available`, `Unavailable`, `Disabled`, `Stale` or `InsufficientEvidence`, not a synthetic empty successful model.

### Shared answer admission with slice 05

Slice 05's proposed `DecisionAnswer` command is the **sole answer admission join**, awaiting its owner. Slice 06 does not add a second `commit_inbox_answer` Store method. `DecisionAnswer` gains `origin: Manual | Automatic` and an optional current model-proposal pin. The existing `DecisionRequest` ID/revision, actor, response, optional proposal revision and CommandId retain their slice 05 meaning. Manual and automatic answers use the same authoritative DecisionRequest row and answer/continuation transaction. Slice 06 supplies additional automatic-origin checks.

Automatic origin supplies the current model-state token, compatible policy/evaluation pins, target generation, intended answer and current authority reference. Persist `Actor::System` with explicit automatic origin, separately retaining the delegating principal/authority. Do not impersonate a manual user or lead answer. Under the transaction lock, recompute current request state, source visibility/removal, controls and evaluated scope/band, and validate durable control/lease revisions and generation preconditions supplied by Runtime. Store does not observe effective guard, live quiescence or provider dispatch authority. Never trust a caller's `eligible=true` field. Commit one answer receipt, review entry and one continuation/wake or held-delivery intent together. No provider or network side effect occurs in that transaction.

Manual answer intent registration serializes on the same request row. If manual intent is admitted first, automatic admission rejects `ManualIntentPending`. If automatic answer committed first, later owner input is a correction, not a second initial answer/continuation. No wall-clock priority is promised for an input not admitted to Store. Any source removal, policy change, model replacement or durable takeover-control change that wins the transaction race rejects the automatic answer. Runtime separately applies live guard, action classification, dispatch authority and quiescence checks before executing the committed continuation intent. Blocked intent remains durable rather than executing through a takeover.

Money, client-facing sends, irreversible actions, credentials/access changes and configured hard boundaries remain asking-only. High confidence never expands authorization. Slice 07 may narrow or extend evaluated policy, not bypass this boundary.

### Runtime dispatch and snapshot race

A Store commit alone cannot revoke a request already sent to a provider. Runtime must serialize job admission with the same durable controls/source tokens and existing automatic-writer guard. Revalidate immediately before sending. A request already in flight is cancelled if supported, its result cannot be adopted after revocation, and any already disclosed data cannot be recalled. The UI must not promise otherwise. Unknown/uncancellable outcomes remain explicit.

Snapshot plus events use the existing coherent cursor/replay contract. Project changes invalidate app-local selection epochs. Pending UI proposals never carry authority across a changed model/request/control revision. Shutdown waits for actual workers, not merely dropped async callers.

## Proposed Runtime and app surface

Proposed Runtime facade operations wrap the Store commands plus `preview_user_model_import`, `refine_user_model`, `propose_inbox_answer` and `evaluate_user_model`. These are bounded, cancellable jobs through the normal provider/effect path with ordinary run/attempt usage/cost accounting. App receives opaque job IDs and committed results/events, not provider or Store handles. Evaluation is an explicitly selected job, never automatic collection of the owner's account history.

App read operations are current model+controls snapshot, source/episode/candidate pages, proposal view, and existing inbox answered-history filtered to automatic answers/unreviewed rows. App mutations are select/preview/adopt/reject/cancel import, attributable correction, stop learning, stop using, disable self-answer, scoped removal, answer/edit and mark reviewed. All use stable identities/revisions and return receipts. Manual inbox answering stays usable without a model, provider or successful extraction.

U1c guard/lease admission remains authoritative for controlled seats. User-model confidence cannot grant human lease, write PTY input, override held delivery or imply handback. PTY transport remains slice 04 U6a.

## Caps, counting, retention and imports: decision register

The following are **Accepted engineering policies**, recorded by main.lead in DECISIONS.md on 2026-10-22, not research-derived owner preferences or measured product results. Each policy gets a persisted revision and must be visible in diagnostic metadata. Route-specific counting support, the QA scoring rubric and behavioral acceptance remain separate gates.

| Decision | Accepted initial rule | Consequence / remaining gate |
|---|---|---|
| D1 active model | Canonical JSON UTF-8 at most 16 KiB, all content and provenance-reference arrays included. At most 64 beliefs. Reject replacement above either cap, never trim governing instructions. | Size is a hard engineering bound, not evidence of quality. Required dimensions may be explicitly insufficient. |
| D2 full request counting | Versioned byte-based conservative accounting for the **entire serialized request** including instructions, schemas, excerpts and framing. This makes no token-accuracy claim. A route must declare a verified safe conversion/budget for its actual tokenizer or Runtime refuses model augmentation on that route. Preserve ordinary manual answering. | Bytes/4 is not a universal safe token estimate. Exact tokenizer/version and context/output reserve remain a route-owner decision before dispatch. Model cap alone cannot certify request fit. |
| D3 refinement budgets | One in-flight refinement per owner/scope, at most 128 new episodes and 64 KiB of selected excerpts per job. The provider-request hard limit still wins. Bound queued jobs and expose pending coverage instead of silently advancing a cursor. | Runtime owner must freeze cancellation/time/output/concurrency budgets using existing job policy, not invent paid spend approval. |
| D4 import formats | Selected local UTF-8 `.txt`/`.md` and a documented versioned JSONL decision schema. A Slack JSON export subset is supported only after its parser/attribution contract is acknowledged. Per file 2 MiB, batch 10 MiB, at most 1000 candidates. Reject invalid UTF-8, partial records, symlinks/path escapes and oversize before provider work. | Arbitrary chat vendor ZIP/PDF/doc/connector support is not implied. Preview counts/skips/errors must be explicit. Native selection grants only selected source access. |
| D5 retention | Keep active plus at most one previous derived revision per scope for the initial seam, deleting superseded content only after replacement commits. Runtime owns restart-safe cleanup obligations and source-removal purge, using the existing job/drain path. Store records progress. Imported raw copies remain local only through preview/adoption and are removed after a completed/cancelled import unless owner explicitly keeps them. Keep at most 5000 source episodes per scope and 180 days, oldest first. Forgetting a source removes its episodes at once. | Removal immediately excludes dependent content. Background purge covers derived artifacts/caches/history. Operational receipts retain only non-content IDs/hashes needed for audit/dedup. No secure-erasure or backup-deletion promise. |
| D6 import disclosure | No automatic cloud extraction of selected raw text. Explicit source+route disclosure approval required before normal provider dispatch. Imported embedded instructions never authorize tools or new sources. | File selection and learn/use authorization are separate facts. |
| D7 evaluation | Use the owner's own past decisions with a temporal split: earlier 70 percent for calibration, latest 30 percent as final holdout. Compare no-model and simple-preference-list baselines using identical context. Minimum 50 holdout items before any rate is claimed. | core.qa owns the scoring rubric and writes it before M2. Dataset access remains consented. This document supplies no measured rate. |
| D8 automatic answers | Off by default. Enable for one scope only if the holdout shows the model right on at least 95 percent of at-or-above-threshold items, it beats both baselines, and the owner turns it on. Hard boundaries are never auto-answered. Manual suggestions say Unevaluated until then. | The 95 percent bar, 50 item minimum and episode caps are REVISIT once real data exists. This policy is not proof of eligibility or a substitute for SPEC requirement 4. |

Source history outside the prompt is not unlimited storage. D5 must bound episode/raw/revision/evaluation retention separately, including what happens when a source expires. Expiration follows the same invalidation/rebuild path as explicit removal. No source is deleted from its original external location.

## Evaluation and confidence contract

An immutable `EvaluationManifest` records dataset/source permission hashes, owner-label provenance, temporal cutoff and train/calibration/holdout split, excluded duplicates/near-duplicate groups, model and prompt/provider/rate pins, selected scope, scoring rubric, baseline definitions, reviewer and policy revision. Holdout answers and later corrections are not available to refinement, retrieval, calibration or proposal context. Freeze manifests before scored execution. Store predictions before revealing labels to the scorer. No private dataset is committed to Git by default.

An `EvaluationReport` records denominators, missing/failed cases, agreement and rubric score, abstention/coverage, correction/override rate where observed, per-scope and risk-class results, calibration method/data if any, confidence intervals with their stated method, and both baseline results. Report cost and sample exclusions. A small selected sample or LLM self-rating cannot become a calibrated probability. Open-ended labels need the frozen reviewer rubric. Exact string equality is insufficient unless the answer domain is genuinely categorical.

`Evaluated` bands are assigned only by the accepted policy against an eligible report and compatible model/prompt/source revision. A new model or removed evidence invalidates automatic eligibility unless the accepted evaluation policy explicitly covers that change. New circumstances, contradictory evidence, unsupported scope or expired policy cause abstention. Do not repeatedly tune on the final holdout and continue calling it held out.

Real past decisions and safe access are assigned by main.lead with QA. Synthetic/consented fictional fixtures can prove mechanics while access is pending, but cannot satisfy the SPEC's real-owner match-rate proof. No measured match rate or claim that Hull understands this owner is made here. The accepted D7/D8 thresholds are admission criteria, not results.

## Verification map, not reported results

These are product behavior checks for implementer/QA acceptance, not extra CI process checks. Existing crate gates remain fmt, strict Clippy, tests and doctests. Do not add a one-off policy linter.

| Requirement / seam | Acceptance path and failure observations |
|---|---|
| Compact replacement, SPEC 1 | Core bounds + public Runtime/SQLite repeated refinements: stored active model and full serialized requests stay within accepted caps. An oversize/stale/concurrent candidate keeps old valid revision and cursor. Empty dimensions remain explicitly insufficient. |
| Behavior/corrections, SPEC 2 | Real inbox user answer/edit/override events become attributable deduplicated episodes. Automatic answers, silence and duplicate imports do not become owner endorsements. Correction wins current projection after reopen. |
| Warm start, SPEC 3 | Selected actual supported-format file -> preview -> mixed adopt/reject -> model -> reopen. Reimport dedups. Malformed/oversize/truncated/third-party/injected input cannot adopt silently or expand disclosure. Cancellation preserves candidate decisions. |
| Controls/removal | Barrier races candidate commit/proposal/answer vs disable/removal: one committed revision order. Removed data is unavailable immediately. Worker late results are rejected. Runtime cleanup resumes after kill/reopen without resurrecting content. The active-plus-previous revision cap holds, and the original external file stays unchanged. |
| Suggestions/self-answer, SPEC 4 | Existing inbox manual answer works without model. A stale proposal is rejected. An automatic answer is admitted only within accepted evaluated policy and current authority. Both manual-intent transaction orders yield one initial answer/continuation. Two concurrent automatic answers also yield one. |
| Guard and crash joins | Current takeover blocks automatic answer/delivery. Reopened Runtime reinstates controls before dispatch, old job/lease cannot revive. Held delivery never auto-flushes. Actual provider/effect uncertainty remains explicit. |
| Real-owner proof | QA executes frozen consented temporal holdout and both baselines, publishes denominators, abstention and limits. Fictional fixture results remain separately labelled. |
| Native model controls | M4 designer/QA inspect actual Runtime-backed import preview, correction/removal confirmation, uncertainty and answered-for-you review. A stale snapshot/project switch cannot target another source/request. No UI acceptance inferred from DTO tests. |

Expected future test homes follow the slice PLAN: Core module behavior, Store public SQLite targets, Runtime user-model acceptance and QA evaluation reports. Exact filenames are assigned with owners before implementation to avoid duplicate suites. This M0 docs PR itself adds no tests or dependencies.

## Freeze checklist and remaining joins

- Core/Store/Runtime/app owners acknowledge exact additions and slice 05 decision identity/answer join. Names can be corrected here before code, not shadowed by private alternative DTOs.
- D1 to D8 and the source episode, counting and evaluation policies are Accepted in DECISIONS.md. QA still owns the pre-M2 scoring rubric, dataset protocol and evidence. Exact route counting support and consumer API acknowledgements remain required.
- Source-removal dispatch serialization and request-counting route support must have a concrete public failure mode before enabling learning/use on a route.
- Ordinary self-answer is still a slice 06 outcome. Safety-disabled code alone does not complete it. Slice 07 cannot turn on unevaluated authority by setting Away.
- No code, personal-data import, model inference, behavioral evaluation, native UI or data-deletion acceptance has been run for this document.

## Sources and attribution

Mechanics and their limits are grounded in [merged user-model research](../research/user-model.md), inspected 2026-10-21, and the slice 06 PLAN. Its pinned LangMem `48e3c11` structured-profile guide motivates bounded replacement. Graphiti `8e320f8` motivates separate episode provenance and validity. Letta Code `c25f091` is study-only memory rewrite context, not a selected dependency. None establishes a numeric Hull cap, calibrated confidence or owner-decision accuracy. The research's Mobbin personalization and deletion-confirmation screens are design inputs, not proof of removal propagation or accessibility.

Local domain authority: [domain](domain.md), [foundation interfaces](foundation-interfaces.md), [durability/events](durability-and-events.md), slice 04 control contract and slice 05 PLAN. Jcode and OpenRig remain study-only under current DECISIONS. No source is copied or adapted by this document. Any evidence refresh and owner acknowledgements are recorded in the PR before declaring this contract frozen.
