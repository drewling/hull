use crate::{
    ProviderRegistration, ProviderRequestDefaults, Route, RouteId, RouteRegistry, RuntimeError,
};

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) defaults: ProviderRequestDefaults,
    pub(super) fallbacks:
        std::vec::IntoIter<(Route, ProviderRegistration, ProviderRequestDefaults)>,
}

pub(super) fn prepare_generation_routes(
    registry: &RouteRegistry,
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
        defaults: request_settings(registry, route_id, choices),
        fallbacks: fallback_routes(registry, route_id, choices).into_iter(),
        route,
        provider,
    })
}

fn fallback_routes(
    registry: &RouteRegistry,
    primary: &RouteId,
    choices: &ProviderRequestDefaults,
) -> Vec<(Route, ProviderRegistration, ProviderRequestDefaults)> {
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
        .filter_map(|candidate| {
            let route = registry.routes.get(&candidate)?;
            let provider = registry.providers.get(&route.provider)?;
            provider.adapter.preflight_route(route).ok()?;
            Some((
                route.clone(),
                provider.clone(),
                request_settings(registry, &candidate, choices),
            ))
        })
        .collect()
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
