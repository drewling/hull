use super::{
    Actor, AggregateId, CommitReceipt, DomainEvent, ProjectId, Store, StoreError, Timestamp,
    TransactionBehavior, append_event, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, validate_project_exists, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{
    NominalScheduledOccurrenceKey, Occurrence, OccurrenceDisposition, OccurrenceFailureReason,
    OccurrenceKey, OccurrenceTiming, RoutineDefinition, RoutineId, RoutineRevision, RunId,
    RunState, TaskId, WakeId,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

const MAX_ROUTINE_LIST_LIMIT: usize = 200;
const MAX_SCHEDULED_HISTORY_ROWS: usize = 128;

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
        RunState::Running => return Err(StoreError::InvalidTransition),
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineLastRun {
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
        validate_routine_definition(&input.definition)?;
        let project = input.definition.scope.project();
        let hash = payload_hash("create_routine", &(input.scheduled_at, &input.definition))?;
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                return Ok(receipt);
            }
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
                Actor::User,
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

    /// Creates a `RunNow` occurrence, task, obligation, wake, and pinned execution input atomically.
    ///
    /// Runtime must verify the authored payload artifact before calling this method. Exact
    /// command retries return the original occurrence and receipt.
    ///
    /// # Errors
    /// Returns an error if validation, caller ID uniqueness, revision checks, or any transactional
    /// write fails. All writes are rolled back together on failure.
    #[allow(clippy::needless_pass_by_value)] // Commands are immutable owned retry payloads.
    #[allow(clippy::too_many_lines)] // The Immediate transaction is intentionally kept as one atomic unit.
    pub fn run_routine_now(
        &self,
        input: RunRoutineNowInput,
    ) -> Result<RunRoutineNowOutcome, StoreError> {
        let hash = run_now_payload_hash(&input)?;
        validate_run_now_occurrence(&input)?;
        if input.title.trim().is_empty() || input.title.chars().count() > 256 {
            return Err(StoreError::InvalidRoutine);
        }

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                let occurrence_json: String = transaction.query_row(
                    "SELECT occurrence_json FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )?;
                let occurrence = serde_json::from_str(&occurrence_json)?;
                transaction.commit()?;
                return Ok(RunRoutineNowOutcome {
                    command_id: input.command_id,
                    receipt,
                    occurrence,
                    newly_created: false,
                });
            }

            let project = routine_project(&transaction, input.routine)?;
            let record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::RoutineNotFound);
            }
            if record.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let scope = record.definition.scope.clone();
            validate_scope_parents(&transaction, &scope)?;
            validate_seat_membership(&transaction, project, record.definition.target)?;

            let task = input.occurrence.task.ok_or(StoreError::InvalidRoutine)?;
            let obligation = input.occurrence.obligation.ok_or(StoreError::InvalidRoutine)?;
            let wake = input.occurrence.wake.ok_or(StoreError::InvalidRoutine)?;
            let identifiers_exist: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)
                     OR EXISTS(SELECT 1 FROM queue_items WHERE id=?2)
                     OR EXISTS(SELECT 1 FROM wake_intents WHERE id=?3)
                     OR EXISTS(SELECT 1 FROM routine_occurrences WHERE occurrence_id=?4)",
                rusqlite::params![
                    task.to_string(),
                    obligation.to_string(),
                    wake.to_string(),
                    input.occurrence.id.to_string(),
                ],
                |row| row.get(0),
            )?;
            if identifiers_exist {
                return Err(StoreError::RoutineRunIdentifierConflict);
            }

            let payload = record.definition.work.payload.clone();
            let occurrence_json = serde_json::to_string(&input.occurrence)?;
            let now = Timestamp::now();

            transaction.execute(
                "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
                rusqlite::params![task.to_string(), project.to_string(), input.title],
            )?;
            transaction.execute(
                "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
                rusqlite::params![
                    obligation.to_string(),
                    task.to_string(),
                    record.definition.target.to_string()
                ],
            )?;
            transaction.execute(
                "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                rusqlite::params![
                    task.to_string(),
                    project.to_string(),
                    scope.mission().map(|id| id.to_string()),
                    scope.slice().map(|id| id.to_string()),
                    record.definition.work.outcome,
                    record.definition.work.done_condition,
                    serde_json::to_string(&Some(record.definition.work.source_revision.clone()))?,
                ],
            )?;
            transaction.execute(
                "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json) VALUES(?1,?2,1,?3)",
                rusqlite::params![task.to_string(), project.to_string(), serde_json::to_string(&payload)?],
            )?;
            transaction.execute(
                "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
                rusqlite::params![
                    wake.to_string(),
                    project.to_string(),
                    task.to_string(),
                    record.definition.target.to_string()
                ],
            )?;
            transaction.execute(
                "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6,?7,?8)",
                rusqlite::params![
                    project.to_string(),
                    input.occurrence.id.to_string(),
                    input.routine.to_string(),
                    i64::try_from(input.expected_revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    serde_json::to_string(&input.occurrence.key)?,
                    input.command_id.to_string(),
                    occurrence_json,
                    timestamp_text(now),
                ],
            )?;

            let first = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::TaskCreated {
                    task,
                    title: input.title,
                },
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::QueueItem(obligation),
                1,
                input.command_id,
                Actor::User,
                DomainEvent::QueueItemCreated {
                    task,
                    item: obligation,
                    owner: record.definition.target,
                    predecessor: None,
                },
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                2,
                input.command_id,
                Actor::User,
                DomainEvent::WorkIntentRecorded {
                    task,
                    outcome: record.definition.work.outcome,
                    done_condition: record.definition.work.done_condition,
                    source_revision: Some(record.definition.work.source_revision),
                },
            )?;
            append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                3,
                input.command_id,
                Actor::User,
                DomainEvent::WorkExecutionInputPinned {
                    task,
                    revision: 1,
                    artifact: payload,
                },
            )?;
            let last = append_event(
                &transaction,
                &scope,
                AggregateId::Task(task),
                4,
                input.command_id,
                Actor::User,
                DomainEvent::WakeRequested { wake, task },
            )?;
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: Some(first),
                last_cursor: Some(last),
                task: Some(task),
                queue_item: Some(obligation),
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(RunRoutineNowOutcome {
                command_id: input.command_id,
                receipt,
                occurrence: input.occurrence,
                newly_created: true,
            })
        })
    }

    /// Atomically admits one resolved scheduled occurrence and advances its pinned due projection.
    ///
    /// Runtime resolves civil time and verifies the authored payload before calling this method.
    /// The command payload, nominal key, and occurrence identifiers must be frozen across retries.
    ///
    /// # Errors
    /// Returns an error if the due/revision CAS is stale, the occurrence is not a resolved scheduled
    /// run, an active occurrence already exists, or any linked write fails. All writes roll back.
    #[allow(clippy::needless_pass_by_value)]
    #[allow(clippy::too_many_lines)]
    pub fn admit_scheduled_occurrence(
        &self,
        input: AdmitScheduledOccurrenceInput,
    ) -> Result<AdmitScheduledOccurrenceOutcome, StoreError> {
        let hash = scheduled_occurrence_payload_hash(&input)?;
        validate_scheduled_occurrence_input(&input)?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                let occurrence_json: String = transaction.query_row(
                    "SELECT occurrence_json FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )?;
                let occurrence = serde_json::from_str(&occurrence_json)?;
                transaction.commit()?;
                return Ok(AdmitScheduledOccurrenceOutcome {
                    command_id: input.command_id,
                    receipt,
                    occurrence,
                    newly_created: false,
                });
            }

            let project = routine_project(&transaction, input.routine)?;
            let key_json = serde_json::to_string(&input.occurrence.key)?;
            let existing: Option<(String, String)> = transaction
                .query_row(
                    "SELECT command_id,occurrence_json FROM routine_occurrences
                     WHERE project_id=?1 AND occurrence_key_json=?2",
                    params![project.to_string(), key_json],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((existing_command, occurrence_json)) = existing {
                let occurrence: hull_core::Occurrence = serde_json::from_str(&occurrence_json)?;
                if occurrence.routine != input.routine
                    || occurrence.routine_revision != input.expected_revision
                    || occurrence.key != input.occurrence.key
                {
                    return Err(StoreError::RoutineRunIdentifierConflict);
                }
                let command_id = parse_id(&existing_command)?;
                let receipt_json: String = transaction.query_row(
                    "SELECT receipt_json FROM receipts WHERE command_id=?1",
                    [existing_command],
                    |row| row.get(0),
                )?;
                let receipt: CommitReceipt = serde_json::from_str(&receipt_json)?;
                transaction.commit()?;
                return Ok(AdmitScheduledOccurrenceOutcome {
                    command_id,
                    receipt,
                    occurrence,
                    newly_created: false,
                });
            }

            let record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::RoutineNotFound);
            }
            let definition = &record.definition;
            if definition.revision != input.expected_revision
                || !definition.enabled
                || definition.next_due.as_ref() != Some(&input.expected_due)
            {
                return Err(StoreError::RevisionConflict);
            }
            validate_scheduled_occurrence_definition(&input, definition)?;
            validate_scope_parents(&transaction, &definition.scope)?;
            validate_seat_membership(&transaction, project, definition.target)?;

            let active: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM routine_occurrences
                 WHERE project_id=?1 AND routine_id=?2
                   AND (disposition IN ('pending','enqueued','delivered','running','interrupted')
                        OR (disposition='failed'
                            AND json_extract(occurrence_json,'$.disposition.state.reason')='effect_uncertain'))) ",
                params![project.to_string(), input.routine.to_string()],
                |row| row.get(0),
            )?;
            let human_control = match super::ensure_no_project_human_control(
                &transaction,
                project,
                input.scheduled_at,
            ) {
                Ok(()) => false,
                Err(StoreError::HumanControlActive) => true,
                Err(error) => return Err(error),
            };
            let mut occurrence = input.occurrence.clone();
            if active && occurrence.disposition == OccurrenceDisposition::Pending {
                occurrence.disposition = OccurrenceDisposition::Held {
                    reason: hull_core::HoldReason::ActiveOccurrence,
                };
                occurrence.task = None;
                occurrence.obligation = None;
                occurrence.wake = None;
            } else if human_control && occurrence.disposition == OccurrenceDisposition::Pending {
                // Keep the linked wake pending under HumanControl. The existing wake claim gate
                // blocks delivery until an explicit user-selected release, while the durable
                // occurrence still identifies the work that was scheduled.
                occurrence.disposition = OccurrenceDisposition::Held {
                    reason: hull_core::HoldReason::HumanControl,
                };
            }
            let creates_work = matches!(
                occurrence.disposition,
                OccurrenceDisposition::Pending
                    | OccurrenceDisposition::Held {
                        reason: hull_core::HoldReason::HumanControl,
                    }
            );
            let task = occurrence.task;
            let obligation = occurrence.obligation;
            let wake = occurrence.wake;
            if creates_work {
                let (Some(task), Some(obligation), Some(wake)) = (task, obligation, wake) else {
                    return Err(StoreError::InvalidRoutine);
                };
                let identifiers_exist: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)
                         OR EXISTS(SELECT 1 FROM queue_items WHERE id=?2)
                         OR EXISTS(SELECT 1 FROM wake_intents WHERE id=?3)
                         OR EXISTS(SELECT 1 FROM routine_occurrences WHERE occurrence_id=?4)",
                    params![task.to_string(), obligation.to_string(), wake.to_string(), occurrence.id.to_string()],
                    |row| row.get(0),
                )?;
                if identifiers_exist {
                    return Err(StoreError::RoutineRunIdentifierConflict);
                }
            } else if occurrence.task.is_some()
                || occurrence.obligation.is_some()
                || occurrence.wake.is_some()
            {
                return Err(StoreError::InvalidRoutine);
            }

            let mut advanced = definition.clone();
            advanced.next_due.clone_from(&input.following_due);
            validate_routine_definition(&advanced)?;
            let updated = transaction.execute(
                "UPDATE routines SET definition_json=?4,updated_at=?5
                 WHERE project_id=?1 AND routine_id=?2 AND revision=?3 AND deleted_at IS NULL",
                params![
                    project.to_string(),
                    input.routine.to_string(),
                    i64::try_from(input.expected_revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    serde_json::to_string(&advanced)?,
                    timestamp_text(input.scheduled_at),
                ],
            )?;
            if updated != 1 {
                return Err(StoreError::RevisionConflict);
            }

            let scope = &definition.scope;
            transaction.execute(
                "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![project.to_string(), occurrence.id.to_string(), input.routine.to_string(),
                    i64::try_from(input.expected_revision.get()).map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                    key_json, occurrence_disposition_label(&occurrence.disposition),
                    input.command_id.to_string(), serde_json::to_string(&occurrence)?,
                    timestamp_text(input.scheduled_at)],
            )?;

            for history in &input.history {
                let historical = &history.occurrence;
                transaction.execute(
                    "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![
                        project.to_string(),
                        historical.id.to_string(),
                        input.routine.to_string(),
                        i64::try_from(input.expected_revision.get())
                            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?,
                        serde_json::to_string(&historical.key)?,
                        occurrence_disposition_label(&historical.disposition),
                        history.command_id.to_string(),
                        serde_json::to_string(historical)?,
                        timestamp_text(input.scheduled_at),
                    ],
                )?;
            }

            let (first, last) = if creates_work {
                let task = task.ok_or(StoreError::InvalidRoutine)?;
                let obligation = obligation.ok_or(StoreError::InvalidRoutine)?;
                let wake = wake.ok_or(StoreError::InvalidRoutine)?;
                let payload = definition.work.payload.clone();
                let title = routine_task_title(&definition.work.outcome);
                transaction.execute(
                    "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
                    params![task.to_string(), project.to_string(), title],
                )?;
                transaction.execute(
                    "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
                    params![obligation.to_string(), task.to_string(), definition.target.to_string()],
                )?;
                transaction.execute(
                    "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
                    params![task.to_string(), project.to_string(), scope.mission().map(|id| id.to_string()),
                        scope.slice().map(|id| id.to_string()), definition.work.outcome,
                        definition.work.done_condition, serde_json::to_string(&Some(definition.work.source_revision.clone()))?],
                )?;
                transaction.execute(
                    "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json) VALUES(?1,?2,1,?3)",
                    params![task.to_string(), project.to_string(), serde_json::to_string(&payload)?],
                )?;
                transaction.execute(
                    "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
                    params![wake.to_string(), project.to_string(), task.to_string(), definition.target.to_string()],
                )?;
                let first = append_event(&transaction, scope, AggregateId::Task(task), 1,
                    input.command_id, Actor::System, DomainEvent::TaskCreated { task, title })?;
                append_event(&transaction, scope, AggregateId::QueueItem(obligation), 1,
                    input.command_id, Actor::System, DomainEvent::QueueItemCreated {
                        task, item: obligation, owner: definition.target, predecessor: None,
                    })?;
                append_event(&transaction, scope, AggregateId::Task(task), 2,
                    input.command_id, Actor::System, DomainEvent::WorkIntentRecorded {
                        task, outcome: definition.work.outcome.clone(),
                        done_condition: definition.work.done_condition.clone(),
                        source_revision: Some(definition.work.source_revision.clone()),
                    })?;
                append_event(&transaction, scope, AggregateId::Task(task), 3,
                    input.command_id, Actor::System, DomainEvent::WorkExecutionInputPinned {
                        task, revision: 1, artifact: payload,
                    })?;
                let last = append_event(&transaction, scope, AggregateId::Task(task), 4,
                    input.command_id, Actor::System, DomainEvent::WakeRequested { wake, task })?;
                (Some(first), Some(last))
            } else {
                (None, None)
            };
            let receipt = CommitReceipt {
                command_id: input.command_id,
                first_cursor: first,
                last_cursor: last,
                task,
                queue_item: obligation,
            };
            save_receipt(&transaction, &hash, &receipt)?;
            transaction.commit()?;
            Ok(AdmitScheduledOccurrenceOutcome {
                command_id: input.command_id,
                receipt,
                occurrence,
                newly_created: true,
            })
        })
    }

    /// Resolves an exact retry or competing scheduler's already-committed nominal occurrence.
    ///
    /// Runtime calls this before touching authored artifact files or checking the now-advanced
    /// routine projection.
    ///
    /// # Errors
    /// Returns an error if a command ID was reused with different input or a durable record is
    /// malformed.
    pub fn scheduled_occurrence_replay(
        &self,
        input: &AdmitScheduledOccurrenceInput,
    ) -> Result<Option<AdmitScheduledOccurrenceOutcome>, StoreError> {
        let hash = scheduled_occurrence_payload_hash(input)?;
        validate_scheduled_occurrence_input(input)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            if let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? {
                let occurrence_json: String = transaction.query_row(
                    "SELECT occurrence_json FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )?;
                let occurrence = serde_json::from_str(&occurrence_json)?;
                transaction.commit()?;
                return Ok(Some(AdmitScheduledOccurrenceOutcome {
                    command_id: input.command_id,
                    receipt,
                    occurrence,
                    newly_created: false,
                }));
            }

            let project = routine_project(&transaction, input.routine)?;
            let key_json = serde_json::to_string(&input.occurrence.key)?;
            let existing: Option<(String, String)> = transaction
                .query_row(
                    "SELECT command_id,occurrence_json FROM routine_occurrences
                     WHERE project_id=?1 AND occurrence_key_json=?2",
                    params![project.to_string(), key_json],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((existing_command, occurrence_json)) = existing else {
                transaction.commit()?;
                return Ok(None);
            };
            let occurrence: hull_core::Occurrence = serde_json::from_str(&occurrence_json)?;
            if occurrence.routine != input.routine
                || occurrence.routine_revision != input.expected_revision
                || occurrence.key != input.occurrence.key
            {
                return Err(StoreError::RoutineRunIdentifierConflict);
            }
            let command_id = parse_id(&existing_command)?;
            let receipt_json: String = transaction.query_row(
                "SELECT receipt_json FROM receipts WHERE command_id=?1",
                [existing_command],
                |row| row.get(0),
            )?;
            let receipt = serde_json::from_str(&receipt_json)?;
            transaction.commit()?;
            Ok(Some(AdmitScheduledOccurrenceOutcome {
                command_id,
                receipt,
                occurrence,
                newly_created: false,
            }))
        })
    }

    /// Checks whether a `RunNow` command already committed, returning its exact durable result.
    ///
    /// Runtime uses this before filesystem verification so an exact retry remains replayable even
    /// if the authored file has since changed or disappeared.
    ///
    /// # Errors
    /// Returns an error when the command ID has a conflicting payload, the input is invalid, or
    /// the persisted receipt/occurrence cannot be decoded.
    pub fn routine_run_now_replay(
        &self,
        input: &RunRoutineNowInput,
    ) -> Result<Option<RunRoutineNowOutcome>, StoreError> {
        let hash = run_now_payload_hash(input)?;
        validate_run_now_occurrence(input)?;
        if input.title.trim().is_empty() || input.title.chars().count() > 256 {
            return Err(StoreError::InvalidRoutine);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let Some(receipt) = replay_receipt(&transaction, input.command_id, &hash)? else {
                transaction.commit()?;
                return Ok(None);
            };
            let occurrence_json: String = transaction.query_row(
                "SELECT occurrence_json FROM routine_occurrences WHERE command_id=?1",
                [input.command_id.to_string()],
                |row| row.get(0),
            )?;
            let occurrence = serde_json::from_str(&occurrence_json)?;
            transaction.commit()?;
            Ok(Some(RunRoutineNowOutcome {
                command_id: input.command_id,
                receipt,
                occurrence,
                newly_created: false,
            }))
        })
    }
}

