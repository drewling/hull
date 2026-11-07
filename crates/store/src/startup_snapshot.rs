mod idle;
mod loaders;

pub use idle::SeatIdleSnapshot;

use self::loaders::{
    load_attempts, load_effects, load_human_control_leases, load_obligations, load_owners,
    load_recovery_attempts, load_recovery_owners, load_recovery_runs, load_runs, load_seats,
    load_unsettled_effect_runs,
};
use super::{
    AttemptId, AttemptRecord, Generation, GenerationRetrySnapshot, OwnerFence, ProjectId,
    RunContext, RunId, RunRecord, StartupRecoverySnapshot, StartupSnapshot, Store, StoreError,
    Timestamp, WakeIntent, current_cursor, parse_attempt_state, parse_id, parse_run_state,
    parse_timestamp, parse_wake_failure, parse_wake_state, parse_wake_stop_reason,
};
use rusqlite::{OptionalExtension, Transaction, params};

impl Store {
    /// Loads only retry-detection state for one generation from a consistent SQLite read.
    ///
    /// This avoids making a generation depend on materializing the complete project-wide
    /// [`StartupSnapshot`]. The latest attempt is returned separately from the requested attempt
    /// because either may be needed to validate a retry.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project, or a database or
    /// deserialization error if the requested run or attempt is malformed.
    pub fn generation_retry_snapshot(
        &self,
        project: ProjectId,
        run: RunId,
        requested_attempt: AttemptId,
    ) -> Result<GenerationRetrySnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;

            let run_record = load_generation_retry_run(&transaction, project, run)?;
            let (requested_attempt_record, latest_attempt) = if run_record.is_some() {
                (
                    load_generation_retry_attempt(&transaction, run, Some(requested_attempt))?,
                    load_generation_retry_attempt(&transaction, run, None)?,
                )
            } else {
                (None, None)
            };

            transaction.commit()?;
            Ok(GenerationRetrySnapshot {
                run: run_record,
                requested_attempt: requested_attempt_record,
                latest_attempt,
            })
        })
    }

    /// Returns all actionable recovery inputs from one SQLite read transaction.
    ///
    /// The queries select only active runs, attempts, and unsettled effects, so completed history
    /// is not materialized just to find the recovery projection. The method returns no partial
    /// result on a database or decoding error.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project, or a database or
    /// deserialization error if the complete view is unavailable.
    pub fn startup_recovery_snapshot(
        &self,
        project: ProjectId,
    ) -> Result<StartupRecoverySnapshot, StoreError> {
        self.startup_recovery_snapshot_with_hook(project, || {})
    }

    /// Returns whether durable project state requires startup recovery before new work begins.
    ///
    /// The query covers active runs and attempts, unresolved external effects, and pending
    /// mutation snapshots in one SQLite read transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] if the project does not exist, or a database
    /// error if the snapshot query fails.
    pub fn project_has_recovery_blockers(&self, project: ProjectId) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;
            let blocked = project_has_recovery_blockers(&transaction, project)?;
            transaction.commit()?;
            Ok(blocked)
        })
    }

    fn startup_recovery_snapshot_with_hook(
        &self,
        project: ProjectId,
        mut after_runs_loaded: impl FnMut(),
    ) -> Result<StartupRecoverySnapshot, StoreError> {
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;

            let runs = load_recovery_runs(&transaction, &project_text)?;
            after_runs_loaded();
            let attempts = load_recovery_attempts(&transaction, &project_text)?;
            let unsettled_effect_runs = load_unsettled_effect_runs(&transaction, &project_text)?;
            let owners = load_recovery_owners(&transaction, &project_text)?;
            let pending_project_mutation_snapshots: bool = transaction.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM project_mutation_snapshots s
                     JOIN project_mutation_rounds r ON r.id=s.round_id
                     WHERE r.project_id=?1 AND s.state='pending'
                 )",
                [&project_text],
                |row| row.get(0),
            )?;

            transaction.commit()?;
            Ok(StartupRecoverySnapshot {
                runs,
                attempts,
                unsettled_effect_runs,
                owners,
                pending_project_mutation_snapshots,
            })
        })
    }

    /// Returns whether an incomplete patch before-image still requires manual recovery.
    ///
    /// This narrow query is safe during an active run, unlike `project_has_recovery_blockers`,
    /// which necessarily sees that running run as a startup blocker.
    ///
    /// # Errors
    ///
    /// Returns a database error if the pending-snapshot query fails.
    pub fn project_has_pending_mutation_snapshots(
        &self,
        project: ProjectId,
    ) -> Result<bool, StoreError> {
        self.with_connection(|connection| {
            let pending = connection.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM project_mutation_snapshots s
                     JOIN project_mutation_rounds r ON r.id=s.round_id
                     WHERE r.project_id=?1 AND s.state='pending'
                 )",
                [project.to_string()],
                |row| row.get(0),
            )?;
            Ok(pending)
        })
    }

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
            })
        })
    }
}

