#[allow(clippy::wildcard_imports)]
use super::*;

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
        fence,
        initial_dispatch_certainty,
    } = admission;
    let (project, retrying_interrupted_run) =
        validate_run_owner_fence_for_attempt_start(transaction, run, fence)?;
    seat_view::ensure_automatic_admission(transaction, project, fence.seat, Timestamp::now())?;
    let context = load_run_context(transaction, run)?;
    let task = context.task;
    if !is_queue_less_execution_task(transaction, task)? {
        validate_unblocked_pending_obligation(transaction, task, fence.seat)?;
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
            fence.seat,
        )?);
    }
    insert_running_attempt(
        transaction,
        run,
        attempt,
        route,
        fence,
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
        Actor::Seat(fence.seat),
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
    fence: OwnerFence,
    dispatch_certainty: Option<&'static str>,
) -> Result<(), StoreError> {
    transaction.execute(
        "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation,provider_dispatch_certainty) VALUES(?1,?2,'running',?3,?4,?5,?6)",
        params![
            run.to_string(),
            attempt.to_string(),
            serde_json::to_string(route)?,
            fence.seat.to_string(),
            i64::try_from(fence.generation.get()).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            dispatch_certainty,
        ],
    )?;
    Ok(())
}
