use crate::team_definition_file::ProjectTeamDefinitionWritePolicy;
use crate::{HostProviderRouteSettings, RouteRegistry, Runtime, RuntimeError};
use hull_core::{ProjectId, SeatId, SeatModelRoute, SeatModelSelection};
use hull_providers::{FailureKind, ModelListCompleteness, ProviderError, RouteId};
use tokio_util::sync::CancellationToken;

mod catalog_cache;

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

#[derive(Clone)]
pub(crate) enum CatalogKey {
    Host(crate::host_config::CatalogIdentity),
    Registered(
        hull_providers::Route,
        std::sync::Arc<dyn hull_providers::Provider>,
    ),
}

impl CatalogKey {
    fn keyless(&self) -> bool {
        matches!(self, Self::Host(identity)
            if identity.provider == hull_providers::ProviderKind::ChatCompletions
                && identity.auth == hull_providers::RouteAuth::ApiKey
                && identity.api_key_env.is_none()
                && identity.credential.is_none())
    }

    fn same_credential(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Host(a), Self::Host(b)) => {
                a.credential.is_some() && a.credential == b.credential && a.auth == b.auth
            }
            (Self::Registered(a, ap), Self::Registered(b, bp)) => {
                a.credential.is_some()
                    && a.credential == b.credential
                    && std::sync::Arc::ptr_eq(ap, bp)
            }
            _ => false,
        }
    }

    fn built_in_models(&self) -> Option<RouteModelDiscovery> {
        let Self::Host(identity) = self else {
            return None;
        };
        let provider = match identity.provider {
            hull_providers::ProviderKind::Anthropic => "anthropic",
            hull_providers::ProviderKind::Openai => "openai",
            _ => return None,
        };
        Some(RouteModelDiscovery::Incomplete {
            models: catalog_models(provider)
                .into_iter()
                .map(|model| hull_providers::ProviderModel {
                    id: model.id.to_owned(),
                    display_name: None,
                    context_window_tokens: Some(model.context_window_tokens),
                    max_output_tokens: Some(model.max_output_tokens),
                    pricing: None,
                })
                .collect(),
        })
    }

    pub(crate) fn matches_saved_transition(
        &self,
        other: &Self,
        credential: &hull_providers::CredentialRef,
    ) -> bool {
        match (self, other) {
            (Self::Host(before), Self::Host(after)) => {
                before.provider == after.provider
                    && before.auth == after.auth
                    && before.endpoint == after.endpoint
                    && before.api_key_env == after.api_key_env
                    && after.credential.as_ref() == Some(credential)
            }
            _ => self == other,
        }
    }
}

impl PartialEq for CatalogKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Host(a), Self::Host(b)) => a == b,
            (Self::Registered(a, a_provider), Self::Registered(b, b_provider)) => {
                a.provider == b.provider
                    && a.endpoint() == b.endpoint()
                    && a.credential == b.credential
                    && std::sync::Arc::ptr_eq(a_provider, b_provider)
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CatalogDenial {
    Provider,
    Credential,
}

pub(crate) struct CatalogGate {
    pub(crate) admission: std::sync::Arc<tokio::sync::Semaphore>,
    pub(crate) denial: std::sync::Mutex<Option<CatalogDenial>>,
    pub(crate) recent:
        std::sync::Mutex<Option<(std::time::Instant, IdentifiedRouteModelDiscovery)>>,
}

pub(crate) fn catalog_key(
    registry: &crate::RouteRegistry,
    route_id: &RouteId,
) -> Option<CatalogKey> {
    let route = registry.routes.get(route_id)?;
    let provider = registry.providers.get(&route.provider)?;
    Some(registry.catalog_identities.get(route_id).map_or_else(
        || CatalogKey::Registered(route.clone(), provider.adapter.clone()),
        |identity| CatalogKey::Host(identity.clone()),
    ))
}

/// Opaque, nonsecret identity of a catalog configuration and credential source.
#[derive(Clone, PartialEq)]
pub struct CatalogRequestIdentity(CatalogKey);

impl Eq for CatalogRequestIdentity {}
impl std::fmt::Debug for CatalogRequestIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("CatalogRequestIdentity([REDACTED])")
    }
}

