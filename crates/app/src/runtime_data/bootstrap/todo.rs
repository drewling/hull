//! Todo plan reads routed through Runtime and the shared project read/shutdown tracker.

use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{ProjectId, SeatId, TodoPlanCursor, TodoPlanPage};
use hull_runtime::DecisionReadContext;

impl RuntimeHostData {
    /// Reads one authorized saved-plan page through Runtime for an explicit view request.
    pub(crate) async fn load_seat_todo_plan_page(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        cursor: Option<TodoPlanCursor>,
    ) -> Result<TodoPlanPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && self
                .project_contexts
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            match (
                std::env::var("HULL_CAPTURE_WORK_PLAN").as_deref(),
                cursor.is_some(),
            ) {
                (Ok("loading"), false) => std::future::pending::<()>().await,
                (Ok("continuation-error"), true) => return Err(ProjectLoadError::ExecutorStopped),
                _ => {}
            }
        }
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move {
            let context =
                DecisionReadContext::for_local_detail(project.into_iter().collect(), project)?;
            runtime
                .seat_todo_plan_page_for_user(&context, project, seat, cursor)
                .await
        })
        .await
    }
}
