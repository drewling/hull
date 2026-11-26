use crate::{ProviderRegistration, Route, RouteId, RouteRegistry, RuntimeError};

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) fallbacks: std::vec::IntoIter<(Route, ProviderRegistration)>,
}

pub(super) fn prepare_generation_routes(
    registry: &RouteRegistry,
    route_id: &RouteId,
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
        fallbacks: fallback_routes(registry, route_id).into_iter(),
        route,
        provider,
    })
}

fn fallback_routes(
    registry: &RouteRegistry,
    primary: &RouteId,
) -> Vec<(Route, ProviderRegistration)> {
    let candidates = match &registry.host_settings {
        Some(settings) => settings.configured_routes.clone(),
        None => {
            let mut routes: Vec<_> = registry.routes.keys().cloned().collect();
            routes.sort_by(|left, right| left.as_str().cmp(right.as_str()));
            routes
        }
    };
    let mut seen = std::collections::HashSet::from([primary.clone()]);
    candidates
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .filter(|id| {
            registry.host_settings.as_ref().is_none_or(|settings| {
                settings.route_summaries.iter().all(|summary| {
                    summary.id != *id
                        || summary.oauth_provider.is_none()
                        || summary.has_credential_metadata
                })
            })
        })
        .filter_map(|id| {
            let route = registry.routes.get(&id)?;
            let provider = registry.providers.get(&route.provider)?;
            provider.adapter.preflight_route(route).ok()?;
            Some((route.clone(), provider.clone()))
        })
        .collect()
}
