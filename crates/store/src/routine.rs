mod reads;

type ChatCaller = (RunId, hull_core::AttemptId, SeatId);

use super::{
    ProjectId, Store, StoreError, Timestamp, TransactionBehavior, parse_id, parse_timestamp,
    validate_project_exists, validate_scope_parents, validate_seat_membership,
};
use hull_core::{
    AdmitScheduledOccurrenceInput, CreateRoutineInput, DeleteOwnRoutineInput, DeleteRoutineInput,
    EditRoutineInput, Occurrence, OccurrenceDisposition, OccurrenceFailureReason,
    RoutineDefinition, RoutineId, RoutineLastRun, RoutineLastRunState, RoutineListItem,
    RoutineListPage, RoutineRevision, RoutineSchedulerPage, RunId, RunState, SeatId,
    SetRoutinePausedInput, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, params};

mod occurrence_admission;
pub(super) mod occurrence_input;

const MAX_ROUTINE_LIST_LIMIT: usize = 200;

pub(super) fn occurrence_started(
    transaction: &Transaction<'_>,
    project: ProjectId,
    task: TaskId,
    run: RunId,
    at: Timestamp,
) -> Result<Option<RoutineId>, StoreError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT occurrence_id,occurrence_json FROM routine_occurrences
             WHERE project_id=?1 AND json_extract(occurrence_json,'$.task')=?2",
            params![project.to_string(), task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, json)) = row else {
        return Ok(None);
    };
    let mut occurrence: Occurrence = serde_json::from_str(&json)?;
    if occurrence.task != Some(task) {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    match &occurrence.disposition {
        OccurrenceDisposition::Pending | OccurrenceDisposition::Interrupted
            if occurrence.run.is_none_or(|previous| previous == run) => {}
        // The occurrence has had its run. A later one continues the task, such as after the user
        // answers its question, and leaves what the occurrence recorded as it is.
        OccurrenceDisposition::Interrupted
        | OccurrenceDisposition::Completed
        | OccurrenceDisposition::Cancelled
        | OccurrenceDisposition::Failed { .. } => return Ok(Some(occurrence.routine)),
        _ => return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition)),
    }
    occurrence.run = Some(run);
    occurrence.started_at.get_or_insert(at);
    occurrence.disposition = OccurrenceDisposition::Running;
    persist_occurrence_transition(transaction, &id, &occurrence)?;
    Ok(Some(occurrence.routine))
}

pub(super) fn occurrence_run_transition(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
    state: RunState,
    at: Timestamp,
) -> Result<(), StoreError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT occurrence_id,occurrence_json FROM routine_occurrences
             WHERE project_id=?1 AND json_extract(occurrence_json,'$.run')=?2",
            params![project.to_string(), run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, json)) = row else {
        return Ok(());
    };
    let mut occurrence: Occurrence = serde_json::from_str(&json)?;
    if occurrence.run != Some(run) {
        return Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        ));
    }
    match state {
        RunState::Running => return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition)),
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
    }
    persist_occurrence_transition(transaction, &id, &occurrence)
}

fn persist_occurrence_transition(
    transaction: &Transaction<'_>,
    occurrence_id: &str,
    occurrence: &Occurrence,
) -> Result<(), StoreError> {
    occurrence.validate().map_err(|source| {
        StoreError::caused(
            StoreError::Persistence(crate::PersistenceError::MalformedRecord),
            source,
        )
    })?;
    let next_label = occurrence_disposition_label(&occurrence.disposition);
    transaction.execute(
        "UPDATE routine_occurrences SET disposition=?2,occurrence_json=?3
         WHERE occurrence_id=?1",
        params![
            occurrence_id,
            next_label,
            serde_json::to_string(occurrence)?,
        ],
    )?;
    Ok(())
}

#[derive(Clone, Copy)]
enum RoutineCreationAuthority {
    User,
    Seat { run: RunId, seat: SeatId },
}

impl Store {
    /// Persists a routine's first immutable definition revision.
    ///
    /// # Errors
    /// Returns an error if validation or persistence fails.
    pub fn create_routine(&self, input: CreateRoutineInput) -> Result<(), StoreError> {
        self.create_routine_inner(input, RoutineCreationAuthority::User)
            .map(|_| ())
    }

