use super::occurrence_input::{
    validate_run_now_occurrence, validate_scheduled_occurrence_definition,
    validate_scheduled_occurrence_input,
};
use super::{
    AdmitScheduledOccurrenceInput, Store, StoreError, Timestamp, TransactionBehavior,
    decode_routine, load_routine, occurrence_disposition_label, routine_project,
    routine_task_title, timestamp_text, validate_routine_definition, validate_scope_parents,
    validate_seat_membership,
};
use hull_core::{Occurrence, OccurrenceDisposition, RoutineDefinition};
use rusqlite::{Transaction, params};

fn persist_routine_work(
    transaction: &Transaction<'_>,
    project: super::ProjectId,
    definition: &RoutineDefinition,
    occurrence: &Occurrence,
    title: &str,
) -> Result<(), StoreError> {
    let task = occurrence
        .task
        .ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
    let wake = occurrence
        .wake
        .ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
    let task = task.to_string();
    let project = project.to_string();
    let target = definition.target.to_string();
    let work = &definition.work;
    let scope = &definition.scope;

    // The task keeps its own copy, so a later routine edit leaves this task's instruction intact.
    let input = crate::work_creation::task_input_json(&[hull_core::Message::new(
        hull_core::MessageId::new(),
        hull_core::Role::User,
        vec![hull_core::ContentBlock::Text {
            text: work.instruction.clone(),
        }],
    )])?;
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title,owner,mission_id,slice_id,outcome,done_condition,input_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![task, project, title, target, scope.mission().map(|id| id.to_string()),
            scope.slice().map(|id| id.to_string()), work.outcome, work.done_condition,
            input],
    )?;
    transaction.execute(
        "INSERT INTO wake_intents(id,project_id,task_id,target_seat,state) VALUES(?1,?2,?3,?4,'pending')",
        params![wake.to_string(), project, task, target],
    )?;

    Ok(())
}

