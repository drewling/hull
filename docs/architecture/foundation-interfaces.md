# Foundation interfaces

Status: slice 03 implementation contract proposal, 2026-10-21. Read with [domain](domain.md), [durability](durability-and-events.md), [ADRs](../adr/) and [implementation plan](../../missions/hull-v1/slices/03-foundation/PLAN.md). Rust signatures describe ownership and ordering, not an already implemented SDK or new dependency requirements. Implementers may simplify names together before their first dependent PR. No product UI, scheduler, user model, away policy or voice implementation belongs here.

## Current autonomy clarification

The dated interfaces below record foundation work, not a new permission system. The 2026-10-25 [autonomy contract](autonomy.md) supersedes disclosure allowlists, per-action approval pins and policy revision rechecks as permission gates for ordinary work. Shell and MCP are ordinary tools. Keep project-root checks, caller identity, run ownership, receipts and recovery ordering.

## Inspected implementation status

Checked main `5b5aa23` on 2026-10-21: F1 core values, F2a's synchronous Store facade, provider routing/SSE primitives including PR #35's typed capability refinements, and PR #27's concrete MCP facade are merged. The provider policy exposes both `next_route` and budget/deadline-aware `decide`, detailed in section 3. It is still not a network provider stream, a persisted Runtime fallback decision or a completed provider portfolio.

At that revision, `crates/runtime/src/lib.rs` exposes no production facade. A later local F5a1 checkpoint, `ae608c4d497afc31c27cd766cc89444083f3037f`, now contains the concrete four-method facade recorded in section 5. Lead authorized its source-backed signature freeze on 2026-10-21. That checkpoint is unmerged and cancellation acceptance is blocked; it is not a foundation acceptance claim. F2a/F3a/F4 owners notify design.architect and reviewer with final PR SHA and exact public signatures on readiness/merge. Align agreed names in a small documentation PR, flag authority/order/replay deviations before dependent integration, and verify actual public-facade tests rather than inferring completion from a merged type definition. This dated status does not block independent owner work or authorize app-side substitutes.

