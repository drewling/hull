use hull_core::{
    AttemptState, ContentHash, Generation, OwnerFence, ProjectId, QueueItemId, RunContext, RunId,
    RunState, SeatId, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{
    EffectRecord, EffectState, StoreError, parse_id, validate_fence,
    validate_unblocked_pending_obligation,
};

type RunTerminalRow = (
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
);
type RunRecoveryRow = (String, String, String, i64, String, Option<String>);
type RunAttemptRow = (String, String, String, Option<String>, Option<String>);

pub(super) fn load_unsettled_effects(
    transaction: &Transaction<'_>,
    run: RunId,
    limit: usize,
) -> Result<Vec<EffectRecord>, StoreError> {
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT attempt_id,effect_id,call_id,tool_name,arguments_hash,state,outcome_json,dispatch_seat,dispatch_generation FROM effects WHERE run_id=?1 AND state IN ('intent','dispatched','unknown') ORDER BY rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![run.to_string(), query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<i64>>(8)?,
        ))
    })?;
    let mut effects = Vec::new();
    for row in rows {
        if effects.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (attempt, effect, call, tool, hash, persisted_state, outcome, seat, generation) = row?;
        let persisted_state = parse_effect_state(&persisted_state)?;
        let state = if persisted_state == EffectState::Dispatched {
            EffectState::Unknown
        } else {
            persisted_state
        };
        let dispatch_fence = seat
            .zip(generation)
            .map(|(seat, generation)| -> Result<OwnerFence, StoreError> {
                Ok(OwnerFence::new(
                    parse_id(&seat)?,
                    Generation::new(u64::try_from(generation).map_err(|source| {
                        StoreError::caused(StoreError::MalformedRecord, source)
                    })?)
                    .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
                ))
            })
            .transpose()?;
        effects.push(EffectRecord {
            run,
            attempt: parse_id(&attempt)?,
            effect: parse_id(&effect)?,
            call: parse_id(&call)?,
            tool_name: tool,
            arguments_hash: ContentHash::new(hash)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            state,
            outcome: outcome
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
            dispatch_fence,
        });
    }
    Ok(effects)
}

