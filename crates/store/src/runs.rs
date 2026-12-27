use super::{RunRecord, Store, StoreError, parse_id, routine, timestamp_text};
use hull_core::{
    AttemptId, NewRun, ProjectId, RunContext, RunId, RunState, RunTarget, SeatId, TaskId, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

pub(crate) const RUN_COLUMNS: &str =
    "id,project_id,task_id,seat_id,state,attempt,route_id,model,error,source_task_id";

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
        _ => {
            return Err(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ));
        }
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
            .ok_or(StoreError::Persistence(
                crate::PersistenceError::MalformedRecord,
            ))?,
        route_id,
        model,
        error,
        source_task_id: source.as_deref().map(parse_id).transpose()?,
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
        .ok_or(StoreError::Run(crate::RunErrorKind::NotFound))
        .and_then(parse_run)
}

pub(crate) fn parse_run_state(value: &str) -> Result<RunState, StoreError> {
    RunState::parse(value).ok_or(StoreError::Persistence(
        crate::PersistenceError::MalformedRecord,
    ))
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

/// Inserts a running run. Project runs need an owned task; Host runs belong to the Hull lead alone.
pub(crate) fn begin_run_in_transaction(
    transaction: &Transaction<'_>,
    new: &NewRun,
) -> Result<RunContext, StoreError> {
    let (project_text, task_text, source_task) = match new.target {
        RunTarget::Project { project, task } => {
            let source = execution_source_task_id(transaction, task, new.seat, Some(project))?;
            crate::work_validation::validate_seat_membership(transaction, project, new.seat)?;
            (Some(project.to_string()), Some(task.to_string()), source)
        }
        RunTarget::Host => {
            crate::seat_view::validate_seat_scope(transaction, None, new.seat).map_err(
                |error| match error {
                    StoreError::Team(crate::TeamErrorKind::SeatNotFound) => {
                        StoreError::Work(crate::WorkErrorKind::WrongOwner)
                    }
                    other => other,
                },
            )?;
            (None, None, None)
        }
    };
    transaction.execute(
        "INSERT INTO runs(id,project_id,task_id,seat_id,state,route_id,model,started_at,source_task_id)
         VALUES(?1,?2,?3,?4,'running',?5,?6,?7,?8)",
        params![
            new.id.to_string(),
            project_text,
            task_text,
            new.seat.to_string(),
            new.route_id,
            new.model,
            timestamp_text(Timestamp::now()),
            source_task.map(|item| item.to_string()),
        ],
    )
    .map_err(run_conflict)?;
    let context = RunContext {
        run: new.id,
        owner: new.seat,
        target: new.target,
    };
    start_occurrence(transaction, &context)?;
    Ok(context)
}

/// The last run that served a task. A request that only ever joined other turns ended with the
/// last one that read it.
macro_rules! last_run {
    () => {
        "last.rowid=COALESCE(
             (SELECT rowid FROM runs WHERE task_id=tasks.id
                 ORDER BY started_at DESC,rowid DESC LIMIT 1),
             (SELECT MAX(read.rowid) FROM transcripts JOIN runs read ON read.id=run_id
                 WHERE message_id=json_extract(tasks.input_json,'$[0].id')
                     AND read.seat_id=tasks.owner))"
    };
}

