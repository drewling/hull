use super::{
    Actor, AggregateId, CommandId, ContentHash, DomainEvent, LifecyclePreconditions, ProjectId,
    ProjectRelativePath, Scope, SeatId, SeatLifecycleState, SourceRevision, Store, StoreError,
    Timestamp, append_event, current_cursor, next_aggregate_version, timestamp_text,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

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

pub(super) fn validate_hull_lead_seat(transaction: &Transaction<'_>) -> Result<(), StoreError> {
    let seat: Option<(Option<String>, String)> = transaction
        .query_row(
            "SELECT project_id,role FROM seats WHERE id=?1",
            [SeatId::HULL_LEAD.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match seat {
        Some((None, role)) if role == "lead" => Ok(()),
        _ => Err(StoreError::WrongOwner),
    }
}

pub(super) fn has_lifecycle_blockers(
    transaction: &Transaction<'_>,
    project: ProjectId,
    seat: SeatId,
    now: Timestamp,
) -> Result<bool, StoreError> {
    // Active work and live human control block the transition to dormancy.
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
    let human_control: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM human_control_state
         WHERE project_id=?1 AND seat_id=?2 AND expires_at>?3)",
        params![project_text, seat_text, now_text],
        |row| row.get(0),
    )?;
    Ok(active_run
        || active_attempt
        || unsettled_effect
        || pending_obligation
        || pending_wake
        || human_control)
}

impl Store {
    /// Applies lifecycle state with snapshot, control, and lifecycle revision checks in one write transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::RevisionConflict`] for stale lifecycle, event-cursor, or control
    /// revisions; [`StoreError::LifecycleBlocked`] when dormancy has active blockers; or a
    /// serialization or database error.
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
        preconditions: LifecyclePreconditions,
    ) -> Result<(), StoreError> {
        self.set_seat_lifecycle_inner(
            command_id,
            project,
            seat,
            expected_revision,
            state,
            last_activity_utc,
            source_revision,
            preconditions,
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
        preconditions: LifecyclePreconditions,
    ) -> Result<(), StoreError> {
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
                return Err(StoreError::SeatNotFound);
            }
            let now = preconditions.now;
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
            if current_cursor(&transaction)? != preconditions.expected_snapshot_cursor {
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
            if control_revision != preconditions.expected_control_revision {
                return Err(StoreError::RevisionConflict);
            }
            if state == SeatLifecycleState::Dormant
                && has_lifecycle_blockers(&transaction, project, seat, now)?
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
            append_event(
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
            transaction.commit()?;
            Ok(())
        })
    }
}