fn scheduled_occurrence_payload_hash(
    input: &AdmitScheduledOccurrenceInput,
) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "admit_scheduled_occurrence_v1",
        &(
            input.routine,
            input.expected_revision,
            &input.expected_due,
            &input.following_due,
            input.scheduled_at,
            &input.occurrence,
            &input.history,
        ),
    )
}

fn run_now_payload_hash(input: &RunRoutineNowInput) -> Result<hull_core::ContentHash, StoreError> {
    payload_hash(
        "run_routine_now_v1",
        &(
            input.routine,
            input.expected_revision,
            input.requested_at,
            &input.occurrence,
            &input.title,
        ),
    )
}

fn validate_run_now_occurrence(input: &RunRoutineNowInput) -> Result<(), StoreError> {
    let occurrence = &input.occurrence;
    if occurrence.routine != input.routine
        || occurrence.routine_revision != input.expected_revision
        || occurrence.key
            != (OccurrenceKey::RunNow {
                command: input.command_id,
            })
        || occurrence.timing
            != (OccurrenceTiming::RunNow {
                requested_at: input.requested_at,
            })
        || occurrence.disposition != OccurrenceDisposition::Pending
        || occurrence.task.is_none()
        || occurrence.obligation.is_none()
        || occurrence.wake.is_none()
        || occurrence.run.is_some()
    {
        return Err(StoreError::InvalidRoutine);
    }
    occurrence
        .validate()
        .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))
}