/// A discovery result paired with the exact configuration snapshot used for admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IdentifiedRouteModelDiscovery {
    pub identity: Option<CatalogRequestIdentity>,
    pub outcome: RouteModelDiscovery,
    /// True when model IDs come from Hull's built-in catalog, not the provider.
    pub built_in: bool,
    /// True when this result was reused rather than fetched for this request.
    pub cached: bool,
    /// True when the operating system explicitly denied credential access.
    pub credential_denied: bool,
    /// True only when the provider explicitly refused this catalog request or its token refresh.
    pub refused: bool,
}

/// Result of explicit model discovery against one configured provider route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteModelDiscovery {
    Complete {
        models: Vec<hull_providers::ProviderModel>,
    },
    Incomplete {
        models: Vec<hull_providers::ProviderModel>,
    },
    Failed {
        reason: String,
        retryable: bool,
    },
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

/// A catalog candidate and the seat revision on which it was offered.
#[derive(Clone, Debug)]
pub struct CatalogModelRequest {
    pub project: Option<ProjectId>,
    pub seat: SeatId,
    pub expected_revision: u64,
    pub source_route: RouteId,
    pub model: String,
}

/// Hull's static model catalog for a provider; this is not account entitlement information.
#[must_use]
pub fn catalog_models(provider: &str) -> Vec<&'static hull_providers::ModelInfo> {
    hull_providers::models_for_provider(provider).collect()
}