F3a routing increment [PR #30](https://github.com/tayoonabule/hull/pull/30), originally inspected at `08d5751ff33a0f743b59f2f1885b74c8ea2b001e`, merged as `555199c`. This is not completed F3a: it adds endpoint/model and capability/disclosure sets to `Route`, a core `AttemptId` to each policy `Attempt`, and pure retry-budget decisions. Follow-up [PR #32](https://github.com/tayoonabule/hull/pull/32), inspected at `30410bd79016ac564499745e831a4f71899d6b8e`, corrects retry admission and Retry-After handling and merged as `1d989f0`. Section 3 records those merged signatures. At that exact SHA, an independent run passed all 21 provider library tests, the unchanged public-API regression that failed at the original PR #30 candidate, and strict locked all-targets provider clippy under Rust 1.99.1. Provider wire adapters, the asynchronous `Provider` trait, normalized request/delta types, durable attempt persistence and usage/pricing remain separate implementation work.

F4 [PR #27](https://github.com/tayoonabule/hull/pull/27) merged as `5b5aa23` after fixes at `9f58a1047f39fc12c5193e582cca3d46b8688231`. Section 4 records its concrete public facade, replacing the original illustrative trait. Independent verification at that exact fix SHA passed three unit tests, three real stdio/Streamable HTTP protocol tests and strict locked all-targets MCP clippy. The real server logs showed zero invocations after cancellation during a successful broker callback and the client returned `Uncertain` with the EffectId. Modern `2026-07-28` negotiated over both transports and legacy `2025-11-25` initialization fallback passed. A separate downstream public-API regression rejected retargeting an HTTP key to another endpoint. These are adapter/protocol results using a test broker, not proof of the pending Runtime/SQLite authority integration.

## Ownership and dependency direction

Preserve the approved boundaries: core has plain types, store owns durable operations, providers owns wire adapters, MCP owns protocol clients, runtime owns orchestration and authorization, app owns native presentation. Store/providers/MCP depend on core, runtime depends on those four, app depends on runtime/core. Never introduce a cycle to share callbacks. Callbacks use core requests and a caller-supplied response channel/future, not a runtime dependency. Use the scaffold's actual directory names if they differ from `crates/{core,store,providers,mcp,runtime,app}`. Six crates are a ceiling, not permission to introduce more.

Core/store owner: core.impl. Providers/runtime owner: core.impl-2. MCP owner: ui.impl. Public integration tests: core.qa. No generic plugin registry, daemon, RPC server or second authority.

## 1. hull-core: stable values

```rust
pub struct Scope {
    pub project: ProjectId,
    pub mission: Option<MissionId>,
    pub slice: Option<SliceId>,
}
pub struct OwnerFence { pub seat: SeatId, pub generation: Generation }
pub struct SourceRevision { pub path: ProjectRelativePath, pub content_hash: ContentHash }
pub struct RunContext {
    pub run: RunId,
    pub task: TaskId,
    pub scope: Scope,
    pub owner: OwnerFence,
    pub sources: Vec<SourceRevision>,
}
pub struct EventEnvelope {
    pub id: EventId,
    pub cursor: EventCursor,
    pub schema_version: u32,
    pub scope: Scope,
    pub aggregate: AggregateId,
    pub aggregate_version: u64,
    pub correlation: CommandId,
    pub causation: Option<EventId>,
    pub actor: Actor,
    pub occurred_at: Timestamp,
    pub event: DomainEvent,
}
```

Typed opaque IDs are distinct serializable newtypes, never display names. Generation and cursor are ordered integers with checked advancement, timestamps are UTC values, durations have explicit units. `Scope::new` and deserialization reject slice without mission. Parent-record ancestry cannot be inferred from an opaque ID: `Scope::validate_parentage` checks supplied authoritative project/mission parents, and store repeats those cross-record checks inside its transaction. `ProjectRelativePath` validates paths at construction and deserialization. Project remains mandatory for ad-hoc work. A rig is a project-scoped team with durable seat/pod membership, not a second process authority.

`Message { id, role, content: Vec<ContentBlock> }` uses `System/User/Assistant/Tool` roles. Content blocks cover text, image references and typed tool-call/result blocks. A `ToolCall { id: ToolCallId, provider_call_id: Option<ProviderCallId>, name, arguments: JsonValue }` is a model proposal, not permission to execute. A `ToolResult { call_id: ToolCallId, effect_id, outcome }` preserves internal correlation even for denial/error. Tool schemas are provider-neutral JSON Schema plus version/hash. No adapter-owned wire structs or secrets enter core.

### Internal identity and provider correlation

`ToolCallId` is Hull's UUID identity, distinct from the provider's external reference and from the durable `EffectId`. `ProviderCallId` is a validated, opaque, serializable nonempty string newtype, not a UUID and not an authorization token. Preserve its exact value without trimming, rewriting or deriving it from a tool name, stream index or Hull ID. The optional field allows local/synthetic proposals without a remote reference. Every provider-emitted complete tool call must carry the original native reference when that protocol requires one. A missing required reference is a typed invalid provider response, never a reason to synthesize a UUID on the wire.

Adapters accumulate provisional fragments by the protocol's stream-local indexes and emit the complete normalized call only after its reference, name and JSON arguments are complete. Runtime commits that call, its origin AttemptId and route identity before any tool dispatch. Store round trips preserve the external reference with the committed assistant message. Persist `(origin_attempt_id, ToolCallId) -> EffectId` for effect ownership, and reject a conflicting repeat instead of executing it twice. External reference strings may repeat in different attempts, providers or seats and are never globally unique keys.

For the next generation, the immutable request contains the persisted originating call and its result. The adapter joins `ToolResult.call_id` to that original `ToolCall.id` and emits the retained native reference. `ToolResult` need not duplicate the external string. An orphan result or ambiguous/cross-origin mapping is rejected before the network call. Restart reconstructs the same mapping from committed messages and attempt/route records, not an adapter-local cache. Reconstructing provider history does not execute a settled effect again. Fallback translates normalized completed call/result pairs into the destination protocol's valid history, preserving internal correlation and never passing origin-only continuation state to a different route.

Primary protocol evidence, checked 2026-10-21: [OpenAI function calling](https://platform.openai.com/docs/guides/function-calling) distinguishes the output item `id` from `call_id`, and `function_call_output` references the latter. [Anthropic handling tool calls](https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls) requires `tool_result.tool_use_id` to match the original `tool_use.id` and requires result blocks immediately after the corresponding assistant turn. These wire envelopes stay in providers. Required response-level continuation handles or opaque signed/encrypted state are a separate provider capability, not interchangeable with `ProviderCallId`. A selected API/model needing such state must have a restart-safe, route-bound continuation path or fail explicitly as unsupported. This contract does not authorize storing or displaying plaintext hidden reasoning.

`DomainEvent` initially covers project/seat/task creation, queue item lifecycle/handoff, ownership generation, run/attempt transitions, effect intent/outcome, committed transcript references, usage, dormancy and wake. Only implement events required by foundation behavior. Do not scaffold future inbox or routine variants. `ProviderDelta` text/tool fragments are provisional and separate from committed `DomainEvent`. Never persist hidden reasoning just because a provider emits it.

### Queue lifecycle and handoff events

The additive F2a contract agreed with core.impl on 2026-10-21 is:

```rust
pub enum QueueItemCloseReason { Completed, HandedOff, Cancelled }
// Additive DomainEvent variants:
QueueItemCreated {
    task: TaskId, item: QueueItemId, owner: SeatId,
    predecessor: Option<QueueItemId>,
}
QueueItemClosed {
    task: TaskId, item: QueueItemId, reason: QueueItemCloseReason,
    successor: Option<QueueItemId>,
}
QueueItemHandedOff {
    task: TaskId, source: QueueItemId, successor: QueueItemId,
    from_owner: SeatId, to_owner: SeatId,
}
```

For source Q1 and successor Q2, one handoff transaction emits `QueueItemClosed` for Q1 with `HandedOff` and `Some(Q2)`, `QueueItemHandedOff` linking Q1/Q2 and their owners, and `QueueItemCreated` for Q2 with `Some(Q1)` and the destination owner. Persist source closure, pending successor, matching typed events, command receipt and successor wake intent atomically. All references must agree on task, lineage and owners. Store validates these relations, not just the Rust enum shape. A handed-off source requires its successor. An in-place `Completed` or `Cancelled` closure has no successor. A terminal source cannot acquire a second successor through a new handoff. Same-CommandId replay returns the original receipt without duplicating successor, event range or wake intent; conflicting payloads fail. Check the existing command receipt and payload identity before terminal-source validation, so a successful handoff can be retried after its source has closed.

Queue closure is not task acceptance. `Completed` describes closing the queue obligation in place and cannot manufacture an acceptance receipt, while `HandedOff` means the receiving stage still owns its verdict. Notify subscribers and attempt wake delivery only after commit. A delivery failure does not undo the committed handoff: retry the durable wake intent without creating another obligation. This is not an exactly-once transport promise.

Source evidence: OpenRig baseline `e69be7b`, `packages/daemon/src/domain/queue-repository.ts:1838-1956` commits source transition, linked pending successor, wake intent and persisted events together, then notifies after commit. `packages/daemon/src/routes/queue.ts:610-622` explicitly distinguishes handoff delivery from acceptance. These are semantic references, not a port of OpenRig's full queue vocabulary or its distributed routing layer.

F2a acceptance uses the production public store facade over real temporary SQLite: successful handoff checks Q1/Q2 linkage, destination owner, pending successor, all three event payloads and successor wake in one receipt range; injected failure before commit leaves none of those partial writes; same-command retry, including reopening the store after a committed result, returns the same receipt and successor without new events/wakes. Conflicting command payload, wrong owner/task/lineage, terminal source and inconsistent close-reason/successor pairs must fail without mutation. These checks are required implementation evidence, not a claim that the F2a path has already passed.

## 2. hull-store: durable commands, fencing and replay

Concrete **synchronous** store methods, not an arbitrary public SQL transaction closure. Lead approved this blocking SQLite boundary on 2026-10-21. The following F2a signatures match merged Store PR #31 at `09288a4` (final candidate `0f496f5`), including the subsequent `close_queue_item` addition:

```rust
impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError>;
    pub fn database_path(&self) -> &Path;
    pub fn linked_sqlite_version() -> &'static str;
    pub fn verify_durability(&self) -> Result<(), StoreError>;
    pub fn create_project(&self, command_id: CommandId, project: ProjectId,
                          name: &str) -> Result<CommitReceipt, StoreError>;
    pub fn create_seat(&self, command_id: CommandId, project: ProjectId, seat: SeatId,
                       name: &str, role: &str) -> Result<CommitReceipt, StoreError>;
    pub fn project_roster(&self, project: ProjectId, limit: usize)
                          -> Result<ProjectRoster, StoreError>;
    pub fn create_task(&self, command_id: CommandId, project: ProjectId, task: TaskId,
                       title: &str, queue_item: QueueItemId, owner: SeatId)
                       -> Result<CommitReceipt, StoreError>;
    pub fn handoff(&self, command_id: CommandId, task: TaskId, source: QueueItemId,
                   successor: QueueItemId, from_owner: SeatId, to_owner: SeatId,
                   fence: OwnerFence) -> Result<CommitReceipt, StoreError>;
    pub fn close_queue_item(&self, command_id: CommandId, task: TaskId,
                            item: QueueItemId, owner: SeatId,
                            reason: QueueItemCloseReason, fence: OwnerFence)
                            -> Result<CommitReceipt, StoreError>;
    pub fn acquire_owner(&self, seat: SeatId, holder: &str, expires_at: Timestamp)
                         -> Result<OwnerLease, StoreError>;
    pub fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, StoreError>;
    pub fn events_after(&self, project: ProjectId, cursor: EventCursor,
                        limit: usize) -> Result<EventPage, StoreError>;
    pub fn pending_wakes(&self, project: ProjectId) -> Result<Vec<WakeIntent>, StoreError>;
    pub fn mark_wake_delivered(&self, wake: WakeId) -> Result<(), StoreError>;
}
```

Canonical payload hashing is internal to the command implementation (canonical JSON through core's SHA-256 ContentHash in the merged facade). The initial snapshot projects that project's tasks/queue items and a coherent cursor, not a full seat/rig/control projection. `events_after` filters the project while cursors may span other projects, so numeric cursor gaps alone do not establish lost history. Initial events are retained; retention-expired and lag-overflow handling must be explicit when implemented. `pending_wakes` filters pending intents by project; marking delivered does not accept a task. No owner renewal is exposed yet. The merged F2a facade adds the `close_queue_item` method shown above: it accepts only `Completed` or `Cancelled`, rejects `HandedOff` (use the atomic `handoff` command instead), emits a closure with no successor, and creates no successor or wake. Receipt/payload lookup precedes terminal-source validation. Completion does not manufacture acceptance. Independent public Store acceptance passed all nine real-SQLite tests on initial `bc14322` and again on the branch rebased to merged `09288a4`: completed/cancelled closure, ordered handoff, replay after reopening, rollback and wake persistence. The initial candidate's six strict-clippy test diagnostics were fixed before merge. Whole-workspace locked tests, doctests and strict all-targets clippy passed after rebasing to the merged Store. This proves the tested Store paths, not complete Runtime, seat projection or live-provider acceptance. Owner renewal and the broader U1 projection remain follow-up interfaces, not completed behavior.

The minimal roster is separate from the task/run snapshot. `ProjectRecord` exposes `{ id, name, created_at: Option<Timestamp> }`; `None` is reserved for projects migrated from a schema that did not record creation time. `SeatRecord` exposes `{ id, project, name, role, created_at }`; SeatId is globally unique and its project membership is immutable. Role is descriptive metadata, not authority, and must contain non-whitespace text, no control characters, and at most 128 Unicode characters. `ProjectRoster` contains the project record, at most 500 seats ordered by `(created_at, SeatId)`, a coherent project event cursor, and `has_more`. A zero or over-500 limit is rejected. Schema migration adds nullable project creation time without fabricating values for legacy rows, plus the seat table and project/order index. `CreateSeat` receipt lookup precedes validation; same-command/same-payload replay returns the original receipt, changed payload conflicts, and missing project, duplicate seat ID, or invalid role fails atomically without an event. `SeatCreated` carries name and role, while deserialization defaults a missing legacy role to the empty descriptive value. These records do not imply pods, occupants, launch behavior, or a broader authority model.

Callers supply CommandId and typed command arguments, not a trusted caller-asserted payload hash. No generic `apply(DurableCommand)` or `renew_owner` is available in this initial facade. Additional run/attempt/effect/cancel/dormancy commands remain required foundation work, not APIs invented by this block. A commit returns the command identity and committed cursor range; same-ID/same-canonical-payload replay returns its original receipt, while conflicting payload fails. Validation failure leaves no partial state.

Runtime remains async and owns a bounded blocking-store execution boundary. It must not perform SQLite waits on Tokio worker or GPUI UI threads, spawn unbounded blocking tasks, or hold a database transaction/connection guard across provider/network awaits. Once admitted, a blocking command may commit even if its awaiting future is cancelled: reconcile by CommandId and committed state rather than treating future cancellation as rollback or blindly resubmitting with a new ID. Admission backpressure and shutdown draining belong to runtime, not a second store process. core.impl-2 owns this wrapper and its public-facade cancellation/replay tests; exact mechanism and bounds are acknowledged with consumers before integration. Store keeps atomic fence/cancel checks at dispatch and short transactions.

The public Runtime facade accepts `RuntimeCommand::CreateProject` and `RuntimeCommand::CreateSeat` through `submit`, returning the standard committed command receipt. `Runtime::project_roster(ProjectId, limit)` is an async bounded read through the same Store worker boundary. It does not alter the existing task/run snapshot projection or start/wake a seat.

Foundation operations ultimately include create project/rig/seat/task, create run pinned to source revisions, begin attempt, record attempt completion/usage, prepare effect, settle effect, mark uncertain, hand off task, request/consume wake, enter dormant and cancel run. Only one active ownership leaf per task.

One local SQLite authority uses WAL, foreign keys and FULL synchronous durability. Verify the linked SQLite version against the fixed floor in ADR 0002, not merely the Rust dependency version. A bounded writer owns connection transactions, readers get coherent snapshots. SQL transactions never span provider/network/filesystem work. Commit mutation + typed event + dedup receipt + wake intent together, then acknowledge. Closing a handoff and creating its successor plus transition/wake is one transaction. Only one active ownership leaf per task.

`OwnerLease` contains a fenced generation, holder identity and expiry. All new run/effect admission writes compare the current fence inside their transaction. A late result for an already admitted effect instead validates the recorded dispatch identity as specified below and cannot advance ownership or authorize further work. Acquisition increments generation atomically only when eligible. An expiry alone never allows an old holder to continue writing. For the initial single-process database, hold an OS-exclusive coordinator lock for the database lifetime and reject a second coordinator. After a process dies, the new lock holder can reconcile stale persisted ownership, then issue a new generation before dispatch. Lease timeouts are liveness hints, not evidence an external operation stopped. Sleep or a long pause requires fence revalidation before any next dispatch.

`SnapshotWithCursor` is a coherent projection and its committed cursor. Replay requests are ordered by cursor, not time. `EventPage` distinguishes empty from `CursorExpired { earliest_available }`; consumers resnapshot on a gap. Foundation may retain all events. Publication notifications are hints: reconnect reads committed events. Bound provisional streaming buffers and coalesce text; never drop terminal state, effect outcomes or usage to keep a viewer responsive.

### Files are intent, SQLite is operational truth

Pin project/spec/checkpoint source hashes before run start. A compact checkpoint contains authored goal/context, source revisions and RunId/TaskId pointers, not an authoritative duplicate task/effect ledger. Restart reads both projections and rebuilds context without requiring full chat history. Editable prose cannot manufacture acceptance or revert a later SQL transition.

File updates use staged content plus a persisted write intent with expected old hash, target path and new hash. Install only if the old revision still matches, sync file/parent as appropriate, then settle the write intent. Restart compares actual hashes, recognizing an already installed write or surfacing a conflict without overwriting a human edit. SQL and filesystem rename are not one transaction. Missing/corrupt files and a truncated stage file produce explicit recovery diagnostics, not invented context.

### F2b recovery and staged-write contract

F2b design agreement was recorded on 2026-10-21 and its implementation merged in PR #53 as `909657d70c36b0b949bf615ba5d2dc58fad40c3f`. core.impl owns the additive types and implementation, core.impl-2 acknowledges the Runtime consumer, and core.qa proves the real SQLite/filesystem paths. F2b includes recovery queries and atomic wake/ownership transitions, not just file installation. The coordinated method shapes below are distinguished from compiler-ready declarations in the merged source.

- `begin_run(CommandId, RunContext)` atomically commits immutable source pins and the initial `Running` transition, receipt and event. Validate task/project ancestry and current ownership in that transaction. Same-command replay returns the existing result. A different command cannot replace the pinned context of an existing RunId. This supersedes the proposed independent `pin_run_sources` operation.
- `recovery_snapshot(ProjectId)` returns one coherent cursor with pinned contexts, active runs, all attempt records/states including their committed route/provider/model snapshot, and unsettled effects. Do not assemble independently timed queries or infer completion from a checkpoint file. This supersedes the proposed separate `run_context`/`incomplete_runs` recovery reads. Bound the snapshot or explicitly report overflow before dispatch resumes.
- Typed run/attempt transitions enforce legal state changes, ancestry and fences in Store. `record_effect_intent`, `mark_effect_dispatched(CommandId, EffectId, OwnerFence)` and `settle_effect` are distinct operations. Runtime checks cancellation before requesting dispatch authorization, and Store atomically checks the persisted cancellation state and current fence when recording admission. The method name `mark_effect_dispatched` means durable admission before transport, not proof bytes were sent. An intent with no committed dispatch admission is not a dispatched effect. Admission without a durable result is conservatively unknown after restart, even if a transport never issued the request. Reconcile, do not blindly replay. Settlement validates the recorded dispatch fence/EffectId, not current lease ownership: accept an idempotent late terminal receipt after takeover, rejecting conflicting results without granting new dispatch authority. Keep all attempt history for retry exclusion even when recovery projects the latest attempt.
- `claim_wake` includes ProjectId and WakeId and atomically claims eligible work with its owner generation. Return the OwnerLease and `newly_claimed` indication. Command replay preserves the original receipt/generation, while a distinct competing command cannot acquire another live occupant for the same wake. Validate project, seat, task and live human-control constraints. `pending_wakes` plus an independent `acquire_owner` call is not an implementation of this atomic contract. Renewal and release compare the current fence and holder. Exact typed signatures and eligibility results remain owner-coordinated additions, not part of the merged F2a facade above.

The additive method set was acknowledged with core.impl on 2026-10-21. F2b implementation subsequently merged in PR #53 as `909657d70c36b0b949bf615ba5d2dc58fad40c3f`, after published candidate `02d10f6`. These argument lists describe the agreed method shapes; the merged source defines concrete borrowed types and `Result` wrappers. All mutations return `Result<CommitReceipt, StoreError>` unless noted, and all queries return `Result<..., StoreError>`:

```rust
begin_run(CommandId, RunContext)
start_attempt(CommandId, RunId, AttemptId, AttemptRouteSnapshot, OwnerFence)
transition_attempt(CommandId, RunId, AttemptId, AttemptState, OwnerFence)
transition_run(CommandId, RunId, RunState, OwnerFence)
record_usage(CommandId, UsageRecord, attempt_fence: OwnerFence)
commit_transcript(CommandId, RunId, ArtifactRef, sequence: u64, OwnerFence)
recovery_snapshot(ProjectId) -> RecoverySnapshot
record_effect_intent(CommandId, RunId, AttemptId, EffectId, ToolCallId,
                     tool_name, args_hash, OwnerFence)
mark_effect_dispatched(CommandId, EffectId, OwnerFence)
settle_effect(CommandId, EffectId, ToolOutcome, recorded_dispatch_fence: OwnerFence)
prepare_staged_write(CommandId, project_root, ProjectId, RunId,
                     ProjectRelativePath, expected_hash, bytes, OwnerFence)
                     -> FileWriteReceipt
install_staged_write(project_root, CommandId, OwnerFence) -> StagedWriteRecord
reconcile_staged_writes(project_root, ProjectId, OwnerFence) -> Vec<StagedWriteRecord>
claim_wake(CommandId, ProjectId, WakeId, holder, expires_at) -> WakeClaim
```

`renew_owner`/`release_owner` require the exact current OwnerFence. Final borrowed/string/time types and renewal return shapes remain coordinated by Store and Runtime before dependent compilation. `WakeClaim` contains an OwnerLease and `newly_claimed`. `AttemptRouteSnapshot` is an additive core value agreed with core.impl: `{ provider: String, route: String, model: String, source_revision: SourceRevision, credential_ref: Option<String> }`. No endpoint or credential material is stored in this value. Store requires the selected configuration `source_revision` to appear in the immutable `RunContext.sources` pinned by `begin_run`; Runtime derives the approved route snapshot from that revision, not a mutable route-name lookup. The credential reference is opaque and must not contain credential values. Recovery returns all attempt records/states within one cursor transaction, not only a latest-attempt summary.

`record_usage(CommandId, UsageRecord, attempt_fence: OwnerFence) -> Result<CommitReceipt, StoreError>` was refined with the Store owner on 2026-10-21 and merged in F2b PR #53. Validate the supplied original attempt fence against the persisted attempt's owner seat/generation, not the current lease, so late reports remain recordable without permitting dispatch. A reporter using that exact stored attempt fence remains admissible after takeover even when its generation is no longer current; any other fence rejects. Persist by `(run, attempt, report_key)`, validating scope and route/provider/model against that attempt. Preserve pinned price-catalog revision, exact integer micros/currency, token counts, status and terminal reason. Unknown means explicitly unavailable usage and requires absent tokens/cost, never zero. Allowed status upgrades are monotonic along Unknown -> Estimated -> ProviderReported; never downgrade or accept conflicting same-status values. `DomainEvent::UsageRecorded` gains `revision: u32`, persisted per report key starting at 1 and incrementing on an allowed upgrade. Projection consumers replace by the highest revision for the key, never sum every UsageRecorded event as another charge. Exact CommandId/payload replay returns its original receipt even after a later upgrade; changed payload conflicts. A new command carrying an exact duplicate gets a no-event receipt. An allowed upgrade gets a new revision/event; other conflicting revisions reject. Late usage remains admissible after run termination, but accounting evidence grants no new run/effect authority. Exact core UsageRecord/event additions are owned by core.impl and acknowledged with Runtime before dependent compilation.

`commit_transcript(command_id: CommandId, run: RunId, artifact: ArtifactRef, sequence: u64, fence: OwnerFence) -> Result<CommitReceipt, StoreError>` was frozen by the Store owner on 2026-10-21 and merged in F2b PR #53. Runtime writes and synchronizes artifact bytes and verifies their hash before metadata admission. Store atomically validates the immutable `RunContext.owner` fence captured at run start, including for a late artifact commit after termination or handoff; a successor's current fence is not a substitute. It persists immutable metadata keyed by `(run, sequence)`, appends TranscriptCommitted and commits the command receipt. Do not require a current live lease merely to record this already-produced artifact, and do not treat the receipt as permission to dispatch new work. Same-command/same-payload replay returns the prior receipt; changed payload conflicts. A distinct command with the same run/sequence and identical artifact is idempotent without another TranscriptCommitted event; a different artifact conflicts. This metadata commit does not make unfinished provider fragments a successful generation or accept a task.

Staged writes retain the proposed prepare/install/reconcile split, with the following required constraints:

1. Bind each intent to its CommandId, project, canonical project-root identity, pinned run, validated project-relative path, expected prior hash and new hash. `None` for the expected hash means the target must be absent, not unconditional overwrite. Reusing an intent under another root or project fails. Runtime authorizes the path and Store verifies the current fence before new filesystem mutation. Path checks include symlink/ancestor escape cases, not just lexical traversal.
2. Persist the intent and command receipt before stage creation. The prepare receipt accepts an intent, not an installed checkpoint. Crash before stage creation produces an explicit missing-stage diagnostic. Stage bytes without a committed intent cannot become an active checkpoint. Never hold a SQLite transaction across filesystem I/O.
3. Before installation verify stage hash and expected target state, preserve the original according to an explicit backup policy, install and verify the new target hash, then persist settlement plus its matching event. A pre-existing backup must not be silently overwritten. File/parent synchronization and failed rename/disk-full behavior need supported-filesystem tests. This is checked replacement with a residual hash-check/rename race, not filesystem compare-and-swap.
4. Reconciliation may recognize an already installed new hash and record that observation. It must not replace a changed target merely because the installed acknowledgement is missing. Missing/corrupt stage and conflicting target remain visible outcomes. Retrying a diagnostic cannot fabricate installation or duplicate events. A new authorized attempt to repair a failed write has explicit identity and state-transition rules.

The lead approved this additive core event in the first F2b implementation commit. Exact fields were acknowledged with core.impl on 2026-10-21:

```rust
FileWriteSettled {
    command: CommandId, project: ProjectId, run: RunId,
    path: ProjectRelativePath, status: FileWriteStatus, new_hash: ContentHash,
    observed_hash: Option<ContentHash>,
    conflict_reason: Option<FileWriteConflictReason>,
}
pub enum FileWriteStatus { Installed, Conflict, MissingStage, CorruptStage }
pub enum FileWriteConflictReason {
    TargetChanged, PostInstallHashMismatch, ProjectRootChanged,
}
```

`StagedWriteRecord` carries `{ command_id: CommandId, path: ProjectRelativePath, status: FileWriteStatus, new_hash: ContentHash, observed_hash: Option<ContentHash>, conflict_reason: Option<FileWriteConflictReason> }`. Batch reconciliation and single installation both return identity-bearing `StagedWriteRecord` values; neither returns a bare status. Batch reconciliation must preserve per-intent identity and evidence, not return an ambiguous list of statuses. The `install_staged_write` return shape was independently checked against PR #53 candidate `9bbf166` and published head `02d10f6` on 2026-10-21. On that final head, 20 production Store tests, four QA acceptance tests and two downstream real-SQLite regressions passed, including cancelled-run unsettled-effect recovery and exact transcript receipt replay after owner replacement. That is Store candidate evidence; PR #53 subsequently merged as `909657d70c36b0b949bf615ba5d2dc58fad40c3f`. Neither the test result nor the merge establishes Runtime/native acceptance. These argument lists remain coordinated method shapes rather than compiler-ready declarations; concrete borrowed types and `Result` wrappers are defined by the implementation PR.

Validate explicit project/run/path against the originating intent and envelope scope. `Conflict` requires a reason, and non-conflict outcomes must not carry one. `Installed` requires an observed target hash equal to the intent's new hash. Events contain no file contents. `Pending` is an unsettled intent, not a settlement outcome. A diagnostic settlement records an observed failure, not successful installation or task acceptance. Settlement state, matching event and dedup receipt commit together, recognizing that the preceding filesystem operation is a separate resource.

Acceptance must exercise the production Store facade against actual temporary SQLite and files: immutable pins, coherent recovery cursor, stage/install/settlement crash windows, missing/truncated stage, conflicting human edit, cross-root/path rejection, stale fence, replay without duplicate settlement, and atomic wake claim with one generation under competing commands. Include effect intent without dispatch, admitted effect without result, late settlement and cancellation/ownership races. Documentation ACK or an enum round trip is not evidence that these paths are implemented.

## 3. hull-providers: immutable requests and separate fallback policy

```rust
pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<ProviderEvent, ProviderError>> + Send>>;
pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub trait Provider: Send + Sync {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability;
    fn stream(&self, request: ProviderRequest, cancellation: CancellationToken)
        -> ProviderFuture<'_, Result<ProviderStream, ProviderError>>;
}
pub struct ProviderRequest {
    // private fields; constructor and read-only accessors
    run: RunId, attempt: AttemptId, route: Route,
    messages: Vec<Message>, tools: Vec<ToolSchema>,
    max_output_tokens: Option<u32>,
}
pub enum ProviderEvent { ... } // #[non_exhaustive]
```

These are now public provider-crate types, with boxed futures keeping the trait object-safe without an async-trait dependency. The stream carries normalized text deltas, incomplete tool-call fragments, complete tool-call proposals, final usage and completion. Consumers must not dispatch a tool call before its complete event. Cancellation before a stream is returned yields `ProviderError::Cancelled`; cancellation during streaming stops the stream promptly, may yield one `Cancelled` error, and discards incomplete tool-call fragments. `ProviderError::failure_kind()` maps adapter errors to retry policy, with protocol violations mapped to non-retryable `FailureKind::Other`; Runtime may preserve `retry_after` separately. The shared `CancellationToken` is the tokio-util primitive used by providers, MCP and runtime, not a core/domain type. Runtime owns a fresh run token and derives child tokens for provider attempts and tool effects. Cancelling an attempt cannot cancel its parent run, while run cancellation reaches all children. Tokens are never reset or reused across runs. The [official CancellationToken docs](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html), checked 2026-10-21, describe child propagation and explicitly warn cancellation is not atomic across children. Therefore committed cancellation state and the owner fence are checked in the dispatch transaction, not inferred from a token read. Provider requests own immutable route/model, normalized messages/tools, generation limits, RunId and AttemptId. Shared adapters never race on `set_model` or mutable current-session state. Credential resolution remains inside adapter/auth services and diagnostics redact secrets.

OpenAI and Anthropic keep their wire formats and provider-specific event validation in their respective adapters. Common adapter infrastructure centralizes cancellation-aware HTTP sends, bounded status-error reads and classification, transport-error mapping, SSE framing and cancellation, and rate-limit window extraction. Changes to those mechanics should preserve each provider's distinct request/response schema and error envelope.

`Route.available_capabilities` is the validated catalog snapshot used to approve and order routes. `Provider::capabilities(route)` reports adapter support for that selected route. Runtime must require both to satisfy the request and fail closed if they disagree. Provider `RateLimited.retry_after` preserves the server's requested delay without pre-clamping; `FallbackPolicy::decide` applies the configured retry budget and uses an eligible approved route or stops when the delay exceeds that budget. It never shortens an over-budget delay into an early retry.

`Route` pins the configured provider, endpoint, model, credential reference/revision, and capability requirements. Seat defaults and optional task-type overrides produce the configured ordered route list. Fallback remains within that list, so ordinary in-project use needs no separate disclosure approval and cannot silently send to an unconfigured destination.

This work removes route-level disclosure approvals. Configured routes remain the boundary for provider destinations; fallback may only use routes explicitly present in the configured route list. The Provider trait below is the public provider boundary added in this increment.

```rust
impl Route {
    pub fn new(id: RouteId, provider: ProviderId, endpoint: impl Into<String>,
               model: impl Into<String>, credential: Option<CredentialRef>,
               capabilities: RouteCapabilities) -> Self;
    pub fn endpoint(&self) -> &str; // explicit transport use, do not log
}
pub struct RouteCapabilities {
    pub required: CapabilityRequirements,
    pub available: CapabilityAvailability,
}
pub struct Attempt {
    pub id: hull_core::AttemptId,
    pub route: RouteId,
    pub failure: FailureKind,
}
impl RetryBudget {
    pub const fn new(max_attempts: usize, deadline: SystemTime,
                     max_retry_after: Duration) -> Self;
}
pub enum RetryDecision { RetryAt(SystemTime), NextRoute(RouteId), Stop }
impl FallbackPolicy {
    pub fn next_route<'a>(routes: &'a [Route], attempts: &[Attempt]) -> Option<&'a Route>;
    pub fn decide(routes: &[Route], attempts: &[Attempt], budget: &RetryBudget,
                  now: SystemTime, retry_after: Option<Duration>,
                  jitter: Duration) -> RetryDecision;
}
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration>;
```

Failure classification is carried on each `Attempt`, not a separate `decide` error argument. `decide` takes the configured ordered routes and injected clock/jitter values rather than reading time, sleeping or dispatching. The policy compares a fallback's validated availability against the request's requirements, verifies that the candidate itself can satisfy its configured requirements, and requires the candidate to represent the same request requirements. Provider-owned `Capability::{Streaming, ToolCalls}` is a non-exhaustive enum. Configuration owners supply verified adapter availability; constructors do not discover capabilities. The endpoint is private and available only through an explicit `endpoint()` accessor for transport construction; `Debug` redacts it, but callers must still avoid logging the accessor result. Runtime captures a validated route snapshot per attempt. `AttemptId` in a policy value does not establish database durability. Runtime must persist the decision and next AttemptId before dispatch, using the final reviewed policy and committed route snapshot. Generation retry validates configured-route membership too, not only fallback selection. PR #32 checks current-route membership before either branch. `parse_retry_after` preserves the requested delay rather than shortening it to a configured cap; when that delay exceeds `RetryBudget`'s `max_retry_after`, the policy chooses an eligible configured fallback or stops, never retries the same route early merely to fit the cap.

Classify rate limit with Retry-After, transient transport/5xx, authentication, invalid request, unsupported capability and cancellation separately. Use bounded attempt/deadline budgets and jitter for transient retry. Auth failure quarantines the credential across sibling models; bad input is not an endless fallback loop. Failed/partial generations are separate attempts. Uncommitted partial text may be discarded or visibly marked interrupted, never merged into a fabricated completion.

Fallback retries generation only. Completed tools feed their existing results into the next generation. Pending/unknown effects must reconcile before a continuation can decide to issue them again. Provider timeout never implies an external tool did not run.

`UsageRecord` is keyed by AttemptId plus a stable report key for deduplication. Preserve scope/seat/run, selected route, input/output/cache-read/cache-write tokens, provider-reported versus estimated versus unknown status, and terminal reason. Price calculation pins catalog revision, model/units, currency and integer minor/micro units or exact decimal, never binary floating point. Missing usage/price is unknown, not zero. Actual replaces an estimate by keyed revision, not by adding another charge. Unknown reports carry no token/cost values and may upgrade monotonically to Estimated or ProviderReported. Project UsageRecorded events by the highest revision per `(run, attempt, report_key)`, not by summing upgrade events. Totals group by seat/project and optional mission without requiring a mission and without rewriting historical price records. A cancelled or failed attempt can still have billable usage.

## 4. hull-mcp: protocol boundary, not tool authority

```rust
impl SessionKey {
    pub fn new(project: ProjectId, root: impl AsRef<Path>, endpoint: TransportIdentity,
               credential_reference: ContentHash, credential_revision: ContentHash,
               authorization_context: ContentHash) -> Result<Self, std::io::Error>;
    pub const fn project(&self) -> ProjectId;
}
impl TransportIdentity {
    pub fn stdio(server: &StdioServer) -> Self;
    pub fn streamable_http(endpoint: &str) -> Self;
}
pub struct StdioServer {
    pub program: PathBuf, pub arguments: Vec<OsString>,
    pub working_directory: PathBuf, pub environment: Vec<(OsString, OsString)>,
}
pub type EffectBroker = dyn Fn(&McpCall)
    -> Pin<Box<dyn Future<Output = Result<(), McpError>> + Send + '_>> + Send + Sync;
impl McpSession {
    pub async fn connect_stdio(key: SessionKey, server: StdioServer,
                               cancellation: CancellationToken) -> Result<Self, McpError>;
    pub async fn connect_http(key: SessionKey, endpoint: impl Into<Arc<str>>,
                              bearer_token: Option<String>, cancellation: CancellationToken)
                              -> Result<Self, McpError>;
    pub fn key(&self) -> &SessionKey;
    pub fn negotiated_protocol_version(&self) -> &str;
    pub async fn discover_tools(&self) -> Result<Vec<ToolSchema>, McpError>;
    pub async fn invoke(&self, call: &McpCall, broker: &EffectBroker,
                        cancellation: &CancellationToken) -> Result<ToolResult, InvocationError>;
    pub async fn close(&self) -> Result<(), McpError>;
}
impl McpSessionPool {
    pub async fn get(&self, key: &SessionKey) -> Option<Arc<McpSession>>;
    pub async fn insert(&self, session: Arc<McpSession>) -> Result<(), Arc<McpSession>>;
    pub async fn close(&self, key: &SessionKey) -> Result<bool, McpError>;
}
pub enum InvocationError {
    BeforeDispatch(McpError),
    Uncertain { effect_id: EffectId, reason: String },
}
```

These signatures match merged PR #27 and wrap RMCP 3.6.0 rather than exporting upstream protocol types. Stdio and Streamable HTTP passed real local protocol tests. Old two-endpoint HTTP+SSE is not included. Legacy initialization over a supported transport is not support for that old transport. `CancellationToken` is the same tokio-util primitive used by Runtime/providers.

SessionKey includes project/canonical root, endpoint/transport, credential-reference/revision hashes and authorization-context hash. `TransportIdentity::stdio` hashes executable, arguments, working directory and explicit environment; HTTP identity hashes the exact endpoint. Debug output hides endpoint/auth identity. Different dimensions produce different pool keys, and connect rejects a key/configured endpoint mismatch. Credential/profile hashes identify policy configuration, never substitute credential values. Pool insertion rejects a duplicate key and returns the unused session for the caller to close.

`McpCall` is ordinary untrusted request data containing RunContext, EffectId, tool schema/catalog revision, arguments and deadline, not an authorization capability. Every production `invoke` requires the Runtime-owned `EffectBroker` callback. It validates policy, scope, persisted intent, fence and committed cancellation state and records admission before the private transport sends once. The callback's `Ok(())` admits only that invocation, not a transferable grant. Runtime must never expose its configured session handle or a permissive callback through the app facade. The MCP crate itself does not persist authority.

The broker future is awaited rather than discarded on token cancellation/deadline. After broker success, cancellation, expiry or close returns `Uncertain { effect_id, .. }` even before a remote send, since durable admission may already exist. Before admission, validation/denial errors use `BeforeDispatch`. The broker must not return a safe-denial error after committing admission: ambiguous Store completion must reconcile by CommandId/EffectId. If a caller drops the invoke future during broker execution, Runtime owns that reconciliation and cannot infer rollback. No adapter retry resolves an ambiguous effect. Real protocol tests cover denial with zero server invocations: `crates/mcp/tests/protocol.rs:165-172` (`verify_http_contract`, exercised by `real_streamable_http_initializes_discovers_and_invokes`) and `:254-265` (`verify_stdio_contract`, exercised by `real_stdio_negotiates_paginates_brokers_and_closes_child`) at `9f58a10` assert `BeforeDispatch(Broker)` plus zero lines in the real server call log. Both top-level tests passed in the independent run noted above. Those helpers also exercise post-broker cancellation with zero invocations but an uncertain result, and timeout after send without a duplicate call.

The merged adapter lists every discovery page and rejects invocation against a stale catalog/schema hash after rediscovery. Automatic change-notification invalidation and policy-routed sampling/elicitation/roots callbacks remain follow-up integration requirements, not behavior proved by this facade. Unsolicited callbacks must not be assigned to the selected seat. MCP server annotations never grant permission. No background auth/login loop is authorized. HTTP expired-session POST replay is disabled; reconnect/discovery must not reissue an ambiguous tool call. A tool error is distinct from a transport-unknown effect. Explicit session close reaped the owned child in the real stdio test. Caller-drop, shutdown and durable broker races still need Runtime acceptance.

## 5. hull-runtime: one owner of the run loop

The four facade signatures below are frozen from concrete local F5a1 checkpoint `ae608c4d497afc31c27cd766cc89444083f3037f`, inspected on 2026-10-21 after lead's explicit source-freeze direction. This is a WIP source checkpoint, not a merged or accepted Runtime. Its initial provider-only scope covers project/task commands, durable run/attempt/usage, streamed generation and cancellation. The cancellation test is currently red because the Store run/attempt cancellation ordering needs an atomic fix; do not claim cancellation acceptance or unblock the app foundation gate from these names. Vendor adapters, effects/MCP dispatch, full seat controls and native rendering retain separate acceptance gates. A UI fake remains fixture-only.

```rust
impl Runtime {
    pub async fn submit(&self, command: RuntimeCommand) -> Result<CommandReceipt, RuntimeError>;
    pub async fn snapshot(&self, project: ProjectId) -> Result<SnapshotWithCursor, RuntimeError>;
    pub async fn events_after(&self, project: ProjectId, cursor: EventCursor)
        -> Result<EventPage, RuntimeError>;
    pub async fn shutdown(&self, mode: ShutdownMode) -> Result<ShutdownReport, RuntimeError>;
}
```

All four methods are async with `&self` and `Result<_, RuntimeError>`, not synchronous or infallible calls. `CommandReceipt` is a public alias of `hull_store::CommitReceipt`; `SnapshotWithCursor` and `EventPage` are the existing Store projections returned through Runtime, not new seat DTOs. `snapshot` delegates to the project Store snapshot (tasks/queue items plus coherent cursor), so durable run/attempt/usage transitions are read from the event stream rather than inferred to be additional snapshot fields. `events_after` currently requests at most 1,000 events per page. `ShutdownMode` is `CancelActive` or `Drain`; `ShutdownReport` contains `cancelled: usize` and `still_running: usize`, neither of which by itself proves effect quiescence.

The checkpoint's `RuntimeCommand` variants are `CreateProject`, `CreateTask`, `Generate` and `Cancel`. There is no create-seat/rig, explicit wake/resume, inbox answer, tool execution or project-discovery API in this initial facade. A supplied SeatId is task ownership, not evidence of a persisted seat roster. Those broader foundation/UI operations remain requirements, not implemented command variants. The source also exposes `subscribe_provisional(&self) -> tokio::sync::broadcast::Receiver<ProvisionalOutput>`; its current item has only RunId, AttemptId, sequence and text and is non-durable. It does not yet satisfy section 5.1's full project/seat/generation-aware UI payload. Do not silently widen its meaning or route it directly to a selected seat without an acknowledged projection boundary.

Persist command receipt before success. The checkpoint's embedded `#[cfg(test)]` module invokes the public Runtime methods, not copied loop code; these are not separate external integration-test binaries. Initial tests use a scripted implementation of the actual Provider trait and real temporary SQLite; production construction accepts a real Store, approved routes and provider registrations. Tool/MCP/clock lifecycle integration follows in later F5 work. No UI object needs SQL access. Queries and subscribing to transcripts must not implicitly wake a seat.

The cancellation repair must commit durable cancellation before signalling the token, preserve dispatched unsettled effects for reconciliation, and retain late usage/transcript/effect receipt admission under the original recorded fences. Store PR #63 at `1f77f26c3dbe9a96e2ac8657d1a6793bdb495a71` adds `cancel_run_attempt(&self, command_id: CommandId, run: RunId, attempt: AttemptId, fence: OwnerFence) -> Result<CommitReceipt, StoreError>`. Its immediate transaction replays an exact command receipt before current-state checks, then validates the live run-owner fence and recorded attempt owner, requires both states Running, and cancels both with RunTransitioned followed by AttemptTransitioned in one receipt range. No-active-attempt cancellation uses `transition_run(Cancelled)`, which rejects a running attempt in the same transaction. Independent verification at that exact Store head passed 23 real-SQLite acceptance tests and a 24-iteration public-command barrier race between attempt start and no-active-attempt cancellation. This verifies the Store repair candidate, not the still-red Runtime checkpoint. If attempt completion wins first, Runtime must reconcile and use the no-active-attempt path rather than treating InvalidTransition as committed cancellation. Signal the token only after a successful durable cancellation receipt.

Independent verification on that exact checkpoint ran `cargo test --locked -p hull-runtime --lib -- --nocapture`: three public-facade/real-SQLite tests passed (generation/usage/transcript/cursor replay, provider failure, unconfigured-route rejection), while `public_cancel_persists_cancelled_run_and_unknown_usage` failed with `Store(InvalidTransition)` at line 1122; exit status was 101. These scripted-provider tests exercise the real Runtime and Store, not a copied loop, but do not establish credentialed vendor, tools/MCP, restart/idle or native app acceptance. Preserve the failing cancellation check until the Store fix and Runtime integration pass together.

Run ordering:

1. Validate project/task/owner and approved route. Pin authored context. Commit run + owner generation before work.
2. Commit AttemptId and route. Call provider, surface bounded provisional deltas, assemble complete tool proposals. Partial arguments cannot dispatch.
3. Validate tool schema and policy, establish current fence/cancel status. Commit EffectIntent before execution. Record an atomic dispatch transition conditioned on the same live fence/cancellation state. Direct tools do this in the broker; MCP does it through the mandatory callback immediately before its private transport sends, not as a second independent dispatch. An in-flight call can outlive cancellation, so never equate cancellation with rollback.
4. Execute through the sole tool broker with EffectId. Use remote idempotency keys when supported. Commit result/receipt before continuing generation. On a crash between dispatch and receipt, mark uncertain and reconcile with trusted readback/idempotency or leave unresolved. No general exactly-once claim.
5. Commit attempt usage and terminal status, then next attempt or result. A final answer is not automatic task acceptance. Failures still retain partial usage and completed effects.

An adapter returning after its fence is stale cannot advance the run or dispatch another effect. Preserve its returned external receipt as reconciliation evidence through a dedicated store operation that validates EffectId and cannot change ownership. Cancellation commits desired cancellation, signals the one-shot token and prevents new dispatch transitions. A cancellation race after dispatch leaves an explicit in-flight/unknown outcome until settled. Do not mark execution quiescent merely because a provider future was dropped.

Durable tool boundaries initially cover project-scoped file read/write and an explicitly authorized bounded process tool plus MCP. Validate paths, output limits, timeouts and process-group ownership. Process termination waits for owned descendants and reports unresolved work. Stable transcript chunks reference attempts/effects and survive restart. Slice 04 adds the emulator/native view: runtime owns PTY/process lifecycle and generation-bound input broker, store owns transcript references, app owns focus/rendering. Restoring a transcript is not restoring a dead OS process.

### 5.1 Runtime to app snapshot payloads

This checklist expands [slice 04's read/control contract](../../missions/hull-v1/slices/04-ui-and-seat-view/PROGRESS.md) and uses [slice 05 W0's compact payload convention](../../missions/hull-v1/slices/05-doing-the-work/PROGRESS.md). It records ui.impl's 2026-10-21 requirements, not new Store tables or an implemented API. Names are conceptual until core.impl-2 and ui.impl acknowledge their exact shape. Existing foundation `SnapshotWithCursor` is the Store's project snapshot, not proof that it already contains seat/transcript/control data. Do not change the source-frozen initial `Runtime::snapshot` return type to the full view silently: owner review must select the later public projection type or a compatible extension and document it here.

| Proposed payload | Minimum fields and invariants | Initial boundary / owner |
|---|---|---|
| SeatViewSnapshot | required ProjectId, coherent committed EventCursor, observed-at timestamp, complete seat rows for that project, explicit availability for not-yet-supported sections | Runtime owns assembly and permission filtering, app consumes. Full seat projection is slice 04, not an F5a1 acceptance claim. |
| SeatView | ProjectId, SeatId, optional PodId, optional current Generation (no fabricated occupant for dormant/unoccupied seats), display name, lifecycle, attention/reason, optional current TaskId/title and RunId, approved route/model display label, optional last_activity_at with explicit never-active/unknown state, observed-at/freshness | Include dormant, failed and ungrouped seats. Optional mission/slice filters never remove unrelated seats from the authoritative all-seat snapshot. Model/route label carries no endpoint, credential or auth handle. |
| SeatDeliveryControl | desired delivery policy, effective delivery guard, execution state, quiescence state, human-control revision, held-delivery count, pending/blocked control reason, each separately represented | Snapshot is observation, not a transferable input/tool grant. Unsupported or stale is explicit, never inferred protected/quiescent from an absent field. Only runtime control receipts establish effective human control. |
| TranscriptPage / TranscriptBlock | project/seat and each block's original generation context; stable block identity and revision, committed cursor, ordered sequence, occurred-at, RunId and optional AttemptId/EffectId/ToolCallId correlation, older-page continuation and explicit gap/unavailable state | Runtime reads verified durable artifacts off the UI thread. Reuse MessageId plus artifact/chunk position where sufficient; `BlockId` is a view identity, not permission for a new core UUID without a second consumer. Page limits and bounded bytes are owner-frozen before UI integration. |
| TranscriptBlockKind | user text, assistant text, tool proposal/call, tool result, typed tool/transport error, lifecycle/status and system notice; copy/select text segments remain available | Reuse existing ContentBlock/ToolOutcome for payloads rather than clone provider wire enums. An error/unknown result is not a successful tool result; a committed tool proposal is not a dispatched effect. Terminal output has its own process/generation/sequence and ended/replay status. |
| ProvisionalOutput | ProjectId, SeatId, Generation, RunId, stream sequence, optional AttemptId and explicit non-durable state; correlation to the durable block that supersedes it | Bounded/replaceable/coalescible presentation stream only. Never merged into committed EventCursor ordering or persisted as a receipt. Generation/project switch discards stale provisional data, not durable history from an older generation. Commit replaces its matching provisional block, not duplicates it. |
| ApprovalView | stable prompt ID, request/control/policy revision, originating ProjectId/SeatId/RunId and optional EffectId, action summary, policy/impact and source description, requested/expiry times, explicit stable choice IDs; state Pending/Approved/Denied/Expired | Only prompts authorized and emitted by Runtime. Rendering does not invent approval policy or imply that a choice dispatched an effect. Answers use CommandId and expected revision through Runtime. Unsupported prompt source is explicit, not a fake empty approval list. No secret/credential material. |
| UsageView | existing UsageRecord plus per-(run,attempt,report_key) revision, approved route identity from persisted attempt snapshot, observed/provenance metadata, tokens and optional exact CostAmount | Current UsageRoute carries provider/model/catalog revision, not the approved route ID, so join its immutable attempt snapshot rather than fabricate a RouteId in core. Retain token input/output/cache categories, Unknown/Estimated/ProviderReported, currency/integer micros and terminal reason. Unknown is not zero. |

Project selection is a separate read API requirement: the shell needs authorized project summaries with ProjectId, display name and optional root display metadata, plus list/recent-project discovery before it knows an ID for `snapshot`. A project snapshot is not that discovery API. Exact method names, pagination/availability and whether recents are window-local or durable preference state require Runtime/app owner acknowledgment; no project enumeration or source-path disclosure is implicitly authorized. Per-seat `last_activity_at` measures actual work activity and is distinct from snapshot observation time, so roster ages do not reset on every refresh.

Coherent snapshot plus `events_after` replay must have no subscribe gap. Apply durable events by EventId/cursor, deduplicate and rebuild on retention gap/lag overflow rather than silently skip committed state. A provisional sequence is not a committed cursor. UI selection epochs prevent late previous-project events from painting or acting in the new project. Grouping, scroll, selection and follow-latest are presentation state and cannot mutate operational ownership or wake a seat.

Durable transcript content, tool/effect receipts, usage revisions and lifecycle/control changes cannot be dropped under backpressure. Only bounded provisional output may coalesce. When artifact bytes are unavailable, preserve the durable block/receipt identity and show an explicit unavailable/gap state. Paging older history must not require holding the complete transcript in memory. A restored terminal recording never claims a process or input lease is live.

Usage totals select the highest committed revision per report key, never add both estimated and upgraded provider reports. Currency totals stay separate. A partially unknown total must disclose incomplete coverage; known subtotals cannot masquerade as a fully known total. No app-owned pricing lookup replaces the persisted catalog revision.

Before UI integration, QA exercises the production public facade and real Store for snapshot/replay overlap, duplicate/gap pages, project/generation replacement, dormant/unoccupied rows, unknown usage and upgraded reports, provisional supersession, bounded slow consumers and stale approval/control revisions. Read-only snapshot/transcript/subscription calls must cause zero wake/dispatch/owner-generation changes. Initial F5a1 tests exercise only the checkpoint's run/attempt/usage scope and attempt cancellation; the exact-checkpoint cancellation failure above remains an open gate. UI fixtures can test rendering, not substitute for production-facade or native acceptance. The full public snapshot method names, transcript paging, provisional subscription and DTO Rust shapes remain a documented owner-ACK gate, not claimed compiled API.

## 6. Idle, restart and wake

Configure separate seat and rig idle durations, with an explicit disabled setting. Activity includes accepted work, active provider/tool calls, useful progress, queued obligations, reconciliation and human control. Unknown/unreachable state is not idle. Viewing output does not restart execution or reset work activity. An entirely idle rig can stop its occupants and pooled resources; the small in-process coordinator remains resident to service future explicit work. Persist dormancy first, release the fenced occupant only after quiescence, and retain task/source/effect references.

WakeIntent is durable and deduplicated by obligation/command, not by selected tab. Claim wake and acquire the next eligible generation transactionally so simultaneous manual/work wake creates one occupant. Resume the same pending task/run recovery checkpoint, not a cloned obligation. Repeated failed startup backs off visibly. A live human-control lease prevents automatic input/wake/replacement. Foundation tests the broker gate; visual takeover/handback ships in slice 04.

On launch, hold the coordinator lock, migrate/check linked SQLite, reconcile file writes and incomplete attempts/effects, reload authored revisions and pending wakes, then dispatch eligible work. On OS wake, revalidate fences and clocks before resuming. Full Quit stops all execution, not just windows. No LaunchAgent, helper or OS wake mechanism is added. Scheduling itself is slice 05 and runs only while the app is resident, with due-work catch-up next launch. This remains the explicit known gap recorded in ADR 0002, not a claim that a quit app can work unattended.

## Source and port boundaries

The implementation source baseline is owner fork jcode `9aad73a2ce973c0c9e3be575b6e77cad317b5055`, not its dirty worktree. The following are adaptation candidates, not assertions of copied code. Preserve required legal notices once with copied code under `docs/CONVENTIONS.md`. No per-PR source ledger or per-item PROVENANCE update is required.

| Hull owner | Pinned jcode source paths | Adaptation boundary |
|---|---|---|
| Runtime | `crates/jcode-app-core/src/agent/{turn_loops,turn_execution,streaming,tools}.rs` | Loop ordering, streamed tool assembly, cancellation tests. No TUI, swarm, self-update or harness server. |
| Runtime/providers | `crates/jcode-agent-runtime/src/lib.rs` | Study interrupt epoch/Notify race handling and tests. Prefer one-shot handles over importing global mutable flags. |
| Providers | `crates/jcode-provider-core/src/{lib,failover,fallback_pick,retry_after,pricing,auth_mode,selection}.rs` | Normalize errors, retry classification, route and usage logic. Replace mutable global model/session methods. |
| Providers | `crates/jcode-provider-{anthropic,openai,openrouter,gemini,bedrock,copilot,antigravity}/src/` and matching `*-runtime` crates, plus `jcode-provider-{cursor-runtime,grok-build-runtime,env,metadata}` | Adapter/catalog/auth inventory and selective wire/auth port. Inventory every baseline provider kind before claiming broad coverage. No wholesale crate import. |
| Store | `crates/jcode-base/src/session/{persistence,journal}.rs`, `crates/jcode-storage/src/session_lease.rs` | Checkpoint/write recovery and fencing concepts. That lease is a migration/session mechanism, not a ready-made Hull seat lease. Implement canonical SQL ownership afresh. |
| MCP | `crates/jcode-base/src/mcp/{manager,pool,client,remote,oauth}.rs` | Lifecycle/isolation/auth study only. Use RMCP, do not copy bespoke protocol transport. |

OpenRig baseline `e69be7b8bd72daefda1cc638d7d0c30fba8b07d3` contributes queue/transition/guard behavior, not its daemon or tmux implementation. Preserve MIT attribution for actual jcode ports and Apache-2.0 notices for actual OpenRig adaptations. [Sources](../research/sources.md) contains upstream evidence and dated caveats. Crate version selection remains an implementation check, not a claim that these proposals compiled.