/// Closes work that no run or message will continue. A request still waiting when nothing holds
/// it is answered with the last thing its finished turn said, or else was stopped. A stopped
/// request sends nothing back, so the work waiting on it is closed the same way.
pub(crate) fn close_ended_task(
    transaction: &Transaction<'_>,
    task: TaskId,
) -> Result<(), StoreError> {
    // Work it passed on ended without an answer, so what it last said is all there will be.
    transaction.execute(
        concat!(
            "UPDATE tasks SET status='answered',
                 reply=COALESCE((SELECT text FROM run_final_replies WHERE run_id=last.id),outcome_result)
             FROM runs last WHERE tasks.id=?1 AND status='waiting' AND last.state='completed'
                 AND COALESCE((SELECT text FROM run_final_replies WHERE run_id=last.id),outcome_result)
                     IS NOT NULL
                 AND NOT ",
            crate::requests::held!("tasks.id"),
            " AND ",
            last_run!()
        ),
        [task.to_string()],
    )?;
    transaction.execute(
        concat!(
            "UPDATE tasks SET status='stopped' WHERE id=?1 AND status='waiting' AND NOT ",
            crate::requests::held!("tasks.id"),
            " AND NOT EXISTS(SELECT 1 FROM runs WHERE task_id=tasks.id AND state='running')"
        ),
        [task.to_string()],
    )?;
    transaction.execute(
        concat!(
            "UPDATE tasks SET revision=revision+1,
             state=CASE WHEN last.state='completed' AND tasks.cancellation_revision IS NULL
                 THEN 'completed' ELSE 'cancelled' END
         FROM runs last
         WHERE tasks.id=?1 AND tasks.state='pending' AND tasks.blocked_reason IS NULL
             AND COALESCE(tasks.status,'') NOT IN ('waiting','working')
             AND ",
            last_run!(),
            "
             AND last.state<>'running'
             AND NOT EXISTS(SELECT 1 FROM pending_messages WHERE task_id=tasks.id)
             AND NOT EXISTS(SELECT 1 FROM commands WHERE task_id=tasks.id AND running)
             AND NOT EXISTS(SELECT 1 FROM decisions JOIN runs ON runs.id=source_run_id
                 WHERE runs.task_id=tasks.id AND decisions.state='open')"
        ),
        [task.to_string()],
    )?;
    let stopped_parent: Option<String> = transaction
        .query_row(
            "SELECT parent FROM tasks WHERE id=?1 AND status='stopped'",
            [task.to_string()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if let Some(parent) = stopped_parent {
        close_ended_task(transaction, parse_id(&parent)?)?;
    }
    Ok(())
}

/// Drops the queued results of `run`'s commands and of those it was reading, and the answers to its
/// questions that have no task of their own to continue.
fn drop_continuations(transaction: &Transaction<'_>, run: RunId) -> Result<(), StoreError> {
    const DROPPED: &str = "pending_messages WHERE continues_run=?1 AND (decision_id IS NULL
        OR EXISTS(SELECT 1 FROM decisions d WHERE d.decision_id=pending_messages.decision_id
            AND d.origin_task_id IS NULL AND d.blocker_task_id IS NULL))
        OR decision_id IS NULL AND continues_run=(SELECT continues_run FROM runs WHERE id=?1)";
    transaction.execute(
        &format!(
            "UPDATE decisions SET continuation_stop='source_interrupted'
             WHERE decision_id IN (SELECT decision_id FROM {DROPPED})"
        ),
        [run.to_string()],
    )?;
    transaction.execute(&format!("DELETE FROM {DROPPED}"), [run.to_string()])?;
    Ok(())
}

/// Moves a running run to a terminal state, or an interrupted one on restart.
pub(crate) fn end_run(
    transaction: &Transaction<'_>,
    context: &RunContext,
    state: RunState,
    error: Option<&str>,
) -> Result<Vec<crate::PendingMessage>, StoreError> {
    let now = Timestamp::now();
    persist_requested_routine_terminal_outcome(transaction, context, state)?;
    transaction.execute(
        "UPDATE runs SET state=?2,ended_at=?3,error=?4 WHERE id=?1 AND state='running'",
        params![
            context.run.to_string(),
            state.as_str(),
            timestamp_text(now),
            error
        ],
    )?;
    crate::pending_messages::show_unread_notices(transaction, context.owner, context.project())?;
    // A stopped or interrupted turn never resumes: its commands and Hull's answers go with it.
    if matches!(state, RunState::Cancelled | RunState::Interrupted) {
        crate::background_commands::stop_running_commands(
            transaction,
            Some(context.run),
            state == RunState::Interrupted,
        )?;
        drop_continuations(transaction, context.run)?;
    }
    let mut released =
        Store::read_pending(transaction, context.project(), None, Some(context.run))?;
    // A reply remains recoverable until its reader finishes, including across a crash.
    if state == RunState::Completed {
        let own = context.task();
        let releases = !released.is_empty() && releases_joined(transaction, context)?;
        // A turn that only waits for its own work still answers what it read, so a result it
        // closed on needs no turn of its own.
        let answered = releases
            && !asked_user(transaction, context)?
            && closed_with_answer(transaction, context)?;
        for message in std::mem::take(&mut released) {
            let Some((_, task)) = message.work else {
                continue;
            };
            // A request whose own work is out stays open and waits for that result.
            if crate::requests::is_held(transaction, task)? {
                continue;
            }
            // A turn that asked the user keeps its own request, a change to it included, open. A
            // result of its own work settles nothing by itself.
            if Some(task) == own && (releases || message.context.is_some()) {
                continue;
            }
            if releases && !(answered && is_result(transaction, &message, task)?) {
                transaction.execute(
                    "UPDATE pending_messages SET claimed_run=NULL WHERE id=?1",
                    [message.id.to_string()],
                )?;
                released.push(message);
            } else {
                transaction.execute(
                    "UPDATE tasks SET state='completed', revision=revision+1
                     WHERE state='pending' AND id=?1",
                    [task.to_string()],
                )?;
            }
        }
        transaction.execute(
            "DELETE FROM pending_messages WHERE claimed_run=?1",
            [context.run.to_string()],
        )?;
    } else {
        // A result of an earlier turn's command had this turn; one failure must not start a turn
        // for each. A turn's own results get one more.
        transaction.execute(
            "DELETE FROM pending_messages WHERE claimed_run=?1 AND context IS NOT NULL
                 AND continues_run IS NOT ?1",
            [context.run.to_string()],
        )?;
        transaction.execute(
            "UPDATE pending_messages SET claimed_run=NULL WHERE claimed_run=?1",
            [context.run.to_string()],
        )?;
    }
    if state == RunState::Completed && context.task().is_some() {
        crate::seat_view::capture_final_reply(transaction, context.run)?;
    }
    crate::requests::end_run(transaction, context.run, context.owner, state, error)?;
    if let Some(task) = context.task() {
        close_ended_task(transaction, task)?;
    }
    crate::unread::mark_reply(transaction, context, state)?;
    if let Some(project) = context.project() {
        routine::occurrence_run_transition(transaction, project, context.run, state, now)?;
    }
    let kind = match state {
        RunState::Failed => Some("run_failed"),
        RunState::Interrupted => Some("run_interrupted"),
        _ => None,
    };
    if let (Some(project), Some(kind)) = (context.project(), kind) {
        transaction.execute(
            "INSERT INTO activity(at,project_id,seat_id,kind,ref_id) VALUES(?1,?2,?3,?4,?5)",
            params![
                timestamp_text(now),
                project.to_string(),
                context.owner.to_string(),
                kind,
                context.run.to_string()
            ],
        )?;
    }
    Ok(released)
}

/// Whether a finished turn leaves the requests that joined it to a turn of their own: it asked the
/// user, or its own request waits for work passed on or a command it started.
fn releases_joined(
    transaction: &Transaction<'_>,
    context: &RunContext,
) -> Result<bool, StoreError> {
    let asked = asked_user(transaction, context)?;
    match context.task() {
        Some(own) if !asked => crate::requests::is_held(transaction, own),
        _ => Ok(asked),
    }
}

fn asked_user(transaction: &Transaction<'_>, context: &RunContext) -> Result<bool, StoreError> {
    Ok(transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM decisions WHERE source_run_id=?1)",
        [context.run.to_string()],
        |row| row.get(0),
    )?)
}

