# hull-store

Synchronous SQLite authority for operational state. Start at [src/lib.rs](src/lib.rs) for the public facade and [persistence.rs](src/persistence.rs) for schema and connection setup. Runtime owns the async boundary, not Store.

| Area | Source |
| --- | --- |
| Run admission, effects and settlement | [execution.rs](src/execution.rs), [seat_turn.rs](src/seat_turn.rs) |
| Project metadata and roster | [project_work.rs](src/project_work.rs) |
| Mission, slice and task/work creation | [work_creation.rs](src/work_creation.rs) |
| Coherent startup recovery snapshots | [startup_snapshot.rs](src/startup_snapshot.rs) |
| Coherent work snapshots | [work_snapshot.rs](src/work_snapshot.rs) |
| Transcript artifact commits and sequence queries | [transcript.rs](src/transcript.rs) |
| Lifecycle and roster | [lifecycle.rs](src/lifecycle.rs), [seat_view.rs](src/seat_view.rs) |
| Atomic project-file writes, mutation snapshots and undo | [project_paths.rs](src/project_paths.rs), [project_mutation.rs](src/project_mutation.rs) |
| Fresh Store schema and version guard | [current_schema.sql](src/current_schema.sql), initialized by [persistence.rs](src/persistence.rs), which rejects older nonzero schema versions |
| Decisions, routines and todos | [decision.rs](src/decision.rs), [routine.rs](src/routine.rs), [todo.rs](src/todo.rs) |
| Return briefing query and event projection | [briefing.rs](src/briefing.rs), [briefing/projection.rs](src/briefing/projection.rs) |
| Immutable routine occurrence inputs and replay hashes | [routine/occurrence_input.rs](src/routine/occurrence_input.rs) |

## Mutation and recovery

The target send contract persists accepted seat messages without per-message artifact files and serves user and agent sends through one Runtime path. A busy seat receives its message on the next turn. New held-delivery persistence and admission have been removed; Core retains hidden raw decoders for historical v58 journal rows. Store human-control and seat-control machinery remains pending a separate cut. See [seat view integration](../../docs/architecture/seat-view-ui.md).

State, matching events, command receipt and required wake intent commit together. Exact receipt replay precedes current-state checks. Changed command payloads conflict. Queue handoff closes the source as handed off, creates its linked successor and wake in the same transaction. A failed transaction leaves neither half accepted. Queue closure does not accept the task, and a later notification failure does not undo a committed handoff.

Recovery reads a coherent cursor with persisted runs, attempts and unsettled effects. Claiming a wake and its next eligible owner generation is atomic. An admitted effect without a result is uncertain, not evidence that nothing happened. New dispatch requires current ownership and cancellation checks. Late usage, transcript and external receipts instead validate the original persisted attempt/run/dispatch identity, without granting new execution authority.

Transcript metadata is immutable by run and sequence: identical artifacts deduplicate, different artifacts conflict. Usage reports deduplicate by run, attempt and report key, upgrade monotonically, and retain pinned prices and explicit unknown cost. Consumers replace revisions rather than adding both reports as charges.

The detailed filesystem and cursor rules live once in [durability-and-events.md](../../docs/architecture/durability-and-events.md). Never hold a SQLite transaction over network work. Staged installation deliberately keeps its owner check and checked filesystem dispatch inside one Immediate transaction to serialize Store mutations, then records settlement separately. That is not atomic commit across SQLite and the filesystem. Source signatures, not copied declarations in documentation, define command DTOs.

Store errors keep their stable public context while retaining typed causes from failed database decoding, validation, and bounded conversions. Consumers can classify source-wrapped errors by their original Store error kind without discarding the source. Mutex poisoning remains a safe `Poisoned` error; the synchronous facade does not unwrap locks on production paths.