pub(super) fn validate_run_owner(
    transaction: &Transaction<'_>,
    run: RunId,
    project: ProjectId,
    fence: OwnerFence,
) -> Result<(), StoreError> {
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((project_text, state, task_text, source_item)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let task_id = parse_id(&task_text)?;
    let current_owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task_text.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if current_owner.as_deref() != Some(&fence.seat.to_string())
        && !(source_item.is_none()
            && current_owner.is_none()
            && is_queue_less_execution_task(transaction, task_id)?)
    {
        return Err(StoreError::WrongOwner);
    }
    Ok(())
}

pub(super) fn validate_run_owner_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<ProjectId, StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((project, state, task, source_item)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let current_item: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let current_item = current_item.filter(|(_, owner)| owner == &fence.seat.to_string());
    let current_item_matches = if let Some(source_item) = source_item {
        current_item
            .as_ref()
            .is_some_and(|(id, _)| id == &source_item)
    } else {
        let task_id = parse_id(&task)?;
        (!task_has_handoff(transaction, task_id)? && current_item.is_some())
            || (current_item.is_none() && is_queue_less_execution_task(transaction, task_id)?)
    };
    if !current_item_matches {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
}

pub(super) fn is_queue_less_execution_task(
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

pub(super) fn execution_source_queue_item_id(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<Option<QueueItemId>, StoreError> {
    if is_queue_less_execution_task(transaction, task)? {
        return Ok(None);
    }
    validate_unblocked_pending_obligation(transaction, task, owner)?;
    pending_queue_item_id(transaction, task, owner).map(Some)
}

pub(super) fn pending_queue_item_id(
    transaction: &Transaction<'_>,
    task: TaskId,
    owner: SeatId,
) -> Result<QueueItemId, StoreError> {
    let row: Option<(String, String, Option<String>)> = transaction
        .query_row(
            "SELECT id,owner,blocked_reason FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, actual_owner, blocked_reason)) = row else {
        return Err(StoreError::WrongOwner);
    };
    if parse_id::<SeatId>(&actual_owner)? != owner {
        return Err(StoreError::WrongOwner);
    }
    if blocked_reason.is_some() {
        return Err(StoreError::WorkBlocked);
    }
    parse_id(&id)
}

pub(super) fn validate_cancel_run_attempt_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
) -> Result<bool, StoreError> {
    match validate_run_attempt_fence(transaction, run, attempt, fence) {
        Ok((_, handed_off_source)) => Ok(handed_off_source),
        Err(StoreError::WrongOwner) => {
            validate_completed_outcome_attempt_fence(transaction, run, attempt, fence)?;
            ensure_no_unsettled_effects(transaction, run)?;
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

pub(super) fn ensure_no_unsettled_effects(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<(), StoreError> {
    let has_unsettled_effect: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM effects WHERE run_id=?1
            AND state IN ('intent','dispatched','unknown'))",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if has_unsettled_effect {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

pub(super) fn validate_run_terminal_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<RunTerminalRow> = transaction
        .query_row(
            "SELECT project_id,state,task_id,owner_seat,owner_generation,source_queue_item_id,current_attempt_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((project, state, task, owner, generation, source_item, current_attempt)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let task_id = parse_id::<TaskId>(&task)?;
    let lineage = validate_source_lineage(transaction, task_id, source_item.as_deref(), fence.seat);
    let handed_off = match lineage {
        Ok(handed_off) => handed_off,
        Err(StoreError::WrongOwner) => {
            let Some((source, attempt)) = source_item.as_deref().zip(current_attempt.as_deref())
            else {
                return Err(StoreError::WrongOwner);
            };
            if completed_outcome_matches_run(transaction, task_id, source, run, attempt, fence)? {
                ensure_no_unsettled_effects(transaction, run)?;
                false
            } else {
                return Err(StoreError::WrongOwner);
            }
        }
        Err(error) => return Err(error),
    };
    if let Some(attempt) = current_attempt {
        let (attempt_state, attempt_fence) = load_attempt_fence(transaction, run, &attempt)?;
        if attempt_fence != fence {
            return Err(StoreError::WrongOwner);
        }
        if attempt_state == "running" {
            return Err(StoreError::InvalidTransition);
        }
        ensure_no_running_attempt(transaction, run)?;
        return Ok((parse_id(&project)?, handed_off));
    }

    ensure_no_running_attempt(transaction, run)?;
    let run_fence = persisted_run_fence(&owner, generation)?;
    if run_fence != fence || handed_off {
        return Err(StoreError::WrongOwner);
    }
    Ok((parse_id(&project)?, false))
}

fn ensure_no_running_attempt(transaction: &Transaction<'_>, run: RunId) -> Result<(), StoreError> {
    let running: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND state='running')",
        [run.to_string()],
        |row| row.get(0),
    )?;
    if running {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}

fn completed_outcome_matches_run(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_item: &str,
    run: RunId,
    attempt: &str,
    fence: OwnerFence,
) -> Result<bool, StoreError> {
    let outcome_actor = serde_json::to_string(&hull_core::Actor::Seat(fence.seat))?;
    transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM work_outcomes o
                JOIN queue_items q ON q.id=o.source_item_id AND q.task_id=o.task_id
                WHERE o.task_id=?1 AND o.source_item_id=?2 AND o.source_run_id=?3
                  AND o.source_attempt_id=?4 AND o.actor_json=?5
                  AND q.owner=?6 AND q.state='completed'
                  AND length(trim(o.result))>0
            )",
            params![
                task.to_string(),
                source_item,
                run.to_string(),
                attempt,
                outcome_actor,
                fence.seat.to_string(),
            ],
            |row| row.get(0),
        )
        .map_err(StoreError::from)
}

pub(super) fn validate_run_recovery_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: Option<hull_core::AttemptId>,
    fence: OwnerFence,
) -> Result<ProjectId, StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<RunRecoveryRow> = transaction
        .query_row(
            "SELECT project_id,state,owner_seat,owner_generation,task_id,current_attempt_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
        )
        .optional()?;
    let Some((project, state, owner, _generation, task, current_attempt)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let persisted_owner = parse_id::<SeatId>(&owner)?;
    if persisted_owner != fence.seat {
        return Err(StoreError::WrongOwner);
    }
    let task_id = parse_id::<TaskId>(&task)?;
    if let Some(current_attempt) = current_attempt {
        let (attempt_state, attempt_fence) =
            load_attempt_fence(transaction, run, &current_attempt)?;
        if attempt_fence.seat != persisted_owner
            || attempt_fence.seat != fence.seat
            || match attempt {
                Some(attempt) => {
                    current_attempt != attempt.to_string() || attempt_state != "running"
                }
                None => attempt_state != "interrupted",
            }
        {
            return Err(StoreError::WrongOwner);
        }
    } else if attempt.is_some() || task_has_handoff(transaction, task_id)? {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
}

pub(super) fn validate_run_attempt_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<RunAttemptRow> = transaction
            .query_row(
                "SELECT project_id,state,task_id,source_queue_item_id,current_attempt_id FROM runs WHERE id=?1",
                [run.to_string()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
    let Some((project, state, task, source_item, current_attempt)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let (attempt_state, attempt_fence) =
        load_attempt_fence(transaction, run, &attempt.to_string())?;
    if attempt_state != "running" || attempt_fence != fence {
        return Err(StoreError::WrongOwner);
    }
    if let Some(current_attempt) = current_attempt {
        if current_attempt != attempt.to_string() {
            return Err(StoreError::WrongOwner);
        }
    } else {
        return Err(StoreError::WrongOwner);
    }
    let handed_off = validate_source_lineage(
        transaction,
        parse_id(&task)?,
        source_item.as_deref(),
        fence.seat,
    )?;
    Ok((parse_id(&project)?, handed_off))
}

/// Allows the already-running attempt that explicitly declared whole-work completion to
/// terminalize after that declaration atomically closes its source assignment. This authority
/// is deliberately separate from `validate_run_attempt_fence`, which remains required for
/// dispatch and other effectful operations.
pub(super) fn validate_completed_outcome_attempt_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: hull_core::AttemptId,
    fence: OwnerFence,
) -> Result<ProjectId, StoreError> {
    type OutcomeRunRow = (String, String, String, Option<String>, Option<String>);
    validate_fence(transaction, fence)?;
    let row: Option<OutcomeRunRow> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id,current_attempt_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()?;
    let Some((project, state, task, source, current_attempt)) = row else {
        return Err(StoreError::RunNotFound);
    };
    let attempt_text = attempt.to_string();
    if state != "running" || current_attempt.as_deref() != Some(attempt_text.as_str()) {
        return Err(StoreError::WrongOwner);
    }
    let (attempt_state, attempt_fence) = load_attempt_fence(transaction, run, &attempt_text)?;
    if attempt_state != "running" || attempt_fence != fence {
        return Err(StoreError::WrongOwner);
    }
    let another_running_attempt: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE run_id=?1 AND attempt_id!=?2 AND state='running')",
        params![run.to_string(), attempt_text],
        |row| row.get(0),
    )?;
    if another_running_attempt {
        return Err(StoreError::InvalidTransition);
    }
    let source = source.ok_or(StoreError::WrongOwner)?;
    if !completed_outcome_matches_run(
        transaction,
        parse_id(&task)?,
        &source,
        run,
        &attempt_text,
        fence,
    )? {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
}

fn validate_source_lineage(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_item: Option<&str>,
    owner: SeatId,
) -> Result<bool, StoreError> {
    if let Some(source_item) = source_item
        && source_item_was_handed_to_another_owner(transaction, task, source_item, owner)?
    {
        return Ok(true);
    }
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
                || (!task_has_handoff(transaction, task)?
                    && current_item
                        .as_ref()
                        .is_some_and(|(_, current_owner)| current_owner == &owner.to_string()))
        }
    };
    if matches_source {
        Ok(false)
    } else {
        Err(StoreError::WrongOwner)
    }
}

fn load_attempt_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: &str,
) -> Result<(String, OwnerFence), StoreError> {
    let row: Option<(String, String, i64)> = transaction
        .query_row(
            "SELECT state,owner_seat,owner_generation FROM attempts WHERE run_id=?1 AND attempt_id=?2",
            params![run.to_string(), attempt],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((state, seat, generation)) = row else {
        return Err(StoreError::AttemptNotFound);
    };
    let generation = u64::try_from(generation)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let generation = Generation::new(generation)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok((state, OwnerFence::new(parse_id(&seat)?, generation)))
}

fn persisted_run_fence(owner: &str, generation: i64) -> Result<OwnerFence, StoreError> {
    let generation = u64::try_from(generation)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    let generation = Generation::new(generation)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?;
    Ok(OwnerFence::new(parse_id(owner)?, generation))
}

fn source_item_was_handed_to_another_owner(
    transaction: &Transaction<'_>,
    task: TaskId,
    source_item: &str,
    owner: SeatId,
) -> Result<bool, StoreError> {
    let source: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT task_id,owner,state,successor FROM queue_items WHERE id=?1",
            [source_item],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((source_task, source_owner, source_state, successor)) = source else {
        return Ok(false);
    };
    let Some(successor) = successor else {
        return Ok(false);
    };
    let successor_row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT task_id,owner,predecessor FROM queue_items WHERE id=?1",
            [successor],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((successor_task, successor_owner, predecessor)) = successor_row else {
        return Ok(false);
    };
    if parse_id::<TaskId>(&source_task)? != task
        || parse_id::<SeatId>(&source_owner)? != owner
        || source_state != "handed_off"
        || parse_id::<TaskId>(&successor_task)? != task
        || parse_id::<SeatId>(&successor_owner)? == owner
        || predecessor != source_item
    {
        return Ok(false);
    }
    Ok(true)
}

fn task_has_handoff(transaction: &Transaction<'_>, task: TaskId) -> Result<bool, StoreError> {
    Ok(transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM queue_items WHERE task_id=?1 AND state='handed_off')",
        [task.to_string()],
        |row| row.get(0),
    )?)
}

