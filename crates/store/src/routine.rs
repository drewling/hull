use super::{
    Actor, AggregateId, CommitReceipt, DomainEvent, ProjectId, Store, StoreError, Timestamp,
    TransactionBehavior, append_event, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, validate_project_exists, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{
    Occurrence, OccurrenceDisposition, OccurrenceFailureReason, OccurrenceId, OwnerFence,
    QueueItemId, RoutineDefinition, RoutineId, RoutineRevision, RunId, RunState, SeatId, TaskId,
    WakeId,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

mod occurrence_admission;
pub(super) mod occurrence_input;

const MAX_ROUTINE_LIST_LIMIT: usize = 200;

pub(super) fn occurrence_delivered(
    transaction: &Transaction<'_>,
    project: ProjectId,
    wake: WakeId,
    at: Timestamp,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT occurrence_id,occurrence_json,disposition FROM routine_occurrences
             WHERE project_id=?1 AND json_extract(occurrence_json,'$.wake')=?2",
            params![project.to_string(), wake.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, json, prior_label)) = row else {
        return Ok(());
    };
    let mut occurrence: Occurrence = serde_json::from_str(&json)?;
    if occurrence.wake != Some(wake) {
        return Err(StoreError::MalformedRecord);
    }
    match &occurrence.disposition {
        OccurrenceDisposition::Pending
        | OccurrenceDisposition::Delivered
        | OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::HumanControl,
        } => {}
        _ => return Err(StoreError::InvalidTransition),
    }
    occurrence.delivered_at.get_or_insert(at);
    occurrence.disposition = OccurrenceDisposition::Delivered;
    persist_occurrence_transition(transaction, &id, &prior_label, &occurrence)
}

pub(super) fn occurrence_started(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    at: Timestamp,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT occurrence_id,occurrence_json,disposition FROM routine_occurrences
             WHERE project_id=?1 AND json_extract(occurrence_json,'$.task')=?2",
            params![project.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, json, prior_label)) = row else {
        return Ok(());
    };
    let mut occurrence: Occurrence = serde_json::from_str(&json)?;
    if occurrence.task != Some(task) {
        return Err(StoreError::MalformedRecord);
    }
    match &occurrence.disposition {
        OccurrenceDisposition::Pending
        | OccurrenceDisposition::Enqueued
        | OccurrenceDisposition::Delivered
        | OccurrenceDisposition::Interrupted
        | OccurrenceDisposition::Held {
            reason: hull_core::HoldReason::HumanControl,
        } => {}
        _ => return Err(StoreError::InvalidTransition),
    }
    if occurrence.run.is_some_and(|previous| previous != run) {
        return Err(StoreError::InvalidTransition);
    }
    occurrence.run = Some(run);
    occurrence.delivered_at.get_or_insert(at);
    occurrence.started_at.get_or_insert(at);
    occurrence.disposition = OccurrenceDisposition::Running;
    persist_occurrence_transition(transaction, &id, &prior_label, &occurrence)
}

pub(super) fn occurrence_run_transition(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
    state: RunState,
    at: Timestamp,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT occurrence_id,occurrence_json,disposition FROM routine_occurrences
             WHERE project_id=?1 AND json_extract(occurrence_json,'$.run')=?2",
            params![project.to_string(), run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, json, prior_label)) = row else {
        return Ok(());
    };
    let mut occurrence: Occurrence = serde_json::from_str(&json)?;
    if occurrence.run != Some(run) {
        return Err(StoreError::MalformedRecord);
    }
    match state {
        RunState::Running | RunState::Blocked => return Err(StoreError::InvalidTransition),
        RunState::Interrupted => occurrence.disposition = OccurrenceDisposition::Interrupted,
        RunState::Completed => {
            occurrence.finished_at = Some(at);
            occurrence.disposition = OccurrenceDisposition::Completed;
        }
        RunState::Cancelled => {
            occurrence.finished_at = Some(at);
            occurrence.disposition = OccurrenceDisposition::Cancelled;
        }
        RunState::Failed => {
            occurrence.finished_at = Some(at);
            occurrence.disposition = OccurrenceDisposition::Failed {
                reason: OccurrenceFailureReason::ExecutionFailed,
            };
        }
        RunState::Uncertain => {
            occurrence.finished_at = Some(at);
            occurrence.disposition = OccurrenceDisposition::Failed {
                reason: OccurrenceFailureReason::EffectUncertain,
            };
        }
    }
    persist_occurrence_transition(transaction, &id, &prior_label, &occurrence)
}

