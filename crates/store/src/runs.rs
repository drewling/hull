use super::{
    CommitReceipt, InterruptedRunDecisionLink, RunRecord, Store, StoreError,
    append_event_with_scope, next_aggregate_version, parse_id, routine, timestamp_text,
    validate_unblocked_pending_obligation,
};
use hull_core::{
    Actor, AggregateId, AttemptId, CommandId, DomainEvent, EventCursor, JournalScope, ProjectId,
    QueueItemId, RunContext, RunId, RunState, RunTarget, Scope, SeatId, TaskId, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

/// A run to admit. It starts at attempt 1 on the given route and model.
#[derive(Clone, Debug)]
pub struct NewRun {
    pub id: RunId,
    pub target: RunTarget,
    pub seat: SeatId,
    pub route_id: String,
    pub model: String,
}

pub(crate) const RUN_COLUMNS: &str =
    "id,project_id,task_id,seat_id,state,attempt,route_id,model,error,source_queue_item_id";

type RawRun = (
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
);

pub(crate) fn raw_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRun> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
    ))
}

pub(crate) fn parse_run(raw: RawRun) -> Result<RunRecord, StoreError> {
    let (id, project, task, seat, state, attempt, route_id, model, error, source) = raw;
    let target = match (project, task) {
        (Some(project), Some(task)) => RunTarget::Project {
            project: parse_id(&project)?,
            task: parse_id(&task)?,
        },
        (None, None) => RunTarget::Host,
        _ => return Err(StoreError::MalformedRecord),
    };
    Ok(RunRecord {
        context: RunContext {
            run: parse_id(&id)?,
            owner: parse_id(&seat)?,
            target,
        },
        state: parse_run_state(&state)?,
        attempt: u32::try_from(attempt)
            .ok()
            .and_then(AttemptId::from_number)
            .ok_or(StoreError::MalformedRecord)?,
        route_id,
        model,
        error,
        source_queue_item_id: source.as_deref().map(parse_id).transpose()?,
    })
}

pub(crate) fn load_run(connection: &Connection, run: RunId) -> Result<RunRecord, StoreError> {
    connection
        .query_row(
            &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id=?1"),
            [run.to_string()],
            raw_run,
        )
        .optional()?
        .ok_or(StoreError::RunNotFound)
        .and_then(parse_run)
}

pub(crate) fn load_run_context(
    connection: &Connection,
    run: RunId,
) -> Result<RunContext, StoreError> {
    load_run(connection, run).map(|record| record.context)
}

pub(crate) fn run_state_text(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted => "interrupted",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

pub(crate) fn parse_run_state(value: &str) -> Result<RunState, StoreError> {
    match value {
        "running" => Ok(RunState::Running),
        "interrupted" => Ok(RunState::Interrupted),
        "completed" => Ok(RunState::Completed),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        _ => Err(StoreError::MalformedRecord),
    }
}

/// Appends one event on the run's own aggregate, attributed to the run's seat.
pub(crate) fn append_run_event(
    transaction: &Transaction<'_>,
    context: &RunContext,
    command_id: CommandId,
    event: DomainEvent,
) -> Result<EventCursor, StoreError> {
    let scope = context.project().map_or(JournalScope::Host, |project| {
        JournalScope::Project(Scope::of_project(project))
    });
    append_event_with_scope(
        transaction,
        scope,
        AggregateId::Run(context.run),
        next_aggregate_version(transaction, "run", &context.run.to_string())?,
        command_id,
        Actor::Seat(context.owner),
        event,
    )
}

/// Links the run to its routine occurrence, if the task came from one.
fn start_occurrence(transaction: &Transaction<'_>, context: &RunContext) -> Result<(), StoreError> {
    let (Some(project), Some(task)) = (context.project(), context.task()) else {
        return Ok(());
    };
    if let Some(routine) =
        routine::occurrence_started(transaction, project, task, context.run, Timestamp::now())?
    {
        transaction.execute(
            "UPDATE runs SET routine_id=?2 WHERE id=?1",
            params![context.run.to_string(), routine.to_string()],
        )?;
    }
    Ok(())
}

/// Inserts a running run and its first transition event. Project runs need an owned task with a
/// valid queue obligation; Host runs belong to the Hull lead alone.
pub(crate) fn begin_run_in_transaction(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    new: &NewRun,
) -> Result<(RunContext, EventCursor), StoreError> {
    let (project_text, task_text, source_queue_item) = match new.target {
        RunTarget::Project { project, task } => {
            let task_project: Option<String> = transaction
                .query_row(
                    "SELECT project_id FROM tasks WHERE id=?1",
                    [task.to_string()],
                    |row| row.get(0),
                )
                .optional()?;
            let task_project = task_project.ok_or(StoreError::TaskNotFound)?;
            if parse_id::<ProjectId>(&task_project)? != project {
                return Err(StoreError::ProjectNotFound);
            }
            let source = execution_source_queue_item_id(transaction, task, new.seat)?;
            (Some(project.to_string()), Some(task.to_string()), source)
        }
        RunTarget::Host => {
            if new.seat != SeatId::HULL_LEAD {
                return Err(StoreError::WrongOwner);
            }
            (None, None, None)
        }
    };
    transaction.execute(
        "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_queue_item_id)
         VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8)",
        params![
            new.id.to_string(),
            project_text,
            task_text,
            new.seat.to_string(),
            new.route_id,
            new.model,
            timestamp_text(Timestamp::now()),
            source_queue_item.map(|item| item.to_string()),
        ],
    )
    .map_err(run_conflict)?;
    let context = RunContext {
        run: new.id,
        owner: new.seat,
        target: new.target,
    };
    start_occurrence(transaction, &context)?;
    let cursor = append_run_event(
        transaction,
        &context,
        command_id,
        DomainEvent::RunTransitioned {
            run: new.id,
            state: RunState::Running,
        },
    )?;
    Ok((context, cursor))
}

