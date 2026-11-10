use crate::{ProviderRegistration, RouteRegistry, Runtime, RuntimeError};
use hull_providers::{Route, RouteId};

impl Runtime {
    /// The source revision of the loaded provider route settings, if any are loaded.
    ///
    /// # Errors
    /// Returns an error when the route registry lock is poisoned.
    pub fn host_route_source(&self) -> Result<Option<hull_core::SourceRevision>, RuntimeError> {
        Ok(self
            .route_registry_snapshot()?
            .host_settings
            .and_then(|settings| settings.route_source))
    }

    /// Whether the route is configured and has a registered provider.
    ///
    /// # Errors
    /// Returns an error when the route registry lock is poisoned.
    pub fn is_route_registered(&self, route: &RouteId) -> Result<bool, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        Ok(registry
            .routes
            .get(route)
            .is_some_and(|configured| registry.providers.contains_key(&configured.provider)))
    }

    /// Reads a seat of the project, failing when it does not belong to the project.
    ///
    /// # Errors
    /// Returns an error when the seat is missing from the project or the Store fails.
    pub async fn project_seat(
        &self,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) -> Result<crate::SeatRecord, RuntimeError> {
        self.store_call(move |store| store.project_seat(project, seat))
            .await
    }

    pub(crate) fn route_registry_snapshot(&self) -> Result<RouteRegistry, RuntimeError> {
        self.inner
            .route_registry
            .read()
            .map(|registry| registry.clone())
            .map_err(|_| RuntimeError::UnknownRoute)
    }

    pub(crate) fn route_provider_snapshot(
        &self,
        route_id: &RouteId,
    ) -> Result<(Route, ProviderRegistration), RuntimeError> {
        let registry = self
            .inner
            .route_registry
            .read()
            .map_err(|_| RuntimeError::UnknownRoute)?;
        // Keep both lookups under one guard so a route replacement cannot pair
        // the old route with a newly registered provider.
        let route = registry
            .routes
            .get(route_id)
            .ok_or(RuntimeError::UnknownRoute)?;
        let provider = registry
            .providers
            .get(&route.provider)
            .ok_or(RuntimeError::UnknownRoute)?;
        Ok((route.clone(), provider.clone()))
    }
}
