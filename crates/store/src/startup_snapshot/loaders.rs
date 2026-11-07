//! Startup snapshot row loaders: the SQL reads behind each snapshot section.
use super::super::{
    AttemptRecord, ContentHash, EffectRecord, EffectState, Generation, HumanControlLeaseRecord,
    OwnerFence, OwnerLease, ProjectId, QueueItemSnapshot, RunContext, RunId, RunRecord,
    SeatLifecycleRecord, StartupRecoveryOwner, StoreError, load_unsettled_effects,
    parse_attempt_state, parse_effect_state, parse_id, parse_run_state, parse_seat_lifecycle_state,
    parse_timestamp,
};
use super::{check_projection_limit, parse_generation, parse_unsigned};
use rusqlite::{Transaction, params};
use std::collections::HashSet;

pub(super) fn load_recovery_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<Vec<RunRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT context_json,state FROM runs r
         WHERE project_id=?1 AND (
             state='running'
             OR (state='uncertain' AND NOT EXISTS(
                 SELECT 1 FROM effects e WHERE e.run_id=r.id AND e.state='settled'
                   AND json_extract(e.outcome_json,'$.status')='unknown'
             ))
         ) ORDER BY rowid",
    )?;
    let rows = statement.query_map([project_text], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut active = Vec::new();
    for row in rows {
        let (context_json, state_text) = row?;
        active.push(RunRecord {
            context: serde_json::from_str(&context_json)?,
            state: parse_run_state(&state_text)?,
        });
    }
    Ok(active)
}

pub(super) fn load_recovery_attempts(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<Vec<AttemptRecord>, StoreError> {
    let mut running = Vec::new();
    let mut statement = transaction.prepare(
        "SELECT a.run_id,a.attempt_id,a.state,a.route_json,a.owner_seat,a.owner_generation
         FROM attempts a JOIN runs r ON r.id=a.run_id
         WHERE r.project_id=?1 AND a.state='running' ORDER BY a.rowid",
    )?;
    let rows = statement.query_map([project_text], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
        ))
    })?;
    for row in rows {
        let (run, attempt, state_text, route, seat, generation) = row?;
        running.push(AttemptRecord {
            run: parse_id(&run)?,
            attempt: parse_id(&attempt)?,
            state: parse_attempt_state(&state_text)?,
            route: serde_json::from_str(&route)?,
            owner: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
        });
    }
    Ok(running)
}

pub(super) fn load_unsettled_effect_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<HashSet<RunId>, StoreError> {
    let mut run_ids = HashSet::new();
    let mut statement = transaction.prepare(
        "SELECT e.run_id,e.attempt_id,e.effect_id,e.call_id,e.tool_name,
                e.arguments_hash,e.state,e.outcome_json,e.dispatch_seat,e.dispatch_generation
         FROM effects e JOIN runs r ON r.id=e.run_id
         WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown')
         ORDER BY e.rowid",
    )?;
    let rows = statement.query_map([project_text], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<i64>>(9)?,
        ))
    })?;
    for row in rows {
        let (
            run,
            attempt,
            effect,
            call,
            tool_name,
            arguments_hash,
            state_text,
            outcome,
            dispatch_seat,
            dispatch_generation,
        ) = row?;
        let run_id = parse_id::<RunId>(&run)?;
        let state = parse_effect_state(&state_text)?;
        let dispatch_fence = dispatch_seat
            .zip(dispatch_generation)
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
        let _validated = EffectRecord {
            run: run_id,
            attempt: parse_id(&attempt)?,
            effect: parse_id(&effect)?,
            call: parse_id(&call)?,
            tool_name,
            arguments_hash: ContentHash::new(arguments_hash)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            state: if state == EffectState::Dispatched {
                EffectState::Unknown
            } else {
                state
            },
            outcome: outcome
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
            dispatch_fence,
        };
        run_ids.insert(run_id);
    }
    Ok(run_ids)
}

pub(super) fn load_recovery_owners(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<Vec<StartupRecoveryOwner>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT seat_id,generation,holder,expires_at FROM owner_leases
         WHERE seat_id IN (
             SELECT owner_seat FROM runs WHERE project_id=?1 AND state='running'
         ) ORDER BY seat_id",
    )?;
    let rows = statement.query_map([project_text], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (seat, generation, holder, expiry) = row?;
        Ok(StartupRecoveryOwner {
            fence: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
            holder,
            expires_at: parse_timestamp(&expiry)?,
        })
    })
    .collect()
}