/// Moves a running run to a terminal state, or an interrupted one on restart.
pub(crate) fn end_run(
    transaction: &Transaction<'_>,
    command_id: CommandId,
    context: &RunContext,
    state: RunState,
    error: Option<&str>,
) -> Result<EventCursor, StoreError> {
    let now = Timestamp::now();
    transaction.execute(
        "UPDATE runs SET state=?2,ended_at=?3,error=?4 WHERE id=?1 AND state='running'",
        params![
            context.run.to_string(),
            run_state_text(state),
            timestamp_text(now),
            error
        ],
    )?;
    if let Some(project) = context.project() {
        routine::occurrence_run_transition(transaction, project, context.run, state, now)?;
    }
    append_run_event(
        transaction,
        context,
        command_id,
        DomainEvent::RunTransitioned {
            run: context.run,
            state,
        },
    )
}

impl Store {
    /// Persists a new running run at attempt 1.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the task owner is invalid, the task or project is missing,
    /// the run already exists, or persistence fails.
    pub fn begin_run(&self, run: &NewRun) -> Result<(), StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            begin_run_in_transaction(&transaction, CommandId::new(), run)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Starts the next attempt of a running run (route fallback) or of an interrupted run, which
    /// becomes running again. The run records the new route and model.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] unless the run is running or interrupted, a
    /// stale decision link, an owner error, or a database error.
    pub fn next_attempt(
        &self,
        run: RunId,
        route_id: &str,
        model: &str,
        decision_link: Option<&InterruptedRunDecisionLink>,
    ) -> Result<AttemptId, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let record = load_run(&transaction, run)?;
            let context = record.context;
            if let RunTarget::Project { project, task } = context.target {
                if execution_source_queue_item_id(&transaction, task, context.owner)?
                    != record.source_queue_item_id
                {
                    return Err(StoreError::WrongOwner);
                }
                if let Some(link) = decision_link
                    && (link.run != run
                        || crate::decision::load_current_link(
                            &transaction,
                            project,
                            link.decision,
                        )?
                        .as_ref()
                            != Some(link))
                {
                    return Err(StoreError::InvalidTransition);
                }
            }
            let restarting = match record.state {
                RunState::Running => false,
                RunState::Interrupted => true,
                _ => return Err(StoreError::InvalidTransition),
            };
            let attempt = record.attempt.next().ok_or(StoreError::LimitExceeded)?;
            if restarting {
                transaction
                    .execute(
                        "UPDATE runs SET state='running',ended_at=NULL,error=NULL WHERE id=?1",
                        [run.to_string()],
                    )
                    .map_err(run_conflict)?;
                start_occurrence(&transaction, &context)?;
                append_run_event(
                    &transaction,
                    &context,
                    CommandId::new(),
                    DomainEvent::RunTransitioned {
                        run,
                        state: RunState::Running,
                    },
                )?;
            }
            transaction.execute(
                "UPDATE runs SET attempt=?2,route_id=?3,model=?4 WHERE id=?1",
                params![run.to_string(), attempt.get(), route_id, model],
            )?;
            transaction.commit()?;
            Ok(attempt)
        })
    }

    /// Ends a running run under its current owner. A failure carries its provider diagnostic.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidTransition`] for an illegal transition,
    /// [`StoreError::RunNotFound`] for an unknown run, or an owner/database error.
    pub fn finish_run(
        &self,
        command_id: CommandId,
        run: RunId,
        state: RunState,
        owner: SeatId,
        error: Option<&str>,
    ) -> Result<CommitReceipt, StoreError> {
        if state == RunState::Running {
            return Err(StoreError::InvalidTransition);
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = validate_run_terminal_owner(&transaction, run, owner)?;
            let cursor = end_run(&transaction, command_id, &context, state, error)?;
            transaction.commit()?;
            Ok(CommitReceipt {
                last_cursor: Some(cursor),
            })
        })
    }

    /// Returns the queue item this run was admitted for, if it has one.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run, attempt or owner is not current.
    pub fn run_source_obligation(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<Option<QueueItemId>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_run_attempt_owner(&transaction, run, attempt, owner)?;
            Ok(load_run(&transaction, run)?.source_queue_item_id)
        })
    }
}

