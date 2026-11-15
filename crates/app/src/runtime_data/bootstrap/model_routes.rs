use hull_core::{CommandId, SeatId, SeatModelTarget};
use hull_runtime::{HostProviderRouteSettings, SeatModelSelection, SeatModelSelectionView};
use tokio_util::sync::CancellationToken;

use super::{ReadAdmission, RuntimeHostData};

#[derive(Clone)]
pub(crate) struct RuntimeModelData {
    host: RuntimeHostData,
    project: Option<hull_core::ProjectId>,
}

impl std::ops::Deref for RuntimeModelData {
    type Target = RuntimeHostData;

    fn deref(&self) -> &Self::Target {
        &self.host
    }
}

impl RuntimeModelData {
    pub(crate) fn new(host: RuntimeHostData, project: Option<hull_core::ProjectId>) -> Self {
        Self { host, project }
    }

    pub(crate) fn project(&self) -> Option<hull_core::ProjectId> {
        self.project
    }

    pub(super) async fn resolve_seat_route(
        &self,
        seat: SeatId,
    ) -> Result<super::provider_routes::ResolvedStartRoute, String> {
        let guard = self.tracker.begin_operation().ok_or_else(|| {
            "Couldn't confirm the message. Check the transcript before sending again.".to_owned()
        })?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let view = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime.seat_model_selection(project, seat).await
            })
            .await
            .map_err(|_| {
                "Couldn't confirm the message. Check the transcript before sending again."
                    .to_owned()
            })?
            .map_err(|error| match error {
                hull_runtime::RuntimeError::ShuttingDown => {
                    "Couldn't confirm the message. Check the transcript before sending again."
                        .to_owned()
                }
                error => error.to_string(),
            })?;
        let pending = view.selection.pending.is_some()
            && view.selection.outcome != Some(hull_core::SeatModelSelectionOutcome::Failed);
        let status = if pending {
            view.pending_route.as_ref().unwrap_or(&view.current_route)
        } else {
            &view.current_route
        };
        let hull_runtime::SeatModelRouteStatus::Configured { route_id, .. } = status else {
            return Err("The selected model is unavailable. Check provider settings.".to_owned());
        };
        let settings = view
            .route_settings
            .as_ref()
            .ok_or_else(|| "Provider settings are unavailable.".to_owned())?;
        RuntimeHostData::resolve_route_with_settings(settings, route_id)
    }

    pub(crate) async fn discover_route_models(
        &self,
        route: hull_runtime::RouteId,
        cancellation: CancellationToken,
    ) -> Result<Vec<String>, String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .discover_route_models(route, cancellation)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn request_catalog_model_change(
        &self,
        request: hull_runtime::CatalogModelRequest,
    ) -> Result<SeatModelSelection, String> {
        let data_dir = self
            .project_contexts
            .data_dir()
            .ok_or_else(|| "Provider configuration is unavailable".to_owned())?
            .to_path_buf();
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .request_catalog_model_change(&data_dir, CommandId::new(), request)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn observe_seat_model_credentials(
        &self,
        seat: SeatId,
    ) -> Result<hull_runtime::SeatModelCredentialObservation, String> {
        let data_dir = self
            .project_contexts
            .data_dir()
            .ok_or_else(|| "Local credential storage is unavailable".to_owned())?
            .to_path_buf();
        let guard = match self.tracker.begin() {
            ReadAdmission::Acquired(guard) => guard,
            ReadAdmission::Busy | ReadAdmission::Closed => {
                return Err("Local credential lookup is unavailable".to_owned());
            }
        };
        let runtime = self.runtime.clone();
        let project = self.project;
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .observe_seat_model_credentials(&data_dir, project, seat)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Local credential lookup stopped".to_owned())?
    }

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
                return Err("Hull is busy. Try again in a moment.".to_owned());
            }
            ReadAdmission::Closed => {
                return Err("Hull stopped. Reopen the project and try again.".to_owned());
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
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn request_seat_model_change(
        &self,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelection, String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?;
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
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }
}
