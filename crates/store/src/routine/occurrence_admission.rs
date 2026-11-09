use super::occurrence_input::{
    validate_run_now_occurrence, validate_scheduled_occurrence_definition,
    validate_scheduled_occurrence_input,
};
use super::{
    Actor, AdmitScheduledOccurrenceInput, AggregateId, DomainEvent, RunRoutineNowInput, Store,
    StoreError, Timestamp, TransactionBehavior, append_event, load_routine,
    occurrence_disposition_label, routine_project, routine_task_title, timestamp_text,
    validate_routine_definition, validate_scope_parents, validate_seat_membership,
};
use hull_core::{CommandId, Occurrence, OccurrenceDisposition, RoutineDefinition};
use rusqlite::{OptionalExtension, Transaction, params};

fn persist_routine_work(
    transaction: &Transaction<'_>,
    project: super::ProjectId,
    definition: &RoutineDefinition,
    occurrence: &Occurrence,
    title: &str,
    command_id: CommandId,
    actor: Actor,
) -> Result<(), StoreError> {
    let task = occurrence.task.ok_or(StoreError::InvalidRoutine)?;
    let obligation = occurrence.obligation.ok_or(StoreError::InvalidRoutine)?;
    let wake = occurrence.wake.ok_or(StoreError::InvalidRoutine)?;
    let work = &definition.work;
    let scope = &definition.scope;
    let payload = work.payload.clone();

    transaction.execute(
        "INSERT INTO tasks(id,project_id,title) VALUES(?1,?2,?3)",
        params![task.to_string(), project.to_string(), title],
    )?;
    transaction.execute(
        "INSERT INTO queue_items(id,task_id,owner,state) VALUES(?1,?2,?3,'pending')",
        params![
            obligation.to_string(),
            task.to_string(),
            definition.target.to_string()
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_intents(task_id,project_id,mission_id,slice_id,outcome,done_condition,source_revision_json,revision)
         VALUES(?1,?2,?3,?4,?5,?6,?7,1)",
        params![
            task.to_string(),
            project.to_string(),
            scope.mission().map(|id| id.to_string()),
            scope.slice().map(|id| id.to_string()),
            work.outcome,
            work.done_condition,
            serde_json::to_string(&Some(work.source_revision.clone()))?,
        ],
    )?;
    transaction.execute(
        "INSERT INTO work_execution_inputs(task_id,project_id,revision,artifact_json) VALUES(?1,?2,1,?3)",
        params![task.to_string(), project.to_string(), serde_json::to_string(&payload)?],
    )?;
    transaction.execute(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
        params![wake.to_string(), project.to_string(), task.to_string(), definition.target.to_string()],
    )?;

    append_routine_work_events(
        transaction,
        definition,
        occurrence,
        title,
        command_id,
        actor,
    )
}

fn append_routine_work_events(
    transaction: &Transaction<'_>,
    definition: &RoutineDefinition,
    occurrence: &Occurrence,
    title: &str,
    command_id: CommandId,
    actor: Actor,
) -> Result<(), StoreError> {
    let task = occurrence.task.ok_or(StoreError::InvalidRoutine)?;
    let obligation = occurrence.obligation.ok_or(StoreError::InvalidRoutine)?;
    let wake = occurrence.wake.ok_or(StoreError::InvalidRoutine)?;
    let scope = &definition.scope;
    let work = &definition.work;
    let payload = work.payload.clone();

    append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        1,
        command_id,
        actor,
        DomainEvent::TaskCreated {
            task,
            title: title.to_owned(),
        },
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::QueueItem(obligation),
        1,
        command_id,
        actor,
        DomainEvent::QueueItemCreated {
            task,
            item: obligation,
            owner: definition.target,
            predecessor: None,
        },
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        2,
        command_id,
        actor,
        DomainEvent::WorkIntentRecorded {
            task,
            outcome: work.outcome.clone(),
            done_condition: work.done_condition.clone(),
            source_revision: Some(work.source_revision.clone()),
        },
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        3,
        command_id,
        actor,
        DomainEvent::WorkExecutionInputPinned {
            task,
            revision: 1,
            artifact: payload,
        },
    )?;
    append_event(
        transaction,
        scope,
        AggregateId::Task(task),
        4,
        command_id,
        actor,
        DomainEvent::WakeRequested { wake, task },
    )?;
    Ok(())
}

