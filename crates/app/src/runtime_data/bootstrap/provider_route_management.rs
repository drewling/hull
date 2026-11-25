use std::path::PathBuf;

use hull_runtime::{
    ProviderConnectionError, ProviderRouteAddOutcome, ProviderRouteDraftHandle,
    ProviderRoutePreviewOutcome, ProviderRouteSetupInput, ProviderRouteSnapshot,
};
use tokio_util::sync::CancellationToken;

use super::RuntimeHostData;

impl RuntimeHostData {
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
        expected_revision: Option<hull_core::SourceRevision>,
        input: ProviderRouteSetupInput,
        cancellation: CancellationToken,
    ) -> Result<ProviderRoutePreviewOutcome, ProviderConnectionError> {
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
                    .preview_provider_route_models(
                        &data_dir,
                        expected_revision,
                        input,
                        cancellation,
                    )
                    .await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    /// Adds exactly the selected model from a revision-bound preview.
    pub(crate) async fn add_provider_route(
        &self,
        draft: ProviderRouteDraftHandle,
        selected_model_id: String,
    ) -> Result<ProviderRouteAddOutcome, ProviderConnectionError> {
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
}

fn provider_data_dir(data: &RuntimeHostData) -> Result<PathBuf, ProviderConnectionError> {
    data.data_dir()
        .map(PathBuf::from)
        .ok_or(ProviderConnectionError::RuntimeUnavailable)
}