pub(super) fn load_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<RunRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT context_json,state
         FROM runs WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (context, state) = row?;
        let context: RunContext = serde_json::from_str(&context)?;
        let state = parse_run_state(&state)?;
        records.push(RunRecord { context, state });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

pub(super) fn load_attempts(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<AttemptRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT a.run_id,a.attempt_id,a.state,a.route_json,a.owner_seat,a.owner_generation
         FROM attempts a JOIN runs r ON r.id=a.run_id
         WHERE r.project_id=?1 ORDER BY r.rowid,a.rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (run, attempt, state, route, seat, generation) = row?;
        records.push(AttemptRecord {
            run: parse_id(&run)?,
            attempt: parse_id(&attempt)?,
            state: parse_attempt_state(&state)?,
            route: serde_json::from_str(&route)?,
            owner: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

pub(super) fn load_effects(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
    prior_records: usize,
) -> Result<Vec<EffectRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT e.run_id FROM effects e JOIN runs r ON r.id=e.run_id
         WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown')
         GROUP BY e.run_id ORDER BY MIN(r.rowid) LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        row.get::<_, String>(0)
    })?;
    let mut run_ids = Vec::new();
    let effect_budget = max_records.saturating_sub(prior_records);
    for row in rows {
        run_ids.push(parse_id::<RunId>(&row?)?);
        check_projection_limit(run_ids.len(), effect_budget)?;
    }
    drop(statement);
    let mut records = Vec::new();
    for run in run_ids {
        let remaining = effect_budget.saturating_sub(records.len());
        records.extend(load_unsettled_effects(transaction, run, remaining)?);
        check_projection_limit(records.len(), effect_budget)?;
    }
    Ok(records)
}

pub(super) fn load_obligations(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<QueueItemSnapshot>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT q.id,q.task_id,q.owner,q.state,q.predecessor,q.successor
         FROM queue_items q JOIN tasks t ON t.id=q.task_id
         WHERE t.project_id=?1 AND q.state='pending' ORDER BY q.rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (id, task, owner, state, predecessor, successor) = row?;
        records.push(QueueItemSnapshot {
            id: parse_id(&id)?,
            task: parse_id(&task)?,
            owner: parse_id(&owner)?,
            state,
            predecessor: predecessor.map(|value| parse_id(&value)).transpose()?,
            successor: successor.map(|value| parse_id(&value)).transpose()?,
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

pub(super) fn load_owners(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<OwnerLease>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT seat_id,generation,expires_at FROM owner_leases
         WHERE seat_id IN (
             SELECT q.owner FROM queue_items q JOIN tasks t ON t.id=q.task_id WHERE t.project_id=?1
             UNION SELECT r.owner_seat FROM runs r WHERE r.project_id=?1
             UNION SELECT seat_id FROM seat_lifecycle WHERE project_id=?1
             UNION SELECT seat_id FROM human_control_state WHERE project_id=?1
         ) ORDER BY seat_id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (seat, generation, expiry) = row?;
        records.push(OwnerLease {
            fence: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
            expires_at: parse_timestamp(&expiry)?,
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

pub(super) fn load_seats(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<SeatLifecycleRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT seat_id,state,last_activity_utc,source_revision,revision
         FROM seat_lifecycle WHERE project_id=?1 ORDER BY seat_id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (seat, state, activity, source_revision, revision) = row?;
        records.push(SeatLifecycleRecord {
            project,
            seat: parse_id(&seat)?,
            state: parse_seat_lifecycle_state(&state)?,
            last_activity_utc: parse_timestamp(&activity)?,
            source_revision: serde_json::from_str(&source_revision)?,
            revision: parse_unsigned(revision)?,
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

pub(super) fn load_human_control_leases(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<HumanControlLeaseRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT seat_id,generation,control_revision,expires_at FROM human_control_state
         WHERE project_id=?1 ORDER BY seat_id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (seat, generation, control_revision, expiry) = row?;
        let revoked = expiry.is_none();
        records.push(HumanControlLeaseRecord {
            project,
            seat: parse_id(&seat)?,
            generation: generation.map(parse_generation).transpose()?,
            control_revision: parse_unsigned(control_revision)?,
            expires_at: expiry.map(|value| parse_timestamp(&value)).transpose()?,
            revoked,
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}
