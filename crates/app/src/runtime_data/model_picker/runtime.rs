use hull_core::{CommandId, SeatId, SeatModelTarget};
use hull_runtime::{HostProviderRouteSettings, SeatModelSelectionReceipt, SeatModelSelectionView};

use super::super::{ReadAdmission, RuntimeProjectData};

impl RuntimeProjectData {
    pub(crate) fn model_route_settings(&self) -> Result<HostProviderRouteSettings, String> {
        self.current_route_settings()
    }

    pub(crate) async fn seat_model_selection(
        &self,
        seat: SeatId,
    ) -> Result<SeatModelSelectionView, String> {
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy => {
                return Err("Runtime is busy. Try again when it is ready.".to_owned());
            }
            ReadAdmission::Closed => {
                return Err("Runtime stopped. Reopen the project and try again.".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .seat_model_selection(project, seat)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn request_seat_model_change(
        &self,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelectionReceipt, String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Runtime stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .request_seat_model_change(
                        CommandId::new(),
                        project,
                        seat,
                        expected_revision,
                        target,
                    )
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Runtime stopped. Reopen the project and try again.".to_owned())?
    }
}
