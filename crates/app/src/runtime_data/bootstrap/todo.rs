//! Todo plan reads routed through Runtime and the shared project read/shutdown tracker.

use super::{ProjectLoadError, RuntimeHostData};
use hull_core::{ProjectId, SeatId, TodoPlanPage};
use hull_runtime::DecisionReadContext;

impl RuntimeHostData {
    /// Reads the whole authorized saved plan through Runtime for an explicit view request. A plan
    /// that changes between its pages fails the read.
    pub(crate) async fn load_seat_todo_plan(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<TodoPlanPage, ProjectLoadError> {
        #[cfg(feature = "offscreen-capture")]
        if std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && self
                .project_contexts
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
        {
            if std::env::var("HULL_CAPTURE_WORK_PLAN").as_deref() == Ok("loading") {
                std::future::pending::<()>().await;
            }
        }
        let runtime = self.runtime.clone();
        self.run_tracked_read(async move {
            let context =
                DecisionReadContext::for_local_detail(project.into_iter().collect(), project)?;
            let mut plan = runtime
                .seat_todo_plan_page_for_user(&context, project, seat, None)
                .await?;
            while let Some(cursor) = plan.next_cursor.take() {
                let page = runtime
                    .seat_todo_plan_page_for_user(&context, project, seat, Some(cursor))
                    .await?;
                plan.items.extend(page.items);
                plan.next_cursor = page.next_cursor;
            }
            Ok(plan)
        })
        .await
    }
}
