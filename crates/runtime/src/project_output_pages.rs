use crate::{Runtime, RuntimeError};
use hull_core::{
    ProjectId, ProjectTaskTitleCursor, ProjectTaskTitlePage, TaskId, WorkOutcomeCursor,
    WorkOutcomePage,
};

impl Runtime {
    /// Reads a revision-bound title page in the trusted local host's open project.
    /// The caller supplies the open project, not a project derived from the cursor.
    pub async fn project_task_title_page(
        &self,
        project: ProjectId,
        task: TaskId,
        cursor: Option<ProjectTaskTitleCursor>,
    ) -> Result<ProjectTaskTitlePage, RuntimeError> {
        self.store_call(move |store| {
            store.get_project_task_title_page_for_user(&[project], project, task, cursor)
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
