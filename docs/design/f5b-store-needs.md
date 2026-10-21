# F5b Store follow-up: startup reconciliation and idle state

Status: implementation is pushed on `slice-03/f5b-store-followups`, commit `fceb2cda97ddac085e29a6fd1638f4573a145f50`, in PR #105. The branch is based on `origin/main` at `6e69a37`. Additive migration advances schema version 7 to 8. Local Store gates pass: rustfmt check, strict Clippy with `-D warnings`, and `cargo test --locked -p hull-store --all-targets` (53 tests across five targets). Runtime integration is not covered by this Store-only verification.

## Implemented and locally verified

### Startup reconciliation snapshot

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
    pub staged_writes: Vec<PendingStagedWrite>,
}

pub struct PendingStagedWrite {
    pub command_id: CommandId,
    pub project: ProjectId,
    pub root_identity: String,
    pub run: RunId,
    pub path: ProjectRelativePath,
    pub expected_hash: Option<ContentHash>,
    pub new_hash: ContentHash,
    pub owner_fence: OwnerFence,
}

impl Store {
    pub fn startup_snapshot(
        &self, project: ProjectId, max_records: usize,
    ) -> Result<StartupSnapshot, StoreError>;

    pub fn reconcile_staged_writes_for_project(
        &self, project_root: impl AsRef<Path>, project: ProjectId, max_records: usize,
    ) -> Result<Vec<StagedWriteRecord>, StoreError>;
}
```

`startup_snapshot` is a single bounded SQLite read transaction. The cap applies to the combined records and returns `StoreError::LimitExceeded` rather than a partial snapshot. Staged-write entries are only existing pending intents. Reconciliation is bounded, does not create intents, binds to each recorded project root, and settles under the immutable `RunContext.owner` for the intent after takeover. It refuses reconciliation while any live project human-control lease exists. Filesystem checking and installation cannot be held inside the SQLite transaction, so external file races are detected by the existing hash/backup/rename/post-install verification and reported as conflicts, not silently overwritten.

### Lifecycle compare-and-set with blocker recheck

```rust
pub struct LifecyclePreconditions {
    pub expected_snapshot_cursor: EventCursor,
    pub expected_control_revision: u64,
    pub now: Timestamp,
}

impl Store {
    pub fn set_seat_lifecycle_checked(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
        preconditions: LifecyclePreconditions,
    ) -> Result<CommitReceipt, StoreError>;
}
```

The checked mutation is replay-first and uses one immediate write transaction. It compares lifecycle revision, snapshot event cursor, and human-control revision, then rechecks active runs/attempts, unsettled effects, pending obligations, due wakes, live wake claims, staged writes, and live human-control leases before allowing `Dormant`. Absent lifecycle/control rows have revision `0`; the first successful mutation advances revision to `1`. Stale revision/cursor/control returns `RevisionConflict`; active blockers return `LifecycleBlocked`. The existing unchecked `set_seat_lifecycle` remains for compatibility, so Runtime must use the checked method for dormancy decisions.

### Durable terminal wake state

```rust
pub enum WakeStopReason { AttemptsExhausted }

impl Store {
    pub fn stop_wake(
        &self,
        command_id: CommandId,
        project: ProjectId,
        wake: WakeId,
        expected_revision: u64,
        reason: WakeStopReason,
    ) -> Result<CommitReceipt, StoreError>;

    pub fn wake_history(
        &self, project: ProjectId, limit: usize,
    ) -> Result<Vec<WakeIntent>, StoreError>;
}
```

`WakeIntent` gains `stop_reason: Option<WakeStopReason>` and `WakeState` gains `Stopped`. Stop is replay-first and revision-CAS, preserves attempts and history, and is receipt-only because core currently has no wake-stop event. Stopped wakes are excluded from pending, due, startup, and claim queries. `wake_history` returns retained pending, delivered, and stopped rows, failing with `LimitExceeded` instead of truncation.

## Existing related operations and boundaries

The existing `defer_wake(command_id, project, wake, expected_revision, next_attempt_at, failure)` increments attempts and revision; `pending_wakes_due(project, now, limit)` uses the injected clock. Human-control lease mutation retains a tombstone revision on revoke. `claim_wake`, `start_attempt`, and `mark_effect_dispatched` remain the transactional dispatch gates. `validate_owner(fence, now)` is only a point-in-time check and does not close a check/use race.

Acceptance coverage in `crates/store/tests/f5b_store_followups.rs` uses temporary on-disk SQLite and filesystem state. All eight tests passed, covering stopped-wake persistence/replay/filtering; lifecycle cursor, control-revision, and blocker rejection; staged-write discovery, cap behavior, and reconciliation after owner takeover; and human-control/no-intent safeguards. The independent QA target passed 9/9, including same-revision concurrent mutation, human-control/clock behavior, due gating, and tombstone persistence. The full Store target passed all five targets (53 tests total), and rustfmt check plus strict Store Clippy passed. The CAS race uses two non-Dormant lifecycle states because a pending obligation correctly blocks Dormant.

## Deliberate scope limits

Authored dormancy thresholds remain outside Store. Runtime acceptance still needs to verify sleep/resume, process restart, concurrent wakes, and its use of `set_seat_lifecycle_checked`. This note does not claim those Runtime behaviors are verified.
