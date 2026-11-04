use super::run_state::project_blocked_run_state;
use super::{
    AttemptId, AttemptRecord, ContentHash, EffectRecord, EffectState, EventCursor, Generation,
    GenerationRetrySnapshot, HumanControlLeaseRecord, OwnerFence, OwnerLease, PendingStagedWrite,
    ProjectId, ProjectRelativePath, QueueItemSnapshot, RunContext, RunId, RunRecord,
    SeatLifecycleRecord, StartupRecoverySnapshot, StartupSnapshot, Store, StoreError, Timestamp,
    WakeIntent, current_cursor, load_unsettled_effects, parse_attempt_state, parse_effect_state,
    parse_id, parse_run_state, parse_seat_lifecycle_state, parse_timestamp, parse_wake_failure,
    parse_wake_state, parse_wake_stop_reason,
};
use hull_core::{AttemptState, RunState};
use rusqlite::{OptionalExtension, Transaction, params};
use std::collections::HashSet;

/// Complete, seat-scoped inputs for one idle decision, read from a single SQLite snapshot.
///
/// Historical runs and attempts are not returned. Their active-state contribution is counted
/// directly in SQLite, so old completed history does not make idle reconciliation hit the
/// project-wide [`StartupSnapshot`] materialization limit.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatIdleSnapshot {
    pub cursor: EventCursor,
    pub seat: Option<SeatLifecycleRecord>,
    pub human_control_lease: Option<HumanControlLeaseRecord>,
    pub running_runs: usize,
    pub running_attempts: usize,
    pub unsettled_effects: usize,
    pub pending_obligations: usize,
    pub eligible_wakes: usize,
}

