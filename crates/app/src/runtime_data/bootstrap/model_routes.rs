use hull_core::{SeatId, SeatModelRoute};
use hull_runtime::{
    CatalogRequestIdentity, IdentifiedRouteModelDiscovery, RouteId, SeatModelSelection,
    SeatModelSelectionView,
};
use tokio_util::sync::CancellationToken;

use super::RuntimeHostData;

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

    pub(crate) fn same_host(&self, other: &Self) -> bool {
        self.host.same_host(&other.host)
    }

    pub(super) async fn resolve_seat_route(
        &self,
        seat: SeatId,
    ) -> Result<super::provider_routes::ResolvedStartRoute, String> {
        let runtime = self.runtime.clone();
        let project = self.project;
        let view = self
            .tracker
            .drain_operation(&self.executor, async move {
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
        let pending = view.selection.pending.is_some() && !view.selection.pending_failed;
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

    pub(crate) fn catalog_request_identity(
        &self,
        route: &RouteId,
    ) -> Result<Option<CatalogRequestIdentity>, String> {
        self.runtime
            .catalog_request_identity(route)
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn cached_route_models(
        &self,
        route: RouteId,
    ) -> Result<Option<IdentifiedRouteModelDiscovery>, String> {
        let Some(data_dir) = self.project_contexts.data_dir() else {
            return Ok(None);
        };
        let data_dir = data_dir.to_path_buf();
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .cached_route_models(&data_dir, route)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn cache_route_models(
        &self,
        route: RouteId,
        discovered: &IdentifiedRouteModelDiscovery,
    ) -> Result<(), String> {
        let Some(data_dir) = self.project_contexts.data_dir() else {
            return Ok(());
        };
        let data_dir = data_dir.to_path_buf();
        let discovered = discovered.clone();
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .cache_route_models(&data_dir, route, &discovered)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Hull stopped. Reopen the project and try again.".to_owned())?
    }

    pub(crate) async fn discover_route_models(
        &self,
        route: RouteId,
        cancellation: CancellationToken,
    ) -> Result<IdentifiedRouteModelDiscovery, String> {
        let runtime = self.runtime.clone();
        self.tracker
            .drain_operation(&self.executor, async move {
                runtime
                    .discover_route_models_identified(route, cancellation)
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
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?
            .to_path_buf();
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .request_catalog_model_change(&data_dir, request)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?;
        result.map_err(|error| error.to_string())
    }

    pub(crate) async fn seat_model_selection(
        &self,
        seat: SeatId,
    ) -> Result<SeatModelSelectionView, String> {
        // The picker loads this once and shows what it gets, so a full read queue is waited out
        // here rather than reported as an error nobody retries.
        let runtime = self.runtime.clone();
        let project = self.project;
        self.tracker
            .wait_and_drain(&self.executor, async move {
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
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, String> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or_else(|| "Hull stopped. Reopen the project and try again.".to_owned())?;
        let runtime = self.runtime.clone();
        let project = self.project;
        let result = self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .request_seat_model_change(project, seat, expected_revision, target)
                    .await
            })
            .await
            .map_err(|error| error.to_string())?;
        result.map_err(|error| error.to_string())
    }
}
