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
    model: Option<&str>,
    choices: &ProviderRequestDefaults,
) -> Result<PreparedGenerationRoutes, RuntimeError> {
    let route = registry
        .routes
        .get(route_id)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    let mut route = route;
    if let Some(model) = model {
        model.clone_into(&mut route.model);
    }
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