fn validate_scheduled_history(
    input: &AdmitScheduledOccurrenceInput,
    anchor_key: &NominalScheduledOccurrenceKey,
) -> Result<(), StoreError> {
    for (index, record) in input.history.iter().enumerate() {
        let occurrence = &record.occurrence;
        let OccurrenceKey::Scheduled(key) = &occurrence.key else {
            return Err(StoreError::InvalidRoutine);
        };
        if record.command_id == input.command_id
            || occurrence.id == input.occurrence.id
            || occurrence.routine != input.routine
            || occurrence.routine_revision != input.expected_revision
            || !nominal_key_precedes(key, anchor_key)
            || input.history[..index].iter().any(|prior| {
                prior.command_id == record.command_id
                    || prior.occurrence.id == occurrence.id
                    || prior.occurrence.key == occurrence.key
            })
        {
            return Err(StoreError::InvalidRoutine);
        }
        match &occurrence.disposition {
            OccurrenceDisposition::Coalesced { into, covered, .. }
                if *into == input.occurrence.id
                    && nominal_key_precedes_or_matches(
                        &input.expected_due.nominal,
                        &covered.first,
                    )
                    && nominal_key_precedes(&covered.last, anchor_key) => {}
            OccurrenceDisposition::Skipped {
                reason:
                    hull_core::SkipReason::DstGap
                    | hull_core::SkipReason::RoutinePaused
                    | hull_core::SkipReason::SupersededByCatchUp,
            } => {}
            _ => return Err(StoreError::InvalidRoutine),
        }
        occurrence
            .validate()
            .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))?;
    }
    Ok(())
}

