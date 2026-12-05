use super::*;

impl Runtime {
    /// Signs in to an OAuth provider, saves the credential, and drops that route's cached model
    /// list so the next fetch shows the new account's models. The host default changes only when
    /// it was unusable and nothing else moved it during sign-in.
    ///
    /// # Errors
    /// Returns a redacted login, profile, or settings error.
    pub async fn reconnect_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let profile = find_profile(data_dir, &route_id)?;
        let initial_default = load_host_provider_routes(data_dir)?
            .settings()
            .default_route;
        auth::login(data_dir, profile.provider, &profile.route_id).await?;
        self.finish_reconnect(data_dir, route_id, initial_default)
            .await
    }

    pub(crate) async fn finish_reconnect(
        &self,
        data_dir: &Path,
        route_id: RouteId,
        initial_default: Option<RouteId>,
    ) -> Result<(), ProviderConnectionError> {
        let operation = self
            .begin_public_operation()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.clone();
        let data_dir = data_dir.to_owned();
        let route = route_id.clone();
        tokio::task::spawn_blocking(move || {
            let _operation = operation;
            let _guard = runtime
                .inner
                .provider_config_writes
                .lock()
                .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
            runtime.retry_provider_routes_locked(&data_dir, &route, initial_default)
        })
        .await
        .map_err(|_| ProviderConnectionError::RuntimeUnavailable)??;
        self.clear_cached_route_models(&route_id).await
    }

    pub(crate) fn retry_provider_routes_locked(
        &self,
        data_dir: &Path,
        route_id: &RouteId,
        initial_default: Option<RouteId>,
    ) -> Result<HostProviderRouteSettings, ProviderConnectionError> {
        let current_default = load_host_provider_routes(data_dir)?
            .settings()
            .default_route;
        select_connected_route(data_dir, route_id, current_default == initial_default)?;
        self.refresh_host_provider_routes_locked(data_dir)
            .map_err(ProviderConnectionError::Configuration)
    }
}