/// Whether the turn's last reply is an answer, not a side reply or a note beside a tool call it
/// then waits on.
fn closed_with_answer(
    transaction: &Transaction<'_>,
    context: &RunContext,
) -> Result<bool, StoreError> {
    let mut statement = transaction
        .prepare("SELECT message_json FROM transcripts WHERE run_id=?1 ORDER BY sequence DESC")?;
    let mut rows = statement.query([context.run.to_string()])?;
    while let Some(row) = rows.next()? {
        let message: hull_core::Message = serde_json::from_str(&row.get::<_, String>(0)?)?;
        if message.role() != hull_core::Role::Assistant || message.is_side_reply() {
            continue;
        }
        return Ok(message.content().iter().any(|block| {
            matches!(block, hull_core::ContentBlock::Text { text } if !text.trim().is_empty())
        }) && !message
            .content()
            .iter()
            .any(|block| matches!(block, hull_core::ContentBlock::ToolCall(_))));
    }
    Ok(false)
}

/// Whether `message` brought `task` the outcome of work it passed on or started, rather than
/// asking or changing something.
fn is_result(
    transaction: &Transaction<'_>,
    message: &crate::PendingMessage,
    task: TaskId,
) -> Result<bool, StoreError> {
    if message.typed_by_user() {
        return Ok(false);
    }
    Ok(transaction.query_row(
        "SELECT requester_seat IS NOT ?2 FROM tasks WHERE id=?1",
        params![task.to_string(), message.from_seat.to_string()],
        |row| row.get(0),
    )?)
}

