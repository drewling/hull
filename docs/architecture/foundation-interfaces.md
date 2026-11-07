# Foundation interfaces

The Rust source defines concrete signatures. This index replaces the foundation's dated implementation checkpoints and illustrative SDK declarations, not the durability contracts or slice acceptance evidence.

| Boundary | Start here | Contract |
| --- | --- | --- |
| Domain values | [Core](../../crates/core/README.md) | Typed identity, scope, messages and provider-native tool correlation |
| Persistence | [Store](../../crates/store/README.md) | Atomic commands, queue handoff, recovery and late settlement |
| Provider transport | [Providers](../../crates/providers/README.md) | Immutable attempts, normalized streams, fallback and keyed usage |
| MCP transport | [MCP](../../crates/mcp/README.md) | Isolated sessions, durable dispatch broker and uncertain outcomes |
| Execution | [Runtime](../../crates/runtime/README.md) | One harness, host bootstrap, cancellation and public projections |
| Desktop | [App](../../crates/app/README.md) | Rendering, input and presentation state |
| Speech | [Voice](../../crates/voice/README.md) | Local transcription behind the core seam |

## Cross-crate contracts

The saved seat plan remains Store authority across compaction and restart, and Runtime reloads it into continuation context. The project's lead can read the same plan through `project.read_seat_plan`. Runtime regression coverage verifies the persisted plan across compaction and restart. Real-run continuation and remaining real-seat acceptance remain open in [Slice 12](../../missions/hull-v1/slices/12-harness-completeness/PROGRESS.md).

- [Durability and events](durability-and-events.md) owns transaction, filesystem reconciliation, effect settlement and cursor rules.
- [Domain](domain.md) owns task, obligation, seat and scope meaning. Queue completion is not task acceptance.
- [Autonomy](autonomy.md) owns the single-switch policy. Transport callbacks and command receipts protect dispatch and replay, not per-action approval.
- [Seat view](seat-view-ui.md) owns transcript, draft-preservation and next-turn delivery. Store retains paused-delivery, acquired-control and human-control admission checks. PR #1976 removed held-delivery persistence and admission.
- [Decision runtime](decision-runtime.md), [Routine scheduler](routine-scheduler.md), [User model](user-model.md) and [Voice](voice.md) own their feature contracts.

## Hull conversation streaming

Runtime's host-conversation stream at `c293e8e8` is a bounded, non-durable broadcast, separate from seat activity. Subscribe before admitting the command, retain its `CommandId`, and filter events by that ID and the current view/turn generation. Ignore stale or other-command events. Deltas are ordered by per-command sequence; append only contiguous, previously unseen deltas to provisional assistant text. A missing sequence, broadcast `Lagged`, closed receiver or `ReconcileRequired` invalidates the provisional stream: read `host_conversation_history` for that command, never assume missing text or silently concatenate later deltas. Show a recoverable error if history cannot be read.

The durable turn is authoritative. If reconciliation finds `Pending`, show an honest in-progress state and poll history with bounded backoff while the turn remains relevant; the final response cannot be reconstructed from the incomplete transient stream. Do not redispatch or create a fresh command to recover it. Stop polling on terminal state, disposal or supersession, and fence late responses. If a turn is absent or history remains unavailable, expose recovery rather than claim completion. A `TurnSettled` event or send result replaces, never appends to, provisional text with that persisted turn and its state. Clear provisional content for failed or uncertain outcomes unless explicitly labeled unconfirmed; never display it as a completed answer. Replayed admission emits no stream and is reconciled from its returned turn or history.

Stop signals the existing turn's cancellation token. It is a request, not proof of cancellation or non-execution: the producer currently persists `Uncertain` for an interrupted or failed provider stream, and persistence errors emit `ReconcileRequired`. Read the authoritative turn and show the actual state, without automatic resend or a false completed/stopped claim. After restart Runtime's recovery marks interrupted pending turns uncertain. Preserve user draft and command identity according to admission outcome. Follow-tail only while the user is pinned to the end, release on deliberate scroll, and do not lose selection or jump the viewport when reconciling.

Producer audit: `c293e8e8` scopes monotonically ordered text and settled/reconcile events by command, does not emit for replay, and persists final or uncertain state before settled. Source tests cover ordering, replay and cancellation/stream failure uncertainty; no live provider or App proof is implied. The producer's stream is transient, so lag recovery and Pending polling are App obligations, not a replay guarantee. Test interleaved command IDs, sequence gap/lag, Pending then terminal, failed history read, settled replacement, replay, stop/uncertain, stale view results and user scroll away from tail at the real App boundary.

A source map is not proof of feature acceptance. Current slice SPEC and PROGRESS files record remaining work.
