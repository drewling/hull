use crate::{ProviderRegistration, RouteRegistry, Runtime, RuntimeError};
use hull_providers::{Route, RouteId};

impl Runtime {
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
