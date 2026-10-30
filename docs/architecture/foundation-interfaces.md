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

- [Durability and events](durability-and-events.md) owns transaction, filesystem reconciliation, effect settlement and cursor rules.
- [Domain](domain.md) owns task, obligation, seat and scope meaning. Queue completion is not task acceptance.
- [Autonomy](autonomy.md) owns the single-switch policy. Transport callbacks and owner fences protect dispatch and replay, not per-action approval.
- [Seat view](seat-view-ui.md) and [Terminal](terminal.md) own control, held delivery, transcript and process-view boundaries.
- [Decision runtime](decision-runtime.md), [Routine scheduler](routine-scheduler.md), [User model](user-model.md) and [Voice](voice.md) own their feature contracts.

## Tool activity in seat transcripts (planned)

The transcript uses a Runtime projection scoped to the selected project, seat, run, attempt and generation, keyed by tool call and effect identity. It merges durable Store history with a fenced live subscription. The existing `ToolActivitySnapshot` reports a redacted run-level authorized-dispatch boundary, not per-call output or proof of remote execution. Provider `ToolCallStarted` is a proposal, not execution. The existing `ToolCall` and `ToolResult` blocks carry call/effect IDs and typed success, error, denied, unknown and cancelled outcomes. Extend the Runtime projection where those existing facts do not cover the behavior below rather than deriving completion from a loader, provider text or elapsed time.

- Show a proposed call separately from dispatch admitted. Show started only on an actual observable local execution start or a verified backend acknowledgement with that meaning. For remote MCP, an admitted request without evidence of execution says dispatched or outcome unknown, never executed or succeeded. A pre-dispatch denial or cancellation is not a started call. Preserve distinct error, denied, cancelled and unknown states and the reason when available.
- Publish bounded, ordered live output chunks only when the backend actually exposes them, with a sequence/cursor and call identity. Shell output, MCP responses and file-tool results use the same projection but do not imply that every backend streams. Final result is authoritative and supersedes provisional output. Truncation, dropped chunks and unavailable output are visible. Do not expose secrets, credentials or unrelated project data in labels, logs or output.
- Persist completed call/result and their order through existing Store message/effect boundaries, adding durable fields only where required. After restart or reconnect, reconstruct from Store and reconcile live state by stable IDs and cursor, without duplicate rows or replaying side effects. In-flight calls with no proven terminal outcome remain unknown/interrupted rather than being invented as success, cancellation or still running. Preserve durable history and do not turn a reconnect into a retry.
- The App consumes the projection for the selected seat and rejects late events from a previous selection or generation. Render shell, MCP and file operations as collapsed transcript tool rows with expandable bounded, scrollable details per [seat view](../design/screens/seat-view.md). Loader 2 Working, as tracked in Slice 11 PROGRESS, can use only the live activity state the Runtime actually knows. Its transition to Finished must not assert a call succeeded, and a run with no known active call must not fabricate one. Keep scroll position when results arrive, keyboard access, reduced motion and consistent loading/error/empty states.
- Test concurrent calls and ordered chunks, denied before dispatch, terminal errors and cancellation, unknown MCP outcome, dropped/truncated output, restart and duplicate-free reconnect, generation/seat changes, and Loader 2 finish without false success. Prove an actual App/Runtime/Store path separately from simulated UI frames. This contract describes required behavior, not evidence that current code provides it.

A source map is not proof of feature acceptance. Current slice SPEC and PROGRESS files record remaining work. Historical foundation verification remains in [the QA record](../qa/foundation-acceptance.md), with its original dates and limitations.
