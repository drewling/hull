use super::{
    Actor, AggregateId, CommandId, CommitReceipt, ContentHash, DomainEvent, Generation,
    LifecyclePreconditions, OwnerFence, ProjectId, ProjectOperationRef, ProjectRelativePath,
    RecoveryRef, Scope, SeatId, SeatLifecycleState, SourceRevision, Store, StoreError, Timestamp,
    append_event, current_cursor, is_unexpired, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, timestamp_text, validate_fence, validate_fence_at,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub(super) fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version == 31 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS seat_lifecycle(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 seat_id TEXT NOT NULL,
                 state TEXT NOT NULL CHECK(state IN ('awake','idle_pending','dormant')),
                 last_activity_utc TEXT NOT NULL,
                 source_revision TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 PRIMARY KEY(project_id,seat_id)
             );",
        )?;
        let source_revision = serde_json::to_string(&initial_seat_source_revision()?)?;
        transaction.execute(
            "INSERT INTO seat_lifecycle(project_id,seat_id,state,last_activity_utc,source_revision,revision)
             SELECT seats.project_id,seats.id,'awake',seats.created_at,?1,1
             FROM seats
             WHERE NOT EXISTS (
                 SELECT 1 FROM seat_lifecycle
                 WHERE seat_lifecycle.project_id=seats.project_id
                   AND seat_lifecycle.seat_id=seats.id
             )",
            [source_revision],
        )?;
        transaction.execute_batch("PRAGMA user_version=32;")?;
        transaction.commit()?;
    }
    Ok(())
}

pub(super) fn initialize_seat_lifecycle(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    created_at: Timestamp,
) -> Result<(), StoreError> {
    let source_revision = serde_json::to_string(&initial_seat_source_revision()?)?;
    transaction.execute(
        "INSERT INTO seat_lifecycle(project_id,seat_id,state,last_activity_utc,source_revision,revision)
         VALUES(?1,?2,'awake',?3,?4,1)",
        params![
            project.to_string(),
            seat.to_string(),
            timestamp_text(created_at),
            source_revision,
        ],
    )?;
    Ok(())
}

fn initial_seat_source_revision() -> Result<SourceRevision, StoreError> {
    let path = ProjectRelativePath::new("hull/seat-created")
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(SourceRevision::new(
        path,
        ContentHash::sha256(b"hull-seat-created-lifecycle-v1"),
    ))
}

pub(super) fn parse_seat_lifecycle_state(value: &str) -> Result<SeatLifecycleState, StoreError> {
    match value {
        "awake" => Ok(SeatLifecycleState::Awake),
        "idle_pending" => Ok(SeatLifecycleState::IdlePending),
        "dormant" => Ok(SeatLifecycleState::Dormant),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn seat_lifecycle_state_text(state: SeatLifecycleState) -> &'static str {
    match state {
        SeatLifecycleState::Awake => "awake",
        SeatLifecycleState::IdlePending => "idle_pending",
        SeatLifecycleState::Dormant => "dormant",
    }
}

pub(super) fn has_lifecycle_blockers(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    fence: OwnerFence,
    now: Timestamp,
) -> Result<bool, StoreError> {
    // The caller's own live lease is required to authorize this transition. A claimed wake for
    // the seat, however, is active work and blocks dormancy until it is delivered or expires.
    let now_text = now.as_utc().to_rfc3339();
    let seat_text = seat.to_string();
    let project_text = project.to_string();
    let active_run: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let active_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND a.state='running')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id
         WHERE r.project_id=?1 AND r.owner_seat=?2 AND e.state IN ('intent','dispatched','unknown'))",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let pending_obligation: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items q JOIN tasks t ON t.id=q.task_id
         WHERE t.project_id=?1 AND q.owner=?2 AND q.state='pending')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    let pending_wake: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wake_intents
         WHERE project_id=?1 AND target_seat=?2 AND state='pending' AND stop_reason IS NULL
           AND (next_attempt_at IS NULL OR next_attempt_at<=?3))",
        params![project_text, seat_text, now_text],
        |row| row.get(0),
    )?;
    let active_wake_claim: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM wake_claims
         WHERE seat_id=?1 AND generation=?2 AND expires_at>?3)",
        params![
            seat_text,
            i64::try_from(fence.generation.get())
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            now_text,
        ],
        |row| row.get(0),
    )?;
    let human_control: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state
         WHERE project_id=?1 AND seat_id=?2 AND expires_at>?3)",
        params![project_text, seat_text, now_text],
        |row| row.get(0),
    )?;
    let pending_staged_write: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM staged_writes s JOIN runs r ON r.id=s.run_id
         WHERE s.project_id=?1 AND r.owner_seat=?2 AND s.state='pending')",
        params![project_text, seat_text],
        |row| row.get(0),
    )?;
    Ok(active_run
        || active_attempt
        || unsettled_effect
        || pending_obligation
        || pending_wake
        || active_wake_claim
        || human_control
        || pending_staged_write)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct OwnerLease {
    pub fence: OwnerFence,
    pub expires_at: Timestamp,
}

