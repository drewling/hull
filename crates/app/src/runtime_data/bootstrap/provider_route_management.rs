use std::path::PathBuf;

use hull_runtime::{
    ProviderConnectionError, ProviderRouteDraftHandle, ProviderRoutePreviewOutcome,
    ProviderRouteSetupInput, ProviderRouteSnapshot,
};
use tokio_util::sync::CancellationToken;

use super::RuntimeHostData;

impl RuntimeHostData {
    pub(crate) async fn set_default_provider_route(
        &self,
        route: hull_runtime::RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.set_default_provider_route(&data_dir, &route)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    pub(crate) fn seat_preference(&self) -> hull_runtime::SeatPreference {
        self.data_dir().map_or_else(Default::default, |dir| {
            self.runtime.seat_preference(std::path::Path::new(dir))
        })
    }

    pub(crate) async fn set_seat_preference(
        &self,
        preference: hull_runtime::SeatPreference,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.set_seat_preference(&data_dir, preference)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    pub(crate) fn auto_compact_percent(&self) -> u8 {
        self.runtime.auto_compact_percent()
    }

    pub(crate) async fn set_auto_compact_percent(
        &self,
        percent: u8,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.set_auto_compact_percent(&data_dir, percent)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    pub(crate) async fn save_seat_effort(
        &self,
        project: Option<hull_core::ProjectId>,
        seat: hull_core::SeatId,
        route: hull_runtime::RouteId,
        effort: Option<hull_runtime::ProviderEffort>,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .set_seat_effort(&data_dir, project, seat, &route, effort)
                    .await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    pub(crate) async fn save_provider_models(
        &self,
        route: hull_runtime::RouteId,
        models: Vec<String>,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.save_provider_models(&data_dir, &route, &models)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(ProviderConnectionError::from)
    }

    /// Reads the safe provider-route snapshot away from the UI thread.
    pub(crate) async fn provider_route_snapshot(
        &self,
    ) -> Result<ProviderRouteSnapshot, ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.provider_route_snapshot(&data_dir)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    /// Previews a route's models without persisting its endpoint or credentials.
    pub(crate) async fn preview_provider_route_models(
        &self,
        input: ProviderRouteSetupInput,
        cancellation: CancellationToken,
    ) -> Result<ProviderRoutePreviewOutcome, ProviderConnectionError> {
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .preview_provider_route_models(input, cancellation)
                    .await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    /// Adds exactly the selected model from the preview.
    pub(crate) async fn add_provider_route(
        &self,
        draft: ProviderRouteDraftHandle,
        selected_model_id: String,
    ) -> Result<ProviderRouteSnapshot, ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.add_provider_route(&data_dir, &draft, &selected_model_id)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    /// Adds a subscription sign-in route that is not configured yet.
    pub(crate) async fn add_subscription_route(
        &self,
        provider: hull_runtime::auth::AuthProvider,
    ) -> Result<ProviderRouteSnapshot, ProviderConnectionError> {
        let data_dir = provider_data_dir(self)?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn_blocking(move || {
                let _guard = guard;
                runtime.add_subscription_route(&data_dir, provider)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }
}

fn provider_data_dir(data: &RuntimeHostData) -> Result<PathBuf, ProviderConnectionError> {
    data.data_dir()
        .map(PathBuf::from)
        .ok_or(ProviderConnectionError::RuntimeUnavailable)
}
