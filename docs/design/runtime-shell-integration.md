---
title: Real Runtime integration with the Slice 04 shell
created_at: 2026-10-21
kind: design_note
status: proposal
---

# Real Runtime integration with the Slice 04 shell

This note describes the next app-local integration step. It is a proposal, not an implementation contract or proof that the current Runtime can yet supply every seat-view field. The source of product requirements remains [GOAL.md](../../GOAL.md); preserve the ownership in [ADR 0001](../adr/0001-runtime-and-domain-boundaries.md) and the [architecture contract](../architecture/README.md).

## Boundary

Keep the seam inside `crates/app`. Replace the shell's fixture-specific input with a small app-owned backend and view projection. The shell consumes app-owned `ShellSnapshot`, `ShellEvent` and action results, not `hull-store` records or Runtime DTOs. Keep a fixture backend for deterministic loading, empty, error, disconnected, populated and keyboard/UI tests. A production backend owns a clone of `hull_runtime::Runtime` and maps its results into those same app-local values. Do not add a crate, RPC layer, second state authority or GPUI dependency to Runtime.

The UI must not call Store, provider adapters or PR #79's tool implementations directly. Runtime remains the sole command/effect authority. PR [#79](https://github.com/tayoonabule/hull/pull/79) was inspected at draft head `fe97b4d` on 2026-10-21: its proposed `RuntimeTool` registrations and dispatch broker commit intent/admission before execution and settle outcomes through Runtime. Treat that API as draft until merged. It reinforces that tool invocation belongs behind Runtime, not in a view callback.

## Read and update flow

At project selection/startup, show Loading and call `Runtime::snapshot(project)` from a cancellable async task, never synchronously on the GPUI thread. The returned `SnapshotWithCursor` is coherent and includes tasks, queue items and the durable cursor. Initialize the app projection from it, then read `Runtime::events_after(project, cursor)` in cursor order, applying each page idempotently and advancing only to `next_cursor`. Continue catching up while pages contain events. The facade currently bounds each page to 1,000 events. It exposes no durable-event subscription; any polling/wakeup policy must be cancellable, bounded and agreed during implementation, not a busy loop. `subscribe_provisional` is a separate bounded, non-durable generation-text channel and must not advance the durable cursor or be used as evidence of committed state.

**Important contract gap:** the merged `snapshot` is task/queue-only, and its own API docs say it is not the Slice 04 `SeatViewSnapshot`. The current shell roster needs seat membership, names, pod, live/control status and age. Do not infer those from task ownership or missing rows, and do not make the real shell appear complete by filling gaps with fixtures. Before replacing the fixture roster, the F5/F6 work must establish the authoritative read/projection contract for those fields and their update events. Keep this as an explicit integration prerequisite.

## Commands and outcomes

Route UI actions through typed `RuntimeCommand` values passed to `Runtime::submit`, on an app-owned async task. The current merged facade supports project/task creation, generation and cancellation. Use a stable `CommandId` for one user intent. If the result is ambiguous, reconcile snapshot/events and retry only with the same ID and identical payload where Runtime's deduplication contract applies. Create commands return a receipt for the committed change. A first `Generate` submission runs through provider finalization before returning its admission receipt (an exact replay may return the prior receipt immediately); surface progress and final state from provisional output and durable events, not by guessing from the receipt. Render pending state as pending; let committed events/snapshots establish authoritative state. The app may keep transient focus/selection locally, but it must not locally commit domain transitions or tool outcomes.

Map typed Runtime errors into concise app-local messages without leaking request contents or credentials. Keep the last good projection when a read fails, show a retryable error/disconnected banner, and do not turn failure into an empty project or empty roster. Distinguish no project, a loaded project with no seats, loading, temporary inability to read Runtime/Store, and provider/route/generation failure. Only render a seat as Stale/Disconnected when the authoritative projection says so; a failed UI refresh is not proof that every agent disconnected. Cancellation and retry controls must respect Runtime's typed outcomes and uncertain-effect semantics.

Cancellation is two separate operations. Cancel a UI-owned snapshot/event-read task when the project changes or the window closes, and ignore any late result from that obsolete view generation. This only stops that UI consumer. Dropping or cancelling the UI future that is awaiting `Runtime::submit` is not durable cancellation and must not be shown as stopping the run. To cancel an admitted generation, explicitly submit `RuntimeCommand::Cancel { command_id, run }` and show the durable outcome from Runtime state/events; surface an error if the cancel command cannot be committed. Do not equate cancellation of an event poll or a `submit` future with that command.

## Implementation and proof gates

No runtime wiring in this task. Wait for F5 and F6 to complete, then confirm their merged public contracts and owner/reviewer acceptance before implementing. The integration PR should prove: snapshot-to-event cursor handoff without missed or duplicated updates; bounded multi-page catch-up; command receipt/replay behavior; last-good-state handling for Runtime/Store/provider errors; distinct empty and disconnected states; cancellation on project switch/window teardown; no blocking work on the UI thread; and that the shell's fixture backend still drives deterministic visual tests. Extend the existing app-local boundary rather than exposing production DTOs to components.
