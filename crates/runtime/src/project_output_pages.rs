use crate::{Runtime, RuntimeError};
use hull_core::{ProjectId, TaskId, WorkOutcomeCursor, WorkOutcomePage};

impl Runtime {
    /// Reads a task's complete title in the trusted local host's open project.
    pub async fn project_task_title(
        &self,
        project: ProjectId,
        task: TaskId,
    ) -> Result<String, RuntimeError> {
        self.store_call(move |store| {
            store.get_project_task_title_for_user(&[project], project, task)
        })
        .await
    }

    /// Reads a revision-bound outcome page in the trusted local host's open project.
    /// Neither the task nor the cursor can select the authorization scope.
    pub async fn work_outcome_page(
        &self,
        project: ProjectId,
        task: TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, RuntimeError> {
        self.store_call(move |store| {
            store.get_work_outcome_page_for_user(&[project], project, task, cursor)
        })
        .await
    }
}
