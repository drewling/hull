//! Todo plan reads routed through Runtime and the shared project read/shutdown tracker.

use super::{ProjectLoadError, ReadAdmission, RuntimeProjectData};
use hull_core::{SeatId, TodoPlan};
use hull_runtime::DecisionReadContext;

pub(crate) enum TodoPlanLoadState {
    Loading,
    Ready(TodoPlan),
    Failed(ProjectLoadError),
}

impl RuntimeProjectData {
    /// Reads one seat's persisted plan through the host-authorized Runtime facade.
    pub(crate) async fn load_seat_todo_plan(
        &self,
        seat: SeatId,
    ) -> Result<TodoPlan, ProjectLoadError> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => return Err(ProjectLoadError::Busy),
            ReadAdmission::Closed => return Err(ProjectLoadError::ExecutorStopped),
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                let context = DecisionReadContext::for_local_user(vec![project])
                    .map_err(ProjectLoadError::from)?;
                runtime
                    .seat_todo_plan_for_user(&context, project, seat)
                    .await
                    .map_err(ProjectLoadError::from)
            })
            .await
            .map_err(super::map_join_error)?
    }
}
