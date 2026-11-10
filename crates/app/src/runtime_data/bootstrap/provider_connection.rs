use std::path::PathBuf;

use hull_runtime::{
    PROVIDER_CHECK_FAILED_MESSAGE, ProviderConnectOutcome, ProviderConnectionError,
    ProviderConnectionOption, ProviderReconnectOutcome, ProviderRecoveryStatus,
    ProviderRouteSelectionOutcome, RouteId,
};

use super::RuntimeHostData;

impl RuntimeHostData {
    /// Returns metadata-backed recovery status for the shared host provider routes.
    #[must_use]
    pub(crate) fn provider_recovery_status(&self) -> ProviderRecoveryStatus {
        let Some(data_dir) = self.project_contexts.data_dir() else {
            return ProviderRecoveryStatus::Unavailable {
                reason: PROVIDER_CHECK_FAILED_MESSAGE,
            };
        };
        self.runtime.provider_recovery_status(data_dir)
    }

    /// Lists supported provider login choices from the current host route configuration.
    pub(crate) fn provider_connection_options(
        &self,
    ) -> Result<Vec<ProviderConnectionOption>, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        self.runtime.provider_connection_options(&data_dir)
    }

    /// Reads one profile's local credential state without refreshing or exposing credentials.
    pub(crate) async fn observe_provider_profile_credentials(
        &self,
        option: ProviderConnectionOption,
    ) -> Result<hull_runtime::auth::OAuthProfileCredentialObservation, ProviderConnectionError>
    {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .observe_provider_profile_credentials(&data_dir, &option)
                    .await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)
    }

    /// Completes provider login while preserving in-flight Runtime operations and project state.
    pub(crate) async fn connect_provider(
        &self,
        route_id: RouteId,
    ) -> Result<ProviderConnectOutcome, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.connect_provider(&data_dir, route_id).await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    /// Reconnects a configured provider profile without changing route selection or defaults.
    pub(crate) async fn reconnect_provider(
        &self,
        route_id: RouteId,
        import_claude_code: bool,
    ) -> Result<ProviderReconnectOutcome, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime
                    .reconnect_provider(&data_dir, route_id, import_claude_code)
                    .await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    /// Signs out only the chosen profile and leaves default route selection unchanged.
    pub(crate) async fn logout_provider(
        &self,
        route_id: RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.logout_provider(&data_dir, route_id).await
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    /// Explicitly selects a connected provider route for future work.
    pub(crate) async fn use_provider_route(
        &self,
        route_id: RouteId,
    ) -> Result<ProviderRouteSelectionOutcome, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.use_provider_route(&data_dir, route_id)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    /// Retries loading route settings after a login or selection was saved but refresh failed.
    pub(crate) async fn refresh_provider_routes(
        &self,
    ) -> Result<hull_runtime::HostProviderRouteSettings, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        Ok(self
            .executor
            .spawn(async move {
                let _guard = guard;
                runtime.refresh_host_provider_routes(&data_dir)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)??)
    }

    /// Retries setup for a route whose credentials were saved before refresh failed.
    pub(crate) async fn retry_provider_routes(
        &self,
        route_id: RouteId,
    ) -> Result<hull_runtime::HostProviderRouteSettings, ProviderConnectionError> {
        let data_dir = self.provider_data_dir()?;
        let guard = self
            .tracker
            .begin_operation()
            .ok_or(ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.runtime.clone();
        self.executor
            .spawn(async move {
                let _guard = guard;
                runtime.retry_provider_routes(&data_dir, &route_id)
            })
            .await
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    fn provider_data_dir(&self) -> Result<PathBuf, ProviderConnectionError> {
        self.project_contexts
            .data_dir()
            .map(PathBuf::from)
            .ok_or(ProviderConnectionError::RuntimeUnavailable)
    }
}
