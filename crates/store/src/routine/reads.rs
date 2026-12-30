use super::{
    MAX_ROUTINE_LIST_LIMIT, ProjectId, RoutineDefinition, RoutineId, RoutineListItem,
    RoutineListPage, RoutineSchedulerPage, Store, StoreError, TransactionBehavior, decode_routine,
    load_routine_optional, params, parse_id, routine_project_optional, validate_project_exists,
};
use hull_core::Occurrence;
use rusqlite::OptionalExtension;

impl Store {
    /// List live routine targets across non-archived projects for the user’s own chat.
    ///
    /// # Errors
    /// Rejects a stale or non-chat caller and invalid stored definitions.
    pub fn chat_routines(
        &self,
        caller: super::ChatCaller,
        offset: u32,
    ) -> Result<Vec<(String, String, RoutineDefinition)>, StoreError> {
        self.with_connection(|connection| {
            let tx=connection.unchecked_transaction()?;
            let (run,attempt,owner)=caller;
            let source=crate::runs::load_run(&tx,run)?;
            crate::runs::validate_live_run(&tx,&source,owner)?;
            if owner!=self.hull_seat_id() || source.attempt!=attempt || source.context.project().is_some(){return Err(StoreError::Work(crate::WorkErrorKind::WrongOwner));}
            let mut query=tx.prepare("SELECT p.name,s.name,r.definition_json FROM routines r JOIN projects p ON p.id=r.project_id
            JOIN seats s ON s.id=json_extract(r.definition_json,'$.target') AND s.project_id=p.id
            WHERE p.archived_at IS NULL AND r.deleted_at IS NULL ORDER BY p.id,r.routine_id LIMIT 26 OFFSET ?1")?;
            let mut rows=query.query([offset])?;
            let mut out=Vec::new();
            while let Some(row)=rows.next()? { out.push((row.get(0)?,row.get(1)?,serde_json::from_str(&row.get::<_,String>(2)?)?)); }
            Ok(out)
        })
    }

    /// Completed routine attempts, newest first, using the card's last-run projection.
    ///
    /// # Errors
    /// Returns an error if the occurrence records cannot be read.
    pub fn routine_history(
        &self,
        project: ProjectId,
        routine: RoutineId,
        offset: usize,
    ) -> Result<Vec<hull_core::RoutineLastRun>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let runs = super::terminal_runs(
                &transaction,
                project,
                routine,
                25,
                i64::try_from(offset)
                    .map_err(|_| StoreError::Read(crate::ReadErrorKind::LimitExceeded))?,
            )?;
            transaction.commit()?;
            Ok(runs)
        })
    }

    /// Reads the latest occurrence of one project-scoped routine.
    ///
    /// # Errors
    /// Returns an error if the routine or its occurrence record cannot be read.
    pub fn latest_routine_occurrence(
        &self,
        project: ProjectId,
        routine: RoutineId,
    ) -> Result<Option<Occurrence>, StoreError> {
        self.with_connection(|connection| {
            let occurrence_json = connection
                .query_row(
                    "SELECT occurrence_json FROM routine_occurrences
                     WHERE project_id=?1 AND routine_id=?2
                     ORDER BY created_at DESC, occurrence_id DESC LIMIT 1",
                    params![project.to_string(), routine.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            occurrence_json
                .map(|json| serde_json::from_str(&json).map_err(StoreError::from))
                .transpose()
        })
    }

    /// Reads one project-scoped routine. Deleted definitions remain available for audit.
    ///
    /// # Errors
    /// Returns an error if the database read or stored definition decoding fails.
    pub fn routine(
        &self,
        project: ProjectId,
        routine: RoutineId,
    ) -> Result<Option<RoutineListItem>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let record = load_routine_optional(&transaction, project, routine)?;
            transaction.commit()?;
            Ok(record)
        })
    }

    /// Reads a routine by its globally unique ID together with its owning project.
    ///
    /// This lookup exists for trusted Runtime operations that must verify project-scoped files
    /// before committing a routine command.
    ///
    /// # Errors
    /// Returns an error if the database read or stored definition decoding fails.
    pub fn routine_with_project(
        &self,
        routine: RoutineId,
    ) -> Result<Option<(ProjectId, RoutineListItem)>, StoreError> {
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let project = routine_project_optional(&transaction, routine)?;
            let result = match project {
                Some(project) => load_routine_optional(&transaction, project, routine)?
                    .map(|item| (project, item)),
                None => None,
            };
            transaction.commit()?;
            Ok(result)
        })
    }

    /// Reads a bounded, stable page of routine definitions, including soft-deleted records.
    ///
    /// # Errors
    /// Returns an error if the page bounds are invalid or the database read fails.
    pub fn list_routines(
        &self,
        project: ProjectId,
        offset: usize,
        limit: usize,
    ) -> Result<RoutineListPage, StoreError> {
        if limit == 0 || limit > MAX_ROUTINE_LIST_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        let query_limit = i64::try_from(limit + 1).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        let query_offset = i64::try_from(offset).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        let next_offset = offset
            .checked_add(limit)
            .ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT definition_json,deleted_at,routine_id FROM routines WHERE project_id=?1
                 ORDER BY deleted_at IS NOT NULL,updated_at DESC,routine_id LIMIT ?2 OFFSET ?3",
            )?;
            let mut rows =
                statement.query(params![project.to_string(), query_limit, query_offset])?;
            let mut routines = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if routines.len() == limit {
                    has_more = true;
                    break;
                }
                routines.push(decode_routine(
                    &transaction,
                    project,
                    parse_id(&row.get::<_, String>(2)?)?,
                    &row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?.as_deref(),
                )?);
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            Ok(RoutineListPage {
                routines,
                next_offset: has_more.then_some(next_offset),
            })
        })
    }

    /// Reads a bounded project-local scheduler page ordered by immutable routine identity.
    ///
    /// Unlike the presentation list, this cursor is unaffected when a due routine's updated time
    /// changes during admission.
    ///
    /// # Errors
    /// Returns an error if bounds are invalid or the project/database read fails.
    pub fn scheduler_routines(
        &self,
        project: ProjectId,
        after: Option<RoutineId>,
        limit: usize,
    ) -> Result<RoutineSchedulerPage, StoreError> {
        if limit == 0 || limit > MAX_ROUTINE_LIST_LIMIT {
            return Err(StoreError::Read(crate::ReadErrorKind::LimitExceeded));
        }
        let query_limit = i64::try_from(limit + 1).map_err(|source| {
            StoreError::caused(
                StoreError::Read(crate::ReadErrorKind::LimitExceeded),
                source,
            )
        })?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let mut statement = transaction.prepare(
                "SELECT routine_id,definition_json FROM routines
                 WHERE project_id=?1 AND deleted_at IS NULL
                   AND (?2 IS NULL OR routine_id>?2)
                 ORDER BY routine_id LIMIT ?3",
            )?;
            let mut rows = statement.query(params![
                project.to_string(),
                after.map(|id| id.to_string()),
                query_limit,
            ])?;
            let mut routines = Vec::with_capacity(limit);
            let mut has_more = false;
            while let Some(row) = rows.next()? {
                if routines.len() == limit {
                    has_more = true;
                    break;
                }
                let definition: RoutineDefinition =
                    serde_json::from_str(&row.get::<_, String>(1)?)?;
                routines.push(RoutineListItem {
                    definition,
                    deleted_at: None,
                    last_run: None,
                    run_now_busy: false,
                    has_scheduled_occurrence: false,
                });
            }
            drop(rows);
            drop(statement);
            transaction.commit()?;
            let next_after = has_more
                .then(|| routines.last().map(|item| item.definition.id))
                .flatten();
            Ok(RoutineSchedulerPage {
                routines,
                next_after,
            })
        })
    }
}
