use crate::{
    ProviderRegistration, ProviderRequestDefaults, Route, RouteId, RouteRegistry, RuntimeError,
    host_config::CatalogIdentity,
};

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) defaults: ProviderRequestDefaults,
    pub(super) connection: Option<CatalogIdentity>,
    pub(super) fallbacks: FallbackRoutes,
}

pub(super) struct PreparedFallback {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) defaults: ProviderRequestDefaults,
    pub(super) connection: Option<CatalogIdentity>,
}

pub(super) struct FallbackRoutes {
    registry: RouteRegistry,
    candidates: std::vec::IntoIter<RouteId>,
    choices: ProviderRequestDefaults,
}

/// Takes the registry snapshot so fallbacks can be prepared lazily without copying it.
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
        connection: registry.catalog_identities.get(route_id).cloned(),
        fallbacks: fallback_routes(registry, route_id, choices),
        route,
        provider,
    })
}

fn fallback_routes(
    registry: RouteRegistry,
    primary: &RouteId,
    choices: &ProviderRequestDefaults,
) -> FallbackRoutes {
    let candidates = match &registry.host_settings {
        Some(settings) => settings.configured_routes.clone(),
        None => {
            let mut routes: Vec<_> = registry.routes.keys().cloned().collect();
            routes.sort_by(|left, right| left.as_str().cmp(right.as_str()));
            routes
        }
    };
    let mut seen = std::collections::HashSet::from([primary.clone()]);
    FallbackRoutes {
        registry,
        candidates: candidates
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect::<Vec<_>>()
            .into_iter(),
        choices: choices.clone(),
    }
}

impl Iterator for FallbackRoutes {
    type Item = PreparedFallback;

    fn next(&mut self) -> Option<Self::Item> {
        self.candidates.by_ref().find_map(|candidate| {
            let route = self.registry.routes.get(&candidate)?;
            let provider = self.registry.providers.get(&route.provider)?;
            let eligible = self.registry.host_settings.as_ref().is_none_or(|settings| {
                settings.route_summaries.iter().all(|summary| {
                    summary.id != candidate
                        || summary.oauth_provider.is_none()
                        || summary.has_credential_metadata
                })
            });
            (eligible && provider.adapter.preflight_route(route).is_ok()).then(|| {
                PreparedFallback {
                    route: route.clone(),
                    provider: provider.clone(),
                    defaults: request_settings(&self.registry, &candidate, &self.choices),
                    connection: self.registry.catalog_identities.get(&candidate).cloned(),
                }
            })
        })
    }
}

fn request_settings(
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
    fn fallback_preflight_waits_for_a_fallback() {
        let primary_calls = Arc::new(AtomicUsize::new(0));
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let primary = route("primary");
        let fallback = route("fallback");
        let mut registry = RouteRegistry::default();
        registry.routes.insert(primary.id.clone(), primary.clone());
        registry
            .routes
            .insert(fallback.id.clone(), fallback.clone());
        registry.providers.insert(
            primary.provider.clone(),
            ProviderRegistration {
                id: primary.provider.clone(),
                name: "primary".into(),
                adapter: Arc::new(CountingProvider(Arc::clone(&primary_calls))),
            },
        );
        registry.providers.insert(
            fallback.provider.clone(),
            ProviderRegistration {
                id: fallback.provider.clone(),
                name: "fallback".into(),
                adapter: Arc::new(CountingProvider(Arc::clone(&fallback_calls))),
            },
        );

        let mut prepared =
            prepare_generation_routes(registry, &primary.id, &ProviderRequestDefaults::default())
                .unwrap();

        assert_eq!(primary_calls.load(Ordering::Relaxed), 1);
        assert_eq!(fallback_calls.load(Ordering::Relaxed), 0);
        assert_eq!(prepared.fallbacks.next().unwrap().route.id, fallback.id);
        assert_eq!(fallback_calls.load(Ordering::Relaxed), 1);
    }
}
