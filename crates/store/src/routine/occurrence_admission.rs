use super::occurrence_input::{
    run_now_payload_hash, scheduled_occurrence_payload_hash, validate_run_now_occurrence,
    validate_scheduled_occurrence_definition, validate_scheduled_occurrence_input,
};
use super::{
    Actor, AdmitScheduledOccurrenceInput, AdmitScheduledOccurrenceOutcome, AggregateId,
    CommitReceipt, DomainEvent, RunRoutineNowInput, RunRoutineNowOutcome, Store, StoreError,
    Timestamp, TransactionBehavior, append_event, load_routine, occurrence_disposition_label,
    parse_id, replay_receipt, routine_project, routine_task_title, save_receipt, timestamp_text,
    validate_routine_definition, validate_scope_parents, validate_seat_membership,
};
use crate::ProjectOperationRef;
use hull_core::OccurrenceDisposition;
use rusqlite::{OptionalExtension, params};

impl Store {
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
        operation: &ProjectOperationRef,
    ) -> Result<RunRoutineNowOutcome, StoreError> {
        let _operation_use = operation.enter(self, operation.project())?;
        let hash = run_now_payload_hash(&input)?;
        validate_run_now_occurrence(&input)?;
        if input.title.trim().is_empty() || input.title.chars().count() > 256 {
            return Err(StoreError::InvalidRoutine);
        }

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let receipt_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(project) = receipt_project
                && parse_id::<super::ProjectId>(&project)? != operation.project()
            {
                return Err(StoreError::InvalidOperationPermit);
            }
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
            if project != operation.project() {
                return Err(StoreError::InvalidOperationPermit);
            }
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
    #[allow(clippy::needless_pass_by_value)] // Commands are immutable owned retry payloads.
    #[allow(clippy::too_many_lines)] // Due CAS, linked work, history and receipt share one Immediate transaction.
    pub fn admit_scheduled_occurrence(
        &self,
        input: AdmitScheduledOccurrenceInput,
        operation: &ProjectOperationRef,
    ) -> Result<AdmitScheduledOccurrenceOutcome, StoreError> {
        let _operation_use = operation.enter(self, operation.project())?;
        let hash = scheduled_occurrence_payload_hash(&input)?;
        validate_scheduled_occurrence_input(&input)?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let receipt_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(project) = receipt_project
                && parse_id::<super::ProjectId>(&project)? != operation.project()
            {
                return Err(StoreError::InvalidOperationPermit);
            }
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
            if project != operation.project() {
                return Err(StoreError::InvalidOperationPermit);
            }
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
            let human_control = match super::super::ensure_no_project_human_control(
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
            let project = routine_project(&transaction, input.routine)?;
            let receipt_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(receipt_project) = receipt_project
                && parse_id::<super::ProjectId>(&receipt_project)? != project
            {
                return Err(StoreError::CommandPayloadConflict);
            }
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
            let project = routine_project(&transaction, input.routine)?;
            let receipt_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM routine_occurrences WHERE command_id=?1",
                    [input.command_id.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(receipt_project) = receipt_project
                && parse_id::<super::ProjectId>(&receipt_project)? != project
            {
                return Err(StoreError::CommandPayloadConflict);
            }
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
