use crate::{
    ProviderRegistration, Route, RouteId, RouteRegistry, Runtime, RuntimeError, ToolDispatchMode,
};

pub(super) struct RoutePreparationInput<'a> {
    pub(super) route_id: &'a RouteId,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) route_registry: Option<&'a RouteRegistry>,
}

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) has_tools: bool,
    pub(super) provider: ProviderRegistration,
    pub(super) fallbacks: std::vec::IntoIter<(Route, ProviderRegistration)>,
}

struct PrimaryRoute {
    route: Route,
    provider: ProviderRegistration,
    has_tools: bool,
}

impl Runtime {
    pub(super) async fn prepare_generation_routes(
        &self,
        input: RoutePreparationInput<'_>,
    ) -> Result<PreparedGenerationRoutes, RuntimeError> {
        let registry = match input.route_registry {
            Some(registry) => registry.clone(),
            None => self.route_registry_snapshot()?,
        };
        let primary = resolve_primary_route(&registry, &input)?;
        primary
            .provider
            .adapter
            .preflight_route(&primary.route)
            .map_err(RuntimeError::ProviderRoutePreflight)?;
        Ok(PreparedGenerationRoutes {
            fallbacks: fallback_routes(&registry, input.route_id).into_iter(),
            route: primary.route,
            has_tools: primary.has_tools,
            provider: primary.provider,
        })
    }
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

fn resolve_primary_route(
    registry: &RouteRegistry,
    input: &RoutePreparationInput<'_>,
) -> Result<PrimaryRoute, RuntimeError> {
    let route = registry
        .routes
        .get(input.route_id)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    let has_tools = input.tool_dispatch == ToolDispatchMode::Enabled;
    let provider = registry
        .providers
        .get(&route.provider)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    Ok(PrimaryRoute {
        route,
        provider,
        has_tools,
    })
}
