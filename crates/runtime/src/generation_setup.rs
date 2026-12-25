use crate::{
    ProviderRegistration, ProviderRequestDefaults, Route, RouteId, RouteRegistry, RuntimeError,
};

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) defaults: ProviderRequestDefaults,
}

pub(super) fn prepare_generation_routes(
    registry: RouteRegistry,
    route_id: &RouteId,
    choices: &ProviderRequestDefaults,
) -> Result<PreparedGenerationRoutes, RuntimeError> {
    let route = registry
        .routes
        .get(route_id)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    let provider = registry
        .providers
        .get(&route.provider)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    provider
        .adapter
        .preflight_route(&route)
        .map_err(RuntimeError::ProviderRoutePreflight)?;
    Ok(PreparedGenerationRoutes {
        defaults: request_settings(&registry, route_id, choices),
        route,
        provider,
    })
}

pub(super) fn request_settings(
    registry: &RouteRegistry,
    route: &RouteId,
    choices: &ProviderRequestDefaults,
) -> ProviderRequestDefaults {
    let Some(settings) = &registry.host_settings else {
        return choices.clone();
    };
    let mut effective = settings
        .request_defaults
        .iter()
        .find(|(id, _)| id == route)
        .map(|(_, defaults)| defaults.clone())
        .unwrap_or_default();
    if settings
        .route_summaries
        .iter()
        .any(|summary| summary.id == *route && !summary.supports_effort)
    {
        effective.effort = None;
    } else if choices.effort.is_some() {
        effective.effort.clone_from(&choices.effort);
    }
    effective.max_output_tokens = choices.max_output_tokens.or(effective.max_output_tokens);
    effective
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_providers::{
        Provider, ProviderError, ProviderFuture, ProviderId, ProviderRequest, ProviderStream,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio_util::sync::CancellationToken;

    struct CountingProvider(Arc<AtomicUsize>);

    impl Provider for CountingProvider {
        fn preflight_route(&self, _route: &Route) -> Result<(), ProviderError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn stream(
            &self,
            _request: ProviderRequest,
            _cancellation: CancellationToken,
        ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
            Box::pin(async { Err(ProviderError::Transient) })
        }
    }

    fn route(id: &str) -> Route {
        Route::new(
            RouteId::from(id),
            ProviderId::from(id),
            "https://provider.test/v1",
            "model",
            None,
        )
    }

    #[test]
    fn prepares_only_the_selected_route() {
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let primary = route("primary");
        let mut registry = RouteRegistry::default();
        registry.routes.insert(primary.id.clone(), primary.clone());
        registry.providers.insert(
            primary.provider.clone(),
            ProviderRegistration {
                id: primary.provider.clone(),
                name: "primary".into(),
                adapter: Arc::new(CountingProvider(Arc::clone(&primary_calls))),
            },
        );
        let prepared =
            prepare_generation_routes(registry, &primary.id, &ProviderRequestDefaults::default())
                .unwrap();

        assert_eq!(primary_calls.load(Ordering::Relaxed), 1);
        assert_eq!(prepared.route.id, primary.id);
    }
}
