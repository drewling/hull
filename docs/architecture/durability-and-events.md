---
title: Durability, lifecycle and event contracts
created_at: 2026-10-21
kind: architecture_draft
---

# Durability, lifecycle and event contracts

One authority per kind of data, and the contracts the code must keep.

## Sources of truth

- **Authored files:** project intent, specs, role/continuity documents and compact resume checkpoints. Capture the selected source revisions/hashes in the run record. User-authored changes are not overwritten by a stale cached projection. Files provide explicit intent and hand-back context rather than forcing the next occupant to infer obligations from a conversation.
- **One local SQLite database:** canonical operational records, owner generations, accepted command IDs, attempts/effects, significant transitions and durable event cursor. Operational truth is not reconstructed by parsing PROGRESS.md or replaying terminal text.
- **Referenced artifacts:** transcript/tool-output chunks and larger attachments may be separate bounded files. A committed record points to a durable revision/hash. A missing/corrupt blob is surfaced as degraded evidence, never interpreted as a successful effect.
- **Credential vault:** provider/MCP secrets stay outside project documents and event payloads. Records store opaque credential references. Credential rotation invalidates the relevant connection identity without exposing secret values.

"File-first resume" means authored intent and explicit checkpoints remain directly inspectable and sufficient to orient a resumed seat, joined with authoritative operational state. It does **not** mean maintaining two competing queue histories in Markdown and SQL, or pretending SQL plus filesystem writes form one atomic transaction. If the database is lost, checkpoints aid recovery but cannot prove historical effects did not occur.

Compaction summaries are immutable, content-addressed seat continuity files under the configured Hull artifact root at `seats/<project-id>/<seat-id>/continuity/<sha256>.json`. The committed SQLite admission and parent chain are the only authority for selecting a checkpoint; app and CLI discovery must expose only admitted files whose path remains inside the canonical artifact root and whose bytes match the admitted hash and source coverage. New writes use owner-only file permissions on Unix; other platforms rely on and must verify the artifact root's private access controls. Existing admitted files at `context-compaction/<project-id>/<seat-id>/<sha256>.json` remain readable during path adoption. Do not create a mutable `latest` pointer or treat an unadmitted orphan as resume state. A file found after database loss can orient a person, but cannot establish operational authority or prove an effect occurred.

Compaction remains file-first and does not claim an atomic transaction across filesystem and SQLite. If a checkpoint is definitively missing, unsafe, or hash-invalid, recovery may invalidate that exact admitted checkpoint and its descendants only through an idempotent, authority-fenced Store command that commits state, receipt, and a bounded diagnostic event together. Transient I/O, permission, cancellation, and unsupported-platform failures do not invalidate. Recovery validates ancestors independently and must either reconstruct the complete committed transcript suffix within the request budget or stop with recovery required before provider dispatch. It never silently skips history, trusts a pathname check as atomic, or rolls back operational state.

### Migration coordination

Snapshot 2026-10-31, main `94424b14` (`CURRENT_SCHEMA_VERSION = 42`). Candidate numbers are provisional, not reservations. The first reviewed migration PR to land claims the next version or versions; later migration branches forward-merge current main and renumber before exact-head checks. Before registering a migration, check current main and all in-flight candidates, then update this table as work lands.

| Version | Change | Owner | PR / status |
|---|---|---|---|
| 40 | Store schema before durable work outcomes | Store | Historical; no longer current |
| 41 | Durable work outcomes | core-store-split | #884 merged 2026-10-30; migration runs from v40 to v41 |
| 42 | Routine send operations and admission receipts | core-store-split | #930 merged 2026-10-30; migration runs from v41 to v42; current on main |
| Candidate next versions | Dispatch certainty (proposed v43) and blocked-run marker/trigger (proposed v44) | core-store-split | Active uncommitted candidate; not reserved. If another reviewed migration lands first, merge updated main and renumber. |
| Candidate next version | Learning enable cursor and revision | core-lint-and-panics | `feat/slice06-learning-cursor-20261030` now uses v43 from current main v42; not reserved. If another reviewed migration lands first, merge updated main and renumber. |
| None | Saved-plan Runtime continuity | core-runtime-split | Runtime confirms it adds no Store migration and consumes the Store admission/replay API. |
| TBD | Routine catch-up continuation, if migration needed | core-runtime-split | Planned; migration necessity and version not confirmed |
| TBD | Durable tool activity, if migration needed | core-store-split | Planned; migration necessity and version not confirmed |

Cache-token changes currently affect persisted JSON, not the schema version. Do not treat candidate numbers as final or assume a planned migration is needed.
### Saved plans across seat compaction