pub(crate) fn validate_run_project(
    transaction: &Transaction<'_>,
    run: RunId,
    project: ProjectId,
) -> Result<(), StoreError> {
    match load_run(transaction, run)?.context.project() {
        Some(run_project) if run_project == project => Ok(()),
        _ => Err(StoreError::ProjectNotFound),
    }
}

/// State, owner and queue lineage checks shared by every live-run authority check.
fn validate_live_run(
    transaction: &Transaction<'_>,
    record: &RunRecord,
    owner: SeatId,
) -> Result<(), StoreError> {
    if record.state != RunState::Running {
        return Err(StoreError::InvalidTransition);
    }
    if record.context.owner != owner {
        return Err(StoreError::WrongOwner);
    }
    let Some(task) = record.context.task() else {
        return Ok(());
    };
    let source = record.source_queue_item_id.map(|item| item.to_string());
    validate_source_lineage(transaction, task, source.as_deref(), owner)
}

pub(crate) fn validate_run_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    project: ProjectId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let record = load_run(transaction, run)?;
    if record.context.project() != Some(project) {
        return Err(StoreError::ProjectNotFound);
    }
    validate_live_run(transaction, &record, owner)
}

pub(crate) fn validate_run_attempt_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    owner: SeatId,
) -> Result<ProjectId, StoreError> {
    let record = load_run(transaction, run)?;
    let project = record
        .context
        .project()
        .ok_or(StoreError::ProjectNotFound)?;
    validate_live_run(transaction, &record, owner)?;
    if record.attempt != attempt {
        return Err(StoreError::WrongOwner);
    }
    Ok(project)
}

/// A run may end after the whole-work outcome closed its source assignment, so this authority is
/// separate from the lineage check used for tool operations.
fn validate_run_terminal_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    owner: SeatId,
) -> Result<RunContext, StoreError> {
    let record = load_run(transaction, run)?;
    if record.state != RunState::Running {
        return Err(StoreError::InvalidTransition);
    }
    if record.context.owner != owner {
        return Err(StoreError::WrongOwner);
    }
    if let Some(task) = record.context.task() {
        let source = record.source_queue_item_id.map(|item| item.to_string());
        match validate_source_lineage(transaction, task, source.as_deref(), owner) {
            Err(StoreError::WrongOwner) => {
                let closed = match source.as_deref() {
                    Some(source) => {
                        completed_outcome_matches_source(transaction, task, source, owner)?
                    }
                    None => false,
                };
                if !closed {
                    return Err(StoreError::WrongOwner);
                }
            }
            other => other?,
        }
    }
    Ok(record.context)
}

pub(crate) fn is_queue_less_execution_task(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM work_execution_inputs AS inputs
                WHERE inputs.task_id=?1
                  AND NOT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1)
                  AND NOT EXISTS(SELECT 1 FROM work_intents WHERE task_id=?1)
            )",
            [task.to_string()],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

pub(crate) fn execution_source_queue_item_id(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<Option<QueueItemId>, StoreError> {
    if is_queue_less_execution_task(transaction, task)? {
        return Ok(None);
    }
    validate_unblocked_pending_obligation(transaction, task, owner)?;
    let item: String = transaction.query_row(
        "SELECT id FROM queue_items WHERE task_id=?1 AND owner=?2 AND state='pending'",
        params![task.to_string(), owner.to_string()],
        |row| row.get(0),
    )?;
    parse_id(&item).map(Some)
}

fn completed_outcome_matches_source(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_item: &str,
    owner: SeatId,
) -> Result<bool, StoreError> {
    let outcome_actor = serde_json::to_string(&hull_core::Actor::Seat(owner))?;
    transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM work_outcomes o
                JOIN queue_items q ON q.id=o.source_item_id AND q.task_id=o.task_id
                WHERE o.task_id=?1 AND o.source_item_id=?2 AND o.actor_json=?3
                  AND q.owner=?4 AND q.state='completed'
                  AND length(trim(o.result))>0
            )",
            params![
                task.to_string(),
                source_item,
                outcome_actor,
                owner.to_string(),
            ],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

fn validate_source_lineage(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_item: Option<&str>,
    owner: SeatId,
) -> Result<(), StoreError> {
    let current_item: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let matches_source = match source_item {
        Some(source_item) => current_item.as_ref().is_some_and(|(id, current_owner)| {
            id == source_item && current_owner == &owner.to_string()
        }),
        None => {
            (current_item.is_none() && is_queue_less_execution_task(transaction, task)?)
                || current_item
                    .as_ref()
                    .is_some_and(|(_, current_owner)| current_owner == &owner.to_string())
        }
    };
    if matches_source {
        Ok(())
    } else {
        Err(StoreError::WrongOwner)
    }
}

/// Maps the runs table's unique indexes: a busy seat, or a run id that already exists.
fn run_conflict(error: rusqlite::Error) -> StoreError {
    match &error {
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation
                && message.contains("runs.seat_id") =>
        {
            StoreError::OwnerBusy
        }
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation
                && message.contains("runs.id") =>
        {
            StoreError::InvalidTransition
        }
        _ => error.into(),
    }
}