impl Store {
    /// Creates a `RunNow` occurrence, task, obligation, wake, and pinned execution input atomically.
    ///
    /// Runtime must verify the authored payload artifact before calling this method.
    ///
    /// # Errors
    /// Returns an error if validation, caller ID uniqueness, revision checks, or any transactional
    /// write fails. All writes are rolled back together on failure.
    #[allow(clippy::needless_pass_by_value)] // Commands are immutable owned retry payloads.
    #[allow(clippy::too_many_lines)] // The Immediate transaction is intentionally kept as one atomic unit.
    pub fn run_routine_now(
        &self,
        input: RunRoutineNowInput,
        project_scope: super::ProjectId,
    ) -> Result<hull_core::Occurrence, StoreError> {
        validate_run_now_occurrence(&input)?;
        if input.title.trim().is_empty() || input.title.chars().count() > 256 {
            return Err(StoreError::InvalidRoutine);
        }

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, input.routine)?;
            if project != project_scope {
                return Err(StoreError::ProjectNotFound);
            }
            let record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::RoutineNotFound);
            }
            if record.definition.revision != input.expected_revision {
                return Err(StoreError::RevisionConflict);
            }
            let definition = record.definition;
            validate_scope_parents(&transaction, &definition.scope)?;
            validate_seat_membership(&transaction, project, definition.target)?;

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

            let occurrence_json = serde_json::to_string(&input.occurrence)?;
            let now = Timestamp::now();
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

            persist_routine_work(
                &transaction,
                project,
                &definition,
                &input.occurrence,
                &input.title,
                input.command_id,
                Actor::User,
            )?;
            transaction.commit()?;
            Ok(input.occurrence)
        })
    }

    /// Atomically admits one resolved scheduled occurrence and advances its pinned due projection.
    ///
    /// Runtime resolves civil time and verifies the authored payload before calling this method.
    ///
    /// # Errors
    /// Returns an error if the due/revision CAS is stale, the occurrence is not a resolved scheduled
    /// run, an active occurrence already exists, or any linked write fails. All writes roll back.
    #[allow(clippy::needless_pass_by_value)] // Commands are immutable owned retry payloads.
    #[allow(clippy::too_many_lines)] // Due CAS, linked work, and history share one Immediate transaction.
    pub fn admit_scheduled_occurrence(
        &self,
        input: AdmitScheduledOccurrenceInput,
        project_scope: super::ProjectId,
    ) -> Result<hull_core::Occurrence, StoreError> {
        validate_scheduled_occurrence_input(&input)?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, input.routine)?;
            if project != project_scope {
                return Err(StoreError::ProjectNotFound);
            }
            let key_json = serde_json::to_string(&input.occurrence.key)?;
            let existing: Option<String> = transaction
                .query_row(
                    "SELECT occurrence_json FROM routine_occurrences
                     WHERE project_id=?1 AND occurrence_key_json=?2",
                    params![project.to_string(), key_json],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(occurrence_json) = existing {
                let occurrence: hull_core::Occurrence = serde_json::from_str(&occurrence_json)?;
                if occurrence.routine != input.routine
                    || occurrence.routine_revision != input.expected_revision
                    || occurrence.key != input.occurrence.key
                {
                    return Err(StoreError::RoutineRunIdentifierConflict);
                }
                transaction.commit()?;
                return Ok(occurrence);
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
            let control_blocked: bool = transaction.query_row(
                "SELECT
                    EXISTS(
                        SELECT 1 FROM seat_control_sessions
                        WHERE project_id=?1 AND seat_id=?2
                          AND outcome IN ('pending','acquired')
                    )
                    OR EXISTS(
                        SELECT 1 FROM seat_delivery_controls
                        WHERE project_id=?1 AND seat_id=?2 AND desired_policy='paused'
                    )",
                params![project.to_string(), definition.target.to_string()],
                |row| row.get(0),
            )?;
            let mut occurrence = input.occurrence.clone();
            if active && occurrence.disposition == OccurrenceDisposition::Pending {
                occurrence.disposition = OccurrenceDisposition::Held {
                    reason: hull_core::HoldReason::ActiveOccurrence,
                };
                occurrence.task = None;
                occurrence.obligation = None;
                occurrence.wake = None;
            } else if control_blocked && occurrence.disposition == OccurrenceDisposition::Pending {
                // Keep the linked wake pending while this seat's control request protects it.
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

            if creates_work {
                let title = routine_task_title(&definition.work.outcome);
                persist_routine_work(
                    &transaction,
                    project,
                    definition,
                    &occurrence,
                    &title,
                    input.command_id,
                    Actor::System,
                )?;
            }
            transaction.commit()?;
            Ok(occurrence)
        })
    }
}
