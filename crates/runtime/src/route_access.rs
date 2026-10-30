use crate::{ProviderRegistration, RouteRegistry, Runtime, RuntimeError};
use hull_providers::{Route, RouteId};

impl Runtime {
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
