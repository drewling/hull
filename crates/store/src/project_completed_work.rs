use super::{
    ProjectId, Store, StoreError, TaskId, WorkSnapshot, parse_id, validate_project_exists,
};
use rusqlite::TransactionBehavior;

/// Number of completed results displayed per Project Home page.
pub const PROJECT_COMPLETED_WORK_PAGE_SIZE: usize = 5;

impl Store {
    /// Reads unaccepted results first, then accepted completed tasks for Project Home.
    ///
    /// # Errors
    /// Returns an error if the project is missing or persisted work cannot be decoded.
    pub fn project_completed_work(
        &self,
        project: ProjectId,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<WorkSnapshot>, StoreError> {
        if limit == 0 || limit > PROJECT_COMPLETED_WORK_PAGE_SIZE + 1 {
            return Err(StoreError::LimitExceeded);
        }
        let offset = i64::try_from(offset).map_err(|_| StoreError::LimitExceeded)?;
        self.with_connection(|connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let task_texts = {
                let mut statement = transaction.prepare(
                    "SELECT id FROM tasks
                     WHERE project_id=?1 AND state='completed'
                     ORDER BY accepted_at IS NOT NULL, outcome_declared_at DESC, id DESC LIMIT ?2 OFFSET ?3",
                )?;
                statement
                    .query_map(
                        rusqlite::params![project.to_string(), limit as i64, offset],
                        |row| row.get::<_, String>(0),
                    )?
                    .collect::<Result<Vec<_>, _>>()?
            };
            let tasks = task_texts
                .into_iter()
                .map(|task| parse_id::<TaskId>(&task))
                .collect::<Result<Vec<_>, _>>()?;
            let mut completed = Vec::with_capacity(tasks.len());
            for task in tasks {
                completed.push(super::work_snapshot::load(
                    &transaction,
                    project,
                    task,
                    100,
                )?);
            }
            transaction.commit()?;
            Ok(completed)
        })
    }
}
