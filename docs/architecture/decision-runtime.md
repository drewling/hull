# Decisions and continuation

The public boundary is [Runtime](../../crates/runtime/src/lib.rs); persistence is [Store's decision module](../../crates/store/src/decision.rs). Concrete DTOs and signatures live in source, not a second SDK in this document. The earlier W3b special-admission proposal is superseded by the existing answer-to-wake path.

## Reads and commands

`CreateDecision`, `AdvanceDecisionRoute`, `AnswerDecision` and `CancelDecision` use the normal Runtime command facade and Store receipt-first transactions. Exact command replay returns its committed result; changed input under the same ID conflicts. Actor identity comes from the trusted host or current fenced seat, not a display label supplied by tool output.

`DecisionReadContext` is constructed by the trusted local host from its authorized project set. It is not a serialized provider/tool capability or an authentication token. Inbox, history and outbox reads cross Runtime's tracked blocking boundary. Store owns cursor context, high-water consistency and project checks. Outbox metadata is neither a send grant nor an OS notification transport. Request/page bounds remain source-defined implementation facts, not copied limits here.

## One answer-to-wake path

Store checks the open request revision, current holder, response shape and pinned blocker before changing state. Automatic origin additionally requires Away in the same transaction; manual answers remain available in either mode. No evaluation unlock or consequence-based approval category is added. See [autonomy](autonomy.md).

For `ResolveBlock`, answer history, obligation unblock, one normal pending wake, event and receipt commit atomically. Other response kinds do not invent a continuation wake. Receipt replay precedes current-state validation, so a committed answer is not rejected merely because its request is now answered. Corrections preserve the executed history.

Runtime's `dispatch_wake` verifies the task's pinned authored execution-input artifact before claiming the wake. Missing/invalid input or unavailable routes produce explicit outcomes rather than metadata-derived prompts. Generate uses the claim's owner fence through the existing wake admission path; claiming is not provider dispatch or proof of task completion. No separate `continue_decision` facade, hold table or second queue is required by this contract.

Project scope, current owner, human control, cancellation and effect uncertainty still constrain dispatch. Answer commitment is not proof that delivery or execution occurred. Held seat messages use the existing [seat control/delivery boundary](seat-view-ui.md); they are not a replacement decision queue, and handback/restart is not permission to resend uncertain effects.

## Evidence and remaining work

The existing [automatic-answer continuation tests](../../crates/runtime/tests/automatic_answer_continuation.rs) exercise the actual answer/wake path. Slice 07 [PROGRESS](../../missions/hull-v1/slices/07-autonomy/PROGRESS.md) records its scoped real-model proof and the broader away-period/native-app gaps. This source map adds no test gate, claims no new execution proof and closes no acceptance box.