impl Store {
    /// Reads the current seat lifecycle rows without loading historical runs, attempts, or events.
    ///
    /// This is suitable for callers that only need to enumerate seats for per-seat reconciliation.
    /// It returns the complete bounded roster or `LimitExceeded`, never a partial list.
    ///
    /// # Errors
    /// Returns an error for an invalid bound, a missing project, an oversized roster, or a failed
    /// query or lifecycle record decode.
    pub fn seat_lifecycle_records(
        &self,
        project: ProjectId,
        max_records: usize,
    ) -> Result<Vec<SeatLifecycleRecord>, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        let query_limit = i64::try_from(max_records + 1)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;
            let seats = load_seats(
                &transaction,
                project,
                &project_text,
                query_limit,
                max_records,
            )?;
            transaction.commit()?;
            Ok(seats)
        })
    }

    /// Reads only the state needed to decide whether one seat may become idle.
    ///
    /// The lifecycle row, control revision, blocker counts, and event cursor come from one SQLite
    /// read transaction. `max_records` bounds the relevant seat-scoped projection, not the
    /// project's completed run/attempt history. No partial result is returned when the active
    /// projection exceeds the bound.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project,
    /// [`StoreError::LimitExceeded`] for an invalid bound or oversized active projection, and a
    /// database or malformed-record error when persisted state cannot be read safely.
    pub fn seat_idle_snapshot(
        &self,
        project: ProjectId,
        seat: hull_core::SeatId,
        now: Timestamp,
        max_records: usize,
    ) -> Result<SeatIdleSnapshot, StoreError> {
        if max_records == 0 || max_records > 10_000 {
            return Err(StoreError::LimitExceeded);
        }
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            let seat_text = seat.to_string();
            ensure_project_exists(&transaction, &project_text)?;
            let cursor = current_cursor(&transaction)?;
            let seat_record = load_idle_seat_record(&transaction, project, &project_text, &seat_text)?;
            let human_control_lease = load_idle_control_record(
                &transaction,
                project,
                &project_text,
                &seat_text,
            )?;
            let now_text = now.as_utc().to_rfc3339();
            let running_runs = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM runs WHERE project_id=?1 AND owner_seat=?2 AND state='running'",
                params![project_text, seat_text],
            )?;
            let running_attempts = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM attempts a JOIN runs r ON r.id=a.run_id
                 WHERE r.project_id=?1 AND a.owner_seat=?2 AND a.state='running'",
                params![project_text, seat_text],
            )?;
            let unsettled_effects = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM effects e JOIN runs r ON r.id=e.run_id
                 WHERE r.project_id=?1 AND r.owner_seat=?2
                   AND e.state IN ('intent','dispatched','unknown')",
                params![project_text, seat_text],
            )?;
            let pending_obligations = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM queue_items q JOIN tasks t ON t.id=q.task_id
                 WHERE t.project_id=?1 AND q.owner=?2 AND q.state='pending'",
                params![project_text, seat_text],
            )?;
            let eligible_wakes = count_rows(
                &transaction,
                "SELECT COUNT(*) FROM wake_intents
                 WHERE project_id=?1 AND target_seat=?2 AND state='pending' AND stop_reason IS NULL
                   AND (next_attempt_at IS NULL OR next_attempt_at<=?3)",
                params![project_text, seat_text, now_text],
            )?;
            let relevant_records = [
                running_runs,
                running_attempts,
                unsettled_effects,
                pending_obligations,
                eligible_wakes,
                usize::from(seat_record.is_some()),
                usize::from(human_control_lease.is_some()),
            ]
            .into_iter()
            .fold(0_usize, usize::saturating_add);
            check_projection_limit(relevant_records, max_records)?;
            transaction.commit()?;
            Ok(SeatIdleSnapshot {
                cursor,
                seat: seat_record,
                human_control_lease,
                running_runs,
                running_attempts,
                unsettled_effects,
                pending_obligations,
                eligible_wakes,
            })
        })
    }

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

    /// Returns all actionable recovery inputs, scanning historical rows in bounded pages.
    ///
    /// Pages share a single read transaction, so a retained Store clone cannot produce a mixed
    /// cross-page view. The method returns no partial result on a database or decoding error.
    /// `page_size` bounds each database page. Pending staged writes retain their independent
    /// caller-selected limit because filesystem reconciliation is itself bounded.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ProjectNotFound`] for an unknown project, or a database,
    /// deserialization, or pending-staged-write limit error if the complete view is unavailable.
    pub fn startup_recovery_snapshot(
        &self,
        project: ProjectId,
        page_size: usize,
        max_pending_staged_writes: usize,
    ) -> Result<StartupRecoverySnapshot, StoreError> {
        self.startup_recovery_snapshot_with_page_hook(
            project,
            page_size,
            max_pending_staged_writes,
            || {},
        )
    }

    /// Returns whether durable project state requires startup recovery before new work begins.
    ///
    /// The query covers active runs and attempts, unresolved external effects, staged writes, and
    /// pending patch snapshots in one SQLite read transaction.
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

    fn startup_recovery_snapshot_with_page_hook(
        &self,
        project: ProjectId,
        page_size: usize,
        max_pending_staged_writes: usize,
        mut after_run_page: impl FnMut(),
    ) -> Result<StartupRecoverySnapshot, StoreError> {
        if page_size == 0 || page_size > 10_000 || max_pending_staged_writes == 0 {
            return Err(StoreError::LimitExceeded);
        }
        let page_limit = i64::try_from(page_size)
            .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
        self.with_connection(|connection| {
            let transaction = connection.unchecked_transaction()?;
            let project_text = project.to_string();
            ensure_project_exists(&transaction, &project_text)?;

            let runs =
                load_recovery_runs(&transaction, &project_text, page_limit, &mut after_run_page)?;
            let attempts = load_recovery_attempts(&transaction, &project_text, page_limit)?;
            let unsettled_effect_runs =
                load_unsettled_effect_runs(&transaction, &project_text, page_limit)?;
            let owners = load_recovery_owners(&transaction, &project_text)?;
            let staged_writes =
                load_pending_staged_writes(&transaction, project, max_pending_staged_writes)?;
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
                staged_writes,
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

pub(crate) fn project_has_recovery_blockers(
    transaction: &Transaction<'_>,
    project: ProjectId,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runs WHERE project_id=?1 AND state IN ('running','uncertain'))
             OR EXISTS(SELECT 1 FROM attempts a JOIN runs r ON r.id=a.run_id WHERE r.project_id=?1 AND a.state='running')
             OR EXISTS(SELECT 1 FROM effects e JOIN runs r ON r.id=e.run_id WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown'))
             OR EXISTS(SELECT 1 FROM staged_writes WHERE project_id=?1 AND state='pending')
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
    let row: Option<(String, String, bool)> = transaction
        .query_row(
            "SELECT context_json,state,
                EXISTS(SELECT 1 FROM blocked_run_resumes b WHERE b.run_id=runs.id)
             FROM runs WHERE project_id=?1 AND id=?2",
            params![project.to_string(), run.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(context, state, has_blocked_marker)| {
        let context: RunContext = serde_json::from_str(&context)?;
        let state = project_blocked_run_state(parse_run_state(&state)?, has_blocked_marker);
        Ok(RunRecord { context, state })
    })
    .transpose()
}

fn load_idle_seat_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    seat_text: &str,
) -> Result<Option<SeatLifecycleRecord>, StoreError> {
    let row: Option<(String, String, String, String, i64)> = transaction
        .query_row(
            "SELECT seat_id,state,last_activity_utc,source_revision,revision
             FROM seat_lifecycle WHERE project_id=?1 AND seat_id=?2",
            params![project_text, seat_text],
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
    row.map(|(seat, state, activity, source_revision, revision)| {
        Ok(SeatLifecycleRecord {
            project,
            seat: parse_id(&seat)?,
            state: parse_seat_lifecycle_state(&state)?,
            last_activity_utc: parse_timestamp(&activity)?,
            source_revision: serde_json::from_str(&source_revision)?,
            revision: parse_unsigned(revision)?,
        })
    })
    .transpose()
}

fn load_idle_control_record(
    transaction: &Transaction<'_>,
    project: ProjectId,
    project_text: &str,
    seat_text: &str,
) -> Result<Option<HumanControlLeaseRecord>, StoreError> {
    let row: Option<(String, Option<i64>, i64, Option<String>)> = transaction
        .query_row(
            "SELECT seat_id,generation,control_revision,expires_at FROM human_control_state
             WHERE project_id=?1 AND seat_id=?2",
            params![project_text, seat_text],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(seat, generation, control_revision, expiry)| {
        let expires_at = expiry.map(|value| parse_timestamp(&value)).transpose()?;
        Ok(HumanControlLeaseRecord {
            project,
            seat: parse_id(&seat)?,
            generation: generation.map(parse_generation).transpose()?,
            control_revision: parse_unsigned(control_revision)?,
            revoked: expires_at.is_none(),
            expires_at,
        })
    })
    .transpose()
}

fn count_rows<P: rusqlite::Params>(
    transaction: &Transaction<'_>,
    sql: &str,
    parameters: P,
) -> Result<usize, StoreError> {
    let count: i64 = transaction.query_row(sql, parameters, |row| row.get(0))?;
    usize::try_from(count).map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))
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

fn load_pending_staged_writes(
    transaction: &Transaction<'_>,
    project: ProjectId,
    limit: usize,
) -> Result<Vec<PendingStagedWrite>, StoreError> {
    let query_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|source| StoreError::caused(StoreError::LimitExceeded, source))?;
    let mut statement = transaction.prepare(
        "SELECT s.command_id,s.project_id,s.root_identity,s.run_id,s.path,s.expected_hash,s.new_hash,r.context_json
         FROM staged_writes s JOIN runs r ON r.id=s.run_id
         WHERE s.project_id=?1 AND s.state='pending' ORDER BY s.rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project.to_string(), query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    let mut writes = Vec::new();
    for row in rows {
        if writes.len() == limit {
            return Err(StoreError::LimitExceeded);
        }
        let (command, project, root, run, path, expected, new_hash, context_json) = row?;
        let context: RunContext = serde_json::from_str(&context_json)?;
        writes.push(PendingStagedWrite {
            command_id: parse_id(&command)?,
            project: parse_id(&project)?,
            root_identity: root,
            run: parse_id(&run)?,
            path: ProjectRelativePath::new(path)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            expected_hash: expected
                .map(ContentHash::new)
                .transpose()
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            new_hash: ContentHash::new(new_hash)
                .map_err(|source| StoreError::caused(StoreError::MalformedRecord, source))?,
            owner_fence: context.owner,
        });
    }
    Ok(writes)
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

fn load_recovery_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
    page_limit: i64,
    after_page: &mut impl FnMut(),
) -> Result<Vec<RunRecord>, StoreError> {
    let mut active = Vec::new();
    let mut after_rowid = 0_i64;
    loop {
        let page = {
            let mut statement = transaction.prepare(
                "SELECT rowid,context_json,state FROM runs
                 WHERE project_id=?1 AND rowid>?2 ORDER BY rowid LIMIT ?3",
            )?;
            statement
                .query_map(params![project_text, after_rowid, page_limit], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if page.is_empty() {
            break;
        }
        after_page();
        for (rowid, context_json, state_text) in page {
            after_rowid = rowid;
            let context = serde_json::from_str(&context_json)?;
            let state = parse_run_state(&state_text)?;
            if matches!(state, RunState::Running | RunState::Uncertain) {
                active.push(RunRecord { context, state });
            }
        }
    }
    Ok(active)
}

fn load_recovery_attempts(
    transaction: &Transaction<'_>,
    project_text: &str,
    page_limit: i64,
) -> Result<Vec<AttemptRecord>, StoreError> {
    let mut running = Vec::new();
    let mut after_rowid = 0_i64;
    loop {
        let page = {
            let mut statement = transaction.prepare(
                "SELECT a.rowid,a.run_id,a.attempt_id,a.state,a.route_json,a.owner_seat,a.owner_generation
                 FROM attempts a JOIN runs r ON r.id=a.run_id
                 WHERE r.project_id=?1 AND a.rowid>?2 ORDER BY a.rowid LIMIT ?3",
            )?;
            statement
                .query_map(params![project_text, after_rowid, page_limit], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if page.is_empty() {
            break;
        }
        for (rowid, run, attempt, state_text, route, seat, generation) in page {
            after_rowid = rowid;
            let record = AttemptRecord {
                run: parse_id(&run)?,
                attempt: parse_id(&attempt)?,
                state: parse_attempt_state(&state_text)?,
                route: serde_json::from_str(&route)?,
                owner: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
            };
            if record.state == AttemptState::Running {
                running.push(record);
            }
        }
    }
    Ok(running)
}

fn load_unsettled_effect_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
    page_limit: i64,
) -> Result<HashSet<RunId>, StoreError> {
    let mut run_ids = HashSet::new();
    let mut after_rowid = 0_i64;
    loop {
        let page = {
            let mut statement = transaction.prepare(
                "SELECT e.rowid,e.run_id,e.attempt_id,e.effect_id,e.call_id,e.tool_name,
                        e.arguments_hash,e.state,e.outcome_json,e.dispatch_seat,e.dispatch_generation
                 FROM effects e JOIN runs r ON r.id=e.run_id
                 WHERE r.project_id=?1 AND e.state IN ('intent','dispatched','unknown')
                   AND e.rowid>?2
                 ORDER BY e.rowid LIMIT ?3",
            )?;
            statement
                .query_map(params![project_text, after_rowid, page_limit], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, Option<String>>(9)?,
                        row.get::<_, Option<i64>>(10)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        if page.is_empty() {
            break;
        }
        for (
            rowid,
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
        ) in page
        {
            after_rowid = rowid;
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
                        .map_err(|source| {
                            StoreError::caused(StoreError::MalformedRecord, source)
                        })?,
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
    }
    Ok(run_ids)
}

fn load_recovery_owners(
    transaction: &Transaction<'_>,
    project_text: &str,
) -> Result<Vec<OwnerLease>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT seat_id,generation,expires_at FROM owner_leases
         WHERE seat_id IN (
             SELECT owner_seat FROM runs WHERE project_id=?1 AND state='running'
         ) ORDER BY seat_id",
    )?;
    let rows = statement.query_map([project_text], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (seat, generation, expiry) = row?;
        Ok(OwnerLease {
            fence: OwnerFence::new(parse_id(&seat)?, parse_generation(generation)?),
            expires_at: parse_timestamp(&expiry)?,
        })
    })
    .collect()
}

fn load_runs(
    transaction: &Transaction<'_>,
    project_text: &str,
    query_limit: i64,
    max_records: usize,
) -> Result<Vec<RunRecord>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT context_json,state,
            EXISTS(SELECT 1 FROM blocked_run_resumes b WHERE b.run_id=runs.id)
         FROM runs WHERE project_id=?1 ORDER BY rowid LIMIT ?2",
    )?;
    let rows = statement.query_map(params![project_text, query_limit], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (context, state, has_blocked_marker) = row?;
        let context: RunContext = serde_json::from_str(&context)?;
        let state = project_blocked_run_state(parse_run_state(&state)?, has_blocked_marker);
        records.push(RunRecord { context, state });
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

#[cfg(test)]
mod tests {
    use super::{Store, StoreError};
    use crate::{
        AttemptId, AttemptRecord, AttemptRouteSnapshot, AttemptState, CommandId, ContentHash,
        CreateWorkInput, ProjectId, ProjectRelativePath, RunContext, RunId, RunRecord, RunState,
        Scope, SeatId, SourceRevision, TaskId, Timestamp,
    };
    use rusqlite::params;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    struct RecoveryFixture {
        _directory: tempfile::TempDir,
        store: Store,
        project: ProjectId,
        task: TaskId,
        owner: crate::OwnerFence,
        running_context: RunContext,
        running_attempt: AttemptId,
        route: AttemptRouteSnapshot,
    }

    #[test]
    fn startup_and_generation_snapshots_handle_long_history_and_retry_state() {
        let fixture = recovery_fixture();
        let (snapshot, new_run) = assert_clone_write_waits_for_snapshot(&fixture);

        assert_eq!(
            snapshot.runs,
            vec![RunRecord {
                context: fixture.running_context.clone(),
                state: RunState::Running,
            }]
        );
        assert_eq!(
            snapshot.attempts,
            vec![AttemptRecord {
                run: fixture.running_context.run,
                attempt: fixture.running_attempt,
                state: AttemptState::Running,
                route: fixture.route.clone(),
                owner: fixture.owner,
            }]
        );
        assert!(snapshot.unsettled_effect_runs.is_empty());
        assert_generation_retry_snapshot_selection(&fixture);
        let next_snapshot = fixture
            .store
            .startup_recovery_snapshot(fixture.project, 17, 10_000)
            .unwrap();
        assert!(
            next_snapshot
                .runs
                .iter()
                .any(|record| record.context.run == new_run)
        );
        assert_eq!(
            fixture
                .store
                .run_record(fixture.project, new_run)
                .unwrap()
                .unwrap()
                .context
                .run,
            new_run
        );
        assert_eq!(
            fixture
                .store
                .latest_run_for_task(fixture.project, fixture.task)
                .unwrap()
                .unwrap()
                .context
                .run,
            new_run
        );
        let missing_task = TaskId::new();
        assert!(
            fixture
                .store
                .latest_run_for_task(fixture.project, missing_task)
                .unwrap()
                .is_none()
        );
        let latest_runs = fixture
            .store
            .latest_runs_for_tasks(fixture.project, &[fixture.task, missing_task])
            .unwrap();
        assert_eq!(latest_runs.len(), 1);
        assert_eq!(latest_runs[0].context.run, new_run);
        assert!(matches!(
            fixture.store.startup_snapshot(fixture.project, 10_000),
            Err(StoreError::LimitExceeded)
        ));
        let lifecycle_records = fixture
            .store
            .seat_lifecycle_records(fixture.project, 1)
            .unwrap();
        assert_eq!(lifecycle_records.len(), 1);
        assert_eq!(lifecycle_records[0].seat, fixture.owner.seat);
        let idle = fixture
            .store
            .seat_idle_snapshot(fixture.project, fixture.owner.seat, Timestamp::now(), 16)
            .unwrap();
        assert_eq!(idle.running_runs, 2); // Original run plus the concurrent write after the snapshot.
        assert_eq!(idle.running_attempts, 1);
        assert_eq!(idle.unsettled_effects, 0);
        assert_eq!(idle.pending_obligations, 1);
        assert_eq!(idle.eligible_wakes, 0);
    }

    fn assert_generation_retry_snapshot_selection(fixture: &RecoveryFixture) {
        let retry_snapshot = fixture
            .store
            .generation_retry_snapshot(
                fixture.project,
                fixture.running_context.run,
                fixture.running_attempt,
            )
            .unwrap();
        let running_run = RunRecord {
            context: fixture.running_context.clone(),
            state: RunState::Running,
        };
        let running_attempt = AttemptRecord {
            run: fixture.running_context.run,
            attempt: fixture.running_attempt,
            state: AttemptState::Running,
            route: fixture.route.clone(),
            owner: fixture.owner,
        };
        assert_eq!(retry_snapshot.run, Some(running_run));
        assert_eq!(
            retry_snapshot.requested_attempt,
            Some(running_attempt.clone())
        );
        assert_eq!(retry_snapshot.latest_attempt, Some(running_attempt.clone()));

        let latest_attempt_id = AttemptId::new();
        fixture
            .store
            .inner
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                 VALUES(?1,?2,'interrupted',?3,?4,?5)",
                params![
                    fixture.running_context.run.to_string(),
                    latest_attempt_id.to_string(),
                    serde_json::to_string(&fixture.route).unwrap(),
                    fixture.owner.seat.to_string(),
                    i64::try_from(fixture.owner.generation.get()).unwrap(),
                ],
            )
            .unwrap();
        let latest_attempt = AttemptRecord {
            run: fixture.running_context.run,
            attempt: latest_attempt_id,
            state: AttemptState::Interrupted,
            route: fixture.route.clone(),
            owner: fixture.owner,
        };
        let retry_snapshot = fixture
            .store
            .generation_retry_snapshot(
                fixture.project,
                fixture.running_context.run,
                fixture.running_attempt,
            )
            .unwrap();
        assert_eq!(retry_snapshot.requested_attempt, Some(running_attempt));
        assert_eq!(retry_snapshot.latest_attempt, Some(latest_attempt.clone()));

        let retry_snapshot = fixture
            .store
            .generation_retry_snapshot(
                fixture.project,
                fixture.running_context.run,
                AttemptId::new(),
            )
            .unwrap();
        assert_eq!(retry_snapshot.requested_attempt, None);
        assert_eq!(retry_snapshot.latest_attempt, Some(latest_attempt));

        let foreign_project = ProjectId::new();
        fixture
            .store
            .create_project(CommandId::new(), foreign_project, "another project")
            .unwrap();
        let retry_snapshot = fixture
            .store
            .generation_retry_snapshot(
                foreign_project,
                fixture.running_context.run,
                fixture.running_attempt,
            )
            .unwrap();
        assert_eq!(retry_snapshot.run, None);
        assert_eq!(retry_snapshot.requested_attempt, None);
        assert_eq!(retry_snapshot.latest_attempt, None);
    }

    fn recovery_fixture() -> RecoveryFixture {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("recovery.sqlite3")).unwrap();
        let project = ProjectId::new();
        let seat = SeatId::new();
        let task = TaskId::new();
        store
            .create_project(CommandId::new(), project, "paged recovery")
            .unwrap();
        store
            .create_seat(CommandId::new(), project, seat, "Worker", "worker")
            .unwrap();
        store
            .create_work(CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Historical work".into(),
                outcome: "Recover the newest run".into(),
                done_condition: "A recovery snapshot finds it".into(),
                first_obligation: hull_core::QueueItemId::new(),
                owner: seat,
                source_revision: None,
            })
            .unwrap();

        let operation = store
            .begin_project_operation(project)
            .expect("project operation is admitted");
        let lease = store
            .acquire_owner(
                seat,
                "recovery-scan-test",
                Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                &operation.as_ref(),
            )
            .unwrap();
        operation.complete_without_generation(&store).unwrap();
        let owner = lease.fence;
        let running_attempt = AttemptId::new();
        let route = fixture_route();
        let running_context =
            seed_recovery_history(&store, project, seat, task, owner, running_attempt, &route);
        RecoveryFixture {
            _directory: directory,
            store,
            project,
            task,
            owner,
            running_context,
            running_attempt,
            route,
        }
    }

    fn seed_recovery_history(
        store: &Store,
        project: ProjectId,
        seat: SeatId,
        task: TaskId,
        owner: crate::OwnerFence,
        running_attempt: AttemptId,
        route: &AttemptRouteSnapshot,
    ) -> RunContext {
        let mut running_context = None;
        {
            let mut connection = store.inner.connection.lock().unwrap();
            let transaction = connection.transaction().unwrap();
            for index in 0..10_001 {
                let run = RunId::new();
                let context = RunContext::new(
                    run,
                    task,
                    Scope::new(project, None, None).unwrap(),
                    owner,
                    Vec::new(),
                );
                let state = if index == 10_000 {
                    running_context = Some(context.clone());
                    "running"
                } else {
                    "completed"
                };
                transaction
                    .execute(
                        "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                         VALUES(?1,?2,?3,?4,?5,?6,?7)",
                        params![
                            run.to_string(),
                            project.to_string(),
                            task.to_string(),
                            serde_json::to_string(&context).unwrap(),
                            state,
                            seat.to_string(),
                            1_i64,
                        ],
                    )
                    .unwrap();
                if index == 10_000 {
                    transaction
                        .execute(
                            "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                             VALUES(?1,?2,'running',?3,?4,?5)",
                            params![
                                run.to_string(),
                                running_attempt.to_string(),
                                serde_json::to_string(&route).unwrap(),
                                owner.seat.to_string(),
                                i64::try_from(owner.generation.get()).unwrap(),
                            ],
                        )
                        .unwrap();
                }
            }
            transaction.commit().unwrap();
        }
        running_context.unwrap()
    }

    fn fixture_route() -> AttemptRouteSnapshot {
        AttemptRouteSnapshot {
            provider: "fixture".into(),
            route: "fixture-route".into(),
            model: "fixture-model".into(),
            source_revision: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"fixture route"),
            ),
            credential_ref: None,
        }
    }

    fn assert_clone_write_waits_for_snapshot(
        fixture: &RecoveryFixture,
    ) -> (super::StartupRecoverySnapshot, RunId) {
        let writer_store = fixture.store.clone();
        let (writer_started, started_rx) = mpsc::channel();
        let (writer_finished, finished_rx) = mpsc::channel();
        let mut writer = None;
        let mut triggered = false;
        let snapshot = fixture
            .store
            .startup_recovery_snapshot_with_page_hook(fixture.project, 17, 10_000, || {
                if triggered {
                    return;
                }
                triggered = true;
                let writer_store = writer_store.clone();
                let run = RunId::new();
                let project = fixture.project;
                let context = RunContext::new(
                    run,
                    fixture.task,
                    Scope::new(project, None, None).unwrap(),
                    fixture.owner,
                    Vec::new(),
                );
                let writer_started = writer_started.clone();
                let writer_finished = writer_finished.clone();
                writer = Some(thread::spawn(move || {
                    writer_started.send(()).unwrap();
                    let result =
                        writer_store
                            .begin_project_operation(project)
                            .and_then(|operation| {
                                writer_store
                                    .begin_run(CommandId::new(), context, &operation.as_ref())
                                    .map(|_| operation)
                            });
                    writer_finished.send((run, result.is_ok())).unwrap();
                }));
                started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                thread::sleep(Duration::from_millis(20));
                assert!(finished_rx.try_recv().is_err());
            })
            .unwrap();
        let (new_run, write_succeeded) = finished_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(
            write_succeeded,
            "retained clone writer should proceed after the read commits"
        );
        writer.unwrap().join().unwrap();
        assert_eq!(snapshot.runs.len(), 1);
        (snapshot, new_run)
    }
}
