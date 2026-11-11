use super::{EventCursor, ProjectLoadError, RuntimeProjectData};
use hull_runtime::ProjectEventSubscription;

impl RuntimeProjectData {
    pub(crate) fn subscribe_project_events(
        &self,
        cursor: EventCursor,
    ) -> Result<ProjectEventSubscription, ProjectLoadError> {
        let _guard = self
            .tracker
            .begin_operation()
            .ok_or(ProjectLoadError::ExecutorStopped)?;
        self.runtime
            .subscribe_project_events(self.project, cursor)
            .map_err(ProjectLoadError::from)
    }

    pub(crate) async fn next_project_event_page(
        &self,
        mut subscription: ProjectEventSubscription,
    ) -> Result<(ProjectEventSubscription, hull_runtime::EventPage), ProjectLoadError> {
        self.run_on_executor(async move {
            let page = subscription
                .next_page()
                .await
                .map_err(ProjectLoadError::from)?;
            Ok((subscription, page))
        })
        .await
    }
}
