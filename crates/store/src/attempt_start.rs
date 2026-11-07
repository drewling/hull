use super::run_state::execution_source_queue_item_id;
#[allow(clippy::wildcard_imports)]
use super::*;

#[allow(
    clippy::too_many_lines,
    reason = "Direct attempt admission validates and commits one transaction."
)]
pub(crate) fn start_attempt_direct_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    decision_link: Option<&InterruptedRunDecisionLink>,
) -> Result<(), StoreError> {
    let run_row: Option<(String, String, String, Option<String>, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id,owner_seat,context_json FROM runs WHERE id=?1",
            [run.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((project_text, state, task_text, source_item_text, owner_text, context_json)) =
        run_row
    else {
        return Err(StoreError::RunNotFound);
    };
    let context: RunContext = serde_json::from_str(&context_json)?;
    let project = context.scope.project();
    let owner = parse_id::<SeatId>(&owner_text)?;
    let task = parse_id::<TaskId>(&task_text)?;
    if context.run != run
        || parse_id::<ProjectId>(&project_text)? != project
        || task != context.task
    {
        return Err(StoreError::MalformedRecord);
    }
    let retrying_interrupted_run = match state.as_str() {
        "running" => false,
        "interrupted" => true,
        _ => return Err(StoreError::InvalidTransition),
    };
    let source_item = source_item_text
        .map(|item| parse_id::<QueueItemId>(&item))
        .transpose()?;
    if execution_source_queue_item_id(transaction, task, owner)? != source_item {
        return Err(StoreError::WrongOwner);
    }
    seat_view::ensure_automatic_admission(transaction, project, owner, Timestamp::now())?;
    if !is_queue_less_execution_task(transaction, task)? {
        validate_unblocked_pending_obligation(transaction, task, owner)?;
    }
    if !context.sources.contains(&route.source_revision) {
        return Err(StoreError::UnpinnedRouteRevision);
    }
    if let Some(link) = decision_link
        && (link.run != run
            || super::decision::load_current_link(transaction, project, link.decision)?.as_ref()
                != Some(link))
    {
        return Err(StoreError::InvalidTransition);
    }
    let existing: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
        params![run.to_string(), attempt.to_string()],
        |row| row.get(0),
    )?;
    if existing {
        return Err(StoreError::InvalidTransition);
    }
    let has_unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_unsettled_effect {
        return Err(StoreError::InvalidTransition);
    }
    let has_running_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_running_attempt {
        return Err(StoreError::InvalidTransition);
    }
    if retrying_interrupted_run {
        restart_interrupted_run(transaction, command_id, run, &context, project, owner)?;
    }
    insert_running_attempt_for_seat(transaction, run, attempt, route, owner, None)?;
    let pinned = transaction.execute(
        "UPDATE runs SET current_attempt_id=?2 WHERE id=?1 AND state='running'",
        params![run.to_string(), attempt.to_string()],
    )?;
    if pinned != 1 {
        return Err(StoreError::InvalidTransition);
    }
    append_event(
        transaction,
        &context.scope,
        AggregateId::Attempt(attempt),
        1,
        command_id,
        Actor::Seat(owner),
        DomainEvent::AttemptTransitioned {
            run,
            attempt,
            state: AttemptState::Running,
            failure_detail: None,
        },
    )?;
    Ok(())
}

pub(crate) fn start_attempt_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    admission: AttemptAdmission,
    receipt_hash: &ContentHash,
) -> Result<(CommitReceipt, RunContext), StoreError> {
    let AttemptAdmission {
        owner,
        initial_dispatch_certainty,
    } = admission;
    let (project, retrying_interrupted_run) =
        validate_run_owner_for_attempt_start(transaction, run, owner)?;
    seat_view::ensure_automatic_admission(transaction, project, owner, Timestamp::now())?;
    let context = load_run_context(transaction, run)?;
    let task = context.task;
    if !is_queue_less_execution_task(transaction, task)? {
        validate_unblocked_pending_obligation(transaction, task, owner)?;
    }
    if !context.sources.contains(&route.source_revision) {
        return Err(StoreError::UnpinnedRouteRevision);
    }
    let existing: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id=?2)",
        params![run.to_string(), attempt.to_string()],
        |row| row.get(0),
    )?;
    if existing {
        return Err(StoreError::InvalidTransition);
    }
    let has_unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown'))",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_unsettled_effect {
        return Err(StoreError::InvalidTransition);
    }
    let has_running_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_running_attempt {
        return Err(StoreError::InvalidTransition);
    }
    let mut first_cursor = None;
    if retrying_interrupted_run {
        first_cursor = Some(restart_interrupted_run(
            transaction,
            command_id,
            run,
            &context,
            project,
            owner,
        )?);
    }
    insert_running_attempt(
        transaction,
        run,
        attempt,
        route,
        owner,
        initial_dispatch_certainty,
    )?;
    let pinned = transaction.execute(
        "UPDATE runs SET current_attempt_id=?2 WHERE id=?1 AND state='running'",
        params![run.to_string(), attempt.to_string()],
    )?;
    if pinned != 1 {
        return Err(StoreError::InvalidTransition);
    }
    let cursor = append_event(
        transaction,
        &context.scope,
        AggregateId::Attempt(attempt),
        1,
        command_id,
        Actor::Seat(owner),
        DomainEvent::AttemptTransitioned {
            run,
            attempt,
            state: AttemptState::Running,
            failure_detail: None,
        },
    )?;
    let receipt = CommitReceipt {
        command_id,
        first_cursor: Some(first_cursor.unwrap_or(cursor)),
        last_cursor: Some(cursor),
        task: Some(context.task),
        queue_item: None,
    };
    save_receipt(transaction, receipt_hash, &receipt)?;
    Ok((receipt, context))
}

fn restart_interrupted_run(
    transaction: &rusqlite::Transaction<'_>,
    command_id: CommandId,
    run: RunId,
    context: &RunContext,
    project: ProjectId,
    seat: SeatId,
) -> Result<EventCursor, StoreError> {
    let has_interrupted_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='interrupted')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if !has_interrupted_attempt {
        return Err(StoreError::InvalidTransition);
    }
    let changed = transaction.execute(
        "UPDATE runs SET state='running' WHERE id=?1 AND state='interrupted'",
        [run.to_string()],
    )?;
    if changed != 1 {
        return Err(StoreError::InvalidTransition);
    }
    let task = context.task;
    routine::occurrence_started(transaction, project, task, run, Timestamp::now())?;
    append_event(
        transaction,
        &context.scope,
        AggregateId::Run(run),
        next_aggregate_version(transaction, "run", &run.to_string())?,
        command_id,
        Actor::Seat(seat),
        DomainEvent::RunTransitioned {
            run,
            state: RunState::Running,
        },
    )
}

fn insert_running_attempt(
    transaction: &rusqlite::Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    owner: SeatId,
    dispatch_certainty: Option<&'static str>,
) -> Result<(), StoreError> {
    insert_running_attempt_for_seat(transaction, run, attempt, route, owner, dispatch_certainty)
}

fn insert_running_attempt_for_seat(
    transaction: &rusqlite::Transaction<'_>,
    run: RunId,
    attempt: AttemptId,
    route: &AttemptRouteSnapshot,
    seat: SeatId,
    dispatch_certainty: Option<&'static str>,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,provider_dispatch_certainty) VALUES(?1,?2,'running',?3,?4,?5)",
        params![
            run.to_string(),
            attempt.to_string(),
            serde_json::to_string(route)?,
            seat.to_string(),
            dispatch_certainty,
        ],
    )?;
    Ok(())
}
