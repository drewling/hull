# W2c and W3c routine scheduler contract

2026-10-23. Plan items: 05-doing-the-work/W2c and 05-doing-the-work/W3c. Source design, not implementation acceptance. Uses the accepted Core `RoutineDefinition`, `Recurrence`, `OccurrenceKey` and `Occurrence` values. W0 DECISIONS remain authoritative. Do not create a parallel timer service, work queue or per-routine process.

## Clock and scheduler ownership

One Runtime-owned scheduler task serves all authorized projects on the existing Tokio driver. Introduce one injected clock shared by routine scheduling and wake retry/due calculations. Wall time determines civil deadlines. Monotonic time determines waiting and elapsed timeout, never persisted occurrence identity.

```rust
pub trait SchedulerClock: Send + Sync {
    fn now(&self) -> Timestamp;
    fn sleep_until<'a>(&'a self, wall_deadline: Timestamp)
        -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}
```

The production implementation converts each wall deadline into a monotonic Tokio delay and rechecks wall time after wake. Clock changes, system resume, routine edits and shutdown signal the same scheduler task to recompute its earliest deadline. Use a single bounded resynchronization wake at most once per minute to detect wall-clock shifts when the host gives no clock-change event. Disable that resynchronization timer while no routine is enabled. This is one shared polling timer, not per-routine polling. All queries and due batches are bounded. Test clock controls both now and wait readiness. Stop closes admission, cancels timer waiting and drains actual admitted work under existing Runtime shutdown rules.

## Civil resolution

Use the existing bundled Jiff database and Core's frozen tzdata revision, not machine-local timezone rules. At the source baseline this is IANA 2026e. `ValidatedZone` and serialized routine history retain their exact data revision. A dependency upgrade is not permission to silently reinterpret old occurrences. Unavailable historical rules are a visible resolution error until the routine is explicitly revised.

OneOff is already an absolute Timestamp. Daily and Weekly enumerate nominal local date/time keys in the saved named zone. Weekly canonical weekday order remains Core-owned. Resolve both fold instants and choose the earlier exactly once. A positively identified gap produces SkippedGap history and no work links. Unknown zone, Etc/Unknown, missing data, range errors or unclassified failures produce the typed visible resolution error, never a gap or UTC substitution. Never calculate tomorrow by adding 24 hours to a UTC instant.

The unique scheduled key is Core's nominal key including routine ID/revision, civil time, zone and data revision. Thus a gap has identity before a UTC instant exists. RunNow uses its CommandId key and requested_at, not a fabricated civil occurrence. Replaying RunNow returns the same receipt and occurrence.

## Store transaction boundary

core.impl owns W2c after W2b. Store persists definitions/revisions, next-due, occurrences, range history and links to the existing task/obligation/wake in one Immediate transaction. Runtime computes a candidate from a pinned routine revision. Store compares that revision, enabled/pause state and expected next-due, enforces unique occurrence key and one active occurrence, then commits occurrence plus normal work/wake links and advances next-due atomically. Two schedulers cannot produce duplicate tasks from the same nominal key. Injected SQL failure leaves none of those outputs partially committed.

Do not hold a SQLite transaction through Jiff enumeration, provider calls, file verification or timer waits. Read bounded candidate input, compute outside the transaction, CAS on commit. A race loses cleanly and recomputes current state. Edits create a new immutable routine revision affecting future calculation only. Stop future scheduling is separate from cancellation of active work. Delete retains old history and active uncertainty. Editing zone or tzdata must not rewrite prior scheduled instants/results.

Before W2c code, freeze concrete DTO names with Store owner using these existing values. Required operations are revisioned put/pause/delete, replay-safe run-now admission, bounded due-page, atomic occurrence/work production and bounded history. Do not invent a generic cron grammar or extra recurrence variants.

## Catch-up, overlap and pause

Coordinator execution is awake-only. On launch/resume recompute against persisted next-due and one captured now. For missed eligible nominal occurrences, admit only the latest within the accepted inclusive 24-hour lookback. Earlier missed keys are represented by a bounded coalesced range with exact count and endpoints, not silently discarded. Enumerate/count calendar days arithmetically or in bounded chunks, never an unbounded per-missed-day transaction. A batch that exceeds the explicit work budget yields a continuation cursor and schedules the next bounded turn rather than monopolizing the executor.

