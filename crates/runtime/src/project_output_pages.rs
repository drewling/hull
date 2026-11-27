use crate::{DecisionReadContext, Runtime, RuntimeError};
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

    /// Reads one authorized, revision-bound page of a completed or cancelled work outcome.
    pub async fn work_outcome_page_for_user(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        task: TaskId,
        cursor: Option<WorkOutcomeCursor>,
    ) -> Result<Option<WorkOutcomePage>, RuntimeError> {
        let authorized_projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.get_work_outcome_page_for_user(&authorized_projects, project, task, cursor)
        })
        .await
    }
}
