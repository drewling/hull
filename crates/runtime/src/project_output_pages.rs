use crate::{DecisionReadContext, Runtime, RuntimeError};
use hull_core::{
    ProjectId, ProjectTaskTitleCursor, ProjectTaskTitlePage, TaskId, WorkOutcomeCursor,
    WorkOutcomePage,
};

impl Runtime {
    /// Reads one authorized, revision-bound page of a task title.
    pub async fn project_task_title_page_for_user(
        &self,
        context: &DecisionReadContext,
        project: ProjectId,
        task: TaskId,
        cursor: Option<ProjectTaskTitleCursor>,
    ) -> Result<ProjectTaskTitlePage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let authorized_projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.get_project_task_title_page_for_user(&authorized_projects, project, task, cursor)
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
        let _operation = self.begin_public_operation()?;
        let authorized_projects = context.authorized_projects.clone();
        self.store_call(move |store| {
            store.get_work_outcome_page_for_user(&authorized_projects, project, task, cursor)
        })
        .await
    }
}