/// A requested routine report must say when its run did not complete, too.  The occurrence keeps
/// its failed or cancelled disposition; this completion is the user-facing delivery record. A task
/// that already has a result or was cancelled keeps it.
fn persist_requested_routine_terminal_outcome(
    transaction: &Transaction<'_>,
    context: &RunContext,
    state: RunState,
) -> Result<(), StoreError> {
    let result = match state {
        RunState::Failed => "The routine failed before it completed.",
        RunState::Cancelled => "The routine was cancelled before it completed.",
        RunState::Interrupted => "The routine was interrupted before it completed.",
        RunState::Running | RunState::Completed => return Ok(()),
    };
    let Some(task) = context.task() else {
        return Ok(());
    };
    let is_requested_routine: bool = transaction.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM routine_occurrences occurrence
             JOIN tasks ON tasks.id=?2
             WHERE occurrence.project_id=?1
               AND json_extract(occurrence.occurrence_json,'$.run')=?3
               AND tasks.delivery_requested=1 AND tasks.state='pending'
               AND tasks.outcome_revision IS NULL AND tasks.cancellation_revision IS NULL
         )",
        params![
            context.project().map(|project| project.to_string()),
            task.to_string(),
            context.run.to_string(),
        ],
        |row| row.get(0),
    )?;
    if !is_requested_routine {
        return Ok(());
    }
    let attempt = transaction.query_row(
        "SELECT attempt FROM runs WHERE id=?1",
        [context.run.to_string()],
        |row| row.get::<_, u32>(0),
    )?;
    let attempt = AttemptId::from_number(attempt).ok_or(StoreError::Persistence(
        crate::PersistenceError::MalformedRecord,
    ))?;
    let declaration = crate::work_outcome::WorkOutcomeDeclaration {
        task,
        run: context.run,
        attempt,
        owner: context.owner,
        result: result.to_owned(),
        evidence: Vec::new(),
    };
    crate::work_outcome::validate_declaration(
        transaction,
        &declaration,
        context
            .project()
            .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))?,
    )?;
    crate::work_outcome::persist_declaration(transaction, &declaration, None)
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
            begin_run_in_transaction(&transaction, run)?;
            transaction.commit()?;
            Ok(())
        })
    }

    /// Ends a running run under its current owner. A failure carries its provider diagnostic.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Run(crate::RunErrorKind::InvalidTransition)`] for an illegal transition,
    /// [`StoreError::Run(crate::RunErrorKind::NotFound)`] for an unknown run, or an owner/database error.
    pub fn finish_run(
        &self,
        run: RunId,
        state: RunState,
        owner: SeatId,
        error: Option<&str>,
    ) -> Result<Vec<crate::PendingMessage>, StoreError> {
        if state == RunState::Running {
            return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
        }
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = validate_run_terminal_owner(&transaction, run, owner)?;
            let released = end_run(&transaction, &context, state, error)?;
            transaction.commit()?;
            Ok(released)
        })
    }

    /// Ends a successful run and, when its source work still awaits completion, completes that
    /// work with the run's final evidence in the same transaction. Work that is no longer
    /// pending, owned, unblocked and uncancelled is left as it is.
    ///
    /// # Errors
    ///
    /// Returns a typed store error and changes nothing if the run, owner or evidence is invalid.
    pub fn finish_run_completing_work(
        &self,
        run: RunId,
        owner: SeatId,
        attempt: AttemptId,
        task: TaskId,
        result: String,
        evidence: &[hull_core::ArtifactRef],
        path_context: Option<hull_core::MessagePathContext>,
    ) -> Result<Vec<crate::PendingMessage>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let context = validate_run_terminal_owner(&transaction, run, owner)?;
            let own = load_run(&transaction, run)?
                .source_task_id
                .filter(|source| *source == task);
            // What joined gets this result too, unless the turn releases it or its work is out.
            let mut joined = Vec::new();
            let messages = Store::read_pending(&transaction, context.project(), None, Some(run))?;
            if !messages.is_empty() && !releases_joined(&transaction, &context)? {
                for (_, task) in messages.into_iter().filter_map(|message| message.work) {
                    if Some(task) != own {
                        joined.push(task);
                    }
                }
            }
            // The run's own task goes last: completing it ends the run's authority over the rest.
            for task in joined.into_iter().chain(own) {
                let Some(project) = context.project() else {
                    break;
                };
                if crate::requests::is_held(&transaction, task)?
                    || !crate::work_lifecycle::work_needs_completion_in(
                        &transaction,
                        project,
                        task,
                        owner,
                    )?
                {
                    continue;
                }
                if result.trim().is_empty() {
                    crate::work_lifecycle::complete_work_in(&transaction, task, owner, evidence)?;
                    continue;
                }
                crate::work_outcome::validate_result(&result, evidence)?;
                let declaration = crate::work_outcome::WorkOutcomeDeclaration {
                    task,
                    run,
                    attempt,
                    owner,
                    result: result.clone(),
                    evidence: evidence.to_vec(),
                };
                crate::work_outcome::validate_declaration(&transaction, &declaration, project)?;
                crate::work_outcome::persist_declaration(
                    &transaction,
                    &declaration,
                    path_context.as_ref(),
                )?;
            }
            let released = end_run(&transaction, &context, RunState::Completed, None)?;
            transaction.commit()?;
            Ok(released)
        })
    }

    /// Reads the scope and owner of a run before storing its transcript.
    ///
    /// # Errors
    /// Returns an error when the run cannot be read.
    pub fn transcript_run_context(&self, run: RunId) -> Result<RunContext, StoreError> {
        self.with_connection(|connection| Ok(load_run(connection, run)?.context))
    }

    /// Returns the task this run was admitted for, if it has one.
    ///
    /// # Errors
    ///
    /// Returns a typed store error if the run, attempt or owner is not current.
    pub fn run_source_task(
        &self,
        run: RunId,
        attempt: AttemptId,
        owner: SeatId,
    ) -> Result<Option<TaskId>, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            validate_run_attempt_owner(&transaction, run, attempt, owner)?;
            Ok(load_run(&transaction, run)?.source_task_id)
        })
    }
}

