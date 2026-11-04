use crate::{
    Capability, DEFAULT_STARTUP_RECOVERY_LIMIT, OWNER_LEASE_SECONDS, ProviderRegistration, Route,
    RouteId, RouteRegistry, Runtime, RuntimeError, ToolDispatchMode,
};
use hull_core::{AttemptId, RunId, Scope, Timestamp};
use hull_store::WakeGenerateAdmission;
use std::collections::HashSet;

type CandidateRoute = (AttemptId, Route, ProviderRegistration);

pub(super) struct RoutePreparationInput<'a> {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: &'a Scope,
    pub(super) route_id: &'a RouteId,
    pub(super) route_source: &'a hull_core::SourceRevision,
    pub(super) route_plan: Option<&'a [(AttemptId, RouteId)]>,
    pub(super) wake_admission: Option<&'a WakeGenerateAdmission>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) route_registry: Option<&'a RouteRegistry>,
}

pub(super) struct PreparedGenerationRoutes {
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) has_tools: bool,
    pub(super) candidate_routes: Vec<CandidateRoute>,
    pub(super) expiry: Timestamp,
    pub(super) admission_holder: String,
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
        self.reconcile_project_startup(input.scope.project(), DEFAULT_STARTUP_RECOVERY_LIMIT)
            .await?;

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
        let expiry = Timestamp::from_utc(
            chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
        );
        let admission_holder = input.wake_admission.map_or_else(
            || format!("hull-runtime:pid:{}:{}", std::process::id(), input.run),
            |wake| wake.holder.clone(),
        );

        Ok(PreparedGenerationRoutes {
            route: primary.route,
            provider: primary.provider,
            has_tools: primary.has_tools,
            candidate_routes,
            expiry,
            admission_holder,
        })
    }
}

fn validate_route_plan(input: &RoutePreparationInput<'_>) -> Result<(), RuntimeError> {
    let Some(routes) = input.route_plan else {
        return Ok(());
    };

    let mut route_ids = HashSet::new();
    let mut attempt_ids = HashSet::new();
    if routes.is_empty()
        || routes.first() != Some(&(input.attempt, input.route_id.clone()))
        || routes.iter().any(|(candidate_attempt, candidate_route)| {
            !route_ids.insert(candidate_route.clone()) || !attempt_ids.insert(*candidate_attempt)
        })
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
        && route.available_capabilities.contains(Capability::ToolCalls)
        && (runtime
            .inner
            .tools
            .keys()
            .any(|(project, _)| project.is_none() || *project == Some(input.scope.project()))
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
                .is_ok_and(|contexts| contexts.contains_key(&input.scope.project())));
    if !route
        .available_capabilities
        .supports(&route.required_capabilities)
        || !route.available_capabilities.contains(Capability::Streaming)
        || (route.required_capabilities.contains(Capability::ToolCalls) && !has_tools)
        || (has_tools && !route.available_capabilities.contains(Capability::ToolCalls))
    {
        return Err(RuntimeError::UnsupportedCapability);
    }
    let provider = registry
        .providers
        .get(&route.provider)
        .cloned()
        .ok_or(RuntimeError::UnknownRoute)?;
    let adapter_capabilities = provider.adapter.capabilities(&route);
    if !adapter_capabilities.supports(&route.required_capabilities)
        || !adapter_capabilities.contains(Capability::Streaming)
        || (has_tools && !adapter_capabilities.contains(Capability::ToolCalls))
    {
        return Err(RuntimeError::UnsupportedCapability);
    }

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
    let mut candidate_routes = vec![(
        input.attempt,
        primary.route.clone(),
        primary.provider.clone(),
    )];
    let Some(routes) = input.route_plan else {
        return Ok(candidate_routes);
    };

    for (candidate_attempt, candidate_id) in routes.iter().skip(1) {
        let candidate_route = registry
            .routes
            .get(candidate_id)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        if !candidate_route
            .available_capabilities
            .supports(&candidate_route.required_capabilities)
            || !candidate_route
                .available_capabilities
                .contains(Capability::Streaming)
            || (candidate_route
                .required_capabilities
                .contains(Capability::ToolCalls)
                && !primary.has_tools)
            || (primary.has_tools
                && !candidate_route
                    .available_capabilities
                    .contains(Capability::ToolCalls))
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        let candidate_provider = registry
            .providers
            .get(&candidate_route.provider)
            .cloned()
            .ok_or(RuntimeError::UnknownRoute)?;
        let capabilities = candidate_provider.adapter.capabilities(&candidate_route);
        if !capabilities.supports(&candidate_route.required_capabilities)
            || !capabilities.contains(Capability::Streaming)
            || (primary.has_tools && !capabilities.contains(Capability::ToolCalls))
        {
            return Err(RuntimeError::UnsupportedCapability);
        }
        candidate_routes.push((*candidate_attempt, candidate_route, candidate_provider));
    }
    Ok(candidate_routes)
}
