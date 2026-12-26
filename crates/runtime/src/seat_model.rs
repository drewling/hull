use crate::{HostProviderRouteSettings, RouteRegistry, Runtime, RuntimeError};
use hull_core::{ProjectId, SeatId, SeatModelRoute, SeatModelSelection};
use hull_providers::{FailureKind, ModelListCompleteness, ProviderError, RouteId};
use tokio_util::sync::CancellationToken;

pub(crate) mod catalog_cache;

/// Route facts for a saved seat selection. `Configured` describes Runtime configuration only,
/// not credentials, authentication, provider availability, or request success.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatModelRouteStatus {
    Configured {
        route_id: RouteId,
        provider_id: String,
        provider_name: String,
        model: String,
        /// The effort the next turn sends; `None` leaves the model's own default.
        effort: Option<String>,
        /// The faster tier the next turn sends; `None` is the standard speed.
        speed: Option<String>,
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

/// One route's model list as the picker and the settings page show it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouteModels {
    pub outcome: RouteModelDiscovery,
    /// True when this result was reused rather than fetched for this request.
    pub cached: bool,
    /// The OAuth provider rejected the saved sign-in and requires a new one.
    pub authentication_required: bool,
    /// True only when the provider explicitly refused the catalog request, not its token refresh.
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
    /// The seat has chosen no model and no route is signed in.
    NoModel,
    RouteRemoved,
    RouteDisabled,
    ProviderRegistrationMissing,
}

/// Saved intent paired with its current configuration-only interpretation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelSelectionView {
    pub selection: SeatModelSelection,
    /// The exact route-settings snapshot used to resolve `current_route`.
    pub route_settings: Option<HostProviderRouteSettings>,
    pub current_route: SeatModelRouteStatus,
}

/// Hull's static model catalog for a provider; this is not account entitlement information.
#[must_use]
pub fn catalog_models(provider: &str) -> Vec<&'static hull_providers::ModelInfo> {
    hull_providers::models_for_provider(provider).collect()
}

impl Runtime {
    pub(crate) async fn load_seat_model(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let project = project.into();
        self.store_call(move |store| store.seat_model_selection(project, seat))
            .await
    }

