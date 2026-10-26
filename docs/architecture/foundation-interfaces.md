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

A source map is not proof of feature acceptance. Current slice SPEC and PROGRESS files record remaining work. Historical foundation verification remains in [the QA record](../qa/foundation-acceptance.md), with its original dates and limitations.