/// State, owner and task lineage checks shared by every live-run authority check.
pub(crate) fn validate_live_run(
    transaction: &Transaction<'_>,
    record: &RunRecord,
    owner: SeatId,
) -> Result<(), StoreError> {
    if record.state != RunState::Running {
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    if record.context.owner != owner {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    let Some(task) = record.context.task() else {
        return Ok(());
    };
    let source = record.source_task_id.map(|item| item.to_string());
    validate_source_lineage(transaction, task, source.as_deref(), owner)
}

pub(crate) fn validate_live_run_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let record = load_run(transaction, run)?;
    validate_live_run(transaction, &record, owner)
}

/// Validates the same live sender authority used for cross-project messages and lead provisioning.
pub(crate) fn validate_live_message_sender(
    transaction: &Transaction<'_>,
    run: RunId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let record = load_run(transaction, run)?;
    if let Some(project) = record.context.project() {
        validate_live_run(transaction, &record, owner)?;
        crate::work_validation::validate_seat_membership(transaction, project, owner)
    } else {
        if record.context.owner != owner || record.state != RunState::Running {
            return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
        }
        crate::seat_view::validate_seat_scope(transaction, None, owner).map_err(|error| match error
        {
            StoreError::Team(crate::TeamErrorKind::SeatNotFound) => {
                StoreError::Work(crate::WorkErrorKind::WrongOwner)
            }
            other => other,
        })
    }
}

pub(crate) fn validate_run_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    project: ProjectId,
    owner: SeatId,
) -> Result<(), StoreError> {
    let record = load_run(transaction, run)?;
    if record.context.project() != Some(project) {
        return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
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
        .ok_or(StoreError::Project(crate::ProjectErrorKind::NotFound))?;
    validate_live_run(transaction, &record, owner)?;
    if record.attempt != attempt {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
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
        return Err(StoreError::Run(crate::RunErrorKind::InvalidTransition));
    }
    if record.context.owner != owner {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    if let Some(task) = record.context.task() {
        let source = record.source_task_id.map(|item| item.to_string());
        match validate_source_lineage(transaction, task, source.as_deref(), owner) {
            Err(StoreError::Work(crate::WorkErrorKind::WrongOwner)) => {
                let closed = match source.as_deref() {
                    Some(source) => {
                        completed_outcome_matches_source(transaction, task, source, owner)?
                    }
                    None => false,
                };
                if !closed {
                    return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
                }
            }
            other => other?,
        }
    }
    Ok(record.context)
}

pub(crate) fn execution_source_task_id(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
    project: Option<ProjectId>,
) -> Result<Option<TaskId>, StoreError> {
    let mut statement = transaction
        .prepare("SELECT project_id,owner,state,blocked_reason FROM tasks WHERE id=?1")?;
    let mut rows = statement.query([task.to_string()])?;
    let row = rows
        .next()?
        .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotFound))?;
    if let Some(project) = project {
        let task_project: String = row.get(0)?;
        if parse_id::<ProjectId>(&task_project)? != project {
            return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
        }
    }
    let task_owner: String = row.get(1)?;
    let state: String = row.get(2)?;
    let blocked_reason: Option<String> = row.get(3)?;
    if parse_id::<SeatId>(&task_owner)? != owner {
        return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));
    }
    match state.as_str() {
        "pending" if blocked_reason.is_some() => {
            Err(StoreError::Work(crate::WorkErrorKind::Blocked))
        }
        "pending" => Ok(Some(task)),
        "completed" | "cancelled" => Ok(None),
        _ => Err(StoreError::Persistence(
            crate::PersistenceError::MalformedRecord,
        )),
    }
}