pub(super) fn validate_run_owner_fence_for_attempt_start(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,state,task_id,source_queue_item_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((project, state, task, source_item)) = row else {
        return Err(StoreError::RunNotFound);
    };
    let interrupted = match state.as_str() {
        "running" => false,
        "interrupted" => true,
        _ => return Err(StoreError::InvalidTransition),
    };
    let current_item: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let current_item = current_item.filter(|(_, owner)| owner == &fence.seat.to_string());
    let current_item_matches = if let Some(source_item) = source_item.as_deref() {
        current_item
            .as_ref()
            .is_some_and(|(id, _)| id == source_item)
    } else {
        let task_id = parse_id(&task)?;
        (!task_has_handoff(transaction, task_id)? && current_item.is_some())
            || (current_item.is_none() && is_queue_less_execution_task(transaction, task_id)?)
    };
    if !current_item_matches {
        return Err(StoreError::WrongOwner);
    }
    Ok((parse_id(&project)?, interrupted))
}

pub(super) fn load_run_context(
    transaction: &Transaction<'_>,
    run: RunId,
) -> Result<RunContext, StoreError> {
    let json: Option<String> = transaction
        .query_row(
            "SELECT context_json FROM runs WHERE id=?1",
            [run.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    serde_json::from_str(&json.ok_or(StoreError::RunNotFound)?).map_err(Into::into)
}

pub(super) fn run_state_text(state: RunState) -> &'static str {
    match state {
        RunState::Running => "running",
        RunState::Interrupted | RunState::Blocked => "interrupted",
        RunState::Completed => "completed",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Uncertain => "uncertain",
    }
}

pub(super) fn parse_run_state(value: &str) -> Result<RunState, StoreError> {
    match value {
        "running" => Ok(RunState::Running),
        "interrupted" => Ok(RunState::Interrupted),
        "completed" => Ok(RunState::Completed),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        "uncertain" => Ok(RunState::Uncertain),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn project_blocked_run_state(state: RunState, has_blocked_marker: bool) -> RunState {
    if state != RunState::Interrupted {
        return state;
    }
    if has_blocked_marker {
        RunState::Blocked
    } else {
        state
    }
}

pub(super) fn attempt_state_text(state: AttemptState) -> &'static str {
    match state {
        AttemptState::Running => "running",
        AttemptState::Completed => "completed",
        AttemptState::Failed => "failed",
        AttemptState::Cancelled => "cancelled",
        AttemptState::Interrupted => "interrupted",
    }
}

pub(super) fn parse_attempt_state(value: &str) -> Result<AttemptState, StoreError> {
    match value {
        "running" => Ok(AttemptState::Running),
        "completed" => Ok(AttemptState::Completed),
        "failed" => Ok(AttemptState::Failed),
        "cancelled" => Ok(AttemptState::Cancelled),
        "interrupted" => Ok(AttemptState::Interrupted),
        _ => Err(StoreError::MalformedRecord),
    }
}

pub(super) fn parse_effect_state(value: &str) -> Result<EffectState, StoreError> {
    match value {
        "intent" => Ok(EffectState::Intent),
        "dispatched" => Ok(EffectState::Dispatched),
        "settled" => Ok(EffectState::Settled),
        "unknown" => Ok(EffectState::Unknown),
        _ => Err(StoreError::MalformedRecord),
    }
}

#[cfg(test)]
mod blocked_projection_tests {
    use super::project_blocked_run_state;
    use hull_core::RunState;

    #[test]
    fn only_marker_backed_interrupted_runs_project_as_blocked() {
        assert_eq!(
            project_blocked_run_state(RunState::Interrupted, false),
            RunState::Interrupted
        );
        assert_eq!(
            project_blocked_run_state(RunState::Interrupted, true),
            RunState::Blocked
        );
        assert_eq!(
            project_blocked_run_state(RunState::Completed, true),
            RunState::Completed
        );
    }
}