impl Store {
    /// Acquires or replaces an expired owner lease with a strictly newer generation.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] if the
    /// operation capability is closed, stale, or scoped to another project. Returns
    /// [`StoreError::SeatNotFound`] if the seat does not exist, [`StoreError::StaleFence`] for an
    /// invalid expiry or conflicting live lease, and a database/lock error if access fails.
    pub fn acquire_owner(
        &self,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
        operation: &ProjectOperationRef,
    ) -> Result<OwnerLease, StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.acquire_owner_for_scope(project, seat, holder, expires_at)
    }

    /// Acquires an expired owner lease while recovering the seat's project.
    ///
    /// # Errors
    ///
    /// Returns a recovery capability error when the lease is stale, or an error if the seat is
    /// outside the recovery project, the expiry is invalid, or database access fails.
    pub fn acquire_owner_during_recovery(
        &self,
        project: ProjectId,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
        recovery: &RecoveryRef,
    ) -> Result<OwnerLease, StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        self.acquire_owner_for_scope(project, seat, holder, expires_at)
    }

    fn acquire_owner_for_scope(
        &self,
        project: ProjectId,
        seat: SeatId,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_owner_project(&transaction, project, seat)?;
            let existing: Option<(i64, String)> = transaction.query_row(
                "SELECT generation, expires_at FROM owner_leases WHERE seat_id=?1",
                [seat.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let generation = match existing {
                Some((_generation, expiry)) if is_unexpired(&expiry, chrono::Utc::now()) => return Err(StoreError::StaleFence),
                Some((generation, _)) => generation.checked_add(1).ok_or(StoreError::StaleFence)?,
                None => 1,
            };
            transaction.execute(
                "INSERT INTO owner_leases(seat_id,generation,holder,expires_at) VALUES(?1,?2,?3,?4) ON CONFLICT(seat_id) DO UPDATE SET generation=excluded.generation, holder=excluded.holder, expires_at=excluded.expires_at",
                params![seat.to_string(), generation, holder, expires_at.as_utc().to_rfc3339()],
            )?;
            transaction.commit()?;
            let generation = Generation::new(
                u64::try_from(generation).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            )
            .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            Ok(OwnerLease { fence: OwnerFence::new(seat, generation), expires_at })
        })
    }

    /// Extends a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] if the
    /// operation capability is closed, stale, or scoped to another project. Returns
    /// [`StoreError::SeatNotFound`] if the seat does not exist, [`StoreError::StaleFence`] for an
    /// expired lease or invalid expiry, and a database/lock error if access fails.
    pub fn renew_owner(
        &self,
        fence: OwnerFence,
        holder: &str,
        expires_at: Timestamp,
        operation: &ProjectOperationRef,
    ) -> Result<OwnerLease, StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.renew_owner_for_scope(project, fence, holder, expires_at)
    }

    fn renew_owner_for_scope(
        &self,
        project: ProjectId,
        fence: OwnerFence,
        holder: &str,
        expires_at: Timestamp,
    ) -> Result<OwnerLease, StoreError> {
        if expires_at.as_utc() <= chrono::Utc::now() {
            return Err(StoreError::StaleFence);
        }
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_owner_project(&transaction, project, fence.seat)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?3 WHERE seat_id=?1 AND generation=?2 AND holder=?4",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                    expires_at.as_utc().to_rfc3339(),
                    holder,
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            transaction.commit()?;
            Ok(OwnerLease { fence, expires_at })
        })
    }

    /// Releases a live lease only when both its fence and holder match.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] if the
    /// operation capability is closed, stale, or scoped to another project. Returns
    /// [`StoreError::SeatNotFound`] if the seat does not exist, [`StoreError::StaleFence`] if the
    /// fence is stale or held by another coordinator, and a database/lock error if the update fails.
    pub fn release_owner(
        &self,
        fence: OwnerFence,
        holder: &str,
        operation: &ProjectOperationRef,
    ) -> Result<(), StoreError> {
        let project = operation.project();
        let _operation_use = operation.enter(self, project)?;
        self.release_owner_for_scope(project, fence, holder, true)
    }

    /// Releases the owner lease for a seat while reconciling its project.
    ///
    /// # Errors
    ///
    /// Returns a recovery capability error when the lease is stale, or an error if the seat is
    /// outside the recovery project or the database update fails.
    pub fn release_owner_during_recovery(
        &self,
        project: ProjectId,
        fence: OwnerFence,
        holder: &str,
        recovery: &RecoveryRef,
    ) -> Result<(), StoreError> {
        let _recovery_use = recovery.enter(self, project)?;
        self.release_owner_for_scope(project, fence, holder, false)
    }

    fn release_owner_for_scope(
        &self,
        project: ProjectId,
        fence: OwnerFence,
        holder: &str,
        apply_pending_selection: bool,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            validate_owner_project(&transaction, project, fence.seat)?;
            validate_fence(&transaction, fence)?;
            let changed = transaction.execute(
                "UPDATE owner_leases SET expires_at=?4 WHERE seat_id=?1 AND generation=?2 AND holder=?3",
                params![
                    fence.seat.to_string(),
                    i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::StaleFence, source))?,
                    holder,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            if changed != 1 {
                return Err(StoreError::StaleFence);
            }
            if apply_pending_selection {
                super::seat_model::apply_pending_at_turn_boundary(
                    &transaction,
                    project,
                    fence.seat,
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }
}

impl Store {
    /// Persists operational seat lifecycle state using an expected revision and owner fence.
    ///
    /// User-configured thresholds remain in authored settings.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] for an
    /// unavailable or incorrectly scoped operation permit, or a project, fence, revision-conflict,
    /// serialization, or database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
    pub fn set_seat_lifecycle(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_lifecycle_inner(
            command_id,
            project,
            seat,
            expected_revision,
            state,
            last_activity_utc,
            source_revision,
            fence,
            None,
            operation,
        )
    }

    /// Applies lifecycle state with snapshot, control, and lifecycle revision checks in one write transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RecoveryRequired`] or [`StoreError::InvalidOperationPermit`] for an
    /// unavailable or incorrectly scoped operation permit. Returns
    /// [`StoreError::RevisionConflict`] for stale lifecycle, event-cursor, or control
    /// revisions; [`StoreError::LifecycleBlocked`] when dormancy has active blockers; or an owner,
    /// serialization, or database error.
    #[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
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
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        self.set_seat_lifecycle_inner(
            command_id,
            project,
            seat,
            expected_revision,
            state,
            last_activity_utc,
            source_revision,
            fence,
            Some(preconditions),
            operation,
        )
    }

    #[allow(
        clippy::needless_pass_by_value,
        clippy::too_many_arguments,
        clippy::too_many_lines
    )]
    fn set_seat_lifecycle_inner(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_revision: u64,
        state: SeatLifecycleState,
        last_activity_utc: Timestamp,
        source_revision: SourceRevision,
        fence: OwnerFence,
        preconditions: Option<LifecyclePreconditions>,
        operation: &ProjectOperationRef,
    ) -> Result<CommitReceipt, StoreError> {
        let _operation_use = operation.enter(self, project)?;
        let payload_hash = if let Some(preconditions) = &preconditions {
            payload_hash(
                "set_seat_lifecycle_checked",
                &(
                    project,
                    seat,
                    expected_revision,
                    state,
                    last_activity_utc,
                    &source_revision,
                    fence,
                    preconditions,
                ),
            )?
        } else {
            payload_hash(
                "set_seat_lifecycle",
                &(
                    project,
                    seat,
                    expected_revision,
                    state,
                    last_activity_utc,
                    &source_revision,
                    fence,
                ),
            )?
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project_exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
                [project.to_string()],
                |row| row.get(0),
            )?;
            if !project_exists {
                return Err(StoreError::ProjectNotFound);
            }
            let seat_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM seats WHERE id=?1",
                    [seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if seat_project.as_deref() != Some(project.to_string().as_str()) {
                return Err(StoreError::InvalidOperationPermit);
            }
            if let Some(receipt) = replay_receipt(&transaction, command_id, &payload_hash)? {
                return Ok(receipt);
            }
            if fence.seat != seat {
                return Err(StoreError::WrongOwner);
            }
            let now = preconditions
                .as_ref()
                .map_or_else(Timestamp::now, |value| value.now);
            validate_fence_at(&transaction, fence, now.as_utc())?;
            let stored_revision: Option<i64> = transaction
                .query_row(
                    "SELECT revision FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
                    params![project.to_string(), seat.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let stored_revision = stored_revision
                .map(|revision| u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source)))
                .transpose()?
                .unwrap_or(0);
            if stored_revision != expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if let Some(guard) = &preconditions {
                if current_cursor(&transaction)? != guard.expected_snapshot_cursor {
                    return Err(StoreError::RevisionConflict);
                }
                let control_revision: Option<i64> = transaction
                    .query_row(
                        "SELECT control_revision FROM human_control_state WHERE project_id=?1 AND seat_id=?2",
                        params![project.to_string(), seat.to_string()],
                        |row| row.get(0),
                    )
                    .optional()?;
                let control_revision = control_revision
                    .map(|revision| u64::try_from(revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source)))
                    .transpose()?
                    .unwrap_or(0);
                if control_revision != guard.expected_control_revision {
                    return Err(StoreError::RevisionConflict);
                }
            }
            if state == SeatLifecycleState::Dormant
                && has_lifecycle_blockers(&transaction, project, seat, fence, now)?
            {
                return Err(StoreError::LifecycleBlocked);
            }
            let next_revision = expected_revision
                .checked_add(1)
                .ok_or(StoreError::MalformedRecord)?;
            let source_revision = serde_json::to_string(&source_revision)?;
            transaction.execute(
                "INSERT INTO seat_lifecycle(project_id,seat_id,state,last_activity_utc,source_revision,revision)
                 VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(project_id,seat_id) DO UPDATE SET state=excluded.state,
                    last_activity_utc=excluded.last_activity_utc,source_revision=excluded.source_revision,
                    revision=excluded.revision",
                params![
                    project.to_string(),
                    seat.to_string(),
                    seat_lifecycle_state_text(state),
                    last_activity_utc.as_utc().to_rfc3339(),
                    source_revision,
                    i64::try_from(next_revision).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ],
            )?;
            let scope = Scope::new(project, None, None).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
            let cursor = append_event(
                &transaction,
                &scope,
                AggregateId::Seat(seat),
                next_aggregate_version(&transaction, "seat", &seat.to_string())?,
                command_id,
                Actor::Seat(seat),
                DomainEvent::DormancyChanged {
                    dormant: state == SeatLifecycleState::Dormant,
                },
            )?;
            let receipt = CommitReceipt {
                command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &payload_hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }
}

fn validate_owner_project(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
) -> Result<(), StoreError> {
    let seat_project: Option<String> = transaction
        .query_row(
            "SELECT project_id FROM seats WHERE id=?1",
            [seat.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(seat_project) = seat_project else {
        return Err(StoreError::SeatNotFound);
    };
    if parse_id::<ProjectId>(&seat_project)? != project {
        return Err(StoreError::InvalidOperationPermit);
    }
    Ok(())
}