    /// Persists a routine created by a project member's live run and returns its committed definition.
    ///
    /// # Errors
    /// Returns an error when the run owner or target membership is invalid, or persistence fails.
    pub fn create_routine_for_seat(
        &self,
        input: CreateRoutineInput,
        run: RunId,
        seat: SeatId,
    ) -> Result<RoutineDefinition, StoreError> {
        self.create_routine_inner(input, RoutineCreationAuthority::Seat { run, seat })
    }

    fn create_routine_inner(
        &self,
        mut input: CreateRoutineInput,
        authority: RoutineCreationAuthority,
    ) -> Result<RoutineDefinition, StoreError> {
        if !input.definition.enabled {
            if !matches!(authority, RoutineCreationAuthority::User)
                || !input.definition.paused_ranges.is_empty()
                || matches!(input.definition.recurrence, hull_core::Recurrence::OneOff { at } if at <= input.scheduled_at)
            {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            input.definition.paused_ranges.push(hull_core::PausedRange {
                paused_at: input.scheduled_at,
                resumed_at: None,
            });
        }
        if input.definition.recurrence.repeats() && input.definition.next_due.is_none() {
            return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
        }
        validate_routine_definition(&input.definition)?;
        let project = input.definition.scope.project();
        self.with_connection(|connection| {
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let RoutineCreationAuthority::Seat { run, seat } = authority {
                super::runs::validate_live_run_owner(&transaction, run, seat)?;
                if input.definition.report_requested
                    && !run_serves_requested_delivery(&transaction, run)?
                {
                    return Err(StoreError::Routine(
                        crate::RoutineErrorKind::ReportNotRequested,
                    ));
                }
            }
            if input.definition.revision != RoutineRevision::FIRST || input.definition.runs_started != 0 {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            validate_scope_parents(&transaction, &input.definition.scope)?;
            validate_seat_membership(&transaction, project, input.definition.target)?;
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM routines WHERE project_id=?1 AND routine_id=?2)",
                params![project.to_string(), input.definition.id.to_string()],
                |row| row.get(0),
            )?;
            if exists {
                return Err(StoreError::Command(crate::CommandErrorKind::Conflict("routine ID already exists")));
            }
            let encoded = serde_json::to_string(&input.definition)?;
            let now = Timestamp::now();
            transaction.execute(
                "INSERT INTO routines(project_id,routine_id,revision,definition_json,deleted_at,updated_at)
                 VALUES(?1,?2,?3,?4,NULL,?5)",
                params![
                    project.to_string(),
                    input.definition.id.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| StoreError::caused(StoreError::Read(crate::ReadErrorKind::LimitExceeded), source))?,
                    encoded,
                    timestamp_text(now),
                ],
            )?;
            transaction.commit()?;
            Ok(input.definition)
        })
    }

    /// Appends a new immutable revision while preserving prior routine history.
    ///
    /// # Errors
    /// Returns an error if validation, revision checks, or persistence fails.
    pub fn edit_routine(&self, input: EditRoutineInput) -> Result<(), StoreError> {
        self.edit_routine_inner(input, None)
    }

    /// Apply a Hull chat edit without transferring the routine to another seat.
    ///
    /// # Errors
    /// Refuses stale callers, archived projects, concurrent edits and changed ownership.
    pub fn edit_routine_from_chat(
        &self,
        input: EditRoutineInput,
        caller: ChatCaller,
    ) -> Result<(), StoreError> {
        self.edit_routine_inner(input, Some(caller))
    }

    fn edit_routine_inner(
        &self,
        mut input: EditRoutineInput,
        caller: Option<ChatCaller>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if input.definition.id != input.routine
                || input.definition.revision
                    != input
                        .expected_revision
                        .next()
                        .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?
            {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            let current = load_routine(
                &transaction,
                input.definition.scope.project(),
                input.routine,
            )?;
            if let Some(caller) = caller {
                self.check_chat_caller(&transaction, input.definition.scope.project(), caller)?;
                if current.definition.target != input.definition.target
                    || current.definition.scope != input.definition.scope
                {
                    return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
                }
            }
            // Scheduling does not change the edit revision. Reject an editor snapshot that
            // would wind progress back after a concurrent admission.
            if current.definition.revision != input.expected_revision
                || current.definition.next_due != input.expected_due
                || current.definition.paused_ranges != input.definition.paused_ranges
                || input.definition.runs_started != current.definition.runs_started
            {
                return Err(StoreError::Command(
                    crate::CommandErrorKind::RevisionConflict,
                ));
            }
            // A title or instruction edit must not put a previously skipped slot back on the calendar.
            if (input.definition.recurrence.repeats() || input.expected_due.is_none())
                && current
                    .definition
                    .recurrence
                    .same_cadence(&input.definition.recurrence)
                && (current.definition.recurrence == input.definition.recurrence
                    || input.expected_due.is_some())
            {
                input.definition.next_due = input.expected_due;
                if let Some(due) = &mut input.definition.next_due {
                    match &mut due.nominal {
                        hull_core::NominalScheduledOccurrenceKey::OneOff { revision, .. }
                        | hull_core::NominalScheduledOccurrenceKey::Recurring {
                            revision, ..
                        } => *revision = input.definition.revision,
                    }
                    match input.definition.recurrence.limit() {
                        hull_core::IntervalLimit::Runs(n) if n <= input.definition.runs_started => {
                            input.definition.next_due = None
                        }
                        hull_core::IntervalLimit::Until(end)
                            if due.resolved_at.is_some_and(|at| at > end) =>
                        {
                            input.definition.next_due = None
                        }
                        _ => (),
                    }
                }
            }
            if input.definition.recurrence.repeats()
                || current.definition.recurrence != input.definition.recurrence
            {
                input.definition.enabled = input.definition.next_due.is_some()
                    && !current
                        .definition
                        .paused_ranges
                        .last()
                        .is_some_and(|range| range.resumed_at.is_none());
            }
            validate_routine_definition(&input.definition)?;
            if current.deleted_at.is_some() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            if current.definition.scope.project() != input.definition.scope.project() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            validate_scope_parents(&transaction, &input.definition.scope)?;
            validate_seat_membership(
                &transaction,
                input.definition.scope.project(),
                input.definition.target,
            )?;
            let now = Timestamp::now();
            transaction.execute(
                "UPDATE routines SET revision=?2,definition_json=?3,updated_at=?4
                 WHERE routine_id=?1",
                params![
                    input.routine.to_string(),
                    i64::try_from(input.definition.revision.get()).map_err(|source| {
                        StoreError::caused(
                            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                            source,
                        )
                    })?,
                    serde_json::to_string(&input.definition)?,
                    timestamp_text(now),
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Pauses or resumes future scheduling without changing the immutable definition revision.
    ///
    /// # Errors
    /// Returns an error if the routine is missing, or persistence fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Pause changes are submitted as one owned Store command."
    )]
    pub fn set_routine_paused(&self, input: SetRoutinePausedInput) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, input.routine)?;
            let mut record = load_routine(&transaction, project, input.routine)?;
            if record.deleted_at.is_some() {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            if !input.paused
                && record.definition.recurrence.repeats()
                && record.definition.next_due.is_none()
            {
                return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
            }
            if record.definition.enabled != input.paused {
                transaction.commit()?;
                return Ok(());
            }
            if input.paused {
                record.definition.enabled = false;
                record
                    .definition
                    .paused_ranges
                    .push(hull_core::PausedRange {
                        paused_at: input.paused_at,
                        resumed_at: None,
                    });
            } else {
                record.definition.enabled = true;
                let Some(open_pause) = record
                    .definition
                    .paused_ranges
                    .last_mut()
                    .filter(|range| range.resumed_at.is_none())
                else {
                    return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
                };
                if input.paused_at < open_pause.paused_at {
                    return Err(StoreError::Routine(crate::RoutineErrorKind::Invalid));
                }
                open_pause.resumed_at = Some(input.paused_at);
            }
            validate_routine_definition(&record.definition)?;
            transaction.execute(
                "UPDATE routines SET definition_json=?2,updated_at=?3
                 WHERE routine_id=?1",
                params![
                    input.routine.to_string(),
                    serde_json::to_string(&record.definition)?,
                    timestamp_text(input.paused_at),
                ],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Soft-deletes a routine while retaining every definition and occurrence row.
    ///
    /// # Errors
    /// Returns an error if the routine is missing, the revision is stale, or persistence fails.
    pub fn delete_routine(&self, input: DeleteRoutineInput) -> Result<(), StoreError> {
        self.delete_routine_inner(&input, None)
    }

    /// Remove future occurrences only if chat still targets the selected revision.
    ///
    /// # Errors
    /// Refuses stale callers or a changed project, target, revision or pause state.
    pub fn delete_routine_from_chat(
        &self,
        expected: &RoutineDefinition,
        caller: ChatCaller,
    ) -> Result<(), StoreError> {
        self.delete_routine_inner(
            &DeleteRoutineInput {
                routine: expected.id,
                deleted_at: Timestamp::now(),
            },
            Some((expected, caller)),
        )
    }

    fn check_chat_caller(
        &self,
        transaction: &Transaction<'_>,
        project: ProjectId,
        caller: ChatCaller,
    ) -> Result<(), StoreError> {
        if caller.2 != self.hull_seat_id() {
            return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
        }
        crate::project_reads::validate_project_target(transaction, project, caller)
    }

    fn delete_routine_inner(
        &self,
        input: &DeleteRoutineInput,
        expected: Option<(&RoutineDefinition, ChatCaller)>,
    ) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let project = routine_project(&transaction, input.routine)?;
            let record = load_routine(&transaction, project, input.routine)?;
            if let Some((definition, caller)) = expected {
                self.check_chat_caller(&transaction, project, caller)?;
                if definition != &record.definition {
                    return Err(StoreError::Command(
                        crate::CommandErrorKind::RevisionConflict,
                    ));
                }
            }
            if record.deleted_at.is_some() {
                transaction.commit()?;
                return Ok(());
            }
            transaction.execute(
                "UPDATE routines SET deleted_at=?2,updated_at=?2
                 WHERE routine_id=?1",
                params![input.routine.to_string(), timestamp_text(input.deleted_at)],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Soft-deletes a routine only when it is targeted to the requesting seat.
    ///
    /// The run owner and routine target are checked inside the same transaction as the deletion.
    ///
    /// # Errors
    /// Returns an error when the routine is missing, belongs to another seat, the run is not owned
    /// by that seat, the revision changed, or persistence fails.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Owned-routine deletion is submitted as one authorized Store command."
    )]
    pub fn delete_own_routine(&self, input: DeleteOwnRoutineInput) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_routine(&transaction, input.project, input.routine)?;
            if record.definition.target != input.seat {
                return Err(StoreError::Routine(crate::RoutineErrorKind::NotFound));
            }
            super::validate_run_owner(&transaction, input.run, input.project, input.seat)?;
            if record.deleted_at.is_some() {
                transaction.commit()?;
                return Ok(());
            }
            let deleted_at = Timestamp::now();
            transaction.execute(
                "UPDATE routines SET deleted_at=?2,updated_at=?2
                 WHERE routine_id=?1",
                params![input.routine.to_string(), timestamp_text(deleted_at)],
            )?;
            transaction.commit()?;
            Ok(())
        })
    }
}

