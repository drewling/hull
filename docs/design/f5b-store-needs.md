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

Acceptance traceability (all use temporary on-disk SQLite; staged-write cases also use real temporary directories):

- Snapshot consistency, project scope and record caps: `startup_lists_pending_staged_writes_and_reconciles_after_owner_takeover`, `staged_write_reconciliation_limit_fails_before_any_write_is_installed`, and QA's `startup_snapshot_rejects_effect_overflow_against_remaining_global_cap`.
- Staged-write recovery safety: `startup_lists_pending_staged_writes_and_reconciles_after_owner_takeover` checks pending-intent discovery, post-takeover recovery, and replay after settlement without reinstalling missing target bytes; it also preserves the zero-result assertion for the startup-only pending-intent API. `project_human_control_lease_blocks_reconciliation_without_installing_or_settling`, `staged_write_reconciliation_does_not_create_intents`, and `pending_staged_write_blocks_dormancy_until_reconciled` cover refusal, no-intent, and blocker paths.
- Lifecycle cursor/control CAS and atomic blocker recheck: `checked_dormancy_rechecks_snapshot_cursor_and_live_blockers`, `only_due_retry_wakes_block_dormancy` (future retry allows dormancy, due retry blocks it), QA's `lifecycle_cas_replay_precedes_stale_revision_and_conflict_is_atomic`, and `concurrent_lifecycle_writers_with_same_revision_have_one_winner`.
- Wake terminal/retry behavior: `stopped_wake_preserves_history_and_exact_replay_after_reopen` proves a retry is due before stop, disappears from pending/due/startup views after stop, and cannot be claimed (`WakeNotEligible`); QA's `wake_deferral_replay_precedes_stale_revision_and_conflict_is_atomic`, `claim_wake_uses_injected_retry_and_owner_expiry_time`, and `claim_wake_uses_supplied_time_for_human_lease_expiry` cover retry revision, injected time, and eligibility boundaries.
- Control lease safeguards and persistence: QA's `human_lease_revocation_tombstone_survives_reopen_and_blocks_stale_reacquire`, `revoking_a_never_leased_seat_persists_a_revision_tombstone`, and `human_lease_blocks_attempt_and_effect_dispatch_without_mutating_effect_state`.

The Store target passed all five targets (53 tests total: 5 + 8 + 9 + 8 + 23) after the final Store predicate and acceptance-test updates. `only_due_retry_wakes_block_dormancy` directly verifies the Runtime-reported distinction. Rustfmt check and strict Store Clippy with `-D warnings` also pass.

## Deliberate scope limits

Authored dormancy thresholds remain outside Store. Runtime public SQLite tests now cover durable Stop, checked lifecycle CAS/blocker checks, due-versus-future wake eligibility, concurrent wake claims, and startup staged-write reconciliation. Actual subprocess restart is owned by F6 QA; actual macOS sleep/resume remains a documented manual acceptance gap. This note does not claim those OS-level behaviors are verified.