The Store's project/seat-scoped todo plan, with stable item IDs, statuses, blocker and revision, is the authority. Compaction does not overwrite it, reconstruct it from a summary, or turn it into a second plan. A successful todo mutation is durably committed through its existing fenced, replay-safe command before it is acknowledged. Before compaction, use the committed plan and transcript, not an unsaved tool argument; an in-flight or failed plan update is not represented as saved. Do not require an unchanged plan revision for the whole provider call: another authorized plan update may land while summarization is running.

After an admitted automatic or manual checkpoint, and after restart or resumed generation, read the latest authorized Store plan for the stable project and seat at each provider dispatch, not at admission. Inject the projection on every request while that checkpoint is the active context base, as a bounded, labelled harness projection separate from the untrusted summary and not as a fabricated user message. Show at most 12 unfinished items, with the in-progress item and its blocker first, then pending items in plan order. Titles are bounded by the existing 256-character Store limit; explicitly say how many more items were omitted and direct the seat to read the todo tool. Preserve item identity and status in the authoritative plan; do not let stale summary text override a newer plan. Empty or finished plans do not trigger an open-todo continuation. Distinguish no plan from unauthorized, corrupt and Store-read errors with distinct safe messages. On a failed read, stop in a visible recoverable state before a provider call, without a new wake or automatic retry loop, failed provider attempt or turn-budget charge. Retry on the next user action or existing wake path. Respect cancellation, human control, owner generation, unresolved effects and existing turn/cost/loop limits before every dispatch or nudge; compaction and restart do not reset budgets or create a wake.

Only a successfully admitted checkpoint is a compaction event. Extend the durable journal/seat transcript projection so each automatic or manual admission has one replay-safe identity keyed by the existing project/seat checkpoint admission identity or artifact reference. Commit the event and admission row in the same Store transaction. The event cursor is the transcript position and its timestamp is the displayed admission time. The existing manual `ContextCheckpointManuallyAdmitted` is the sole divider source for a manual admission; automatic admission needs a corresponding event, never a second event for the same manual checkpoint. Checkpoints admitted before a durable admission event existed get no retroactive divider. Do not emit a second row on command replay, a failed attempt, file creation alone, or checkpoint invalidation. A later invalidation does not hide the historical divider, though it may be marked invalidated. Reconstruct the divider after reload from admitted durable data, not ephemeral progress or the summary, and merge it with transcript rows in stable cursor order. The designer's proposed compacted state (commit `aeb72758`) specifies a muted `Context compacted` divider with time; copy remains subject to product confirmation. Do not claim what was dropped. No first post-compaction usage report means usage is not reported, not zero. This is a proposed integration contract, not a claim that the current App renders it.

Regression coverage: exercise real automatic and explicit manual checkpoint admission with a committed unfinished plan and stable IDs/statuses; verify latest Store plan in the next provider request after compaction and restart, including a newer concurrent update between admission and the first request and an empty/finished plan; verify unauthorized read blocks dispatch, corrupt and Store read errors are distinct, corrupt checkpoint, failure before admission and orphan artifacts do not fabricate success or lose the plan; exercise retry/replay with one divider per manual or automatic admission, no manual double count, invalidation, timestamp/order and restart reconstruction; check owner/project isolation, cancellation, takeover and turn/cost/loop stops do not dispatch extra work. Use existing fast provider fixtures for these regressions and do not represent them as real-model or native UI acceptance. Slice 12's separate real-seat and visible-app proof remains open.

## Transaction contract

One store writer serializes small operational mutations. Query consumers use bounded snapshots/read transactions. State mutation, matching durable event, deduplication receipt and any required wake intent commit together. Only then may the runtime acknowledge a command as durably accepted or notify a consumer. Duplicate command IDs return the prior result, subject to exact payload-hash equality.

### Migration coordination

Snapshot 2026-10-30, main `961f7117`. Reservations are hints for coordination, not proof a migration has shipped. The PR that lands claims its actual number; if two PRs use the same number, the later merge forward-merges and renumbers. Optional migrations can be skipped and numbering stays contiguous in landing order, not reservation order. Before registering any migration, check current main and all in-flight migrations; update this table as work lands.

| Version | Change | Owner | PR / status |
|---|---|---|---|
| 40 | Current Store schema | Store | On main (`CURRENT_SCHEMA_VERSION = 40`) |
| 41 | Durable work outcomes | core-store-split | #884 draft head `4f61ddb5`: `CURRENT_SCHEMA_VERSION = 41` in `crates/store/src/lib.rs`; `schema_migration.rs` runs `work_outcome::migrate_schema` from v40 to v41. Cache-token changes add no migration. |
| 42 | Learning enable cursor and revision | core-lint-and-panics | Reserved after #884; PR not yet identified |
| 43 | Routine catch-up continuation, if migration needed | core-runtime-split | Planned; PR not yet identified |
| 44 | Durable tool activity, if migration needed | core-store-split | Planned after #884; PR not yet identified |

