use super::occurrence_input::{
    validate_run_now_occurrence, validate_scheduled_occurrence_definition,
    validate_scheduled_occurrence_input,
};
use super::{
    AdmitScheduledOccurrenceInput, Store, StoreError, Timestamp, TransactionBehavior,
    decode_routine, has_unfinished_occurrence, load_routine, routine_project, routine_task_title,
    timestamp_text, validate_routine_definition, validate_scope_parents, validate_seat_membership,
};
use hull_core::{Occurrence, RoutineDefinition};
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
    let task = task.to_string();
    let project = project.to_string();
    let target = definition.target.to_string();
    let work = &definition.work;
    let scope = &definition.scope;

    // The task keeps its own copy, so a later routine edit leaves this task's instruction intact.
    // Bare, the instruction reads as something just typed, and the seat reports the run as still due.
    let message = hull_core::Message::from_text(
        hull_core::Role::User,
        format!("This is your routine running now:\n\n{}", work.instruction),
    )
    .with_display_text(work.instruction.clone());
    let input = crate::work_creation::task_input_json(std::slice::from_ref(&message))?;
    transaction.execute(
        "INSERT INTO tasks(id,project_id,title,delivery_requested,owner,mission_id,outcome,done_condition,input_json)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![task, project, title, definition.report_requested, target, scope.mission().map(|id| id.to_string()), work.outcome, work.done_condition,
            input],
    )?;
    // The run is an assignment waiting for its seat, delivered like any queued message.
    transaction.execute(
        "INSERT INTO pending_messages(id,seat_id,task_id,from_seat,from_name,text,created_at,message_json,context)
         VALUES(?1,?2,?3,?2,(SELECT name FROM seats WHERE id=?2),'',?4,?5,'{\"kind\":\"routine\"}')",
        params![message.id().to_string(), target, task, timestamp_text(occurrence.created_at), serde_json::to_string(&message)?],
    )?;

    Ok(())
}

fn ensure_occurrence_identifiers_available(
    transaction: &Transaction<'_>,
    occurrence: &Occurrence,
) -> Result<(), StoreError> {
    let task = occurrence
        .task
        .ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
    let identifiers_exist: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)
             OR EXISTS(SELECT 1 FROM routine_occurrences WHERE occurrence_id=?2)",
        params![task.to_string(), occurrence.id.to_string()],
        |row| row.get(0),
    )?;
    if identifiers_exist {
        return Err(StoreError::Command(crate::CommandErrorKind::Conflict(
            "a caller-supplied routine run identifier is already in use",
        )));
    }
    Ok(())
}

fn persist_occurrence(
    transaction: &Transaction<'_>,
    project: super::ProjectId,
    occurrence: &Occurrence,
    command: &str,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO routine_occurrences(project_id,occurrence_id,routine_id,revision,occurrence_key_json,disposition,command_id,occurrence_json,created_at)
         VALUES(?1,?2,?3,?4,?5,'pending',?6,?7,?8)",
        params![
            project.to_string(),
            occurrence.id.to_string(),
            occurrence.routine.to_string(),
            i64::try_from(occurrence.routine_revision.get()).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?,
            serde_json::to_string(&occurrence.key)?,
            command,
            serde_json::to_string(occurrence)?,
            timestamp_text(occurrence.created_at),
        ],
    )?;
    Ok(())
}

impl Store {
    /// Creates a `RunNow` occurrence, task, queued assignment, and the task's copy of the instruction atomically.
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
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, occurrence.routine)?;
            if project != project_scope {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            let record = load_routine(&transaction, project, occurrence.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            if record.definition.revision != occurrence.routine_revision {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            let definition = record.definition;
            if matches!(
                definition.recurrence,
                hull_core::Recurrence::Interval { .. }
            ) && definition.next_due.is_none()
            {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            validate_scope_parents(&transaction, &definition.scope)?;
            validate_seat_membership(&transaction, project, definition.target)?;

            // Identifier reuse is reported first, even while another run is active.
            ensure_occurrence_identifiers_available(&transaction, &occurrence)?;
            if record.has_active_manual_run {
                return Err(StoreError::Command(crate::CommandErrorKind::Conflict(
                    "this routine is already queued or running",
                )));
            }
            persist_occurrence(&transaction, project, &occurrence, &command.to_string())?;

            let title = routine_task_title(&definition.work.outcome);
            persist_routine_work(&transaction, project, &definition, &occurrence, &title)?;
            transaction.commit()?;
            Ok(occurrence)
        })
    }

    /// Atomically advances the routine's next due time and starts the given run, if any.
    ///
    /// Runtime resolves civil time before calling this method. Returns the started run, or `None`
    /// when none was given or another run of this routine is still active.
    ///
    /// # Errors
    /// Returns an error if the due/revision CAS is stale, the run is not a resolved scheduled run,
    /// or any linked write fails. All writes roll back.
    #[expect(
        clippy::too_many_lines,
        reason = "Due CAS and linked work share one immediate transaction."
    )]
    pub fn admit_scheduled_occurrence(
        &self,
        input: AdmitScheduledOccurrenceInput,
        project_scope: super::ProjectId,
    ) -> Result<Option<hull_core::Occurrence>, StoreError> {
        validate_scheduled_occurrence_input(&input)?;
        let (routine, expected_revision) = input.expected_due.nominal.routine_revision();
        let now = Timestamp::now();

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

            // A run that is still active keeps this time from starting a second one.
            let has_unfinished_occurrence = has_unfinished_occurrence(&transaction, project, routine)?;
            let occurrence = input.occurrence.filter(|_| !has_unfinished_occurrence);

            let mut advanced = record.definition;
            advanced.next_due = input.following_due;
            if let hull_core::Recurrence::Interval { limit, .. } = advanced.recurrence {
                // Overlapping slots and manual runs do not consume a scheduled run.
                if occurrence.is_some() {
                    advanced.runs_started = advanced.runs_started.checked_add(1)
                        .ok_or(StoreError::Routine(crate::RoutineErrorKind::Invalid))?;
                    if limit == hull_core::IntervalLimit::Runs(advanced.runs_started) {
                        advanced.next_due = None;
                    }
                }
                if advanced.next_due.is_none() {
                    advanced.enabled = false;
                }
            }
            validate_routine_definition(&advanced)?;
            transaction.execute(
                "UPDATE routines SET definition_json=?2,updated_at=?3 WHERE routine_id=?1",
                params![
                    routine.to_string(),
                    serde_json::to_string(&advanced)?,
                    timestamp_text(now),
                ],
            )?;

            if let Some(occurrence) = &occurrence {
                ensure_occurrence_identifiers_available(&transaction, occurrence)?;
                persist_occurrence(
                    &transaction,
                    project,
                    occurrence,
                    &format!("scheduled:{}", occurrence.id),
                )?;
                let title = routine_task_title(&advanced.work.outcome);
                persist_routine_work(&transaction, project, &advanced, occurrence, &title)?;
            }
            transaction.commit()?;
            Ok(occurrence)
        })
    }
}