fn persist_occurrence_transition(
    transaction: &Transaction<'_>,
    occurrence_id: &str,
    expected_label: &str,
    occurrence: &Occurrence,
) -> Result<(), StoreError> {
    occurrence
        .validate()
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let next_label = occurrence_disposition_label(&occurrence.disposition);
    let changed = transaction.execute(
        "UPDATE routine_occurrences SET disposition=?2,occurrence_json=?3
         WHERE occurrence_id=?1 AND disposition=?4",
        params![
            occurrence_id,
            next_label,
            serde_json::to_string(occurrence)?,
            expected_label,
        ],
    )?;
    if changed == 1 {
        Ok(())
    } else {
        Err(StoreError::InvalidTransition)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CreateRoutineInput {
    pub command_id: super::CommandId,
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Copy)]
enum RoutineCreationAuthority {
    User,
    Lead { run: RunId, fence: OwnerFence },
    Seat { run: RunId, fence: OwnerFence },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EditRoutineInput {
    pub command_id: super::CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    /// Frozen scheduler evaluation time so exact retries derive the same projection.
    pub scheduled_at: Timestamp,
    pub definition: RoutineDefinition,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SetRoutinePausedInput {
    pub command_id: super::CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub paused_at: Timestamp,
    pub paused: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteRoutineInput {
    pub command_id: super::CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub deleted_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteOwnRoutineInput {
    pub command_id: super::CommandId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub run: RunId,
    pub fence: OwnerFence,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListItem {
    pub definition: RoutineDefinition,
    pub deleted_at: Option<Timestamp>,
    #[serde(default)]
    pub last_run: Option<RoutineLastRun>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineLastRunState {
    Ok,
    Failed,
    Uncertain,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineLastRun {
    pub project: ProjectId,
    pub routine: RoutineId,
    pub occurrence: OccurrenceId,
    pub task: TaskId,
    pub obligation: QueueItemId,
    pub run: RunId,
    pub state: RoutineLastRunState,
    pub at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListPage {
    pub routines: Vec<RoutineListItem>,
    pub next_offset: Option<usize>,
}

/// Stable cursor page of live routine definitions for scheduler evaluation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineSchedulerPage {
    pub routines: Vec<RoutineListItem>,
    pub next_after: Option<RoutineId>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunRoutineNowInput {
    pub command_id: super::CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub requested_at: Timestamp,
    pub occurrence: hull_core::Occurrence,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunRoutineNowOutcome {
    pub command_id: super::CommandId,
    pub receipt: CommitReceipt,
    pub occurrence: hull_core::Occurrence,
    pub newly_created: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdmitScheduledOccurrenceInput {
    pub command_id: super::CommandId,
    pub routine: RoutineId,
    pub expected_revision: RoutineRevision,
    pub expected_due: hull_core::NextDue,
    pub following_due: Option<hull_core::NextDue>,
    pub scheduled_at: Timestamp,
    pub occurrence: hull_core::Occurrence,
    /// Bounded missed-key history committed with the admitted or catch-up anchor occurrence.
    pub history: Vec<ScheduledOccurrenceHistory>,
}

/// One frozen history row attached to a scheduled admission transaction.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScheduledOccurrenceHistory {
    pub command_id: super::CommandId,
    pub occurrence: hull_core::Occurrence,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdmitScheduledOccurrenceOutcome {
    pub command_id: super::CommandId,
    pub receipt: CommitReceipt,
    pub occurrence: hull_core::Occurrence,
    pub newly_created: bool,
}

impl Store {
    /// Persists an enabled routine's first immutable definition revision.
    ///
    /// # Errors
    /// Returns an error if validation, persistence, or command replay fails.
    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    pub fn create_routine(&self, input: CreateRoutineInput) -> Result<CommitReceipt, StoreError> {
        self.create_routine_inner(input, RoutineCreationAuthority::User)
    }

    /// Persists a routine only while the creating run remains owned by the designated project lead.
    ///
    /// # Errors
    /// Returns an error when the routine is invalid, the run no longer has lead authority, or the
    /// command receipt conflicts with a prior command.
    pub fn create_routine_for_lead(
        &self,
        input: CreateRoutineInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_routine_inner(input, RoutineCreationAuthority::Lead { run, fence })
    }

    /// Persists a routine only when it targets the seat that owns the creating run.
    ///
    /// # Errors
    /// Returns an error when the run owner fence is stale, the routine targets another seat, or
    /// routine validation, persistence, or command replay fails.
    pub fn create_routine_for_seat(
        &self,
        input: CreateRoutineInput,
        run: RunId,
        fence: OwnerFence,
    ) -> Result<CommitReceipt, StoreError> {
        self.create_routine_inner(input, RoutineCreationAuthority::Seat { run, fence })
    }

    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    fn create_routine_inner(
        &self,
        input: CreateRoutineInput,
        authority: RoutineCreationAuthority,
    ) -> Result<CommitReceipt, StoreError> {
        validate_routine_definition(&input.definition)?;
        let project = input.definition.scope.project();
        let hash = match authority {
            RoutineCreationAuthority::User => create_routine_payload_hash(&input, false)?,
            RoutineCreationAuthority::Lead { .. } => create_routine_payload_hash(&input, true)?,
            RoutineCreationAuthority::Seat { run, fence } => {
                let mut definition = input.definition.clone();
                definition.next_due = None;
                payload_hash(
                    "create_routine_for_seat",
                    &(project, run, fence, &definition),
                )?
            }
        };
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let actor = match authority {
                RoutineCreationAuthority::User => Actor::User,
                RoutineCreationAuthority::Lead { run, fence } => {
                    super::team_composition::validate_lead_mutation(
                        &transaction,
                        project,
                        Actor::Seat(fence.seat),
                        Some((run, fence)),
                    )?;
                    Actor::Seat(fence.seat)
                }
                RoutineCreationAuthority::Seat { run, fence } => {
                    let run_project = crate::validate_run_owner_fence(&transaction, run, fence)?;
                    if run_project != project {
                        return Err(StoreError::ProjectNotFound);
                    }
                    if input.definition.target != fence.seat {
                        return Err(StoreError::WrongOwner);
                    }
                    Actor::Seat(fence.seat)
                }
            };
            if input.definition.revision != RoutineRevision::FIRST || !input.definition.enabled {
                return Err(StoreError::InvalidRoutine);
            }
            validate_scope_parents(&transaction, &input.definition.scope)?;
            validate_seat_membership(&transaction, project, input.definition.target)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM routines WHERE project_id=?1 AND routine_id=?2)",
                params![project.to_string(), input.definition.id.to_string()],
                |row| row.get(0),
            )?;
            if exists {
                return Err(StoreError::RoutineAlreadyExists);
            }
            let encoded = serde_json::to_string(&input.definition)?;
            let now = Timestamp::now();
            transaction.execute(
                "INSERT INTO routines(project_id,routine_id,revision,definition_json,deleted_at,updated_at)
                 VALUES(?1,?2,?3,?4,NULL,?5)",
                params![
                    project.to_string(),
                    input.definition.id.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    encoded,
                    timestamp_text(now),
                ],
            )?;
            transaction.execute(
                "INSERT INTO routine_revisions(project_id,routine_id,revision,definition_json,changed_at,change_kind)
                 VALUES(?1,?2,?3,?4,?5,'created')",
                params![
                    project.to_string(),
                    input.definition.id.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    serde_json::to_string(&input.definition)?,
                    timestamp_text(now),
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &input.definition.scope,
                AggregateId::Routine(input.definition.id),
                next_aggregate_version(&transaction, "routine", &input.definition.id.to_string())?,
                input.command_id,
                actor,
                DomainEvent::RoutineCreated {
                    definition: input.definition.clone(),
                },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(cursor),
                last_cursor: Some(cursor),
                task: None,
                queue_item: None,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Appends a new immutable revision while preserving prior routine history.
    ///
    /// # Errors
    /// Returns an error if validation, revision checks, persistence, or replay fails.
    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    pub fn edit_routine(&self, input: EditRoutineInput) -> Result<CommitReceipt, StoreError> {
        validate_routine_definition(&input.definition)?;
        let hash = payload_hash(
            "edit_routine",
            &(
                input.routine,
                input.expected_revision,
                input.scheduled_at,
                &input.definition,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            if input.definition.id != input.routine
                || input.definition.revision != input.expected_revision.next().ok_or(StoreError::LimitExceeded)?
            {
                return Err(StoreError::InvalidRoutine);
            }
            let current = load_routine(&transaction, input.definition.scope.project(), input.routine)?;
            if current.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if current.deleted_at.is_some() {
                return Err(StoreError::RoutineNotFound);
            }
            if current.definition.scope.project() != input.definition.scope.project() {
                return Err(StoreError::InvalidRoutine);
            }
            validate_scope_parents(&transaction, &input.definition.scope)?;
            validate_seat_membership(
                &transaction,
                input.definition.scope.project(),
                input.definition.target,
            )?;
            let now = Timestamp::now();
            transaction.execute(
                "UPDATE routines SET revision=?3,definition_json=?4,updated_at=?5
                 WHERE project_id=?1 AND routine_id=?2 AND revision=?6 AND deleted_at IS NULL",
                params![
                    input.definition.scope.project().to_string(),
                    input.routine.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    serde_json::to_string(&input.definition)?,
                    timestamp_text(now),
                    i64::try_from(input.expected_revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
            )?;
            transaction.execute(
                "INSERT INTO routine_revisions(project_id,routine_id,revision,definition_json,changed_at,change_kind)
                 VALUES(?1,?2,?3,?4,?5,'revision_created')",
                params![
                    input.definition.scope.project().to_string(),
                    input.routine.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    serde_json::to_string(&input.definition)?,
                    timestamp_text(now),
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &input.definition.scope,
                AggregateId::Routine(input.routine),
                next_aggregate_version(&transaction, "routine", &input.routine.to_string())?,
                input.command_id,
                Actor::User,
                DomainEvent::RoutineRevisionCreated {
                    definition: input.definition.clone(),
                },
            )?;
            let receipt = routine_receipt(input.command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Pauses or resumes future scheduling without changing the immutable definition revision.
    ///
    /// # Errors
    /// Returns an error if the routine is missing, the revision is stale, or persistence fails.
    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    pub fn set_routine_paused(
        &self,
        input: SetRoutinePausedInput,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "set_routine_paused",
            &(
                input.routine,
                input.expected_revision,
                input.paused_at,
                input.paused,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let project = routine_project(&transaction, input.routine)?;
            let mut record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::RoutineNotFound);
            }
            if record.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            if record.definition.enabled != input.paused {
                let receipt = routine_receipt(input.command_id, None);
                save_receipt(&transaction, &hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            if input.paused {
                record.definition.enabled = false;
                record
                    .definition
                    .paused_ranges
                    .push(hull_core::PausedRange {
                        paused_at: input.paused_at,
                        resumed_at: None,
                        first: None,
                        last: None,
                        skipped_count: 0,
                    });
            } else {
                record.definition.enabled = true;
                let Some(open_pause) = record
                    .definition
                    .paused_ranges
                    .last_mut()
                    .filter(|range| range.resumed_at.is_none())
                else {
                    return Err(StoreError::InvalidRoutine);
                };
                if input.paused_at < open_pause.paused_at {
                    return Err(StoreError::InvalidRoutine);
                }
                open_pause.resumed_at = Some(input.paused_at);
            }
            validate_routine_definition(&record.definition)?;
            transaction.execute(
                "UPDATE routines SET definition_json=?3,updated_at=?4
                 WHERE project_id=?1 AND routine_id=?2 AND revision=?5 AND deleted_at IS NULL",
                params![
                    project.to_string(),
                    input.routine.to_string(),
                    serde_json::to_string(&record.definition)?,
                    timestamp_text(input.paused_at),
                    i64::try_from(input.expected_revision.get())
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
            )?;
            let event = if input.paused {
                DomainEvent::RoutinePaused {
                    routine: input.routine,
                    revision: input.expected_revision,
                    paused_at: input.paused_at,
                }
            } else {
                DomainEvent::RoutineResumed {
                    routine: input.routine,
                    revision: input.expected_revision,
                    resumed_at: input.paused_at,
                }
            };
            let cursor = append_event(
                &transaction,
                &record.definition.scope,
                AggregateId::Routine(input.routine),
                next_aggregate_version(&transaction, "routine", &input.routine.to_string())?,
                input.command_id,
                Actor::User,
                event,
            )?;
            let receipt = routine_receipt(input.command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Soft-deletes a routine while retaining every definition and occurrence row.
    ///
    /// # Errors
    /// Returns an error if the routine is missing, the revision is stale, or persistence fails.
    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    pub fn delete_routine(&self, input: DeleteRoutineInput) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "delete_routine",
            &(input.routine, input.expected_revision, input.deleted_at),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let project = routine_project(&transaction, input.routine)?;
            let record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                let receipt = routine_receipt(input.command_id, None);
                save_receipt(&transaction, &hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            if record.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            transaction.execute(
                "UPDATE routines SET deleted_at=?3,updated_at=?3
                 WHERE project_id=?1 AND routine_id=?2 AND revision=?4 AND deleted_at IS NULL",
                params![
                    project.to_string(),
                    input.routine.to_string(),
                    timestamp_text(input.deleted_at),
                    i64::try_from(input.expected_revision.get())
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &record.definition.scope,
                AggregateId::Routine(input.routine),
                next_aggregate_version(&transaction, "routine", &input.routine.to_string())?,
                input.command_id,
                Actor::User,
                DomainEvent::RoutineDeleted {
                    routine: input.routine,
                    revision: input.expected_revision,
                    deleted_at: input.deleted_at,
                },
            )?;
            let receipt = routine_receipt(input.command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Soft-deletes a routine only when it is targeted to the requesting seat.
    ///
    /// Ownership and the admitted run owner fence are checked inside the same transaction as the
    /// deletion. Replay identity excludes generated deletion time while including the fence, so an
    /// exact retry returns its original receipt after ownership changes.
    ///
    /// # Errors
    /// Returns an error when the routine is missing, belongs to another seat, the run owner fence
    /// is stale, the revision changed, or persistence fails.
    #[allow(clippy::needless_pass_by_value)] // Store commands are submitted as owned immutable payloads.
    pub fn delete_own_routine(
        &self,
        input: DeleteOwnRoutineInput,
    ) -> Result<CommitReceipt, StoreError> {
        let hash = payload_hash(
            "delete_own_routine",
            &(
                input.project,
                input.seat,
                input.run,
                input.fence,
                input.routine,
                input.expected_revision,
            ),
        )?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
            let run_project =
                crate::validate_run_owner_fence(&transaction, input.run, input.fence)?;
            if run_project != input.project {
                return Err(StoreError::ProjectNotFound);
            }
            let record = load_routine(&transaction, input.project, input.routine)?;
            if record.definition.target != input.seat {
                return Err(StoreError::RoutineNotFound);
            }
            if input.seat != input.fence.seat {
                return Err(StoreError::WrongOwner);
            }
            if record.deleted_at.is_some() {
                let receipt = routine_receipt(input.command_id, None);
                save_receipt(&transaction, &hash, &receipt)?;
                transaction.commit()?;
                return Ok(receipt);
            }
            if record.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let deleted_at = Timestamp::now();
            transaction.execute(
                "UPDATE routines SET deleted_at=?3,updated_at=?3
                 WHERE project_id=?1 AND routine_id=?2 AND revision=?4 AND deleted_at IS NULL",
                params![
                    input.project.to_string(),
                    input.routine.to_string(),
                    timestamp_text(deleted_at),
                    i64::try_from(input.expected_revision.get())
                        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                ],
            )?;
            let cursor = append_event(
                &transaction,
                &record.definition.scope,
                AggregateId::Routine(input.routine),
                next_aggregate_version(&transaction, "routine", &input.routine.to_string())?,
                input.command_id,
                Actor::Seat(input.seat),
                DomainEvent::RoutineDeleted {
                    routine: input.routine,
                    revision: input.expected_revision,
                    deleted_at,
                },
            )?;
            let receipt = routine_receipt(input.command_id, Some(cursor));
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(receipt)
        })
    }

    /// Reads one project-scoped routine. Deleted definitions remain available for audit.
    ///
    /// # Errors
    /// Returns an error if the database read or stored definition decoding fails.
    pub fn routine(
        &self,
        project: ProjectId,
        routine: RoutineId,
    ) -> Result<Option<RoutineListItem>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let record = load_routine_optional(&transaction, project, routine)?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Reads a routine by its globally unique ID together with its owning project.
    ///
    /// This lookup exists for trusted Runtime operations that must verify project-scoped files
    /// before committing a routine command.
    ///
    /// # Errors
    /// Returns an error if the database read or stored definition decoding fails.
    pub fn routine_with_project(
        &self,
        routine: RoutineId,
    ) -> Result<Option<(ProjectId, RoutineListItem)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project = routine_project_optional(&transaction, routine)?;
            let result = match project {
                Some(project) => load_routine_optional(&transaction, project, routine)?
                    .map(|item| (project, item)),
                None => None,
            };
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Reads a bounded, stable page of routine definitions, including soft-deleted records.
    ///
    /// # Errors
    /// Returns an error if the page bounds are invalid or the database read fails.
    pub fn list_routines(
        &self,
        project: ProjectId,
        offset: usize,
        limit: usize,
    ) -> Result<RoutineListPage, StoreError> {
        if limit == 0 || limit > MAX_ROUTINE_LIST_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(limit + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let query_offset = i64::try_from(offset)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        let next_offset = offset.checked_add(limit).ok_or(StoreError::LimitExceeded)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT definition_json,deleted_at FROM routines WHERE project_id=?1
                 ORDER BY deleted_at IS NOT NULL,updated_at DESC,routine_id LIMIT ?2 OFFSET ?3",
            )?;
            let mut rows =
                statement.query(params![project.to_string(), query_limit, query_offset])?;
            let mut routines = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if routines.len() == limit {
                    has_more = true;
                    break;
                }
                let definition: RoutineDefinition =
                    serde_json::from_str(&row.get::<_, String>(0)?)?;
                routines.push(RoutineListItem {
                    last_run: latest_terminal_run(&transaction, project, definition.id)?,
                    definition,
                    deleted_at: row
                        .get::<_, Option<String>>(1)?
                        .as_deref()
                        .map(parse_timestamp)
                        .transpose()?,
                });
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            Ok(RoutineListPage {
                routines,
                next_offset: has_more.then_some(next_offset),
            })
        })
    }

    /// Reads a bounded project-local scheduler page ordered by immutable routine identity.
    ///
    /// Unlike the presentation list, this cursor is unaffected when a due routine's updated time
    /// changes during admission.
    ///
    /// # Errors
    /// Returns an error if bounds are invalid or the project/database read fails.
    pub fn scheduler_routines(
        &self,
        project: ProjectId,
        after: Option<RoutineId>,
        limit: usize,
    ) -> Result<RoutineSchedulerPage, StoreError> {
        if limit == 0 || limit > MAX_ROUTINE_LIST_LIMIT {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(limit + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT routine_id,definition_json FROM routines
                 WHERE project_id=?1 AND deleted_at IS NULL
                   AND (?2 IS NULL OR routine_id>?2)
                 ORDER BY routine_id LIMIT ?3",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                after.map(|id| id.to_string()),
                query_limit,
            ])?;
            let mut routines = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if routines.len() == limit {
                    has_more = true;
                    break;
                }
                let definition: RoutineDefinition =
                    serde_json::from_str(&row.get::<_, String>(1)?)?;
                routines.push(RoutineListItem {
                    definition,
                    deleted_at: None,
                    last_run: None,
                });
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            let next_after = has_more
                .then(|| routines.last().map(|item| item.definition.id))
                .flatten();
            Ok(RoutineSchedulerPage {
                routines,
                next_after,
            })
        })
    }
}

fn create_routine_payload_hash(
    input: &CreateRoutineInput,
    is_lead_command: bool,
) -> Result<hull_core::ContentHash, StoreError> {
    // The lead tool derives `scheduled_at` and `next_due` from the current clock. A crash after
    // commit but before tool-result settlement must replay the same logical command even if that
    // clock has advanced. The command ID and immutable routine definition still fence changed
    // tool arguments.
    if is_lead_command {
        let mut definition = input.definition.clone();
        definition.next_due = None;
        payload_hash("create_routine_for_lead", &definition)
    } else {
        payload_hash("create_routine", &(input.scheduled_at, &input.definition))
    }
}

fn occurrence_disposition_label(disposition: &OccurrenceDisposition) -> &'static str {
    match disposition {
        OccurrenceDisposition::Pending => "pending",
        OccurrenceDisposition::Held { .. } => "held",
        OccurrenceDisposition::Skipped { .. } => "skipped",
        OccurrenceDisposition::Coalesced { .. } => "coalesced",
        OccurrenceDisposition::Enqueued => "enqueued",
        OccurrenceDisposition::Delivered => "delivered",
        OccurrenceDisposition::Running => "running",
        OccurrenceDisposition::Interrupted => "interrupted",
        OccurrenceDisposition::Completed => "completed",
        OccurrenceDisposition::Cancelled => "cancelled",
        OccurrenceDisposition::Failed { .. } => "failed",
    }
}

fn routine_task_title(outcome: &str) -> String {
    const MAX_TITLE_CHARS: usize = 256;
    let first_line = outcome.lines().next().unwrap_or(outcome).trim();
    let mut title = first_line.chars().take(MAX_TITLE_CHARS).collect::<String>();
    if title.is_empty() {
        return "Scheduled routine".to_owned();
    }
    if first_line.chars().count() > MAX_TITLE_CHARS || outcome.lines().count() > 1 {
        title.push('…');
    }
    title
}

fn validate_routine_definition(definition: &RoutineDefinition) -> Result<(), StoreError> {
    definition
        .validate()
        .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))
}

fn routine_receipt(
    command_id: super::CommandId,
    cursor: Option<super::EventCursor>,
) -> CommitReceipt {
    CommitReceipt {
        command_id,
        first_cursor: cursor,
        last_cursor: cursor,
        task: None,
        queue_item: None,
    }
}

fn load_routine(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<RoutineListItem, StoreError> {
    load_routine_optional(transaction, project, routine)?.ok_or(StoreError::RoutineNotFound)
}

fn latest_terminal_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<Option<RoutineLastRun>, StoreError> {
    let occurrence_json: Option<String> = transaction
        .query_row(
            "SELECT occurrence_json FROM routine_occurrences
             WHERE project_id=?1 AND routine_id=?2
               AND disposition IN ('completed','cancelled','failed')
               AND json_extract(occurrence_json,'$.run') IS NOT NULL
               AND json_extract(occurrence_json,'$.finished_at') IS NOT NULL
             ORDER BY json_extract(occurrence_json,'$.finished_at') DESC, occurrence_id DESC
             LIMIT 1",
            params![project.to_string(), routine.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    occurrence_json
        .map(|json| {
            let occurrence: Occurrence = serde_json::from_str(&json)?;
            let state = match occurrence.disposition {
                OccurrenceDisposition::Completed => RoutineLastRunState::Ok,
                OccurrenceDisposition::Failed {
                    reason: OccurrenceFailureReason::EffectUncertain,
                } => RoutineLastRunState::Uncertain,
                OccurrenceDisposition::Cancelled | OccurrenceDisposition::Failed { .. } => {
                    RoutineLastRunState::Failed
                }
                _ => return Err(StoreError::MalformedRecord),
            };
            let at = occurrence.finished_at.ok_or(StoreError::MalformedRecord)?;
            Ok(RoutineLastRun {
                project,
                routine,
                occurrence: occurrence.id,
                task: occurrence.task.ok_or(StoreError::MalformedRecord)?,
                obligation: occurrence.obligation.ok_or(StoreError::MalformedRecord)?,
                run: occurrence.run.ok_or(StoreError::MalformedRecord)?,
                state,
                at,
            })
        })
        .transpose()
}

fn load_routine_optional(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<Option<RoutineListItem>, StoreError> {
    let row: Option<(String, Option<String>)> = transaction
        .query_row(
            "SELECT definition_json,deleted_at FROM routines WHERE project_id=?1 AND routine_id=?2",
            params![project.to_string(), routine.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(json, deleted_at)| {
        Ok(RoutineListItem {
            last_run: latest_terminal_run(transaction, project, routine)?,
            definition: serde_json::from_str(&json)?,
            deleted_at: deleted_at.as_deref().map(parse_timestamp).transpose()?,
        })
    })
    .transpose()
}

fn routine_project(
    transaction: &rusqlite::Transaction<'_>,
    routine: RoutineId,
) -> Result<ProjectId, StoreError> {
    let project: Option<String> = transaction
        .query_row(
            "SELECT project_id FROM routines WHERE routine_id=?1",
            [routine.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    project
        .as_deref()
        .map(parse_id)
        .transpose()?
        .ok_or(StoreError::RoutineNotFound)
}

fn routine_project_optional(
    transaction: &rusqlite::Transaction<'_>,
    routine: RoutineId,
) -> Result<Option<ProjectId>, StoreError> {
    let project: Option<String> = transaction
        .query_row(
            "SELECT project_id FROM routines WHERE routine_id=?1",
            [routine.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    project.as_deref().map(parse_id).transpose()
}

fn parse_timestamp(value: &str) -> Result<Timestamp, StoreError> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|timestamp| Timestamp::from_utc(timestamp.with_timezone(&chrono::Utc)))
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp.as_utc().to_rfc3339()
}

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let mut version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > super::CURRENT_SCHEMA_VERSION {
        return Err(StoreError::MalformedRecord);
    }
    if version == 20 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE routines(
             project_id TEXT NOT NULL REFERENCES projects(id),
             routine_id TEXT NOT NULL UNIQUE,
             revision INTEGER NOT NULL CHECK(revision > 0),
             definition_json TEXT NOT NULL,
             deleted_at TEXT,
             updated_at TEXT NOT NULL,
             PRIMARY KEY(project_id,routine_id)
         );
         CREATE INDEX routines_by_project_updated ON routines(project_id,deleted_at,updated_at,routine_id);
         CREATE TABLE routine_revisions(
             project_id TEXT NOT NULL,
             routine_id TEXT NOT NULL,
             revision INTEGER NOT NULL CHECK(revision > 0),
             definition_json TEXT NOT NULL,
             changed_at TEXT NOT NULL,
             change_kind TEXT NOT NULL CHECK(change_kind IN ('created','revision_created')),
             PRIMARY KEY(project_id,routine_id,revision),
             FOREIGN KEY(project_id,routine_id) REFERENCES routines(project_id,routine_id)
         );
         CREATE TABLE routine_occurrences(
             project_id TEXT NOT NULL REFERENCES projects(id),
             occurrence_id TEXT NOT NULL UNIQUE,
             routine_id TEXT NOT NULL,
             revision INTEGER NOT NULL CHECK(revision > 0),
             occurrence_key_json TEXT NOT NULL,
             disposition TEXT NOT NULL CHECK(disposition IN ('pending','held','skipped','coalesced','enqueued','delivered','running','completed','failed')),
             command_id TEXT NOT NULL UNIQUE,
             occurrence_json TEXT NOT NULL,
             created_at TEXT NOT NULL,
             PRIMARY KEY(project_id,occurrence_id),
             UNIQUE(project_id,occurrence_key_json),
             FOREIGN KEY(project_id,routine_id) REFERENCES routines(project_id,routine_id)
         );
         CREATE INDEX routine_occurrences_by_routine_created ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
             PRAGMA user_version=21;",
        )?;
        transaction.commit()?;
        version = 21;
    }
    if version == 21 {
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        transaction.execute_batch(
            "CREATE TABLE routine_occurrences_v22(
                 project_id TEXT NOT NULL REFERENCES projects(id),
                 occurrence_id TEXT NOT NULL UNIQUE,
                 routine_id TEXT NOT NULL,
                 revision INTEGER NOT NULL CHECK(revision > 0),
                 occurrence_key_json TEXT NOT NULL,
                 disposition TEXT NOT NULL CHECK(disposition IN ('pending','held','skipped','coalesced','enqueued','delivered','running','interrupted','completed','cancelled','failed')),
                 command_id TEXT NOT NULL UNIQUE,
                 occurrence_json TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 PRIMARY KEY(project_id,occurrence_id),
                 UNIQUE(project_id,occurrence_key_json),
                 FOREIGN KEY(project_id,routine_id) REFERENCES routines(project_id,routine_id)
             );
             INSERT INTO routine_occurrences_v22
                 SELECT project_id,occurrence_id,routine_id,revision,occurrence_key_json,
                        disposition,command_id,occurrence_json,created_at
                 FROM routine_occurrences;
             DROP TABLE routine_occurrences;
             ALTER TABLE routine_occurrences_v22 RENAME TO routine_occurrences;
             CREATE INDEX routine_occurrences_by_routine_created
                 ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
             CREATE INDEX routine_occurrences_by_task
                 ON routine_occurrences(project_id,json_extract(occurrence_json,'$.task'));
             CREATE INDEX routine_occurrences_by_wake
                 ON routine_occurrences(project_id,json_extract(occurrence_json,'$.wake'));
             CREATE INDEX routine_occurrences_by_run
                 ON routine_occurrences(project_id,json_extract(occurrence_json,'$.run'));
             PRAGMA user_version=22;",
        )?;
        transaction.commit()?;
    } else if version < 22 {
        return Err(StoreError::MalformedRecord);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
