# Architecture verification

Use the [project workflow](../../AGENTS.md) for local checks, review and UI evidence. This is a map to existing contracts and proof locations, not another gate or a list of test files to create. Slice SPEC and PROGRESS files own acceptance state.

## Boundaries worth checking

| Boundary | Contract and observable evidence |
| --- | --- |
| Crates and facade | [Architecture map](README.md) and crate READMEs. Check actual Cargo edges and consumer imports. The quality pass's A1 removes App's direct Store/provider coupling, not a second Runtime facade. |
| Durable commands and recovery | [Durability](durability-and-events.md). State/event/receipt/wake commit together; exact retry does not duplicate work. Process death before/after dispatch leaves a receipt or explicit uncertainty, never blind replay. |
| Provider and MCP dispatch | [Provider](../../crates/providers/README.md) and [MCP](../../crates/mcp/README.md) boundaries. Complete tool proposals only, persisted attempts, configured fallback, no repeat of completed/uncertain effects, redacted credentials and keyed usage. |
| Live views and control | [Seat view](seat-view-ui.md) and [transport](terminal.md). Snapshot/cursor overlap, gap recovery, stale selection rejection, read-only observation, takeover/handback and held-message replay use the public Runtime. Native UI evidence is distinct from transport/unit proof. |
| Decisions and autonomy | [Decision](decision-runtime.md), [user model](user-model.md) and [autonomy](autonomy.md) contracts. Manual/automatic answers share durable resolution, corrections remain history, one switch controls automatic answers and no consequence category creates an approval hold. |
| Routines | [Scheduler](routine-scheduler.md). Persisted due state, nominal-key replay, overlap and restart catch-up remain coherent. No claim of execution while the machine is asleep or powered off. |
| Voice | [Voice](voice.md). Actual capture, cancellation, recognition, review and insertion need platform evidence, not inference from a trait or dependency. |
| Footprint | [Existing measurement protocol](../qa/footprint-baseline.md). Compare like workloads and builds, with idle/active process and memory context. Do not invent a new threshold or claim measurements from empty crates. |

## Evidence rules

Exercise the real public facade and persistence/transport where those boundaries matter. Synthetic fixtures help mechanics and failure injection, not credentialed provider or native app acceptance. Model-path checks use the tiny real-model call specified in AGENTS.md. Unknown usage is not zero, partial history is not complete, and a cancellation acknowledgement is not proof an external action rolled back.

The [foundation record](../qa/foundation-acceptance.md) preserves dated proof and limitations. It is not current test-creation instructions. Dependency choices are in Cargo and ADRs, current implementation status is in slice PROGRESS, and the [quality plan](../../missions/hull-v2/QUALITY-PASS.md) records refactor order. Delete stale parallel accounts rather than adding another checklist.
