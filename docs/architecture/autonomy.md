# A2 Runtime autonomy admission contract

2026-10-23. Plan item: 07-autonomy/A2. Source contract for reviewer gate, not executable acceptance. Uses the existing A1 presence journal, slice 06 model evaluation, slice 05 DecisionAnswer and F5 broker. No new loop, permission service or queue.

## Public boundary

Runtime owns `crates/runtime/src/autonomy.rs`. Core owns only genuinely shared values. The host derives the local User context and authorized projects, never accepts a caller-supplied `eligible` flag as authority.

```rust
pub struct ProposeAwayAnswerInput {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub decision: DecisionId,
    pub expected_request_revision: DecisionRevision,
}
pub enum AwayAnswerOutcome {
    Recorded { receipt: CommitReceipt },
    NeedsUser { reason: AwayIneligibility },
}
pub enum AwayIneligibility {
    Present, ModelUnavailable, UseDisabled, SelfAnswerDisabled,
    Unevaluated, OutsideEvaluatedScope, InsufficientEvidence,
    AskingOnly, UnclassifiedAction, HumanControl, StaleContext,
}
// Proposed Runtime methods, not existing APIs.
async fn propose_away_answer(&self, input: ProposeAwayAnswerInput)
    -> Result<AwayAnswerOutcome, RuntimeError>;
```

The operation generates a bounded proposal through the existing provider/run/attempt path. It does not execute an action. On a valid proposal it invokes the sole decision-answer transaction with Automatic origin, not a second automatic-answer queue. `NeedsUser` leaves the request pending and creates no answer or wake. Transport or storage errors remain errors, not an abstention presented as success. Exact committed replay returns the original receipt before fresh policy/model/artifact checks. Same CommandId with different immutable input conflicts.

## Eligibility and immutable evidence

A new automatic answer requires Away at the current A1 revision and interval, active model use, separately enabled self-answer, accepted evaluation covering this exact decision class and scope, and current model/source/evidence permissions. M1's two learning booleans do not introduce or imply self-answer enablement. The slice 06 evaluated-answer consumer supplies that later control and immutable evaluation artifact. Until that consumer exists, A2 automatic answering is not ready to dispatch.

A proposal pins decision/request and selected option, typed response, optional exact proposal artifact, project/seat/optional occupant generation, model revision and model-state revision, evidence cursor and bounded evidence references, accepted evaluation and band/scope IDs, A1 policy revision/interval, and delegating authority. Runtime loads these from trusted persisted snapshots. Delegating authority must equal the current decision holder as Core already requires. StaleContext includes policy revocation or holder changes during proposal generation. No provider confidence number constructs an evaluated assessment. Rationale is bounded attributable basis, not hidden reasoning or training truth.

The accepted answer uses `Actor::System` and `AnswerOrigin::Automatic { delegating_authority }`. Never synthesize Actor::User. Manual answering remains independent of model availability.

## Sole broker never-list

Add a closed classification to immutable host tool registrations at the existing Runtime tool broker: `ConstrainedOrdinary`, `Spending`, `ClientFacingSend`, `Irreversible`, `CredentialOrAccessChange`, `Unclassified`. This is host policy plus validated arguments/destination constraints, not a model-produced label or an MCP tool description. General shell/process tools and unconstrained MCP tools are Unclassified. A constrained ordinary tool must enforce its declared restriction at its own argument/target boundary. Every existing ToolRegistration constructor defaults to Unclassified, so unmigrated registrations fail closed. Only the project-root-contained read-only file tool may be explicitly classified ConstrainedOrdinary after its path constraints are verified. Project file writes, bounded process and MCP registrations remain Unclassified in this first A2 migration. The process name or bounded timeout does not prove an ordinary effect.

During Away, only ConstrainedOrdinary may proceed under existing authority. Every other class requires an explicit manual approval for the exact action/arguments/destination and current revisions. An automatic answer never grants that approval. Manual approval is recorded by the real User through the existing typed decision approval path, pinning the action/arguments/destination hash and current revisions. No generic Yes text, model claim or presence switch grants it. Until this exact approval grant is represented and consumed at the broker, non-ordinary invocation remains blocked even after a manual answer. Do not disable the existing broker or bypass it for routines, resumed obligations, file/process tools or MCP. Provider disclosure/credential rules still apply to proposal generation.

Serialize policy revocation and dispatch admission under the existing Runtime admission gate, then perform the existing Store effect-intent transaction with durable generation/control/policy preconditions. Recheck immediately before the irreversible dispatch boundary. A policy change must either precede admission and block it, or follow a durably recorded dispatch. No check-unlock-invoke gap. Preserve admitted versus dispatched versus uncertain states. Already dispatched uncertain effects are not automatically retried.

## Store and W3b join

Current W2b `AnswerDecisionInput` accepts manual answers. An additive automatic-answer admission is required, owned by core.impl after M1 Store, not by the Runtime implementer. It must share the existing answer writer, hash/replay helper, DecisionAnswer events, and atomic continuation wake transaction. It adds validated immutable model/evaluation/policy pins and checks their current durable state in the same transaction. No second answer receipt or answer table. Exact signatures for evaluation/proposal IDs freeze with their slice 06 consumer, not invented M1 scaffolding.

W3b owns normal Runtime decision commands, reads and the continuation dispatch seam. A2 supplies eligibility and answer pins to that seam. After answer commit, do not recheck the old Open/holder state. Dispatch checks the persisted terminal answer/continuation identity and current owner generation, membership, control, cancellation and effect authority. One wake intent is not evidence of delivery or exactly-once external effects.

Human control records a durable hold with exact continuation identity and reason. Restart and handback do not flush it. Selected release must be an explicit new admission under the existing held-delivery protocol. The existing artifact-Generate held row cannot be reused by pretending a wake is an artifact. W3b must freeze the smallest typed continuation hold extension with Store owner before code. This is a concrete design dependency, not permission for an alternate queue.

## Required acceptance

| Requirement | Public acceptance observation |
|---|---|
| Eligible answer | Real Runtime and SQLite, accepted evaluation fixture at its real boundary, one automatic System answer with pinned basis and one continuation intent. |
| Asking-only enforcement | Spending/send/irreversible/credential and unclassified process/MCP attempts invoke zero external tools, even with high model confidence. |
| Revocation races | Mode-off, source removal, use disable, occupant/control change and cancellation compete at admission. Stale work stays pending/held with no dispatch. |
| Replay | Exact answer replay after model changes and artifact deletion returns original receipt, changed payload conflicts, no second wake/effect. |
| Restart/control | Held continuation survives reopen and handback. Only explicit fresh release progresses it. |
| Honesty | Failed/uncertain downstream work remains distinct from recorded answer. Briefing links decision basis and durable source events. |

These checks have not run for A2. A1 storage acceptance does not establish Runtime autonomy. Automatic answering remains not-ready until the evaluated slice 06 answer consumer and W3b typed continuation hold join are frozen and integrated. Core2 may implement the broker classification and bounded eligibility surface against this contract without claiming those dependencies complete.
