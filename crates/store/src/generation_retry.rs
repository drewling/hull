use super::{
    AttemptId, AttemptRecord, GenerationRetrySnapshot, ProjectId, RunContext, RunId, RunRecord,
    Store, StoreError, parse_attempt_state, parse_id, parse_run_state,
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
    let row: Option<(String, String, String, String)> = transaction
        .query_row(
            "SELECT attempt_id,state,route_json,owner_seat FROM attempts
             WHERE run_id=?1 AND (?2 IS NULL OR attempt_id=?2)
             ORDER BY rowid DESC LIMIT 1",
            params![run.to_string(), attempt_text],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(attempt, state, route, seat)| {
        Ok(AttemptRecord {
            run,
            attempt: parse_id(&attempt)?,
            state: parse_attempt_state(&state)?,
            route: serde_json::from_str(&route)?,
            owner: parse_id(&seat)?,
        })
    })
    .transpose()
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
