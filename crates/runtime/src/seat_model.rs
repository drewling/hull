use crate::team_definition_file::ProjectTeamDefinitionWritePolicy;
use crate::{HostProviderRouteSettings, RouteRegistry, Runtime, RuntimeError};
use hull_core::{
    ProjectId, SeatId, SeatModelRoute, SeatModelSelection, SeatModelTarget, SourceRevision,
};
use hull_providers::{ModelListCompleteness, ProviderError, RouteId};
use tokio_util::sync::CancellationToken;

/// Route facts for a saved seat selection. `Configured` describes Runtime configuration only,
/// not credentials, authentication, provider availability, or request success.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatModelRouteStatus {
    Configured {
        route_id: RouteId,
        provider_id: String,
        provider_name: String,
        model: String,
    },
    Unavailable {
        reason: SeatModelUnavailableReason,
    },
}

/// Result of explicit model discovery against one configured provider route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteModelDiscovery {
    Complete { model_ids: Vec<String> },
    Incomplete { model_ids: Vec<String> },
    Failed { reason: String },
}

/// Why a saved selection cannot be resolved from the Runtime's current host route snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeatModelUnavailableReason {
    HostRouteSettingsUnavailable,
    ProviderConfigurationUnavailable,
    NoHostDefault,
    RouteRemoved,
    RouteDisabled,
    ProviderRegistrationMissing,
}

/// Saved intent paired with its current configuration-only interpretation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelSelectionView {
    pub selection: SeatModelSelection,
    /// The exact route-settings snapshot used to resolve `current_route` and `pending_route`.
    pub route_settings: Option<HostProviderRouteSettings>,
    pub current_route: SeatModelRouteStatus,
    pub pending_route: Option<SeatModelRouteStatus>,
}

/// A catalog candidate and the exact configuration and seat revision on which it was offered.
#[derive(Clone, Debug)]
pub struct CatalogModelRequest {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub expected_revision: u64,
    pub source_route: RouteId,
    pub model: String,
    pub route_source: SourceRevision,
}

/// Hull's static model catalog for a provider; this is not account entitlement information.
#[must_use]
pub fn catalog_models(provider: &str) -> Vec<&'static hull_providers::ModelInfo> {
    hull_providers::models_for_provider(provider).collect()
}

impl Runtime {
    pub(crate) fn initial_seat_model(&self) -> Result<Option<SeatModelRoute>, RuntimeError> {
        Ok(initial_model(&self.route_registry_snapshot()?))
    }

    pub(crate) async fn load_pinned_seat_model(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        registry: &RouteRegistry,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let project = project.into();
        let route = initial_model(registry);
        match (project, route) {
            (Some(project), Some(route)) => {
                self.store_change_with_team_definition(
                    project,
                    Some(project),
                    None,
                    ProjectTeamDefinitionWritePolicy::KeepStoreChangesOnFailure,
                    move |store| store.pin_default_seat_model(Some(project), seat, &route),
                )
                .await
            }
            (project, Some(route)) => {
                self.store_call(move |store| store.pin_default_seat_model(project, seat, &route))
                    .await
            }
            (project, None) => {
                self.store_call(move |store| store.seat_model_selection(project, seat))
                    .await
            }
        }
    }

    /// Lists model identifiers and reports only provider-guaranteed pagination completeness.
    /// Provider failures become sanitized `Failed` results; cancellation remains an error.
    ///
    /// # Errors
    /// Returns an error when cancelled or when the route snapshot is unavailable.
    pub async fn discover_route_models(
        &self,
        route_id: RouteId,
        cancellation: CancellationToken,
    ) -> Result<RouteModelDiscovery, RuntimeError> {
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let registry = self.route_registry_snapshot()?;
        let Some(route) = registry.routes.get(&route_id) else {
            return Ok(RouteModelDiscovery::Failed {
                reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
            });
        };
        let Some(adapter) = registry.providers.get(&route.provider) else {
            return Ok(RouteModelDiscovery::Failed {
                reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
            });
        };
        let result = adapter
            .adapter
            .list_models(route, cancellation.clone())
            .await;
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        match result {
            Ok(models) => Ok(match models.completeness {
                ModelListCompleteness::Complete => RouteModelDiscovery::Complete {
                    model_ids: models.model_ids,
                },
                ModelListCompleteness::Incomplete => RouteModelDiscovery::Incomplete {
                    model_ids: models.model_ids,
                },
            }),
            Err(ProviderError::Cancelled) => Err(RuntimeError::Provider(ProviderError::Cancelled)),
            Err(error) => Ok(RouteModelDiscovery::Failed {
                reason: error.to_string(),
            }),
        }
    }

