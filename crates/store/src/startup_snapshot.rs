use super::{
    AttemptRecord, EffectRecord, Generation, HumanControlLeaseRecord, OwnerFence, OwnerLease,
    ProjectId, QueueItemSnapshot, RunId, RunRecord, SeatLifecycleRecord, StartupSnapshot, Store,
    StoreError, current_cursor, load_pending_staged_writes, load_pending_wakes,
    load_unsettled_effects, parse_attempt_state, parse_id, parse_run_state,
    parse_seat_lifecycle_state, parse_timestamp,
};
use rusqlite::{Transaction, params};

impl Store {
    /// Returns all startup reconciliation inputs from one bounded `SQLite` read transaction.
    ///
    /// Returns [`StoreError::LimitExceeded`] instead of a partial snapshot when any projection
    /// exceeds the cap or the combined record count is too large.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project, or a database,
    /// deserialization, or limit error if the snapshot cannot be returned completely.
    pub fn startup_snapshot(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<StartupSnapshot, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(max_records + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let cursor = current_cursor(&transaction)?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;

            let runs = load_runs(&transaction, &project_text, query_limit, max_records)?;
            let attempts = load_attempts(&transaction, &project_text, query_limit, max_records)?;
            let effects = load_effects(
                &transaction,
                &project_text,
                query_limit,
                max_records,
                runs.len().saturating_add(attempts.len()),
            )?;
            let obligations =
                load_obligations(&transaction, &project_text, query_limit, max_records)?;
            let wakes = load_pending_wakes(&transaction, project, None, max_records)?;
            let owners = load_owners(&transaction, &project_text, query_limit, max_records)?;
            let seats = load_seats(
                &transaction,
                project,
                &project_text,
                query_limit,
                max_records,
            )?;
            let human_control_leases = load_human_control_leases(
                &transaction,
                project,
                &project_text,
                query_limit,
                max_records,
            )?;
            let staged_writes = load_pending_staged_writes(&transaction, project, max_records)?;
            enforce_combined_limit(
                max_records,
                [
                    runs.len(),
                    attempts.len(),
                    effects.len(),
                    obligations.len(),
                    wakes.len(),
                    owners.len(),
                    seats.len(),
                    human_control_leases.len(),
                    staged_writes.len(),
                ],
            )?;
            transaction.commit()?;
            Ok(StartupSnapshot {
                project,
                cursor,
                runs,
                attempts,
                unsettled_effects: effects,
                obligations,
                wakes,
                owners,
                seats,
                human_control_leases,
                staged_writes,
            })
        })
    }
}

fn ensure_project_exists(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<(), StoreError> {
    let project_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [project_text],
        |row| row.get(0),
    )?;
    if project_exists {
        Ok(())
    } else {
        Err(StoreError::ProjectNotFound)
    }
}

fn load_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<RunRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT context_json,state FROM runs WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (context, state) = row?;
        records.push(RunRecord {
            context: serde_json::from_str(&context)?,
            state: parse_run_state(&state)?,
        });
        check_projection_limit(records.len(), max_records)?;
    }
    Ok(records)
}

fn load_attempts(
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

fn load_effects(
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

fn load_obligations(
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

fn load_owners(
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

fn load_seats(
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

fn load_human_control_leases(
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

fn parse_generation(value: i64) -> Result<Generation, StoreError> {
    Generation::new(parse_unsigned(value)?)
        .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn parse_unsigned(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
}

fn check_projection_limit(count: usize, limit: usize) -> Result<(), StoreError> {
    if count > limit {
        Err(StoreError::LimitExceeded)
    } else {
        Ok(())
    }
}

fn enforce_combined_limit(
    max_records: usize,
    projections: impl IntoIterator<Item = usize>,
) -> Result<(), StoreError> {
    let total = projections.into_iter().fold(0_usize, usize::saturating_add);
    check_projection_limit(total, max_records)
}