/// A seat may request a recurring delivery only while serving a user-requested assignment.
/// This follows task provenance rather than trusting the model to classify its own routine.
fn run_serves_requested_delivery(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(
             SELECT 1 FROM runs JOIN tasks ON tasks.id=runs.source_task_id
             WHERE runs.id=?1 AND tasks.delivery_requested=1
         )",
            [run.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn occurrence_disposition_label(disposition: &OccurrenceDisposition) -> &'static str {
    match disposition {
        OccurrenceDisposition::Pending => "pending",
        OccurrenceDisposition::Running => "running",
        OccurrenceDisposition::Interrupted => "interrupted",
        OccurrenceDisposition::Completed => "completed",
        OccurrenceDisposition::Cancelled => "cancelled",
        OccurrenceDisposition::Failed { .. } => "failed",
    }
}

fn routine_task_title(outcome: &str) -> String {
    const MAX_TITLE_CHARS: usize = 256;
    let outcome = outcome.trim();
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
    definition.validate().map_err(|source| {
        StoreError::caused(
            StoreError::Routine(crate::RoutineErrorKind::Invalid),
            source,
        )
    })
}

fn load_routine(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<RoutineListItem, StoreError> {
    load_routine_optional(transaction, project, routine)?
        .ok_or(StoreError::Routine(crate::RoutineErrorKind::NotFound))
}

fn terminal_runs(
    transaction: &Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
    limit: i64,
    offset: i64,
) -> Result<Vec<RoutineLastRun>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT o.occurrence_json, r.seat_id,
                    EXISTS(SELECT 1 FROM tasks t
                           WHERE t.id=json_extract(o.occurrence_json,'$.task')
                             AND t.outcome_source_task_id=t.id)
             FROM routine_occurrences o
             JOIN runs r ON r.id=json_extract(o.occurrence_json,'$.run')
             WHERE o.project_id=?1 AND o.routine_id=?2
               AND ((o.disposition IN ('completed','cancelled','failed')
                     AND json_extract(o.occurrence_json,'$.finished_at') IS NOT NULL)
                    OR (o.disposition='interrupted'
                        AND json_extract(o.occurrence_json,'$.started_at') IS NOT NULL))
             ORDER BY COALESCE(json_extract(o.occurrence_json,'$.finished_at'),
                               json_extract(o.occurrence_json,'$.started_at')) DESC,
                      o.occurrence_id DESC
             LIMIT ?3 OFFSET ?4",
    )?;
    let mut rows = statement.query(params![
        project.to_string(),
        routine.to_string(),
        limit,
        offset
    ])?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next()? {
        let json: String = row.get(0)?;
        let seat: String = row.get(1)?;
        let has_declared_result = row.get(2)?;
        let occurrence: Occurrence = serde_json::from_str(&json)?;
        let state = match occurrence.disposition {
            OccurrenceDisposition::Completed => RoutineLastRunState::Ok,
            OccurrenceDisposition::Cancelled | OccurrenceDisposition::Failed { .. } => {
                RoutineLastRunState::Failed
            }
            OccurrenceDisposition::Interrupted => RoutineLastRunState::Interrupted,
            _ => {
                return Err(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ));
            }
        };
        let at =
            occurrence
                .finished_at
                .or(occurrence.started_at)
                .ok_or(StoreError::Persistence(
                    crate::PersistenceError::MalformedRecord,
                ))?;
        runs.push(RoutineLastRun {
            project,
            routine,
            occurrence: occurrence.id,
            seat: parse_id(&seat)?,
            task: occurrence.task.ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?,
            has_declared_result,
            state,
            at,
        });
    }
    Ok(runs)
}

