# F5b Store-side needs: startup reconciliation and idle state

Status: F5b Store API contract frozen for draft branch `slice-03/f5b-store`, based on origin/main `74f4b5152225bb4f0b98f5ad13c36846976a385f`. Runtime-facing signatures are listed below. Database behavior and real-SQLite verification are still in progress. Authority: `missions/hull-v1/slices/03-foundation/PLAN.md` F5b row and `docs/adr/0002-file-first-durability.md` approved awake-only lifecycle limit.

## Existing Store support

The merged Store provides `recovery_snapshot(project)`, `pending_wakes(project)`, atomic `claim_wake(command_id, project, wake, holder, expires_at)`, owner leases, run/attempt/effect records, and event cursors. `claim_wake` advances the target seat's owner generation in the same transaction and remains the safe wake-claim path. The existing snapshot and wake reads are separate, and wake intents have no retry deadline or failure reason.

## Frozen F5b Store API

The APIs below are additive. Store limits are explicit, and a bounded snapshot fails as a whole rather than returning partial reconciliation input.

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
    pub human_control_leases: Vec<HumanControlLease>,
}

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
// WakeIntent gains next_attempt_at: Option<Timestamp> and last_failure: Option<WakeFailure>.

pub struct HumanControlLease {
    pub project: ProjectId,
    pub seat: SeatId,
    pub generation: Generation,
    pub control_revision: u64,
    pub expires_at: Timestamp,
}

impl Store {
    pub fn startup_snapshot(&self, project: ProjectId, max_records: usize)
        -> Result<StartupSnapshot, StoreError>;
    pub fn set_seat_lifecycle(&self, command_id: CommandId, project: ProjectId,
        seat: SeatId, state: SeatLifecycleState, last_activity_utc: Timestamp,
        source_revision: SourceRevision, fence: OwnerFence)
        -> Result<CommitReceipt, StoreError>;
    pub fn defer_wake(&self, command_id: CommandId, project: ProjectId, wake: WakeId,
        next_attempt_at: Timestamp, failure: WakeFailure)
        -> Result<CommitReceipt, StoreError>;
    pub fn pending_wakes_due(&self, project: ProjectId, now: Timestamp, limit: usize)
        -> Result<Vec<WakeIntent>, StoreError>;
    pub fn set_human_control_lease(&self, command_id: CommandId, project: ProjectId,
        seat: SeatId, lease: Option<HumanControlLease>) -> Result<CommitReceipt, StoreError>;
    pub fn human_control_lease(&self, project: ProjectId, seat: SeatId, now: Timestamp)
        -> Result<Option<HumanControlLease>, StoreError>;
    pub fn validate_owner(&self, fence: OwnerFence, now: Timestamp)
        -> Result<(), StoreError>;
}
```

`startup_snapshot` is one project-scoped SQLite read transaction. It contains all run and attempt history, all unsettled effects including those on terminal runs, pending/deferred wakes and retry metadata, pending queue obligations, current owner fences with expiries, lifecycle records, and human-control leases. `max_records` is a positive global record cap. Overflow returns `StoreError::LimitExceeded` with no partial snapshot. Runtime must treat missing or malformed state as a reason to remain awake.

`set_seat_lifecycle` validates the owner fence in the write transaction and persists operational lifecycle facts only. User thresholds and enablement remain in authored settings. `defer_wake` increments attempts while retaining the wake as owed; it never marks a failed delivery as delivered. `pending_wakes_due` returns pending wakes with no deadline or a deadline at/before `now`, in stable insertion order, and enforces a positive limit. `set_human_control_lease` uses `None` to revoke and `Some` to set/replace a lease. `human_control_lease` filters expired leases using its supplied time. `validate_owner` compares exact seat generation and expiry against its supplied time. `Store::open` already owns the exclusive coordinator lock; sleep/resume revalidation is a Runtime call to `validate_owner` before dispatch, not a new Store sleep API.

The current core event vocabulary has no dedicated wake-deferral or human-control-lease event. Those writes persist idempotent command receipts with no event cursor. Lifecycle changes use the existing `DormancyChanged` event. If consumers require replay of wake retry or human-lease changes from the event log, add dedicated core event variants before merge.

## Implementation and verification status

- [x] Runtime-facing type and method names frozen and sent to `core-impl-2`.
- [x] Additive SQLite migration for wake retry columns, seat lifecycle rows, and human-control leases (source added; migration not yet exercised).
- [x] Implement bounded coherent startup snapshot and typed/idempotent Store commands (source added; compile and behavior not yet verified).
- [x] Add real temporary SQLite acceptance coverage for startup snapshot, wake retry/reopen, lifecycle, human lease, and explicit-time owner validation. Tests are not yet run.
- [ ] Run formatter, strict Clippy, Store acceptance, and workspace checks after host load is below 40. Cargo commands must use the shared `/tmp/hull-cargo.lock` mutex and `CARGO_BUILD_JOBS=2`.

## Safety and acceptance boundaries

- A failed wake remains owed with a persisted attempt count, retry time, and failure classification. Retry policy and clock choice remain Runtime-owned.
- An admitted/dispatched effect without a settled receipt remains unresolved and is never automatically replayed.
- Runtime may enter dormant only when no active run/attempt, unsettled effect, pending queue obligation, live human-control lease, or due wake requires activity. Unknown or over-limit state means stay awake.
- Wake claim and owner-generation acquisition continue to use `claim_wake` atomically. Full Quit does not wake, and v1 does not wake while the machine sleeps.
- Store acceptance uses real SQLite reopen and transactional cursor checks. Runtime acceptance additionally needs injected-clock idle behavior, subprocess restart, simultaneous wake, human-lease gating, and explicit Quit. Store tests do not substitute for the Runtime path.
