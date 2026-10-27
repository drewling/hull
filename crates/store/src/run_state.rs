use hull_core::{
    AttemptState, ContentHash, Generation, OwnerFence, ProjectId, RunContext, RunId, RunState,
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
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, state, task)) = row else {
        return Err(StoreError::RunNotFound);
    };
    if state != "running" {
        return Err(StoreError::InvalidTransition);
    }
    let owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    if owner.as_deref() != Some(&fence.seat.to_string()) {
        return Err(StoreError::WrongOwner);
    }
    parse_id(&project)
}

pub(super) fn validate_run_owner_fence_for_attempt_start(
    transaction: &Transaction<'_>,
    run: RunId,
    fence: OwnerFence,
) -> Result<(ProjectId, bool), StoreError> {
    validate_fence(transaction, fence)?;
    let row: Option<(String, String, String)> = transaction
        .query_row(
            "SELECT project_id,state,task_id FROM runs WHERE id=?1",
            [run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project, state, task)) = row else {
        return Err(StoreError::RunNotFound);
    };
    let interrupted = match state.as_str() {
        "running" => false,
        "interrupted" => true,
        _ => return Err(StoreError::InvalidTransition),
    };
    let owner: Option<String> = transaction
        .query_row(
            "SELECT owner FROM queue_items WHERE task_id=?1 AND state='pending'",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    if owner.as_deref() != Some(&fence.seat.to_string()) {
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