fn has_unfinished_occurrence(
    transaction: &Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM routine_occurrences
             WHERE project_id=?1 AND routine_id=?2
               AND disposition IN ('pending','running'))",
            params![project.to_string(), routine.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn has_active_manual_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM routine_occurrences
             WHERE project_id=?1 AND routine_id=?2
               AND disposition IN ('pending','running')
               AND command_id NOT LIKE 'scheduled:%')",
            params![project.to_string(), routine.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn has_scheduled_occurrence(
    transaction: &Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
    revision: RoutineRevision,
) -> Result<bool, StoreError> {
    let revision = i64::try_from(revision.get()).map_err(|source| {
        StoreError::caused(
            StoreError::Read(crate::ReadErrorKind::LimitExceeded),
            source,
        )
    })?;
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM routine_occurrences
             WHERE project_id=?1 AND routine_id=?2 AND revision=?3
               AND command_id LIKE 'scheduled:%')",
            params![project.to_string(), routine.to_string(), revision],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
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
        decode_routine(transaction, project, routine, &json, deleted_at.as_deref())
    })
    .transpose()
}

fn decode_routine(
    transaction: &rusqlite::Transaction<'_>,
    project: ProjectId,
    routine: RoutineId,
    definition: &str,
    deleted_at: Option<&str>,
) -> Result<RoutineListItem, StoreError> {
    let definition = serde_json::from_str::<RoutineDefinition>(definition)?;
    Ok(RoutineListItem {
        last_run: terminal_runs(transaction, project, routine, 1, 0)?.pop(),
        run_now_busy: if definition.recurrence.repeats() {
            has_unfinished_occurrence(transaction, project, routine)?
        } else {
            has_active_manual_run(transaction, project, routine)?
        },
        has_scheduled_occurrence: has_scheduled_occurrence(
            transaction,
            project,
            routine,
            definition.revision,
        )?,
        definition,
        deleted_at: deleted_at.map(parse_timestamp).transpose()?,
    })
}

fn routine_project(
    transaction: &rusqlite::Transaction<'_>,
    routine: RoutineId,
) -> Result<ProjectId, StoreError> {
    routine_project_optional(transaction, routine)?
        .ok_or(StoreError::Routine(crate::RoutineErrorKind::NotFound))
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

fn timestamp_text(timestamp: Timestamp) -> String {
    timestamp.to_string()
}

#[cfg(test)]
mod tests;