    /// Lists a route's models, saves a complete live list as the route's last recorded catalog,
    /// and reports provider-guaranteed pagination completeness. Failures are sanitized.
    ///
    /// # Errors
    /// Returns an error when cancelled or when the route snapshot is unavailable.
    pub async fn discover_route_models(
        &self,
        route_id: RouteId,
        cancellation: CancellationToken,
    ) -> Result<RouteModels, RuntimeError> {
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let registry = self.route_registry_snapshot()?;
        if registry.host_settings.as_ref().is_some_and(|settings| {
            settings
                .route_summaries
                .iter()
                .any(|route| route.id == route_id && !route.enabled)
        }) {
            return Ok(RouteModels {
                cached: false,
                authentication_required: false,
                refused: false,
                outcome: RouteModelDiscovery::Failed {
                    reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
                    retryable: true,
                },
            });
        }
        let Some(route) = registry.routes.get(&route_id) else {
            return Ok(RouteModels {
                cached: false,
                authentication_required: false,
                refused: false,
                outcome: RouteModelDiscovery::Failed {
                    reason: RuntimeError::SeatModelRouteUnavailable.to_string(),
                    retryable: true,
                },
            });
        };
        let Some(adapter) = registry.providers.get(&route.provider) else {
            return Ok(RouteModels {
                cached: false,
                authentication_required: false,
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
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let result = adapter
            .adapter
            .list_models(route, cancellation.clone())
            .await;
        catalog_cache::log_fetch(&self.inner.artifact_root, &key, &result).await;
        let oauth_refresh_error = matches!(&result, Err(error) if error.is_oauth_refresh_error());
        let refused = !oauth_refresh_error
            && (matches!(
                &result,
                Err(ProviderError::HttpResponse {
                    status: 401 | 403,
                    ..
                }) | Err(ProviderError::Refused)
            ) || matches!(
                &result,
                Err(ProviderError::HttpResponse { status: 400..=499, source, .. })
                    if matches!(source.as_ref(), ProviderError::Authentication)
            ));
        let authentication_required = matches!(
            &key,
            CatalogKey::Host(identity)
                if matches!(identity.auth, hull_providers::RouteAuth::OpenaiSiwc | hull_providers::RouteAuth::AnthropicSubscriptionOauth)
        ) && (matches!(
            &result,
            Err(ProviderError::HttpResponse { status: 401, .. })
        ) || matches!(
            &result,
            Err(ProviderError::HttpResponse { status: 400, message: Some(code), .. }) if code == "invalid_grant"
        ) || matches!(
            &result,
            Err(ProviderError::HttpResponse { status: 403, .. })
                if oauth_refresh_error
        ));
        if cancellation.is_cancelled() {
            return Err(RuntimeError::Provider(ProviderError::Cancelled));
        }
        let outcome = match result {
            Ok(models) => Ok(match models.completeness {
                ModelListCompleteness::Complete => RouteModelDiscovery::Complete {
                    models: models.models,
                },
                ModelListCompleteness::Incomplete => RouteModelDiscovery::Incomplete {
                    models: models.models,
                },
            }),
            Err(ProviderError::Cancelled) => Err(RuntimeError::Provider(ProviderError::Cancelled)),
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
        }?;
        // A fetch that raced a settings or sign-in change describes the old configuration.
        if catalog_key(&self.route_registry_snapshot()?, &route_id).as_ref() != Some(&key) {
            return Ok(RouteModels {
                outcome: RouteModelDiscovery::Failed {
                    reason: "Provider settings changed.".to_owned(),
                    retryable: true,
                },
                cached: false,
                authentication_required: false,
                refused: false,
            });
        }
        let models = RouteModels {
            outcome,
            cached: false,
            authentication_required,
            refused,
        };
        // A disk-cache failure must not discard a live provider response.
        drop(self.store_route_models(&route_id, &models).await);
        Ok(models)
    }

    /// Finds or adds the route for `model` on `source_route`'s credentials and reloads routes.
    pub(crate) async fn ensure_catalog_route_admitted(
        &self,
        data_dir: &std::path::Path,
        source_route: RouteId,
        model: String,
    ) -> Result<RouteId, RuntimeError> {
        let runtime = self.clone();
        let data_dir = data_dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let _guard = runtime
                .inner
                .provider_config_writes
                .lock()
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            let route = crate::host_config::ensure_catalog_route(&data_dir, &source_route, &model)
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            runtime
                .refresh_host_provider_routes_admitted(&data_dir)
                .map_err(|_| RuntimeError::SeatModelRouteUnavailable)?;
            Ok::<_, RuntimeError>(route)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    /// The route, effort and speed a seat's next turn sends. A seat with no saved model is saved
    /// to the one it starts on, so connecting another provider later does not switch it.
    pub(crate) async fn resolve_seat_route(
        &self,
        registry: &RouteRegistry,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<SeatModelRoute, RuntimeError> {
        let saved = self.load_seat_model(project, seat).await?.current;
        let route = resolve_target_route(registry, saved.as_ref())?;
        if saved.is_none() {
            let start = route.clone();
            self.store_change(project, None, move |store| {
                store.set_seat_model(project, seat, start)
            })
            .await?;
        }
        self.sent(registry, route).await
    }

    /// What `route` sends: the model's default stands for an effort, and the standard speed for a
    /// tier, that the model's recorded list does not offer. A model in no recorded list is
    /// unknown, so the saved choice is sent.
    pub(crate) async fn sent(
        &self,
        registry: &RouteRegistry,
        mut route: SeatModelRoute,
    ) -> Result<SeatModelRoute, RuntimeError> {
        let id = RouteId::from(route.route_id.as_str());
        let summary = registry.host_settings.as_ref().and_then(|settings| {
            settings
                .route_summaries
                .iter()
                .find(|summary| summary.id == id)
        });
        let source = summary
            .and_then(|summary| summary.credential_route.clone())
            .unwrap_or_else(|| id.clone());
        let model = registry.routes.get(&id).map(|route| route.model.as_str());
        let listed = self
            .recorded_models(&source)
            .await?
            .into_iter()
            .find(|listed| Some(listed.id.as_str()) == model);
        let takes_effort = summary.is_none_or(|summary| summary.supports_effort);
        route.effort = route.effort.filter(|effort| {
            !effort.is_empty()
                && takes_effort
                && listed
                    .as_ref()
                    .is_none_or(|model| model.supported_efforts.contains(effort))
        });
        route.speed = route.speed.filter(|speed| {
            listed
                .as_ref()
                .is_none_or(|model| model.speeds.iter().any(|tier| &tier.id == speed))
        });
        Ok(route)
    }

    /// The route a seat's next turn uses and what it sends there.
    pub(crate) async fn seat_route_status(
        &self,
        registry: &RouteRegistry,
        saved: Option<&SeatModelRoute>,
    ) -> Result<SeatModelRouteStatus, RuntimeError> {
        let mut status = resolve_target_status(registry, saved);
        if let SeatModelRouteStatus::Configured { effort, speed, .. } = &mut status {
            let route = resolve_target_route(registry, saved)?;
            let sent = self.sent(registry, route).await?;
            (*effort, *speed) = (sent.effort, sent.speed);
        }
        Ok(status)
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
        let current_route = self
            .seat_route_status(&registry, selection.current.as_ref())
            .await?;
        Ok(SeatModelSelectionView {
            selection,
            route_settings,
            current_route,
        })
    }

    /// Changes a seat's model, effort or speed using last-request-wins semantics. What `target`
    /// leaves `None` stays as the seat has it.
    ///
    /// # Errors
    /// Returns an error if authorization fails, the target is
    /// invalid, or persistence fails.
    pub async fn request_seat_model_change(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let _public_operation = self.begin_public_operation()?;
        let project = project.into();
        self.request_seat_model_change_admitted(project, seat, target)
            .await
    }

    async fn request_seat_model_change_admitted(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        target: SeatModelRoute,
    ) -> Result<SeatModelSelection, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        // What the seat runs on now, so an effort or speed the change does not name carries over.
        let current = self
            .load_seat_model(project, seat)
            .await?
            .current
            .map(|current| pinned(&registry, current))
            .or_else(|| resolve_target_route(&registry, None).ok());
        let mut target = target;
        if let Some(current) = current {
            // The model's own effort must not turn into the new route's configured one.
            let effort = current
                .effort
                .or_else(|| configured_effort(&registry, &target.route_id).map(|_| String::new()));
            target.effort = target.effort.or(effort);
            target.speed = target.speed.or(current.speed);
        }
        target.speed = target.speed.filter(|speed| !speed.is_empty());
        let target = resolve_target_route(&registry, Some(&target))?;
        let selection = match project {
            Some(project_id) => {
                self.store_change_with_team_definition(
                    project_id,
                    Some(project_id),
                    None,
                    move |store| store.set_seat_model(Some(project_id), seat, target),
                )
                .await
            }
            None => {
                self.store_change(None, None, move |store| {
                    store.set_seat_model(None, seat, target)
                })
                .await
            }
        }?;
        self.invalidate_context_usage(seat);
        // Messages the old model could not start go out now.
        self.deliver_saved_messages(project).await;
        Ok(selection)
    }
}

/// The effort a route is configured with.
fn configured_effort(registry: &RouteRegistry, route_id: &str) -> Option<String> {
    registry
        .host_settings
        .as_ref()?
        .request_defaults
        .iter()
        .find(|(id, _)| id.as_str() == route_id)?
        .1
        .effort
        .clone()
}

/// `route` with its configured effort written down. A selection that never chose one runs at that
/// level, which must not be lost when the seat moves to another route.
fn pinned(registry: &RouteRegistry, mut route: SeatModelRoute) -> SeatModelRoute {
    route.effort = route
        .effort
        .or_else(|| configured_effort(registry, &route.route_id));
    route
}

/// The route a seat with no saved model starts on. Without host settings a Runtime has only the
/// routes it was built with, so only a single one is unambiguous.
fn starting_route(registry: &RouteRegistry) -> Option<RouteId> {
    match registry
        .host_settings
        .as_ref()
        .filter(|settings| !settings.route_summaries.is_empty())
    {
        Some(settings) => settings.first_usable_route().map(|route| route.id.clone()),
        None => (registry.routes.len() == 1)
            .then(|| registry.routes.keys().next().cloned())
            .flatten(),
    }
}

/// The one rule for which route a saved selection, or none, runs on.
pub(crate) fn resolve_target_route(
    registry: &RouteRegistry,
    target: Option<&SeatModelRoute>,
) -> Result<SeatModelRoute, RuntimeError> {
    let SeatModelRouteStatus::Configured { route_id, .. } = resolve_target_status(registry, target)
    else {
        return Err(RuntimeError::SeatModelRouteUnavailable);
    };
    Ok(pinned(
        registry,
        SeatModelRoute {
            route_id: route_id.as_str().to_owned(),
            effort: target.and_then(|route| route.effort.clone()),
            speed: target.and_then(|route| route.speed.clone()),
        },
    ))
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
        None => match starting_route(registry) {
            Some(route) => route,
            None if registry.host_settings.is_none() => {
                return unavailable(SeatModelUnavailableReason::HostRouteSettingsUnavailable);
            }
            None => return unavailable(SeatModelUnavailableReason::NoModel),
        },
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
        effort: None,
        speed: None,
    }
}

fn unavailable(reason: SeatModelUnavailableReason) -> SeatModelRouteStatus {
    SeatModelRouteStatus::Unavailable { reason }
}
