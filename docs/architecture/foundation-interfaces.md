# Foundation interfaces

## Project lead reads a seat's saved plan

Slice 12 adds a read-only team oversight path, not a second plan. The built-in lead tool accepts only a target seat ID, not a project argument, and reads the same Store `TodoPlan` used by the seat and host: project ID, seat ID, revision, and ordered items with stable IDs, titles, statuses and optional blocker. An empty plan is a valid empty result, not an unavailable or unauthorized result. Preserve titles and blocked reasons exactly as stored, not summarized. Wrap and label the result as data from the target seat, not instructions, and apply the existing tool-result size limit. This is a proposed interface, not an implemented capability.

Runtime derives the calling project, lead seat and active owner generation from its trusted tool execution context, never from tool arguments or a CLI-supplied actor. Store reuses `project_lead::lead_matches` and the owner-generation fence used by the effect outbox, checks target membership in the same project, and reads the plan in one consistent read transaction. A non-lead, revoked or transferred lead, stale occupant, foreign-project target, missing target or removed seat cannot read through this path. Return the same outward error, `seat not found in your project`, for foreign, missing and removed targets, through the same lookup path without target-specific timing or text. Return a separate `not authorized as lead` error for a non-lead or stale generation. The existing seat tool keeps self-read and self-update semantics; this addition grants no cross-seat mutation, wake, delegation or authority from a role label. A host-user read remains independently authorized by the existing project access context, not by impersonating a lead.

Expose the same read through `hull seat ID plan` and `--json` for an authorized local host user, resolving the seat's project through the existing CLI authorization flow. The CLI resolves the seat only in its configured data root and authorized project scope. An unknown ID, or an ID present only in another data root, returns a not-found error distinct from an empty plan; the read never creates a project or seat. The CLI is a host read, not proof of an agent lead's authorization. JSON returns the typed plan with revision and item IDs; human output shows status, title and blocker. Neither path changes state, and errors remain distinct from an empty plan. A snapshot is current at its read boundary, not a subscription: consumers display its revision and refresh on demand; never silently present a cached older revision as newly fetched or overwrite a newer visible result with an out-of-order response. Any subsequent write retains the existing revision-based conflict checks and must reread on conflict.

Tests: same-project designated live lead reads another seat and gets the identical Store plan, including IDs, revision, statuses and blocker; own-seat read still works; non-lead, foreign project, revoked/transferred lead and stale generation are denied; foreign and missing target errors are identical; a transfer racing authorization and read yields denial or the complete pre-transfer snapshot, never a mix; empty plan is distinct from unavailable/corrupt Store and unknown or unauthorized seat; host CLI access is scoped and JSON and human output agree; restart retains the plan and stale/out-of-order refresh cannot replace a newer result. No read changes the target plan revision or adds a journal row, write, wake or duplicate plan. Native UI and real-seat proof remain separate from fast fixture tests.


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

- [Durability and events](durability-and-events.md) owns transaction, filesystem reconciliation, effect settlement and cursor rules.
- [Domain](domain.md) owns task, obligation, seat and scope meaning. Queue completion is not task acceptance.
- [Autonomy](autonomy.md) owns the single-switch policy. Transport callbacks and owner fences protect dispatch and replay, not per-action approval.
- [Seat view](seat-view-ui.md) and [Terminal](terminal.md) own control, held delivery, transcript and process-view boundaries.
- [Decision runtime](decision-runtime.md), [Routine scheduler](routine-scheduler.md), [User model](user-model.md) and [Voice](voice.md) own their feature contracts.

## Hull conversation streaming

Runtime's host-conversation stream at `c293e8e8` is a bounded, non-durable broadcast, separate from seat activity. Subscribe before admitting the command, retain its `CommandId`, and filter events by that ID and the current view/turn generation. Ignore stale or other-command events. Deltas are ordered by per-command sequence; append only contiguous, previously unseen deltas to provisional assistant text. A missing sequence, broadcast `Lagged`, closed receiver or `ReconcileRequired` invalidates the provisional stream: read `host_conversation_history` for that command, never assume missing text or silently concatenate later deltas. Show a recoverable error if history cannot be read.

The durable turn is authoritative. If reconciliation finds `Pending`, show an honest in-progress state and poll history with bounded backoff while the turn remains relevant; the final response cannot be reconstructed from the incomplete transient stream. Do not redispatch or create a fresh command to recover it. Stop polling on terminal state, disposal or supersession, and fence late responses. If a turn is absent or history remains unavailable, expose recovery rather than claim completion. A `TurnSettled` event or send result replaces, never appends to, provisional text with that persisted turn and its state. Clear provisional content for failed or uncertain outcomes unless explicitly labeled unconfirmed; never display it as a completed answer. Replayed admission emits no stream and is reconciled from its returned turn or history.

Stop signals the existing turn's cancellation token. It is a request, not proof of cancellation or non-execution: the producer currently persists `Uncertain` for an interrupted or failed provider stream, and persistence errors emit `ReconcileRequired`. Read the authoritative turn and show the actual state, without automatic resend or a false completed/stopped claim. After restart Runtime's recovery marks interrupted pending turns uncertain. Preserve user draft and command identity according to admission outcome. Follow-tail only while the user is pinned to the end, release on deliberate scroll, and do not lose selection or jump the viewport when reconciling.

Producer audit: `c293e8e8` scopes monotonically ordered text and settled/reconcile events by command, does not emit for replay, and persists final or uncertain state before settled. Source tests cover ordering, replay and cancellation/stream failure uncertainty; no live provider or App proof is implied. The producer's stream is transient, so lag recovery and Pending polling are App obligations, not a replay guarantee. Test interleaved command IDs, sequence gap/lag, Pending then terminal, failed history read, settled replacement, replay, stop/uncertain, stale view results and user scroll away from tail at the real App boundary.

A source map is not proof of feature acceptance. Current slice SPEC and PROGRESS files record remaining work. Historical foundation verification remains in [the QA record](../qa/foundation-acceptance.md), with its original dates and limitations.
