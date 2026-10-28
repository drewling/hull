use hull_core::{
    AttemptState, ContentHash, Generation, OwnerFence, ProjectId, QueueItemId, RunContext, RunId,
    RunState, SeatId, TaskId,
};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{EffectRecord, EffectState, StoreError, parse_id, validate_fence};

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
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project_text, state, task_text)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if parse_id::<ProjectId>(&project_text)? != project {
        return Err(StoreError::ProjectNotFound);
    }
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let current_owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task_text],
            |row| row.get(0),
        )
        .optional()?;
    if current_owner.as_deref() != Some(&fence.seat.to_string()) {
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
    let current_item_matches = match source_item {
        Some(source_item) => current_item
            .as_ref()
            .is_some_and(|(id, _)| id == &source_item),
        None => !task_has_handoff(transaction, parse_id(&task)?)? && current_item.is_some(),
    };
    if !current_item_matches {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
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

pub(super) fn validate_run_terminal_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String, String, i64, Option<String>)> = transaction
        .query_row(
            "SELECT project_id,state,task_id,owner_seat,owner_generation,source_queue_item_id FROM runs WHERE id=?1",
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
    let Some((project, state, task, owner, generation, source_item)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let persisted_fence = OwnerFence::new(
        parse_id(&owner)?,
        Generation::new(
            u64::try_from(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        )
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    );
    if persisted_fence != fence {
        return Err(StoreError::WrongOwner);
    }
    let task_id = parse_id::<TaskId>(&task)?;
    let handed_off_source = match source_item.as_deref() {
        Some(source_item) => {
            source_item_was_handed_to_another_owner(transaction, task_id, source_item, fence.seat)?
        }
        None => false,
    };
    let current_item: Option<(String, String)> = transaction
        .query_row(
            "SELECT id,owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if handed_off_source {
        return Ok((parse_id(&project)?, true));
    }
    let current_item_matches = current_item.as_ref().is_some_and(|(id, owner)| {
        owner == &fence.seat.to_string()
            && match source_item.as_deref() {
                Some(source_item) => id == source_item,
                None => false,
            }
    });
    let legacy_owner_is_unambiguous = source_item.is_none()
        && !task_has_handoff(transaction, task_id)?
        && current_item
            .as_ref()
            .is_some_and(|(_, owner)| owner == &fence.seat.to_string());
    if current_item_matches || legacy_owner_is_unambiguous {
        return Ok((parse_id(&project)?, false));
    }
    Err(StoreError::WrongOwner)
}

pub(super) fn validate_run_recovery_fence(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, OwnerFence), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String, i64)> = transaction
        .query_row(
            "SELECT project_id,state,owner_seat,owner_generation FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((project, state, owner, generation)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let persisted_fence = OwnerFence::new(
        parse_id(&owner)?,
        Generation::new(
            u64::try_from(generation)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
        )
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
    );
    if persisted_fence.seat != fence.seat {
        return Err(StoreError::WrongOwner);
    }
    Ok((parse_id(&project)?, persisted_fence))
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
    let current_item_matches = match source_item.as_deref() {
        Some(source_item) => current_item
            .as_ref()
            .is_some_and(|(id, _)| id == source_item),
        None => !task_has_handoff(transaction, parse_id(&task)?)? && current_item.is_some(),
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
        RunState::Interrupted => "interrupted",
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