    /// Creates or reuses the catalog route, refreshes configuration, and saves the seat selection.
    /// A failed selection can leave an unused route, but never automatically repeats a turn.
    ///
    /// # Errors
    /// Returns an error if configuration changed, the base route is unavailable, or selection fails.
    pub async fn request_catalog_model_change(
        &self,
        data_dir: &std::path::Path,
        request: CatalogModelRequest,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let registry = self.route_registry_snapshot()?;
        let settings = registry
            .host_settings
            .as_ref()
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
        if settings.route_source.as_ref() != Some(&request.route_source) {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        }
        let source = settings
            .route_summaries
            .iter()
            .find(|route| route.id == request.source_route)
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
        if source.oauth_provider.is_some() && !source.has_credential_metadata {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        }
        let runtime = self.clone();
        let data_dir = data_dir.to_path_buf();
        let source_route = request.source_route.clone();
        let model = request.model.clone();
        let route = tokio::task::spawn_blocking(move || {
            let _guard = runtime
                .inner
                .provider_config_writes
                .lock()
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            let current = runtime.route_registry_snapshot()?;
            let route_source = revalidate_catalog_source(&registry, &current, &source_route)?;
            let route = crate::host_config::ensure_catalog_route(
                &data_dir,
                &source_route,
                &model,
                &route_source,
            )
            .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            runtime
                .refresh_host_provider_routes_admitted(&data_dir)
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            Ok::<_, RuntimeError>(route)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        self.request_seat_model_change_admitted(
            request.project,
            request.seat,
            request.expected_revision,
            SeatModelTarget::Explicit(SeatModelRoute {
                route_id: route.as_str().to_owned(),
            }),
        )
        .await
    }

    pub(crate) async fn fail_unavailable_pending_selection(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
        target: &SeatModelTarget,
    ) -> Result<bool, RuntimeError> {
        let target = target.clone();
        let project = project.into();
        self.store_change(project, None, move |store| {
            store.fail_pending_seat_model_change(project, seat, expected_revision, &target)
        })
        .await
        .map(|selection| selection.is_some())
    }

    /// Reads durable seat route intent and resolves it against one current host-registry snapshot.
    /// The returned configuration status is not an authentication or connectivity check.
    ///
    /// # Errors
    /// Returns an error if Store access fails, the seat does not exist, or Runtime is shutting down.
    pub async fn seat_model_selection(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
    ) -> Result<SeatModelSelectionView, RuntimeError> {
        let project = project.into();
        let registry = self.route_registry_snapshot()?;
        let selection = self
            .load_pinned_seat_model(project, seat, &registry)
            .await?;
        let route_settings = registry.host_settings.clone();
        let current_route = resolve_target_status(&registry, &selection.current);
        let pending_route = selection
            .pending
            .as_ref()
            .map(|target| resolve_target_status(&registry, target));
        Ok(SeatModelSelectionView {
            selection,
            route_settings,
            current_route,
            pending_route,
        })
    }

    /// Saves a configured route using last-request-wins semantics.
    ///
    /// # Errors
    /// Returns an error if authorization fails, the expected revision is stale, the target is
    /// invalid, or persistence fails.
    pub async fn request_seat_model_change(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let project = project.into();
        self.request_seat_model_change_admitted(project, seat, expected_revision, target)
            .await
    }

    async fn request_seat_model_change_admitted(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        expected_revision: u64,
        target: SeatModelTarget,
    ) -> Result<SeatModelSelection, RuntimeError> {
        if matches!(target, SeatModelTarget::HostDefault) {
            return Err(RuntimeError::SeatModelRouteUnavailable);
        }
        let registry = self.route_registry_snapshot()?;
        resolve_target_route(&registry, &target)?;
        match project {
            Some(project_id) => {
                self.store_change_with_team_definition(
                    project_id,
                    Some(project_id),
                    None,
                    ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
                    {
                        let target = target.clone();
                        move |store| {
                            store.request_seat_model_change(
                                Some(project_id),
                                seat,
                                expected_revision,
                                target,
                            )
                        }
                    },
                )
                .await
            }
            None => {
                self.store_change(None, None, move |store| {
                    store.request_seat_model_change(None, seat, expected_revision, target)
                })
                .await
            }
        }
    }
}

fn revalidate_catalog_source(
    original: &RouteRegistry,
    current: &RouteRegistry,
    source: &RouteId,
) -> Result<SourceRevision, RuntimeError> {
    let old = original
        .host_settings
        .as_ref()
        .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
    let new = current
        .host_settings
        .as_ref()
        .ok_or(RuntimeError::SeatModelRouteUnavailable)?;
    let summary = |settings: &HostProviderRouteSettings| {
        settings
            .route_summaries
            .iter()
            .find(|route| &route.id == source)
            .cloned()
    };
    let defaults = |settings: &HostProviderRouteSettings| {
        settings
            .request_defaults
            .iter()
            .find(|(id, _)| id == source)
            .cloned()
    };
    if !original.routes.contains_key(source)
        || original.routes.get(source) != current.routes.get(source)
        || summary(old) != summary(new)
        || defaults(old) != defaults(new)
    {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    }
    new.route_source
        .clone()
        .ok_or(RuntimeError::SeatModelRouteUnavailable)
}

fn initial_model(registry: &RouteRegistry) -> Option<SeatModelRoute> {
    registry
        .host_settings
        .as_ref()
        .and_then(|settings| settings.default_route.as_ref())
        .filter(|route| registry.routes.contains_key(*route))
        .and_then(|route| SeatModelRoute::new(route.as_str()).ok())
}

pub(crate) fn admission_target(selection: &SeatModelSelection) -> (&SeatModelTarget, bool) {
    let apply_pending = selection.pending.is_some() && !selection.pending_failed;
    let target = if apply_pending {
        selection.pending.as_ref().unwrap_or(&selection.current)
    } else {
        &selection.current
    };
    (target, apply_pending)
}

pub(crate) fn resolve_target_route(
    registry: &RouteRegistry,
    target: &SeatModelTarget,
) -> Result<SeatModelRoute, RuntimeError> {
    let route_id = match target {
        SeatModelTarget::HostDefault => registry
            .host_settings
            .as_ref()
            .and_then(|settings| settings.default_route.as_ref())
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?
            .as_str(),
        SeatModelTarget::Explicit(route) => route.route_id.as_str(),
    };
    if registry.host_settings.as_ref().is_some_and(|settings| {
        settings
            .route_summaries
            .iter()
            .any(|route| route.id.as_str() == route_id && !route.enabled)
    }) {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    }
    let Some(configured_route) = registry.routes.get(&RouteId::from(route_id)) else {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    };
    if !registry.providers.contains_key(&configured_route.provider) {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    }
    Ok(SeatModelRoute {
        route_id: route_id.to_owned(),
    })
}

pub(crate) fn resolve_target_status(
    registry: &RouteRegistry,
    target: &SeatModelTarget,
) -> SeatModelRouteStatus {
    if registry
        .host_settings
        .as_ref()
        .is_some_and(|settings| settings.provider_config_unavailable)
    {
        return unavailable(SeatModelUnavailableReason::ProviderConfigurationUnavailable);
    }
    let route_id = match target {
        SeatModelTarget::HostDefault => {
            let Some(settings) = registry.host_settings.as_ref() else {
                return unavailable(SeatModelUnavailableReason::HostRouteSettingsUnavailable);
            };
            match settings.default_route.as_ref() {
                Some(route) => route.clone(),
                None => return unavailable(SeatModelUnavailableReason::NoHostDefault),
            }
        }
        SeatModelTarget::Explicit(route) => RouteId::from(route.route_id.as_str()),
    };
    if registry.host_settings.as_ref().is_some_and(|settings| {
        settings
            .route_summaries
            .iter()
            .any(|route| route.id == route_id && !route.enabled)
    }) {
        return unavailable(SeatModelUnavailableReason::RouteDisabled);
    }
    let Some(route) = registry.routes.get(&route_id) else {
        return unavailable(SeatModelUnavailableReason::RouteRemoved);
    };
    let Some(provider) = registry.providers.get(&route.provider) else {
        return unavailable(SeatModelUnavailableReason::ProviderRegistrationMissing);
    };
    SeatModelRouteStatus::Configured {
        route_id,
        provider_id: route.provider.as_str().to_owned(),
        provider_name: provider.name.clone(),
        model: route.model.clone(),
    }
}

fn unavailable(reason: SeatModelUnavailableReason) -> SeatModelRouteStatus {
    SeatModelRouteStatus::Unavailable { reason }
}