Cache-token work currently changes persisted JSON, not the schema version. Reservations do not authorize skipping a version or assuming a planned migration is needed.

For WAL, use a fixed SQLite containing the WAL-reset fix, not an arbitrary OS copy. SQLite's [WAL documentation](https://sqlite.org/wal.html#the_wal_reset_bug), retrieved 2026-10-21 and updated 2026-08-25, reports the fix in 3.51.3 and later, with backports 3.50.7/3.44.6. Default candidate policy is 3.51.3 or later. Verify the actual linked version in a test and artefact, including a bundled build. SQLite's [atomic-commit documentation](https://sqlite.org/atomiccommit.html) and [WAL documentation](https://sqlite.org/wal.html) describe guarantees and hardware/filesystem assumptions, not immunity to disk damage or faulty flushes.

Enable foreign-key enforcement on every connection. Start with WAL and `synchronous=FULL` for accepted operational changes, verify applied settings, bound busy/retry behavior and keep the DB on a local filesystem. Read transactions cannot remain open for the lifetime of a view, because they can impede checkpoint progress. Checkpoint outside critical UI paths and verify growth remains bounded. The [Store manifest](../../crates/store/Cargo.toml) owns its SQLite interface selection. Do not claim this configuration has been benchmarked.

## Filesystem intent and reconciliation

When Hull updates a checkpoint/artifact that must agree with operational state:

1. Persist a file-write intent with expected prior revision, proposed content hash and staging reference.
2. Write the new content to a sibling temporary file, flush as required by the chosen filesystem contract and install by a checked atomic replacement. Validate the expected prior revision before replacing user-authored content.
3. Commit the installed revision/reference and corresponding durable event. Only then report it as the active checkpoint.
4. On restart, reconcile pending intents against staged/installed hashes. Complete an already-installed result, retry only a safe identical write, or retain a visible conflict. Never treat a missing DB acknowledgement as permission to overwrite a newer user edit.

Implementation must specify and test parent-directory synchronization, disk-full and failed-rename behavior on the supported filesystem. No cross-resource atomicity or universal power-loss guarantee is asserted. External tool effects follow the separate intent/result/unknown contract below rather than the file replacement algorithm blindly.

The F2b contract binds each write intent to the project, canonical root identity, pinned run, relative path, expected prior hash and new hash. An absent expected hash means an absent target, not an unchecked overwrite. Revalidate current ownership before new mutation and reject root/path retargeting or symlink escape. The expected-hash check followed by replacement has a residual concurrent-edit race and is not filesystem compare-and-swap. Stage or backup artifacts cannot silently replace a changed target.

The lead approved additive `FileWriteSettled` with `Installed`, `Conflict`, `MissingStage` and `CorruptStage` outcomes in the first F2b implementation commit. Correlate settlement with its originating write CommandId/path and envelope scope. Carry `new_hash: ContentHash` separately from `observed_hash`, so success and mismatch are independently interpretable. `Installed` requires observed hash equal to new hash. Batch reconciliation returns identified `StagedWriteRecord` entries with command, path, status and hash/reason evidence, not bare statuses. Persist the settlement state, matching event and dedup result together. `Pending` remains an intent without settlement. A missing/corrupt-stage or conflict event is a diagnostic, never a successful checkpoint. Repeated reconciliation must not duplicate settlements, and later repair needs explicit transition/command identity. This is an implementation contract, not verified crash-safety evidence. The [Store source guide](../../crates/store/README.md) maps the concrete recovery and staged-write implementation. Source signatures define the command shapes.

## Runtime and effect lifecycle

A seat run starts by loading current authored project/role/continuity files, its durable task/obligation state and the last valid checkpoint. Acquire a new owner generation before dispatch. Old generations cannot commit new authoritative transitions. Persist each provider attempt ID and route before issuing the request.

Before a tool/external effect, validate complete input and current authority, persist effect identity plus payload hash and authorization revision, then dispatch. Record the correlated result. If the process stops after dispatch but before result commit, recovery marks the effect **unknown** and reconciles using an external receipt/idempotency key or a tool-specific read-back. A new model generation must not silently repeat it. Transactional internal commands can deduplicate by command ID. External exactly-once execution is not promised.

Cancellation stops new provider/tool dispatch, propagates to active operations, and settles each into completed, safely canceled or unknown. Late terminal receipts for previously admitted effects are accepted idempotently against their recorded dispatch identity even after lease replacement, without allowing that old owner to advance a run or dispatch again. A transport cancellation acknowledgement is not proof the remote action was rolled back. Owner/control generation fencing protects new dispatch and local writes, not an already-issued irreversible request. Hand-back/restart reconciles those outstanding effects first.

Usage belongs to the attempt and is aggregated by seat/project/optional mission from unique records. Persist reported versus estimated usage, price-catalog revision and unknown cost explicitly. Replaying an event does not add the cost a second time. Fallback changes the attempt, not the task or effect history.

## Events and projections

One durable ordered stream serves the app, inbox, briefing and a possible future remote adapter. Store an event envelope containing schema version, global cursor/event ID, event kind, project ID, aggregate ID/version, optional task/seat/run IDs, correlation/causation IDs, actor and wall-clock time. Ordering is by committed cursor, not clocks. Only domain transitions are a compatibility contract, not every renderer notification.

The durable stream and current state commit in the same transaction. Consumers load a coherent projection with its cursor, then use `Runtime::subscribe_project_events` to replay ordered, project-scoped pages from that cursor. A delivered page remains pending until the consumer applies it and acknowledges its final cursor; reconnect or restart from the last applied cursor replays anything not yet applied. A snapshot includes the last visible committed cursor. If a consumer falls behind retention, it must refresh a snapshot rather than silently skip history. Domain state is not rebuilt from an unversioned UI event feed. Do not commit to full event sourcing or permanent retention of every token.

Provider text deltas may flow on a bounded **provisional** channel for responsiveness. Commit transcript chunks and terminal output before treating them as durable evidence. Normal shutdown drains pending writes. A crash can discard an uncommitted preview, but it cannot silently discard an acknowledged command or committed chunk. The UI must not present a provisional preview as a saved checkpoint. Final chunk size, flush cadence and recovery presentation require explicit foundation/UI tests.

On lag, coalesce provisional text by run and request a fresh projection. Never drop durable tool outcomes, usage, authority changes or terminal transitions to keep the screen fast. Wake delivery is an outbox-style intent tied to the transition transaction. A failed wake remains owed and retryable, without duplicating the underlying task/decision.

Public command/query/event DTOs must avoid GPUI, SQL rows and raw provider/MCP SDK types. A future remote bridge can authenticate and filter that boundary, but no socket, remote credential service or plugin ABI is built now. Event visibility must be project-scoped and secret-redacted before it leaves the runtime, including local UI consumers and diagnostics. Retained error source chains are sensitive diagnostic data and may include malformed configuration snippets: never dump them into the UI or ordinary logs, and keep public Display/Debug redacted.

## Idle, shutdown and wake

Differentiate window hidden/closed, app Quit, seat quiescence, provider wait, blocked work, human takeover and machine sleep. Unknown activity is not idle. A configurable idle deadline may stop a quiescent occupant only after a valid checkpoint and durable obligation state exist. A blocked seat can be dormant while its question remains owed. Wake on durable eligible work, not terminal keystroke replay.

Window close does not implicitly cancel work. Quit is a graceful application shutdown: stop accepting new work, stop/cancel workers, persist/reconcile within a bounded shutdown deadline, drain writes and exit. If work cannot be proven stopped, record recoverable/unknown state rather than a fictitious success. On restart the supervisor recovers the same obligations, fences stale owners, reconciles effects and wakes eligible seats with bounded restart backoff.

Slice 05 scheduling must reserve a unique `(routine_id, scheduled_for)` occurrence and create its ordinary task plus next-due advancement in one transaction. Duplicate wake events cannot create duplicate occurrences. Sleep/resume performs policy-driven missed-run reconciliation. The schedule parser is not the source of truth and no in-memory closure is a persisted job.

The v1 default is a lightweight resident coordinator while windows are closed. It keeps durable wake/schedule dispatch available while the app is running and the machine is awake, even when every seat occupant is dormant. Full Quit stops that coordinator and all in-process scheduling. On next launch/resume, reconcile due occurrences using each routine's explicit catch-up policy, either executing eligible work or surfacing it in the briefing. Do not install a helper or LaunchAgent in v1. Show the running/stopped scheduling state honestly. This is a proposed Hull behavior decision, approved by the lead on 2026-10-21, not a verified GPUI/macOS lifecycle result. Slice 04/05 must exercise it on the real app. **Known gap / REVISIT:** unattended wake implied by GOAL.md requirement 7 and away mode is not provided after Quit or while the machine sleeps/off. Revisit native wake/background support if the approved awake-only limit is insufficient.

## Required fault probes

Kill between command acceptance and dispatch, effect intent and effect result, checkpoint staging/install/recording, handoff and wake delivery, usage insertion and final completion. Also cover disk full, corrupted blob, migration rollback, stale owner, duplicate event, lagging subscriber, interrupted graceful shutdown, sleep across a due time and a user edit racing checkpoint installation. Existing proof owners and the distinction between fixture checks and real end-to-end effects are mapped in [validation.md](validation.md).