fn nominal_key_precedes_or_matches(
    left: &NominalScheduledOccurrenceKey,
    right: &NominalScheduledOccurrenceKey,
) -> bool {
    left == right || nominal_key_precedes(left, right)
}

fn nominal_key_precedes(
    left: &NominalScheduledOccurrenceKey,
    right: &NominalScheduledOccurrenceKey,
) -> bool {
    match (left, right) {
        (
            NominalScheduledOccurrenceKey::OneOff {
                routine: left_id,
                at: left_at,
                ..
            },
            NominalScheduledOccurrenceKey::OneOff {
                routine: right_id,
                at: right_at,
                ..
            },
        ) => left_id == right_id && left_at < right_at,
        (
            NominalScheduledOccurrenceKey::Recurring {
                routine: left_id,
                revision: left_revision,
                local: left_local,
                zone_name: left_zone,
                tzdata_revision: left_tzdata,
            },
            NominalScheduledOccurrenceKey::Recurring {
                routine: right_id,
                revision: right_revision,
                local: right_local,
                zone_name: right_zone,
                tzdata_revision: right_tzdata,
            },
        ) => {
            left_id == right_id
                && left_revision == right_revision
                && left_zone == right_zone
                && left_tzdata == right_tzdata
                && left_local < right_local
        }
        _ => false,
    }
}

fn validate_scheduled_occurrence_input(
    input: &AdmitScheduledOccurrenceInput,
) -> Result<(), StoreError> {
    let occurrence = &input.occurrence;
    let key = match &occurrence.key {
        OccurrenceKey::Scheduled(key) => key,
        OccurrenceKey::RunNow { .. } => return Err(StoreError::InvalidRoutine),
    };
    if occurrence.routine != input.routine
        || occurrence.routine_revision != input.expected_revision
        || (key != &input.expected_due.nominal && input.history.is_empty())
        || occurrence.run.is_some()
        || input.history.len() > MAX_SCHEDULED_HISTORY_ROWS
    {
        return Err(StoreError::InvalidRoutine);
    }
    match (&occurrence.timing, &occurrence.disposition) {
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Pending,
        ) if *scheduled_for <= input.scheduled_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_some()
            && occurrence.obligation.is_some()
            && occurrence.wake.is_some() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            },
        ) if *scheduled_for <= input.scheduled_at
            && (key != &input.expected_due.nominal
                || input.expected_due.resolved_at == Some(*scheduled_for))
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::SkippedGap { .. },
            },
            OccurrenceDisposition::Skipped {
                reason: hull_core::SkipReason::DstGap,
            },
        ) if matches!(key, NominalScheduledOccurrenceKey::Recurring { .. })
            && (key != &input.expected_due.nominal || input.expected_due.resolved_at.is_none())
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved { scheduled_for, .. },
            },
            OccurrenceDisposition::Skipped {
                reason:
                    hull_core::SkipReason::SupersededByCatchUp | hull_core::SkipReason::RoutinePaused,
            },
        ) if *scheduled_for <= input.scheduled_at
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        (
            OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Error { .. },
            },
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ResolutionError,
            },
        ) if (key != &input.expected_due.nominal || input.expected_due.resolved_at.is_none())
            && occurrence.task.is_none()
            && occurrence.obligation.is_none()
            && occurrence.wake.is_none() => {}
        _ => return Err(StoreError::InvalidRoutine),
    }
    match (&input.expected_due.nominal, &input.following_due) {
        (NominalScheduledOccurrenceKey::OneOff { .. }, None) => {}
        (NominalScheduledOccurrenceKey::Recurring { local, .. }, Some(next)) => {
            let next_key = match &next.nominal {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if next_key <= local {
                return Err(StoreError::InvalidRoutine);
            }
        }
        _ => return Err(StoreError::InvalidRoutine),
    }
    occurrence
        .validate()
        .map_err(|source| StoreError::caused(StoreError::InvalidRoutine, source))?;
    validate_scheduled_history(input, key)
}

fn validate_scheduled_occurrence_definition(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let OccurrenceKey::Scheduled(anchor_key) = &input.occurrence.key else {
        return Err(StoreError::InvalidRoutine);
    };
    if !scheduled_occurrence_identity_matches(input, definition)
        || !scheduled_nominal_matches(anchor_key, definition)
        || input.history.iter().any(|record| {
            let OccurrenceKey::Scheduled(key) = &record.occurrence.key else {
                return true;
            };
            !scheduled_nominal_matches(key, definition)
        })
    {
        return Err(StoreError::InvalidRoutine);
    }
    validate_following_due(input, definition)
}

fn scheduled_occurrence_identity_matches(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> bool {
    scheduled_nominal_matches(&input.expected_due.nominal, definition)
}

fn scheduled_nominal_matches(
    key: &NominalScheduledOccurrenceKey,
    definition: &RoutineDefinition,
) -> bool {
    match (&definition.recurrence, key) {
        (
            hull_core::Recurrence::OneOff { at },
            NominalScheduledOccurrenceKey::OneOff {
                routine,
                revision,
                at: key_at,
            },
        ) => *at == *key_at && *routine == definition.id && *revision == definition.revision,
        (
            hull_core::Recurrence::Daily { at_local, zone },
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local,
                zone_name,
                tzdata_revision,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && zone.name() == zone_name
                && zone.tzdata_revision() == tzdata_revision
        }
        (
            hull_core::Recurrence::Weekly {
                weekdays,
                at_local,
                zone,
            },
            NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local,
                zone_name,
                tzdata_revision,
            },
        ) => {
            *routine == definition.id
                && *revision == definition.revision
                && local.time() == *at_local
                && weekdays.contains(&local.date().weekday())
                && zone.name() == zone_name
                && zone.tzdata_revision() == tzdata_revision
        }
        _ => false,
    }
}

