use super::*;

impl Runtime {
    /// Signs in to an OAuth provider, saves the credential, and drops that route's cached model
    /// list so the next fetch shows the new account's models.
    ///
    /// # Errors
    /// Returns a redacted login, profile, or settings error.
    pub async fn reconnect_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let profile = find_profile(data_dir, &route_id)?;
        auth::login(data_dir, profile.provider, &profile.route_id).await?;
        self.finish_reconnect(data_dir, route_id).await
    }

    pub(crate) async fn finish_reconnect(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let operation = self
            .begin_public_operation()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?;
        let runtime = self.clone();
        let data_dir = data_dir.to_owned();
        tokio::task::spawn_blocking(move || {
            let _operation = operation;
            let _guard = runtime
                .inner
                .provider_config_writes
                .lock()
                .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
            runtime
                .refresh_host_provider_routes_locked(&data_dir)
                .map_err(ProviderConnectionError::Configuration)
        })
        .await
        .map_err(|_| ProviderConnectionError::RuntimeUnavailable)??;
        self.clear_cached_route_models(&route_id).await
    }
}
