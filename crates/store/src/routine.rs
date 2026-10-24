use super::{
    Actor, AggregateId, CommitReceipt, DomainEvent, ProjectId, Store, StoreError, Timestamp,
    TransactionBehavior, append_event, next_aggregate_version, parse_id, payload_hash,
    replay_receipt, save_receipt, validate_project_exists, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{
    OccurrenceDisposition, OccurrenceKey, OccurrenceTiming, RoutineDefinition, RoutineId,
    RoutineRevision,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

const MAX_ROUTINE_LIST_LIMIT: usize = 200;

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
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RoutineListPage {
    pub routines: Vec<RoutineListItem>,
    pub next_offset: Option<usize>,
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
                    i64::try_from(input.definition.revision.get()).map_err(|_| StoreError::LimitExceeded)?,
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
                    i64::try_from(input.definition.revision.get()).map_err(|_| StoreError::LimitExceeded)?,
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
                    i64::try_from(input.definition.revision.get()).map_err(|_| StoreError::LimitExceeded)?,
                    serde_json::to_string(&input.definition)?,
                    timestamp_text(now),
                    i64::try_from(input.expected_revision.get()).map_err(|_| StoreError::LimitExceeded)?,
                ],
            )?;
            transaction.execute(
                "INSERT INTO routine_revisions(project_id,routine_id,revision,definition_json,changed_at,change_kind)
                 VALUES(?1,?2,?3,?4,?5,'revision_created')",
                params![
                    input.definition.scope.project().to_string(),
                    input.routine.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|_| StoreError::LimitExceeded)?,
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
                        .map_err(|_| StoreError::LimitExceeded)?,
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
                        .map_err(|_| StoreError::LimitExceeded)?,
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
        let query_limit = i64::try_from(limit + 1).map_err(|_| StoreError::LimitExceeded)?;
        let query_offset = i64::try_from(offset).map_err(|_| StoreError::LimitExceeded)?;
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
                    i64::try_from(input.expected_revision.get()).map_err(|_| StoreError::LimitExceeded)?,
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
        .map_err(|_| StoreError::InvalidRoutine)
}

fn validate_routine_definition(definition: &RoutineDefinition) -> Result<(), StoreError> {
    definition
        .validate()
        .map_err(|_| StoreError::InvalidRoutine)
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
        .map_err(|_| StoreError::MalformedRecord)
}

fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp.as_utc().to_rfc3339()
}

pub(super) fn migrate(connection: &mut rusqlite::Connection) -> Result<(), StoreError> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= 21 {
        return Ok(());
    }
    if version != 20 {
        return Err(StoreError::MalformedRecord);
    }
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{
        ArtifactRef, CommandId, ContentHash, MissedRunPolicy, NextDue,
        NominalScheduledOccurrenceKey, Occurrence, OccurrenceId, ProjectId, ProjectRelativePath,
        QueueItemId, Recurrence, RoutineDefinition, RoutineRevision, Scope, SeatId, SourceRevision,
        TaskId, WakeId,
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