One active occurrence per routine. A due occurrence while the previous run remains active is recorded as Held with its nominal key and the reason previous run active, matching W0 gate 1 and the W4 history row. Keep at most one such held admission candidate per routine. Later missed keys retain exact coalesced range/count history, with the latest eligible key becoming the held candidate and the superseded key represented in that range rather than silently lost. On completion, the held candidate is considered under the accepted latest-one/inclusive-24-hour rule with fresh admission checks, not replayed as a burst. An aged-out candidate remains explained in history and is not dispatched. Active-run holding is distinct from HumanControl holding, which always requires explicit selected release.

Paused ranges are skipped and recorded, including an open paused interval. Resume does not convert paused ticks into catch-up work. Human-control protection is different: a due occurrence may be Held with its existing work/wake links and typed HumanControl reason. Restart or handback never flushes held delivery. Explicit fresh selected release validates current generation/control/authority through the existing guard. Scheduler cannot bypass this by issuing a new nominal key.

## Lifecycle and results

Store occurrence state follows actual admission/delivery/run events, never elapsed time or model prose. Record delivered_at, started_at and finished_at only when observed. Pre-dispatch failure can have a finish without a start. Preserve EffectUncertain and Interrupted semantics, never retry merely to fill a result. Results remain immutable ArtifactRefs linked to the real task/run and the existing decision inbox or return briefing, not a routine-only result database.

## Acceptance mapping

| Requirement | Real public path |
|---|---|
| DST | Named New York fold/gap plus a second DST zone and a non-hour transition zone. Earlier fold once, gap history with zero work, invalid zone/data visible. |
| Shared clock | Deterministic clock advance/backward shift, resume and edit signal drive the real scheduler facade. One shared wait, no busy loop. |
| Atomic production | Competing real SQLite connections, rollback injection, reopen, same-key/RunNow replay and altered-payload conflict prove one occurrence/task/wake. |
| Catch-up | Exactly 24h boundary and just outside, including a DST-change day, long downtime, active-run Held history and overlap completion, and paused interval: latest admitted once, exact coalesced/skipped ranges. |
| Guard | Takeover races due admission, held restart/handback remains held, explicit selected release only. |
| History | Revision/zone/data edit and deletion preserve prior instants, result refs and uncertain effects. Real subprocess relaunch restores next-due without duplicate work. |

No scheduler, timer, Store API or acceptance test has run under this documentation. W2c concrete signatures are a Store-owner freeze before implementation. W3c consumes that merged transaction seam and existing W3a/W3b/F5 dispatch, never a direct adapter path.

## Proposed mission modes and agent-owned routines

2026-10-30. Slice 05 owns the mission and routine capability; Slice 07 consumes its existing events for autonomy and briefing. This is a proposed implementation contract, not evidence of shipped behavior. The owner chooses Defined or Open-ended at mission creation, as a toggle in the existing New Work mission flow, not a new screen. This is new App creation work: main currently exposes `hull mission create` through the CLI and Runtime command, but no production App mission-create caller was found. Extend the CLI creation inputs too. Both are the same project-scoped mission and slice tree, with a nonempty goal and done condition. Defined starts with a known slice plan; Open-ended lets the designated project lead add slices as it learns. An open-ended mission can have a finite goal; it is not automatically perpetual, and neither a run finishing nor an empty slice list marks the mission done. User acceptance and the existing task authority remain unchanged.

### Mission data and authority

Add Core `MissionMode { Defined, OpenEnded }` and a durable mission definition containing mode, goal and done condition to the existing mission identity. Today Store `CreateMissionInput` and `DomainEvent::MissionCreated` carry only ID and name, and `missions` stores ID, project and name. Extend the create input, receipt hash, durable projection and replay representation together, or add an explicitly linked definition event. Existing missions and old events must remain readable: represent missing legacy definition explicitly as unknown, not a fabricated mode, goal or done condition. Do not require old missions to be edited before they remain usable. New creates reject blank goal or done condition, with an explicit validation error and no partial record. A replay with the same command and complete payload returns the original receipt; a changed mode, goal or done condition conflicts.

Use the existing `CreateSliceInput`, `Scope` and `SliceCreated` model for growing the tree, not a second plan or queue. Add a Runtime lead tool/command for adding a slice to an open-ended mission. Derive project, lead seat, run and owner generation from trusted execution context, never from model-provided authority. Store verifies current designated project lead, owner fence, mission/project membership and mode in the same transaction as slice creation, event and receipt. Stable call-derived command and slice IDs make replay safe. A stale occupant, non-lead, foreign mission or a Defined mission is rejected without a partial slice. Existing user-authorized slice operations keep their current semantics; this restriction applies to the new autonomous growth path. Check-ins are ordinary mission-scoped routines targeted to the current designated project lead, not an additional scheduler or direct model call. Resolve and validate that lead when the routine is created; later lead changes must not silently retarget an existing pinned routine. A visible edit or replacement can target the new lead.

