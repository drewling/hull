# W3b exact Runtime boundary

2026-10-23. Plan item: 05-doing-the-work/W3b. Frozen source proposal for reviewer gate. Canonical Store DTOs are re-exported unchanged. No automatic-answer evaluation API in W3b.

## Commands and reads

Extend existing RuntimeCommand with tuple variants `CreateDecision(CreateDecisionInput)`, `AdvanceDecisionRoute(AdvanceDecisionRouteInput)`, `AnswerDecision(AnswerDecisionInput)`, `CancelDecision(CancelDecisionInput)`. Submit remains the existing async `submit(RuntimeCommand) -> Result<CommandReceipt, RuntimeError>`. Preserve Store hash tuples and receipt-first behavior. No wrapper receipts. Actor fields identify the real application-resolved User or fenced Seat, never an unauthenticated label. The current manual command rejects Automatic origin; the planned automatic path shares its answer/continuation writer under the one-switch [autonomy contract](autonomy.md), without a separate evaluation unlock.

Runtime read signatures reuse Store page types, but derive actor and authorized projects from a host-owned context that cannot be constructed by provider/tool arguments:

```rust
pub struct DecisionReadContext { /* Runtime-private Actor and sorted authorized ProjectIds */ }
// Trusted local host only. Canonicalizes <=100 existing authorized projects.
impl DecisionReadContext {
    pub fn for_local_user(authorized_projects: Vec<ProjectId>)
        -> Result<Self, RuntimeError>;
}
// Fixed Actor::User identifies the trusted local application boundary, not arbitrary caller authentication.
// This constructor is neither serialized nor registered as a provider/tool API.
async fn decision_inbox_page(&self, context: &DecisionReadContext,
    filter: DecisionInboxFilter, cursor: Option<DecisionInboxCursor>, limit: usize)
    -> Result<DecisionInboxPage, RuntimeError>;
async fn decision_history_page(&self, context: &DecisionReadContext,
    project: ProjectId, decision: DecisionId,
    cursor: Option<DecisionHistoryCursor>, limit: usize)
    -> Result<DecisionHistoryPage, RuntimeError>;
async fn decision_outbox_page(&self, context: &DecisionReadContext,
    cursor: Option<DecisionOutboxCursor>, limit: usize)
    -> Result<DecisionOutboxPage, RuntimeError>;
```

Use current Store bounds: at most 100 authorized projects and page size 1..100. Every read runs in the tracked Tokio worker. Cursor context/HWM validation is Store-owned. Cursors are validated value structs, not signed capabilities. Do not claim cryptographic integrity or silently restart a changed context. Outbox fields remain the existing safe metadata projection, never a send grant or an OS notification transport.

## Continuation identity and explicit admission

A continuation is the existing WakeId created atomically by answer_decision for ResolveBlock. Its immutable identity is `(project, decision, answer_command, wake, task, obligation)` resolved from the committed answer event and blocker pin, not supplied as new prose. Non-ResolveBlock answers create no invented wake. Terminal answer receipt replay never revalidates the pre-answer Open revision or holder.

```rust
pub struct ContinueDecisionInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub decision: DecisionId,
    pub answer_command: CommandId,
    pub wake: WakeId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub holder: String,
    pub now: Timestamp,
    pub expires_at: Timestamp,
}
pub enum DecisionContinuationOutcome {
    Admitted { receipt: CommitReceipt, claim: WakeClaim },
    Held { receipt: CommitReceipt },
}
async fn continue_decision(&self, input: ContinueDecisionInput)
    -> Result<DecisionContinuationOutcome, RuntimeError>;
```

This explicit operation admits the exact persisted wake through existing F5 wake claim and begin_run machinery. It does not fabricate Generate messages. The existing obligation/task supplies work payload through the normal work executor. No new queue or direct provider/tool path. If that executor cannot yet consume the linked work payload, return a typed unavailable error and do not mark delivery or run started.

## Durable hold extension and Store ownership

Add a nullable typed hold to the existing wake state, not a new held-Generate artifact row or second queue. `DecisionContinuationHold { decision: DecisionId, answer_command: CommandId, control_revision: u64, generation: Option<Generation> }` binds the committed identity and the observed control state. Use the existing u64 control revision convention without introducing a new revision alias. Hold reason is HumanControl. Store owner core.impl implements the wake-row extension and corresponding event/receipt transaction after M1 Store, with Runtime owner core.impl-3 consuming it. A persisted held wake is excluded from every automatic pending/due/claim admission query, including startup recovery. Existing public wake claim must reject it, not just the new facade.

When answer_decision creates a ResolveBlock wake, it must atomically attach its decision/answer linkage and mark that wake AwaitingAdmission before the answer transaction commits. Ordinary pending/due/claim paths exclude these linked wakes from the outset, not only after the first human-control check. This closes the answer-commit-to-hold race. W3b claims only through the specialized continuation transaction.

Store adds `admit_decision_continuation(input: AdmitDecisionContinuationInput) -> Result<DecisionContinuationAdmission, StoreError>`. Its exact fields are identical to ContinueDecisionInput. All fields, including holder and captured times, are immutable command payload, supplied once by the trusted host. Runtime must not regenerate them on replay. Holder is Runtime-owned with the same bounds as existing wake claim. Do not require a pre-existing OwnerFence: existing claim_wake creates/acquires the OwnerLease, so requiring its output as input would be circular. Return `DecisionContinuationAdmission { receipt: CommitReceipt, outcome: DecisionContinuationAdmissionOutcome }`, where outcome is `Held` or `Claimed(WakeClaim)`, using existing Store WakeClaim unchanged. Persist this complete result under the command receipt so exact replay reconstructs its original outcome without fresh state checks.

Runtime serializes against live control admission. The Store Immediate transaction replays first, verifies committed answer/wake/task/obligation linkage, membership, current generation/control revision and eligibility, then records HumanControl hold or performs the existing wake claim body and saves the composite result atomically. Never hold a SQLite transaction open across an await. Runtime retains its live admission fence through the separate existing F5 begin_run/effect admission, and those transactions recheck durable control/owner facts. A successful claim is not a run or dispatch. Never claim quiescence from a Store-only check. A changed payload conflicts.

Restart retains the hold. Handback never clears it. Explicit `continue_decision` with a new CommandId after acknowledged handback revalidates the persisted answer and current guard, then clears the hold and claims atomically. Retiring a held continuation stops its existing wake with an audited explicit User action, never deletes the answer. No stale actor or lease is resurrected after reopen. Once dispatch might have occurred, preserve effect uncertainty and do not blindly retry.

## Test contract and readiness

Tests may target commands and bounded reads now. Full continuation implementation waits for the named Store wake-hold transaction and the actual linked-work executor consumer. It must prove real Runtime+SQLite answer/receipt replay, altered-payload conflict, two-project isolation, stable HWM pages, stale pins, held wake excluded from ordinary claim before and after reopen/handback, explicit release, and no second external effect after uncertain dispatch. Aggregate unit counts are not acceptance for these paths.

No code, Store migration, executable continuation or native proof is claimed by this document. The Store dependency is explicit and cannot be bypassed with a Runtime-only preflight.
