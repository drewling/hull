# F5b Store-side needs: startup reconciliation and idle state

Status: F5b API implementation is in draft PR #96, branch `slice-03/f5b-store`, based on origin/main. Review fixes are in progress and the APIs below describe the current candidate, not a merged contract. Store verification is pending on real SQLite and Clippy runs under the shared load/mutex policy.

## Startup and recovery contract

`Store::startup_snapshot(project, max_records)` reads the event cursor and project reconciliation records in one SQLite read transaction. `max_records` must be between 1 and 10,000. It returns `StoreError::LimitExceeded` rather than a partial snapshot if any projection or the combined result exceeds the cap. The projections are runs and all attempts, unsettled effects including effects from terminal runs, pending queue obligations, pending/deferred wakes with attempt/revision/retry metadata, current owner leases and expiries, seat lifecycle records, and human-control lease records including revoked/expired revisions.

```rust
pub struct StartupSnapshot {
    pub project: ProjectId,
    pub cursor: EventCursor,
    pub runs: Vec<RunRecord>,
    pub attempts: Vec<AttemptRecord>,
    pub unsettled_effects: Vec<EffectRecord>,
    pub obligations: Vec<QueueItemSnapshot>,
    pub wakes: Vec<WakeIntent>,
    pub owners: Vec<OwnerLease>,
    pub seats: Vec<SeatLifecycleRecord>,
    pub human_control_leases: Vec<HumanControlLeaseRecord>,
}

pub struct HumanControlLeaseRecord {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Option<Generation>,
    pub control_revision: u64,
    pub expires_at: Option<Timestamp>,
    pub revoked: bool,
}
```

Staged-write recovery records are intentionally not part of `StartupSnapshot` yet. Runtime must query `Store::reconcile_staged_writes(project_root, project, fence)` separately before dispatch/resume, and treat unresolved/conflicting writes as blockers. A bounded startup snapshot does not imply that staged files are reconciled.

## Lifecycle, wake, and human-control mutations

All mutable lifecycle, wake retry, and human-control writes use `CommandId` receipts and an expected revision included in the payload hash. An absent row has revision `0`; the first successful mutation advances it to `1`. Exact same-command retries return the original receipt before revision or current-state rejection. A different command with an old revision gets `StoreError::RevisionConflict`.

```rust
pub enum SeatLifecycleState { Awake, IdlePending, Dormant }
pub struct SeatLifecycleRecord {
    pub project: ProjectId,
    pub seat: SeatId,
    pub state: SeatLifecycleState,
    pub last_activity_utc: Timestamp,
    pub source_revision: SourceRevision,
    pub revision: u64,
}

pub enum WakeFailure { Transient, TargetUnavailable, StaleOwner, Cancelled }
// WakeIntent includes attempts: u32, revision: u64,
// next_attempt_at: Option<Timestamp>, and last_failure: Option<WakeFailure>.

pub struct HumanControlLease {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Generation,
    pub control_revision: u64,
    pub expires_at: Timestamp,
}

impl Store {
    pub fn set_seat_lifecycle(
        &self, command_id: CommandId, project: ProjectId, seat: SeatId,
        expected_revision: u64, state: SeatLifecycleState,
        last_activity_utc: Timestamp, source_revision: SourceRevision,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError>;

    pub fn defer_wake(
        &self, command_id: CommandId, project: ProjectId, wake: WakeId,
        expected_revision: u64, next_attempt_at: Timestamp, failure: WakeFailure,
    ) -> Result<CommitReceipt, StoreError>;

    pub fn pending_wakes_due(
        &self, project: ProjectId, now: Timestamp, limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError>;

    pub fn claim_wake(
        &self, command_id: CommandId, project: ProjectId, wake: WakeId,
        holder: &str, now: Timestamp, expires_at: Timestamp,
    ) -> Result<WakeClaim, StoreError>;

    pub fn set_human_control_lease(
        &self, command_id: CommandId, project: ProjectId, seat: SeatId,
        expected_revision: u64, lease: Option<HumanControlLease>,
    ) -> Result<CommitReceipt, StoreError>;

    pub fn human_control_lease(
        &self, project: ProjectId, seat: SeatId, now: Timestamp,
    ) -> Result<Option<HumanControlLease>, StoreError>;

    pub fn validate_owner(
        &self, fence: OwnerFence, now: Timestamp,
    ) -> Result<(), StoreError>;
}
```

Revocation writes a tombstone and increments `control_revision`; it never deletes the revision. Reacquisition must use the tombstone's current revision. A live human-control lease is an atomic Store-side gate on `start_attempt`, `mark_effect_dispatched`, and `claim_wake`. The read-only `human_control_lease` query is informational and is not dispatch authorization. These gates block future work but do not cancel already-dispatched effects or erase their `Unknown` recovery state. `claim_wake` uses its injected `now` for retry eligibility, human lease expiry, and owner lease expiry. `validate_owner` checks a supplied fence and time, but callers must still use the transactional dispatch gates to close check/use races.

Retry time and policy are caller-owned. A deferred wake stays pending/owed and due queries include only rows with no retry deadline or a deadline at/before the supplied `now`, ordered by insertion. Store does not choose exponential backoff.

## Event and acceptance boundaries

Lifecycle writes emit `DormancyChanged`; wake retry and human-control lease mutations currently persist idempotent command receipts without advancing the event cursor because core has no dedicated events for those changes. Consumers must refresh a Store snapshot/query after these receipt-only mutations rather than expecting event-log replay.

The Store acceptance path uses temporary on-disk SQLite and filesystem state, closes/reopens the Store, and verifies replay, limits, revisions, and mutation gates. It does not substitute for Runtime acceptance of sleep/resume, subprocess restart, simultaneous wakes, or explicit Quit. Settings and dormancy thresholds remain authored configuration, not persisted Store policy.
