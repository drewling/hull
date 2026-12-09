use crate::{ProjectId, Store, StoreError, TaskId, validate_project_exists};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

/// Largest title a Project Home detail request reads in full.
const MAX_FULL_TITLE_BYTES: i64 = 16 * 1024 * 1024;

impl Store {
    /// Reads one project task's complete title for an authorized user.
    pub fn get_project_task_title_for_user(
        &self,
        authorized_projects: &[ProjectId],
        project: ProjectId,
        task: TaskId,
    ) -> Result<String, StoreError> {
        if !authorized_projects.contains(&project) {
            return Err(StoreError::Work(crate::WorkErrorKind::NotAuthorized));
        }
        self.with_connection(move |connection| {
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
            validate_project_exists(&transaction, project)?;
            let (stored_project, title) = transaction
                .query_row(
                    "SELECT project_id,CASE WHEN octet_length(title)<=?2 THEN title END FROM tasks WHERE id=?1",
                    params![task.to_string(), MAX_FULL_TITLE_BYTES],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                )
                .optional()?
                .ok_or(StoreError::Work(crate::WorkErrorKind::TaskNotFound))?;
            if crate::parse_id::<ProjectId>(&stored_project)? != project {
                return Err(StoreError::Project(crate::ProjectErrorKind::NotFound));
            }
            title.ok_or(StoreError::Read(crate::ReadErrorKind::LimitExceeded))
        })
    }
}