pub(crate) fn project_has_recovery_blockers(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r WHERE project_id=?1 AND (
                 state='running'
                 OR (state='uncertain' AND NOT EXISTS(
                     SELECT 1 FROM effects e WHERE e.run_id=r.id AND e.state='settled'
                       AND json_extract(e.outcome_json,'$.status')='unknown'
                 ))
             ))
             OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.state='running')
             OR EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown'))
             OR EXISTS(SELECT 1 FROM project_mutation_snapshots s
                       JOIN project_mutation_rounds r ON r.id=s.round_id
                       WHERE r.project_id=?1 AND s.state='pending')",
            [project.to_string()],
            |row| row.get(0),
        )
        .map_err(Into::into)
}

fn load_generation_retry_run(
    transaction: &Transaction<'_>,
    project: ProjectId,
    run: RunId,
) -> Result<Option<RunRecord>, StoreError> {
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT context_json,state
             FROM runs WHERE project_id=?1 AND id=?2",
            params![project.to_string(), run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(context, state)| {
        let context: RunContext = serde_json::from_str(&context)?;
        let state = parse_run_state(&state)?;
        Ok(RunRecord { context, state })
    })
    .transpose()
}

fn load_generation_retry_attempt(
    transaction: &Transaction<'_>,
    run: RunId,
    attempt: Option<AttemptId>,
) -> Result<Option<AttemptRecord>, StoreError> {
    let attempt_text = attempt.map(|attempt| attempt.to_string());
    let row: Option<(String, String, String, String, i64)> = transaction
        .query_row(
            "SELECT attempt_id,state,route_json,owner_seat,owner_generation FROM attempts
             WHERE run_id=?1 AND (?2 IS NULL OR attempt_id=?2)
             ORDER BY rowid DESC LIMIT 1",
            params![run.to_string(), attempt_text],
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
    row.map(|(attempt, state, route, seat, generation)| {
        Ok(AttemptRecord {
            run,
            attempt: parse_id(&attempt)?,
            state: parse_attempt_state(&state)?,
            route: serde_json::from_str(&route)?,
            owner: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
        })
    })
    .transpose()
}

fn load_pending_wakes(
    transaction: &Transaction<'_>,
    project: ProjectId,
    due_before: Option<Timestamp>,
    limit: usize,
) -> Result<Vec<WakeIntent>, StoreError> {
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let deadline = due_before.map(|value| value.as_utc().to_rfc3339());
    let mut statement = transaction.prepare(
        "SELECT id,project_id,task_id,target_seat,state,attempts,revision,next_attempt_at,last_failure,stop_reason,continuation_context
         FROM wake_intents WHERE project_id=?1 AND state='pending' AND stop_reason IS NULL
         AND (?2 IS NULL OR next_attempt_at IS NULL OR next_attempt_at<=?2)
         ORDER BY rowid LIMIT ?3",
    )?;
    let rows = statement.query_map(params![project.to_string(), deadline, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, Option<String>>(10)?,
        ))
    })?;
    let mut wakes = Vec::new();
    for row in rows {
        if wakes.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (
            id,
            project,
            task,
            target,
            state,
            attempts,
            revision,
            next_attempt_at,
            last_failure,
            stop_reason,
            continuation_context,
        ) = row?;
        wakes.push(WakeIntent {
            id: parse_id(&id)?,
            project: parse_id(&project)?,
            task: parse_id(&task)?,
            target: parse_id(&target)?,
            state: parse_wake_state(&state)?,
            attempts: u32::try_from(attempts)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            revision: u64::try_from(revision)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            next_attempt_at: next_attempt_at
                .map(|value| parse_timestamp(&value))
                .transpose()?,
            last_failure: last_failure
                .map(|value| parse_wake_failure(&value))
                .transpose()?,
            stop_reason: stop_reason
                .map(|value| parse_wake_stop_reason(&value))
                .transpose()?,
            continuation_context,
        });
    }
    Ok(wakes)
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

#[cfg(test)]
mod tests;