fn validate_following_due(
    input: &AdmitScheduledOccurrenceInput,
    definition: &RoutineDefinition,
) -> Result<(), StoreError> {
    let OccurrenceKey::Scheduled(key) = &input.occurrence.key else {
        return Err(StoreError::InvalidRoutine);
    };
    match (&definition.recurrence, &input.following_due) {
        (hull_core::Recurrence::OneOff { .. }, None) => Ok(()),
        (hull_core::Recurrence::Daily { at_local, zone }, Some(next)) => {
            let NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: next_local,
                zone_name,
                tzdata_revision,
            } = &next.nominal
            else {
                return Err(StoreError::InvalidRoutine);
            };
            let current_local = match key {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if *routine != definition.id
                || *revision != definition.revision
                || next_local <= current_local
                || next_local.time() != *at_local
                || zone.name() != zone_name
                || zone.tzdata_revision() != tzdata_revision
            {
                return Err(StoreError::InvalidRoutine);
            }
            Ok(())
        }
        (
            hull_core::Recurrence::Weekly {
                weekdays,
                at_local,
                zone,
            },
            Some(next),
        ) => {
            let NominalScheduledOccurrenceKey::Recurring {
                routine,
                revision,
                local: next_local,
                zone_name,
                tzdata_revision,
            } = &next.nominal
            else {
                return Err(StoreError::InvalidRoutine);
            };
            let current_local = match key {
                NominalScheduledOccurrenceKey::Recurring { local, .. } => local,
                NominalScheduledOccurrenceKey::OneOff { .. } => {
                    return Err(StoreError::InvalidRoutine);
                }
            };
            if *routine != definition.id
                || *revision != definition.revision
                || next_local <= current_local
                || next_local.time() != *at_local
                || !weekdays.contains(&next_local.date().weekday())
                || zone.name() != zone_name
                || zone.tzdata_revision() != tzdata_revision
            {
                return Err(StoreError::InvalidRoutine);
            }
            Ok(())
        }
        _ => Err(StoreError::InvalidRoutine),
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
               AND NOT (disposition='failed' AND
                        json_extract(occurrence_json,'$.disposition.state.reason')='effect_uncertain')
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
                OccurrenceDisposition::Cancelled | OccurrenceDisposition::Failed { .. } => {
                    RoutineLastRunState::Failed
                }
                _ => return Err(StoreError::MalformedRecord),
            };
            let at = occurrence.finished_at.ok_or(StoreError::MalformedRecord)?;
            Ok(RoutineLastRun { state, at })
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
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, CommandId, ContentHash, MissedRunPolicy, NextDue,
        NominalScheduledOccurrenceKey, Occurrence, OccurrenceId, OwnerFence, ProjectId,
        ProjectRelativePath, QueueItemId, Recurrence, RoutineDefinition, RoutineRevision, Scope,
        SeatId, SourceRevision, TaskId, WakeId,
    };
    use std::path::PathBuf;

    struct Fixture {
        _directory: tempfile::TempDir,
        database: PathBuf,
        store: Store,
        payload: ArtifactRef,
        input: RunRoutineNowInput,
    }

    fn fixture() -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("routine-run-now.sqlite3");
        let store = Store::open(&database).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        store
            .create_project(CommandId::new(), project, "Routine project")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Routine seat", "worker")
            .unwrap();

        let routine = RoutineId::new();
        let at = Timestamp::now();
        let payload = ArtifactRef {
            path: ProjectRelativePath::new(".hull/work-inputs/plan.json").unwrap(),
            content_hash: ContentHash::sha256(b"authored work input"),
            media_type: Some("application/json".to_owned()),
        };
        let scope = Scope::new(project, None, None).unwrap();
        let definition = RoutineDefinition {
            id: routine,
            revision: RoutineRevision::FIRST,
            scope,
            target: seat,
            work: hull_core::PinnedRoutineWork {
                outcome: "routine work completed".to_owned(),
                done_condition: "completion is recorded".to_owned(),
                payload: payload.clone(),
                source_revision: SourceRevision::new(
                    ProjectRelativePath::new("plans/source.md").unwrap(),
                    ContentHash::sha256(b"source revision"),
                ),
            },
            recurrence: Recurrence::OneOff { at },
            enabled: true,
            missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
            paused_ranges: Vec::new(),
            next_due: Some(NextDue {
                nominal: NominalScheduledOccurrenceKey::OneOff {
                    routine,
                    revision: RoutineRevision::FIRST,
                    at,
                },
                resolved_at: Some(at),
            }),
        };
        store
            .create_routine(CreateRoutineInput {
                command_id: CommandId::new(),
                scheduled_at: Timestamp::now(),
                definition: definition.clone(),
            })
            .unwrap();

        let command_id = CommandId::new();
        let requested_at = Timestamp::now();
        let task = TaskId::new();
        let obligation = QueueItemId::new();
        let wake = WakeId::new();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::RunNow {
                command: command_id,
            },
            routine,
            routine_revision: RoutineRevision::FIRST,
            timing: OccurrenceTiming::RunNow { requested_at },
            disposition: OccurrenceDisposition::Pending,
            task: Some(task),
            obligation: Some(obligation),
            wake: Some(wake),
            run: None,
            created_at: requested_at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        let input = RunRoutineNowInput {
            command_id,
            routine,
            expected_revision: RoutineRevision::FIRST,
            requested_at,
            occurrence,
            title: "Run the routine now".to_owned(),
        };
        Fixture {
            _directory: directory,
            database,
            store,
            payload,
            input,
        }
    }

    fn start_routine_run(
        fixture: &Fixture,
        holder: &str,
    ) -> (RunRoutineNowOutcome, RunId, OwnerFence) {
        let outcome = fixture
            .store
            .run_routine_now(fixture.input.clone())
            .unwrap();
        let routine = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1;
        fixture
            .store
            .mark_wake_delivered(outcome.occurrence.wake.unwrap())
            .unwrap();
        let expires_at =
            Timestamp::from_utc(Timestamp::now().as_utc() + chrono::Duration::minutes(5));
        let owner = fixture
            .store
            .acquire_owner(routine.definition.target, holder, expires_at)
            .unwrap();
        let run = RunId::new();
        fixture
            .store
            .begin_run(
                CommandId::new(),
                hull_core::RunContext::new(
                    run,
                    outcome.receipt.task.unwrap(),
                    routine.definition.scope,
                    owner.fence,
                    Vec::new(),
                ),
            )
            .unwrap();
        (outcome, run, owner.fence)
    }

    fn scheduled_input(
        fixture: &Fixture,
        due: NextDue,
        scheduled_at: Timestamp,
    ) -> AdmitScheduledOccurrenceInput {
        AdmitScheduledOccurrenceInput {
            command_id: CommandId::new(),
            routine: fixture.input.routine,
            expected_revision: RoutineRevision::FIRST,
            expected_due: due.clone(),
            following_due: None,
            scheduled_at,
            occurrence: Occurrence {
                id: OccurrenceId::new(),
                key: OccurrenceKey::Scheduled(due.nominal),
                routine: fixture.input.routine,
                routine_revision: RoutineRevision::FIRST,
                timing: OccurrenceTiming::Scheduled {
                    resolution: hull_core::OccurrenceResolution::Resolved {
                        scheduled_for: due.resolved_at.unwrap(),
                        offset_seconds: 0,
                    },
                },
                disposition: OccurrenceDisposition::Pending,
                task: Some(TaskId::new()),
                obligation: Some(QueueItemId::new()),
                wake: Some(WakeId::new()),
                run: None,
                created_at: scheduled_at,
                delivered_at: None,
                started_at: None,
                finished_at: None,
                result: None,
            },
            history: Vec::new(),
        }
    }

    #[test]
    fn schema_upgrade_preserves_occurrence_history_and_accepts_run_lifecycle_states() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE projects(id TEXT PRIMARY KEY);
                 CREATE TABLE routines(
                     project_id TEXT NOT NULL,
                     routine_id TEXT NOT NULL,
                     PRIMARY KEY(project_id,routine_id)
                 );
                 CREATE TABLE routine_occurrences(
                     project_id TEXT NOT NULL,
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
                 CREATE INDEX routine_occurrences_by_routine_created
                     ON routine_occurrences(project_id,routine_id,created_at,occurrence_id);
                 INSERT INTO projects VALUES('project');
                 INSERT INTO routines VALUES('project','routine');
                 INSERT INTO routine_occurrences VALUES(
                     'project','old-occurrence','routine',1,'old-key','completed',
                     'old-command','{}','2026-10-24T00:00:00Z'
                 );
                 PRAGMA user_version=21;",
            )
            .unwrap();

        migrate(&mut connection).unwrap();

        let version = connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, 22);
        let retained: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM routine_occurrences WHERE occurrence_id='old-occurrence' AND disposition='completed'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retained, 1);
        connection
            .execute(
                "INSERT INTO routine_occurrences VALUES(
                    'project','interrupted-occurrence','routine',1,'interrupted-key','interrupted',
                    'interrupted-command','{}','2026-10-24T00:00:00Z'
                )",
                [],
            )
            .unwrap();
        let indexed_links: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index'
                 AND name IN ('routine_occurrences_by_task','routine_occurrences_by_wake','routine_occurrences_by_run')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(indexed_links, 3);
    }

    fn persisted_count(store: &Store, table: &str, column: &str, value: &str) -> i64 {
        // Table and column are test-only constants selected by each call site.
        store
            .with_connection(|connection| {
                let sql = format!("SELECT COUNT(*) FROM {table} WHERE {column}=?1");
                connection
                    .query_row(&sql, [value], |row| row.get(0))
                    .map_err(StoreError::from)
            })
            .unwrap()
    }

    #[test]
    fn routine_reads_and_mutations_preserve_revision_and_pause_state_across_reopen() {
        let fixture = fixture();
        let routine = fixture.input.routine;
        let (project, item) = fixture
            .store
            .routine_with_project(routine)
            .unwrap()
            .unwrap();
        assert_eq!(item.definition.id, routine);
        assert_eq!(
            fixture.store.routine(project, routine).unwrap(),
            Some(item.clone())
        );
        let page = fixture.store.list_routines(project, 0, 1).unwrap();
        assert_eq!(page.routines, vec![item.clone()]);
        assert_eq!(page.next_offset, None);

        fixture
            .store
            .set_routine_paused(SetRoutinePausedInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                paused_at: Timestamp::now(),
                paused: true,
            })
            .unwrap();
        let mut paused = fixture.store.routine(project, routine).unwrap().unwrap();
        assert!(!paused.definition.enabled);
        assert_eq!(paused.definition.paused_ranges.len(), 1);

        let resumed_at = Timestamp::now();
        fixture
            .store
            .set_routine_paused(SetRoutinePausedInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                paused_at: resumed_at,
                paused: false,
            })
            .unwrap();
        paused = fixture.store.routine(project, routine).unwrap().unwrap();
        assert!(paused.definition.enabled);
        assert_eq!(
            paused.definition.paused_ranges[0].resumed_at,
            Some(resumed_at)
        );

        let mut revision = paused.definition;
        revision.revision = RoutineRevision::new(2).unwrap();
        revision.work.outcome = "updated routine work".to_owned();
        revision.next_due = None;
        fixture
            .store
            .edit_routine(EditRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                scheduled_at: Timestamp::now(),
                definition: revision.clone(),
            })
            .unwrap();
        assert_eq!(
            fixture
                .store
                .routine(project, routine)
                .unwrap()
                .unwrap()
                .definition,
            revision
        );
        assert!(matches!(
            fixture.store.edit_routine(EditRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: RoutineRevision::FIRST,
                scheduled_at: Timestamp::now(),
                definition: revision.clone(),
            }),
            Err(StoreError::RevisionConflict)
        ));

        fixture
            .store
            .delete_routine(DeleteRoutineInput {
                command_id: CommandId::new(),
                routine,
                expected_revision: revision.revision,
                deleted_at: Timestamp::now(),
            })
            .unwrap();
        drop(fixture.store);
        let reopened = Store::open(&fixture.database).unwrap();
        let deleted = reopened.routine(project, routine).unwrap().unwrap();
        assert!(deleted.deleted_at.is_some());
        assert_eq!(deleted.definition.revision, revision.revision);
    }

    #[test]
    fn scheduled_nominal_key_creates_one_atomic_run_and_replays_after_due_advances() {
        let fixture = fixture();
        let due = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due
            .unwrap();
        let scheduled_at = Timestamp::now();
        let command_id = CommandId::new();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::Scheduled(due.nominal.clone()),
            routine: fixture.input.routine,
            routine_revision: RoutineRevision::FIRST,
            timing: OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved {
                    scheduled_for: due.resolved_at.unwrap(),
                    offset_seconds: 0,
                },
            },
            disposition: OccurrenceDisposition::Pending,
            task: Some(TaskId::new()),
            obligation: Some(QueueItemId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: scheduled_at,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        let input = AdmitScheduledOccurrenceInput {
            command_id,
            routine: fixture.input.routine,
            expected_revision: RoutineRevision::FIRST,
            expected_due: due,
            following_due: None,
            scheduled_at,
            occurrence,
            history: Vec::new(),
        };

        let committed = fixture
            .store
            .admit_scheduled_occurrence(input.clone())
            .unwrap();
        assert!(committed.newly_created);
        assert_eq!(committed.receipt.task, input.occurrence.task);
        assert_eq!(
            fixture
                .store
                .routine_with_project(input.routine)
                .unwrap()
                .unwrap()
                .1
                .definition
                .next_due,
            None
        );

        let exact_retry = fixture
            .store
            .admit_scheduled_occurrence(input.clone())
            .unwrap();
        assert!(!exact_retry.newly_created);
        assert_eq!(exact_retry.occurrence, committed.occurrence);
        assert_eq!(exact_retry.receipt, committed.receipt);

        let mut competing = input.clone();
        competing.command_id = CommandId::new();
        competing.occurrence.id = OccurrenceId::new();
        competing.occurrence.task = Some(TaskId::new());
        competing.occurrence.obligation = Some(QueueItemId::new());
        competing.occurrence.wake = Some(WakeId::new());
        let replay = fixture.store.admit_scheduled_occurrence(competing).unwrap();
        assert!(!replay.newly_created);
        assert_eq!(replay.command_id, command_id);
        assert_eq!(replay.occurrence, committed.occurrence);
        assert_eq!(
            persisted_count(
                &fixture.store,
                "routine_occurrences",
                "routine_id",
                &input.routine.to_string(),
            ),
            1
        );
    }

    #[test]
    fn scheduled_overlap_is_held_without_creating_a_second_task_or_wake() {
        let fixture = fixture();
        let active = fixture
            .store
            .run_routine_now(fixture.input.clone())
            .unwrap();
        let due = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due
            .unwrap();
        let scheduled_at = Timestamp::now();
        let input = AdmitScheduledOccurrenceInput {
            command_id: CommandId::new(),
            routine: fixture.input.routine,
            expected_revision: RoutineRevision::FIRST,
            expected_due: due.clone(),
            following_due: None,
            scheduled_at,
            occurrence: Occurrence {
                id: OccurrenceId::new(),
                key: OccurrenceKey::Scheduled(due.nominal),
                routine: fixture.input.routine,
                routine_revision: RoutineRevision::FIRST,
                timing: OccurrenceTiming::Scheduled {
                    resolution: hull_core::OccurrenceResolution::Resolved {
                        scheduled_for: due.resolved_at.unwrap(),
                        offset_seconds: 0,
                    },
                },
                disposition: OccurrenceDisposition::Pending,
                task: Some(TaskId::new()),
                obligation: Some(QueueItemId::new()),
                wake: Some(WakeId::new()),
                run: None,
                created_at: scheduled_at,
                delivered_at: None,
                started_at: None,
                finished_at: None,
                result: None,
            },
            history: Vec::new(),
        };

        let held = fixture.store.admit_scheduled_occurrence(input).unwrap();
        assert_eq!(
            held.occurrence.disposition,
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            }
        );
        assert!(held.occurrence.task.is_none());
        assert!(held.occurrence.obligation.is_none());
        assert!(held.occurrence.wake.is_none());
        assert_eq!(held.receipt.task, None);
        assert_eq!(
            persisted_count(
                &fixture.store,
                "tasks",
                "id",
                &active.occurrence.task.unwrap().to_string(),
            ),
            1
        );
        assert_eq!(
            persisted_count(
                &fixture.store,
                "routine_occurrences",
                "routine_id",
                &fixture.input.routine.to_string(),
            ),
            2
        );
    }

    #[test]
    fn interrupted_routine_run_survives_reopen_and_keeps_the_next_occurrence_held() {
        let fixture = fixture();
        let (run_now, run, fence) = start_routine_run(&fixture, "routine-lifecycle-test");
        let routine = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1;
        let task = run_now.receipt.task.unwrap();
        fixture
            .store
            .transition_run(CommandId::new(), run, RunState::Interrupted, fence)
            .unwrap();
        let scheduled = scheduled_input(
            &fixture,
            routine.definition.next_due.unwrap(),
            Timestamp::now(),
        );

        drop(fixture.store);
        let reopened = Store::open(&fixture.database).unwrap();
        let replay = reopened.run_routine_now(fixture.input.clone()).unwrap();
        assert!(!replay.newly_created);
        assert_eq!(replay.occurrence.run, Some(run));
        assert_eq!(
            replay.occurrence.disposition,
            OccurrenceDisposition::Interrupted
        );
        assert!(replay.occurrence.delivered_at.is_some());
        assert!(replay.occurrence.started_at.is_some());
        assert!(replay.occurrence.finished_at.is_none());

        let held = reopened.admit_scheduled_occurrence(scheduled).unwrap();
        assert_eq!(
            held.occurrence.disposition,
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            }
        );
        assert!(held.occurrence.task.is_none());
        assert!(held.occurrence.wake.is_none());
        assert_eq!(
            persisted_count(&reopened, "tasks", "id", &task.to_string()),
            1
        );
        assert_eq!(
            persisted_count(
                &reopened,
                "routine_occurrences",
                "routine_id",
                &fixture.input.routine.to_string(),
            ),
            2
        );
    }

    #[test]
    fn uncertain_effect_run_remains_blocking_after_its_run_state_changes() {
        let fixture = fixture();
        let (run_now, run, fence) = start_routine_run(&fixture, "uncertain-routine-test");
        fixture
            .store
            .transition_run(CommandId::new(), run, RunState::Uncertain, fence)
            .unwrap();

        let replay = fixture
            .store
            .run_routine_now(fixture.input.clone())
            .unwrap();
        assert!(!replay.newly_created);
        assert_eq!(replay.occurrence.run, Some(run));
        assert_eq!(
            replay.occurrence.disposition,
            OccurrenceDisposition::Failed {
                reason: OccurrenceFailureReason::EffectUncertain,
            }
        );
        assert!(replay.occurrence.finished_at.is_some());

        let due = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap()
            .1
            .definition
            .next_due
            .unwrap();
        let held = fixture
            .store
            .admit_scheduled_occurrence(scheduled_input(&fixture, due, Timestamp::now()))
            .unwrap();
        assert_eq!(
            held.occurrence.disposition,
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::ActiveOccurrence,
            }
        );
        assert_eq!(
            persisted_count(
                &fixture.store,
                "routine_occurrences",
                "routine_id",
                &fixture.input.routine.to_string(),
            ),
            2
        );
        assert_eq!(run_now.occurrence.run, None);
    }

    #[test]
    fn completed_and_cancelled_runs_keep_distinct_occurrence_outcomes() {
        for (run_state, expected) in [
            (RunState::Completed, OccurrenceDisposition::Completed),
            (RunState::Cancelled, OccurrenceDisposition::Cancelled),
        ] {
            let fixture = fixture();
            let project = fixture
                .store
                .routine_with_project(fixture.input.routine)
                .unwrap()
                .unwrap()
                .0;
            let (_, run, fence) = start_routine_run(&fixture, "terminal-routine-test");
            fixture
                .store
                .transition_run(CommandId::new(), run, run_state, fence)
                .unwrap();
            let replay = fixture
                .store
                .run_routine_now(fixture.input.clone())
                .unwrap();
            assert_eq!(replay.occurrence.run, Some(run));
            assert_eq!(replay.occurrence.disposition, expected);
            let listed = fixture.store.list_routines(project, 0, 1).unwrap();
            assert_eq!(
                listed.routines[0].last_run,
                Some(RoutineLastRun {
                    state: if run_state == RunState::Completed {
                        RoutineLastRunState::Ok
                    } else {
                        RoutineLastRunState::Failed
                    },
                    at: replay.occurrence.finished_at.unwrap(),
                })
            );
            assert!(replay.occurrence.finished_at.is_some());
        }
    }

    #[test]
    fn scheduled_work_stays_linked_but_undeliverable_under_human_control() {
        let fixture = fixture();
        let (project, item) = fixture
            .store
            .routine_with_project(fixture.input.routine)
            .unwrap()
            .unwrap();
        let seat = item.definition.target;
        let now = Timestamp::now();
        let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5));
        let owner = fixture
            .store
            .acquire_owner(seat, "routine-test", expiry)
            .unwrap();
        fixture
            .store
            .set_human_control_lease(
                CommandId::new(),
                project,
                seat,
                0,
                Some(crate::HumanControlLease {
                    project,
                    seat,
                    generation: owner.fence.generation,
                    control_revision: 1,
                    expires_at: expiry,
                }),
            )
            .unwrap();

        let due = item.definition.next_due.unwrap();
        let occurrence = Occurrence {
            id: OccurrenceId::new(),
            key: OccurrenceKey::Scheduled(due.nominal.clone()),
            routine: fixture.input.routine,
            routine_revision: RoutineRevision::FIRST,
            timing: OccurrenceTiming::Scheduled {
                resolution: hull_core::OccurrenceResolution::Resolved {
                    scheduled_for: due.resolved_at.unwrap(),
                    offset_seconds: 0,
                },
            },
            disposition: OccurrenceDisposition::Pending,
            task: Some(TaskId::new()),
            obligation: Some(QueueItemId::new()),
            wake: Some(WakeId::new()),
            run: None,
            created_at: now,
            delivered_at: None,
            started_at: None,
            finished_at: None,
            result: None,
        };
        let admitted = fixture
            .store
            .admit_scheduled_occurrence(AdmitScheduledOccurrenceInput {
                command_id: CommandId::new(),
                routine: fixture.input.routine,
                expected_revision: RoutineRevision::FIRST,
                expected_due: due,
                following_due: None,
                scheduled_at: now,
                occurrence,
                history: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            admitted.occurrence.disposition,
            OccurrenceDisposition::Held {
                reason: hull_core::HoldReason::HumanControl,
            }
        );
        let task = admitted.occurrence.task.unwrap();
        let wake = admitted.occurrence.wake.unwrap();
        assert_eq!(admitted.receipt.task, Some(task));
        assert_eq!(
            persisted_count(&fixture.store, "tasks", "id", &task.to_string()),
            1
        );
        assert_eq!(
            persisted_count(&fixture.store, "wake_intents", "id", &wake.to_string()),
            1
        );
        assert!(matches!(
            fixture
                .store
                .claim_wake(CommandId::new(), project, wake, "routine-test", now, expiry,),
            Err(StoreError::HumanControlActive)
        ));
    }

    #[test]
    #[allow(clippy::too_many_lines)] // One integration test deliberately verifies the complete persisted graph and replay.
    fn run_now_preserves_caller_ids_and_exact_replay_survives_reopen() {
        let fixture = fixture();
        let original = fixture
            .store
            .run_routine_now(fixture.input.clone())
            .unwrap();
        assert!(original.newly_created);
        assert_eq!(
            fixture
                .store
                .routine_run_now_replay(&fixture.input)
                .unwrap(),
            Some(RunRoutineNowOutcome {
                newly_created: false,
                ..original.clone()
            })
        );
        assert_eq!(original.occurrence, fixture.input.occurrence);
        assert_eq!(original.receipt.task, fixture.input.occurrence.task);
        assert_eq!(
            original.receipt.queue_item,
            fixture.input.occurrence.obligation
        );

        for (table, column, id) in [
            (
                "tasks",
                "id",
                fixture.input.occurrence.task.unwrap().to_string(),
            ),
            (
                "queue_items",
                "id",
                fixture.input.occurrence.obligation.unwrap().to_string(),
            ),
            (
                "wake_intents",
                "id",
                fixture.input.occurrence.wake.unwrap().to_string(),
            ),
            (
                "routine_occurrences",
                "occurrence_id",
                fixture.input.occurrence.id.to_string(),
            ),
        ] {
            assert_eq!(persisted_count(&fixture.store, table, column, &id), 1);
        }
        assert_eq!(
            persisted_count(
                &fixture.store,
                "work_intents",
                "task_id",
                &fixture.input.occurrence.task.unwrap().to_string(),
            ),
            1
        );
        assert_eq!(
            persisted_count(
                &fixture.store,
                "work_execution_inputs",
                "task_id",
                &fixture.input.occurrence.task.unwrap().to_string(),
            ),
            1
        );
        let pinned_event_count: i64 = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT COUNT(*) FROM events
                         WHERE json_extract(payload,'$.aggregate.kind')='task'
                           AND json_extract(payload,'$.aggregate.id')=?1
                           AND json_extract(payload,'$.event.kind')='work_execution_input_pinned'",
                        [fixture.input.occurrence.task.unwrap().to_string()],
                        |row| row.get(0),
                    )
                    .map_err(StoreError::from)
            })
            .unwrap();
        assert_eq!(pinned_event_count, 1);
        let persisted_payload: String = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT artifact_json FROM work_execution_inputs WHERE task_id=?1",
                        [fixture.input.occurrence.task.unwrap().to_string()],
                        |row| row.get(0),
                    )
                    .map_err(StoreError::from)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<ArtifactRef>(&persisted_payload).unwrap(),
            fixture.payload
        );

        drop(fixture.store);
        let reopened = Store::open(&fixture.database).unwrap();
        let replayed = reopened.run_routine_now(fixture.input.clone()).unwrap();
        assert!(!replayed.newly_created);
        assert_eq!(replayed.receipt, original.receipt);
        assert_eq!(replayed.occurrence, original.occurrence);
        assert_eq!(
            persisted_count(
                &reopened,
                "routine_occurrences",
                "command_id",
                &fixture.input.command_id.to_string()
            ),
            1
        );
    }

    #[test]
    fn run_now_rejects_changed_payload_and_preexisting_caller_ids() {
        let fixture = fixture();
        let created = fixture
            .store
            .run_routine_now(fixture.input.clone())
            .unwrap();
        let mut changed = fixture.input.clone();
        changed.title.push('!');
        assert!(matches!(
            fixture.store.run_routine_now(changed),
            Err(StoreError::CommandPayloadConflict)
        ));

        let mut task_collision = fixture.input.clone();
        task_collision.command_id = CommandId::new();
        task_collision.occurrence.key = OccurrenceKey::RunNow {
            command: task_collision.command_id,
        };
        task_collision.occurrence.id = OccurrenceId::new();
        task_collision.occurrence.task = created.occurrence.task;
        task_collision.occurrence.obligation = Some(QueueItemId::new());
        task_collision.occurrence.wake = Some(WakeId::new());
        assert!(matches!(
            fixture.store.run_routine_now(task_collision),
            Err(StoreError::RoutineRunIdentifierConflict)
        ));

        let mut obligation_collision = fixture.input.clone();
        obligation_collision.command_id = CommandId::new();
        obligation_collision.occurrence.key = OccurrenceKey::RunNow {
            command: obligation_collision.command_id,
        };
        obligation_collision.occurrence.id = OccurrenceId::new();
        obligation_collision.occurrence.task = Some(TaskId::new());
        obligation_collision.occurrence.obligation = created.occurrence.obligation;
        obligation_collision.occurrence.wake = Some(WakeId::new());
        assert!(matches!(
            fixture.store.run_routine_now(obligation_collision),
            Err(StoreError::RoutineRunIdentifierConflict)
        ));

        let mut wake_collision = fixture.input.clone();
        wake_collision.command_id = CommandId::new();
        wake_collision.occurrence.key = OccurrenceKey::RunNow {
            command: wake_collision.command_id,
        };
        wake_collision.occurrence.id = OccurrenceId::new();
        wake_collision.occurrence.task = Some(TaskId::new());
        wake_collision.occurrence.obligation = Some(QueueItemId::new());
        wake_collision.occurrence.wake = created.occurrence.wake;
        assert!(matches!(
            fixture.store.run_routine_now(wake_collision),
            Err(StoreError::RoutineRunIdentifierConflict)
        ));

        let mut occurrence_collision = fixture.input.clone();
        occurrence_collision.command_id = CommandId::new();
        occurrence_collision.occurrence.key = OccurrenceKey::RunNow {
            command: occurrence_collision.command_id,
        };
        occurrence_collision.occurrence.id = created.occurrence.id;
        occurrence_collision.occurrence.task = Some(TaskId::new());
        occurrence_collision.occurrence.obligation = Some(QueueItemId::new());
        occurrence_collision.occurrence.wake = Some(WakeId::new());
        assert!(matches!(
            fixture.store.run_routine_now(occurrence_collision),
            Err(StoreError::RoutineRunIdentifierConflict)
        ));
    }

    #[test]
    fn run_now_rolls_back_every_write_when_receipt_insert_fails() {
        let fixture = fixture();
        fixture
            .store
            .with_connection(|connection| {
                connection
                    .execute_batch(
                        "CREATE TRIGGER fail_run_now_receipt
                         BEFORE INSERT ON receipts
                         BEGIN SELECT RAISE(ABORT,'injected receipt insert failure'); END;",
                    )
                    .map_err(StoreError::from)
            })
            .unwrap();

        assert!(
            fixture
                .store
                .run_routine_now(fixture.input.clone())
                .is_err()
        );
        for (table, column, id) in [
            (
                "tasks",
                "id",
                fixture.input.occurrence.task.unwrap().to_string(),
            ),
            (
                "queue_items",
                "id",
                fixture.input.occurrence.obligation.unwrap().to_string(),
            ),
            (
                "wake_intents",
                "id",
                fixture.input.occurrence.wake.unwrap().to_string(),
            ),
            (
                "routine_occurrences",
                "occurrence_id",
                fixture.input.occurrence.id.to_string(),
            ),
            (
                "routine_occurrences",
                "command_id",
                fixture.input.command_id.to_string(),
            ),
            (
                "work_intents",
                "task_id",
                fixture.input.occurrence.task.unwrap().to_string(),
            ),
            (
                "work_execution_inputs",
                "task_id",
                fixture.input.occurrence.task.unwrap().to_string(),
            ),
            (
                "receipts",
                "command_id",
                fixture.input.command_id.to_string(),
            ),
        ] {
            assert_eq!(persisted_count(&fixture.store, table, column, &id), 0);
        }
        let task_events: i64 = fixture
            .store
            .with_connection(|connection| {
                connection
                    .query_row(
                        "SELECT COUNT(*) FROM events
                         WHERE (json_extract(payload,'$.aggregate.kind')='task'
                                AND json_extract(payload,'$.aggregate.id')=?1)
                            OR (json_extract(payload,'$.aggregate.kind')='queue_item'
                                AND json_extract(payload,'$.aggregate.id')=?2)",
                        rusqlite::params![
                            fixture.input.occurrence.task.unwrap().to_string(),
                            fixture.input.occurrence.obligation.unwrap().to_string(),
                        ],
                        |row| row.get(0),
                    )
                    .map_err(StoreError::from)
            })
            .unwrap();
        assert_eq!(task_events, 0);

        fixture
            .store
            .with_connection(|connection| {
                connection
                    .execute_batch("DROP TRIGGER fail_run_now_receipt;")
                    .map_err(StoreError::from)
            })
            .unwrap();
        assert!(
            fixture
                .store
                .run_routine_now(fixture.input)
                .unwrap()
                .newly_created
        );
    }
}