### Seat-owned schedules

Main currently has `RoutineDefinition`, `PinnedRoutineWork`, `Recurrence::{OneOff, Daily, Weekly}`, nominal occurrence keys and Store revision/occurrence records. The existing `project.create_routine` tool is lead-only and accepts a target; it is not yet the seat-owned API. Add a separate Runtime tool surface to schedule, list and cancel the calling seat's own routines. Derive project, seat and owner generation from `ToolExecutionContext`; reject a supplied foreign target or scope, and verify current owner fence and project membership inside the Store transaction. List is bounded, project-and-owner filtered, with a continuation cursor and an explicit more indicator. User and existing lead operations keep their separate authority. Store records creator/owner identity durably; a legacy routine without that evidence is not silently attributed to a seat. Define a fenced Store create/list/cancel seam, using existing `CreateRoutineInput`, `DeleteRoutineInput`, immutable `RoutineRevision`, receipts and events rather than a parallel database. Scope check and authorization must precede any revealing result.

Extend Core `Recurrence` with `Interval { anchor: Timestamp, every_seconds: u64 }`, an absolute elapsed-time interval specified in whole minutes or hours. Add a distinct scheduled nominal key containing routine, revision and interval index; derive each nominal instant from anchor plus index times interval with checked arithmetic, never from the previous actual dispatch. A revision establishes a new anchor and does not rewrite old keys. Daily and weekly keep the pinned IANA civil-time and DST semantics above. One-off retains its absolute timestamp. Reject zero, invalid units, overflow and schedules too frequent for the configured limit, with a specific visible tool error and no routine or wake admitted. For the first implementation, use a one-minute minimum interval and at most one agent-owned occurrence admission per seat per rolling minute, across all its routines including one-offs. Enforce the aggregate bound atomically at occurrence admission, including concurrent schedules, using durable admission timestamps; a throttled occurrence is explicitly recorded with its reason and visible in routine history rather than silently dropped. A per-routine interval check alone can be bypassed by multiple routines. Rate rejection must be visible, not an extra approval prompt; already admitted work is not retroactively erased.

Creation pins the requested work before the Store transaction, then atomically admits the definition, owner and receipt, using the existing artifact publication/reconciliation rules. Cancel stops future scheduling atomically with the definition revision and receipt; it does not cancel, release or retry already admitted, held, running or uncertain work. List shows cancellation and historical occurrences truthfully. Concurrent cancel versus due admission serializes at the Store boundary: either the already admitted occurrence remains, or cancellation wins and none is created. Restart reconstructs next due and rate state from durable facts, with no burst, duplicate or newly invented success. Follow the reviewed `feada92f` missed-window and retry contract when integrated: bounded continuation, coalescing, occurrence identity, replay, HumanControl and owner fencing remain the same. Never bypass these guards for check-ins.

### First implementation steps and checks

1. **Mission definition and growth:** core-impl owns Store/Core mission migration and fenced Runtime lead growth; coordinate with Store owner on the next contiguous migration number at landing, not a reservation. App creation toggle and display belong to ui-impl after the data boundary is ready. Preserve old rows and events, and carry this contract in the code PR. Test legacy reopen, both modes and validation, same/changed command replay, lead and stale-generation denial, cross-project isolation, and slice growth across restart. Test that completion is not inferred from an empty or finished slice list.
2. **Seat schedules and check-ins:** core-runtime-split owns the tool and scheduler extension with core-store-split for durable owner, atomic rate limiting and any migration. Assign the next schema number only after forward-merging the migrations that actually land. The one-minute bounds above are initial design values for reviewer and main to assess, not an existing product setting. Test one-off, anchored interval, daily and weekly, interval overflow, cap boundary and multiple-routine bypass, denied foreign seat, stale fence, bounded list, receipt replay/payload conflict, cancellation versus admission, restart and missed-window coalescing, and HumanControl/uncertain work preservation. Verify a mission check-in follows the normal routine-to-lead wake path and does not retarget on lead transfer. The UI and CLI must expose actual rejection and history, not claim an unobserved wake or result.