impl Store {
    /// Creates a `RunNow` occurrence, task, wake, and the task's copy of the instruction atomically.
    ///
    /// # Errors
    /// Returns an error if validation, caller ID uniqueness, revision checks, or any transactional
    /// write fails. All writes are rolled back together on failure.
    pub fn run_routine_now(
        &self,
        occurrence: Occurrence,
        project_scope: super::ProjectId,
    ) -> Result<Occurrence, StoreError> {
        let command = validate_run_now_occurrence(&occurrence)?;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, occurrence.routine)?;
            if project != project_scope {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let record = load_routine(&transaction, project, occurrence.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            if record.definition.revision != occurrence.routine_revision {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            let definition = record.definition;
            validate_scope_parents(&transaction, &definition.scope)?;
            validate_seat_membership(&transaction, project, definition.target)?;

            let task = occurrence.task.ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
            let wake = occurrence.wake.ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
            let identifiers_exist: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)
                     OR EXISTS(SELECT 1 FROM wake_intents WHERE id=?2)
                     OR EXISTS(SELECT 1 FROM routine_occurrences WHERE occurrence_id=?3)",
                rusqlite::params![
                    task.to_string(),
                    wake.to_string(),
                    occurrence.id.to_string(),
                ],
                |row| row.get(0),
            )?;
            if identifiers_exist {
                return Err(StoreError::Command(crate::CommandErrorKind::Conflict("a caller-supplied routine run identifier is already in use")));
            }

            let occurrence_json = serde_json::to_string(&occurrence)?;
            let now = Timestamp::now();
            transaction.execute(
                "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                 VALUES(?1,?2,?3,?4,?5,'pending',?6,?7,?8)",
                rusqlite::params![
                    project.to_string(),
                    occurrence.id.to_string(),
                    occurrence.routine.to_string(),
                    i64::try_from(occurrence.routine_revision.get()).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?,
                    serde_json::to_string(&occurrence.key)?,
                    command.to_string(),
                    occurrence_json,
                    timestamp_text(now),
                ],
            )?;

            let title = routine_task_title(&definition.work.outcome);
            persist_routine_work(&transaction, project, &definition, &occurrence, &title)?;
            transaction.commit()?;
            Ok(occurrence)
        })
    }

    /// Atomically admits one resolved scheduled occurrence and advances its pinned due projection.
    ///
    /// Runtime resolves civil time before calling this method.
    ///
    /// # Errors
    /// Returns an error if the due/revision CAS is stale, the occurrence is not a resolved scheduled
    /// run, an active occurrence already exists, or any linked write fails. All writes roll back.
    #[expect(
        clippy::too_many_lines,
        reason = "Due CAS, linked work, and history share one immediate transaction."
    )]
    pub fn admit_scheduled_occurrence(
        &self,
        input: AdmitScheduledOccurrenceInput,
        project_scope: super::ProjectId,
    ) -> Result<hull_core::Occurrence, StoreError> {
        validate_scheduled_occurrence_input(&input)?;
        let routine = input.occurrence.routine;
        let expected_revision = input.occurrence.routine_revision;

        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = project_scope;
            let record = {
                let mut statement = transaction.prepare(
                    "SELECT definition_json,deleted_at,project_id FROM routines WHERE routine_id=?1",
                )?;
                let mut rows = statement.query([routine.to_string()])?;
                let row = rows.next()?.ok_or(StoreError::Routine(crate::RoutineErrorKind::NotFound))?;
                let saved_project: String = row.get(2)?;
                if crate::parse_id::<super::ProjectId>(&saved_project)? != project {
                    return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
                }
                // The scoped lookup matched the canonical project ID.
                if saved_project != project.to_string() {
                    return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
                }
                let definition: String = row.get(0)?;
                let deleted_at: Option<String> = row.get(1)?;
                decode_routine(&transaction, project, routine, &definition, deleted_at.as_deref())?
            };
            if record.deleted_at.is_some() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            let definition = &record.definition;
            if definition.revision != expected_revision
                || !definition.enabled
                || definition.next_due.as_ref() != Some(&input.expected_due)
            {
                return Err(StoreError::Command(crate::CommandErrorKind::RevisionConflict));
            }
            validate_scheduled_occurrence_definition(&input, definition)?;
            validate_scope_parents(&transaction, &definition.scope)?;
            validate_seat_membership(&transaction, project, definition.target)?;

            let mut occurrence = input.occurrence;
            if occurrence.disposition == OccurrenceDisposition::Pending
                && transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM routine_occurrences
                     WHERE project_id=?1 AND routine_id=?2
                       AND disposition IN ('pending','running','interrupted'))",
                    params![project.to_string(), routine.to_string()],
                    |row| row.get::<_, bool>(0),
                )?
            {
                occurrence.disposition = OccurrenceDisposition::Held {
                    reason: hull_core::HoldReason::ActiveOccurrence,
                };
                occurrence.task = None;
                occurrence.wake = None;
            }
            let creates_work = occurrence.disposition == OccurrenceDisposition::Pending;
            let task = occurrence.task;
            let wake = occurrence.wake;
            if creates_work {
                let (Some(task), Some(wake)) = (task, wake) else {
                    return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
                };
                let identifiers_exist: bool = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)
                         OR EXISTS(SELECT 1 FROM wake_intents WHERE id=?2)
                         OR EXISTS(SELECT 1 FROM routine_occurrences WHERE occurrence_id=?3)",
                    params![task.to_string(), wake.to_string(), occurrence.id.to_string()],
                    |row| row.get(0),
                )?;
                if identifiers_exist {
                    return Err(StoreError::Command(crate::CommandErrorKind::Conflict("a caller-supplied routine run identifier is already in use")));
                }
            } else if occurrence.task.is_some()
                || occurrence.wake.is_some()
            {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }

            let mut advanced = record.definition;
            advanced.next_due = input.following_due;
            validate_routine_definition(&advanced)?;
            let project_id = project.to_string();
            let routine_id = routine.to_string();
            let created_at = timestamp_text(occurrence.created_at);
            transaction.execute(
                "UPDATE routines SET definition_json=?2,updated_at=?3 WHERE routine_id=?1",
                params![
                    routine_id,
                    serde_json::to_string(&advanced)?,
                    created_at,
                ],
            )?;

            let revision = i64::try_from(expected_revision.get())
                .map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?;
            let mut insert_occurrence = transaction.prepare(
                "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'scheduled:'||?2,?7,?8)",
            )?;
            for row in std::iter::once(&occurrence).chain(&input.history) {
                insert_occurrence.execute(params![
                    project_id,
                    row.id.to_string(),
                    routine_id,
                    revision,
                    serde_json::to_string(&row.key)?,
                    occurrence_disposition_label(&row.disposition),
                    serde_json::to_string(row)?,
                    created_at,
                ])?;
            }
            drop(insert_occurrence);

            if creates_work {
                let title = routine_task_title(&advanced.work.outcome);
                persist_routine_work(
                    &transaction,
                    project,
                    &advanced,
                    &occurrence,
                    &title,
                )?;
            }
            transaction.commit()?;
            Ok(occurrence)
        })
    }
}