impl Runtime {
    pub(crate) fn catalog_credential_denied(&self, key: &CatalogKey) -> Result<bool, RuntimeError> {
        let gates = self
            .inner
            .catalog_refusals
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        for (known, gate) in gates.iter() {
            if (known == key || known.same_credential(key))
                && *gate
                    .denial
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?
                    == Some(CatalogDenial::Credential)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) async fn load_seat_model(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let project = project.into();
        self.store_call(move |store| store.seat_model_selection(project, seat))
            .await
    }

    /// Returns the current nonsecret catalog identity, if the route and provider are present.
    ///
    /// # Errors
    /// Returns an error if the route registry cannot be read.
    pub fn catalog_request_identity(
        &self,
        route_id: &RouteId,
    ) -> Result<Option<CatalogRequestIdentity>, RuntimeError> {
        Ok(catalog_key(&self.route_registry_snapshot()?, route_id).map(CatalogRequestIdentity))
    }

    /// Lists models with the exact nonsecret identity and explicit-refusal classification.
    /// Reports provider-guaranteed pagination completeness and sanitizes failures.
    ///
    /// # Errors
    /// Returns an error when cancelled or when the route snapshot is unavailable.
    pub async fn discover_route_models_identified(
        &self,
        route_id: RouteId,
        cancellation: CancellationToken,
    ) -> Result<IdentifiedRouteModelDiscovery, RuntimeError> {
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let registry = self.route_registry_snapshot()?;
        let Some(route) = registry.routes.get(&route_id) else {
            return Ok(IdentifiedRouteModelDiscovery {
                identity: None,
                built_in: false,
                cached: false,
                credential_denied: false,
                refused: false,
                outcome: RouteModelDiscovery::Failed {
                    reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
                    retryable: true,
                },
            });
        };
        let Some(adapter) = registry.providers.get(&route.provider) else {
            return Ok(IdentifiedRouteModelDiscovery {
                identity: None,
                built_in: false,
                cached: false,
                credential_denied: false,
                refused: false,
                outcome: RouteModelDiscovery::Failed {
                    reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
                    retryable: true,
                },
            });
        };
        let Some(key) = catalog_key(&registry, &route_id) else {
            return Err(RuntimeError::StoreWorkerFailed);
        };
        let identified = |outcome, refused, built_in| IdentifiedRouteModelDiscovery {
            identity: Some(CatalogRequestIdentity(key.clone())),
            outcome,
            built_in,
            cached: false,
            credential_denied: false,
            refused,
        };
        let gate = {
            let mut gates = self
                .inner
                .catalog_refusals
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if let Some((_, gate)) = gates.iter().find(|(known, _)| known == &key) {
                gate.clone()
            } else {
                let gate = std::sync::Arc::new(CatalogGate {
                    admission: std::sync::Arc::new(tokio::sync::Semaphore::new(1)),
                    denial: std::sync::Mutex::new(None),
                    recent: std::sync::Mutex::new(None),
                });
                gates.push((key.clone(), gate.clone()));
                gate
            }
        };
        let _permit = tokio::select! {
            _ = cancellation.cancelled() => return Err(RuntimeError::Provider(ProviderError::Cancelled)),
            permit = gate.admission.acquire() => permit.map_err(|_| RuntimeError::StoreWorkerFailed)?,
        };
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let current = self.route_registry_snapshot()?;
        if catalog_key(&current, &route_id).as_ref() != Some(&key) {
            return Ok(identified(
                RouteModelDiscovery::Failed {
                    reason: "Provider settings changed.".to_owned(),
                    retryable: true,
                },
                false,
                false,
            ));
        }
        let denial = if self.catalog_credential_denied(&key)? {
            Some(CatalogDenial::Credential)
        } else {
            *gate
                .denial
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?
        };
        if let Some(denial) = denial {
            if denial == CatalogDenial::Provider
                && let Some(fallback) = key.built_in_models()
            {
                return Ok(identified(fallback, true, true));
            }
            let mut result = identified(RouteModelDiscovery::Failed {
                reason: if denial == CatalogDenial::Credential { "Credential access was denied." } else { "The provider denied access. Check the credentials and permissions, then try again." }.to_owned(),
                retryable: false,
            }, denial == CatalogDenial::Provider, false);
            result.credential_denied = denial == CatalogDenial::Credential;
            return Ok(result);
        }
        if key.keyless() {
            let recent = gate
                .recent
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if let Some((when, result)) = recent.as_ref()
                && when.elapsed() < std::time::Duration::from_secs(300)
            {
                let mut result = result.clone();
                result.cached = true;
                return Ok(result);
            }
        }
        let result = adapter
            .adapter
            .list_models(route, cancellation.clone())
            .await;
        catalog_cache::log_fetch(&self.inner.artifact_root, &key, &result).await;
        let refused = matches!(
            &result,
            Err(ProviderError::HttpResponse {
                status: 401 | 403,
                ..
            }) | Err(ProviderError::Refused)
        );
        let refused = refused
            || matches!(
                &result,
                Err(ProviderError::HttpResponse { status: 400..=499, source, .. })
                    if matches!(source.as_ref(), ProviderError::Authentication)
            );
        let credential_denied = matches!(&result, Err(ProviderError::KeychainAccessDenied));
        if refused || credential_denied {
            *gate
                .denial
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)? = Some(if refused {
                CatalogDenial::Provider
            } else {
                CatalogDenial::Credential
            });
        }
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        if matches!(&result, Err(error)
            if refused || (!matches!(error, ProviderError::Cancelled | ProviderError::CredentialStateUnavailable | ProviderError::KeychainAccessDenied)
                && !error.is_local_credential_failure()
                && error.failure_kind() != FailureKind::Authentication))
            && let Some(fallback) = key.built_in_models()
        {
            return Ok(identified(fallback, refused, true));
        }
        let result = match result {
            Ok(models) => Ok(match models.completeness {
                ModelListCompleteness::Complete => RouteModelDiscovery::Complete {
                    models: models.models,
                },
                ModelListCompleteness::Incomplete => RouteModelDiscovery::Incomplete {
                    models: models.models,
                },
            }),
            Err(ProviderError::Cancelled) => Err(RuntimeError::Provider(ProviderError::Cancelled)),
            Err(ProviderError::KeychainAccessDenied) => Ok(RouteModelDiscovery::Failed {
                reason: "Credential access was denied.".to_owned(),
                retryable: false,
            }),
            Err(ProviderError::ModelCatalogLimit) => Ok(RouteModelDiscovery::Failed {
                reason: ProviderError::ModelCatalogLimit.to_string(),
                retryable: true,
            }),
            Err(ref error) if error.is_local_credential_failure() =>
            {
                Ok(RouteModelDiscovery::Failed {
                    reason: "Hull couldn’t access the provider credential. Check the connection in Settings, then try again.".to_owned(),
                    retryable: true,
                })
            }
            Err(ProviderError::HttpResponse { status, source, .. })
                if (400..=499).contains(&status)
                    && !matches!(status, 401 | 403)
                    && matches!(source.as_ref(), ProviderError::Authentication) =>
            {
                Ok(RouteModelDiscovery::Failed {
                    reason: format!("The provider rejected the sign-in (HTTP {status})."),
                    retryable: false,
                })
            }
            Err(ProviderError::HttpResponse { status: 401 | 403, .. } | ProviderError::Refused) => {
                Ok(RouteModelDiscovery::Failed {
                    reason: "The provider denied access. Check the credentials and permissions, then try again.".to_owned(),
                    retryable: false,
                })
            }
            Err(error) if error.failure_kind() == FailureKind::UnsupportedCapability => {
                Ok(RouteModelDiscovery::Failed {
                    reason: "Couldn’t load models.".to_owned(),
                    retryable: false,
                })
            }
            Err(error) => Ok(RouteModelDiscovery::Failed {
                retryable: error.failure_kind() != FailureKind::Authentication,
                reason: match error.failure_kind() {
                    FailureKind::Authentication => "Couldn’t verify this provider sign-in.",
                    _ => "Couldn’t load models.",
                }
                .to_owned(),
            }),
        }.map(|outcome| {
            let mut result = identified(outcome, refused, false);
            result.credential_denied = credential_denied;
            result
        })?;
        if key.keyless() && matches!(result.outcome, RouteModelDiscovery::Complete { .. }) {
            *gate
                .recent
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)? =
                Some((std::time::Instant::now(), result.clone()));
        }
        Ok(result)
    }

    /// Creates or reuses the catalog route, refreshes configuration, and saves the seat selection.
    /// A failed selection can leave an unused route, but never automatically repeats a turn.
    ///
    /// # Errors
    /// Returns an error if the base route is unavailable or selection fails.
    pub async fn request_catalog_model_change(
        &self,
        data_dir: &std::path::Path,
        request: CatalogModelRequest,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let runtime = self.clone();
        let data_dir = data_dir.to_path_buf();
        let route = tokio::task::spawn_blocking(move || {
            let _guard = runtime
                .inner
                .provider_config_writes
                .lock()
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            let route = crate::host_config::ensure_catalog_route(
                &data_dir,
                &request.source_route,
                &request.model,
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
            SeatModelRoute {
                route_id: route.as_str().to_owned(),
            },
        )
        .await
    }

    pub(crate) async fn fail_unavailable_pending_selection(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        expected_revision: u64,
    ) -> Result<(), RuntimeError> {
        let project = project.into();
        self.store_change(project, None, move |store| {
            store.fail_pending_seat_model_change(project, seat, expected_revision)
        })
        .await
        .map(|_| ())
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
        let selection = self.load_seat_model(project, seat).await?;
        let route_settings = registry.host_settings.clone();
        let current_route = resolve_target_status(&registry, selection.current.as_ref());
        let pending_route = selection
            .pending
            .as_ref()
            .map(|target| resolve_target_status(&registry, Some(target)));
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
        target: SeatModelRoute,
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
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        resolve_target_route(&registry, Some(&target))?;
        match project {
            Some(project_id) => {
                self.store_change_with_team_definition(
                    project_id,
                    Some(project_id),
                    None,
                    ProjectTeamDefinitionWritePolicy::RollbackOnFailure,
                    move |store| {
                        store.request_seat_model_change(
                            Some(project_id),
                            seat,
                            expected_revision,
                            target,
                        )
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

pub(crate) fn admission_target(selection: &SeatModelSelection) -> (Option<&SeatModelRoute>, bool) {
    let pending = selection
        .pending
        .as_ref()
        .filter(|_| !selection.pending_failed);
    (
        pending.or(selection.current.as_ref()),
        pending.is_some() || selection.current.is_none(),
    )
}

pub(crate) fn resolve_target_route(
    registry: &RouteRegistry,
    target: Option<&SeatModelRoute>,
) -> Result<SeatModelRoute, RuntimeError> {
    let route_id = match target {
        None => registry
            .host_settings
            .as_ref()
            .and_then(|settings| settings.default_route.as_ref())
            .ok_or(RuntimeError::SeatModelRouteUnavailable)?
            .as_str(),
        Some(route) => route.route_id.as_str(),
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
    target: Option<&SeatModelRoute>,
) -> SeatModelRouteStatus {
    if registry
        .host_settings
        .as_ref()
        .is_some_and(|settings| settings.provider_config_unavailable)
    {
        return unavailable(SeatModelUnavailableReason::ProviderConfigurationUnavailable);
    }
    let route_id = match target {
        None => {
            let Some(settings) = registry.host_settings.as_ref() else {
                return unavailable(SeatModelUnavailableReason::HostRouteSettingsUnavailable);
            };
            match settings.default_route.as_ref() {
                Some(route) => route.clone(),
                None => return unavailable(SeatModelUnavailableReason::NoHostDefault),
            }
        }
        Some(route) => RouteId::from(route.route_id.as_str()),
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
