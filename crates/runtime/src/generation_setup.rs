use crate::{
    ProviderRegistration, Route, RouteId, RouteRegistry, Runtime, RuntimeError, ToolDispatchMode,
};
use hull_core::ProjectId;
use std::collections::HashSet;

type CandidateRoute = (Route, ProviderRegistration);

pub(super) struct RoutePreparationInput<'a> {
    /// None for the Hull lead, whose tools are all built in.
    pub(super) project: Option<ProjectId>,
    pub(super) route_id: &'a RouteId,
    pub(super) route_source: &'a hull_core::SourceRevision,
    pub(super) route_plan: Option<&'a [RouteId]>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) route_registry: Option<&'a RouteRegistry>,
}

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) has_tools: bool,
    pub(super) candidate_routes: Vec<CandidateRoute>,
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
        validate_route_plan(&input)?;

        let registry = match input.route_registry {
            Some(registry) => registry.clone(),
            None => self.route_registry_snapshot()?,
        };
        if registry
            .host_settings
            .as_ref()
            .is_some_and(|settings| settings.route_source.as_ref() != Some(input.route_source))
        {
            return Err(RuntimeError::ProviderRouteSettingsChanged);
        }
        let primary = resolve_primary_route(self, &registry, &input)?;
        primary
            .provider
            .adapter
            .preflight_route(&primary.route)
            .map_err(RuntimeError::ProviderRoutePreflight)?;
        let candidate_routes = resolve_candidate_routes(&registry, &input, &primary)?;
        Ok(PreparedGenerationRoutes {
            route: primary.route,
            has_tools: primary.has_tools,
            candidate_routes,
        })
    }
}

fn validate_route_plan(input: &RoutePreparationInput<'_>) -> Result<(), RuntimeError> {
    let Some(routes) = input.route_plan else {
        return Ok(());
    };

    let mut route_ids = HashSet::new();
    if routes.first() != Some(input.route_id) || !routes.iter().all(|route| route_ids.insert(route))
    {
        return Err(RuntimeError::InvalidRouteSet);
    }
    Ok(())
}

fn resolve_primary_route(
    runtime: &Runtime,
    registry: &RouteRegistry,
    input: &RoutePreparationInput<'_>,
) -> Result<PrimaryRoute, RuntimeError> {
    let route = registry
        .routes
        .get(input.route_id)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    let has_tools = input.tool_dispatch == ToolDispatchMode::Enabled
        && (input.project.is_none()
            || runtime
                .inner
                .tools
                .keys()
                .any(|(project, _)| project.is_none() || *project == input.project)
            || runtime.inner.tools.values().any(|registration| {
                matches!(
                    registration.backend,
                    crate::tools::ToolBackend::Skill { .. }
                )
            })
            || runtime
                .inner
                .project_host_contexts
                .read()
                .is_ok_and(|contexts| {
                    input
                        .project
                        .is_some_and(|project| contexts.contains_key(&project))
                }));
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

fn resolve_candidate_routes(
    registry: &RouteRegistry,
    input: &RoutePreparationInput<'_>,
    primary: &PrimaryRoute,
) -> Result<Vec<CandidateRoute>, RuntimeError> {
    let mut candidate_routes = vec![(primary.route.clone(), primary.provider.clone())];
    let Some(routes) = input.route_plan else {
        return Ok(candidate_routes);
    };

    for candidate_id in routes.iter().skip(1) {
        let candidate_route = registry
            .routes
            .get(candidate_id)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let candidate_provider = registry
            .providers
            .get(&candidate_route.provider)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        candidate_routes.push((candidate_route, candidate_provider));
    }
    Ok(candidate_routes)
}
