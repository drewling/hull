use crate::{
    ProviderRegistration, Route, RouteId, RouteRegistry, Runtime, RuntimeError, ToolDispatchMode,
};
use hull_core::ProjectId;

pub(super) struct RoutePreparationInput<'a> {
    /// None for the Hull lead, whose tools are all built in.
    pub(super) project: Option<ProjectId>,
    pub(super) route_id: &'a RouteId,
    pub(super) route_source: &'a hull_core::SourceRevision,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) route_registry: Option<&'a RouteRegistry>,
}

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) has_tools: bool,
    pub(super) provider: ProviderRegistration,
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
        Ok(PreparedGenerationRoutes {
            route: primary.route,
            has_tools: primary.has_tools,
            provider: primary.provider,
        })
    }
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