fn completed_outcome_matches_source(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_task: &str,
    owner: SeatId,
) -> Result<bool, StoreError> {
    let outcome_actor = serde_json::to_string(&hull_core::Actor::Seat(owner))?;
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1 AND outcome_source_task_id=?2 AND outcome_actor_json=?3 AND owner=?4 AND state='completed' AND length(trim(outcome_result))>0)",
            params![
                task.to_string(),
                source_task,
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
    source_task: Option<&str>,
    owner: SeatId,
) -> Result<(), StoreError> {
    let current_task: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,state FROM tasks WHERE id=?1 AND owner=?2",
            params![task.to_string(), owner.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let matches_source = match source_task {
        Some(source_task) => current_task
            .as_ref()
            .is_some_and(|(id, state)| id == source_task && state == "pending"),
        None => current_task.is_some(),
    };
    if matches_source {
        Ok(())
    } else {
        Err(StoreError::Work(crate::WorkErrorKind::WrongOwner))
    }
}

/// Maps the runs table's unique indexes: a busy seat, or a run id that already exists.
fn run_conflict(error: rusqlite::Error) -> StoreError {
    match &error {
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation
                && message.contains("runs.seat_id") =>
        {
            StoreError::Run(crate::RunErrorKind::OwnerBusy)
        }
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation
                && message.contains("runs.id") =>
        {
            StoreError::Run(crate::RunErrorKind::InvalidTransition)
        }
        _ => error.into(),
    }
}
