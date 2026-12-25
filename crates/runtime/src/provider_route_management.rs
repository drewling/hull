use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    path::Path,
    sync::Arc,
};

use hull_providers::{
    CredentialRef, DEFAULT_ANTHROPIC_API_ENDPOINT, DEFAULT_OPENAI_API_ENDPOINT,
    DEFAULT_OPENROUTER_API_ENDPOINT, ModelListCompleteness, ProviderError, ProviderKind, RouteAuth,
    RouteEntry, RouteFile,
    adapters::{CredentialFileStore, CredentialSource, DraftCredentialSource, Secret},
    resolve_model_discovery_probe, valid_endpoint,
};
use tokio_util::sync::CancellationToken;

use crate::{
    HostProviderConfigError, Runtime, RuntimeError,
    host_config::{RouteEditor, read_host_provider_route_file},
};

/// Credential configuration supported by a route, without exposing secrets or environment names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderRouteCredentialMode {
    ApiKey,
    Subscription,
    Keyless,
}

/// Provider choices available in the Add provider flow. Subscription sign-in is separate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderRouteSetupKind {
    OpenAiApiKey,
    AnthropicApiKey,
    OpenRouterApiKey,
    OpenAiCompatible,
}

/// Unsaved Add form input. Endpoint and key are never included in diagnostics or responses.
pub struct ProviderRouteSetupInput {
    pub provider: ProviderRouteSetupKind,
    pub server_url: Option<String>,
    pub api_key: Option<String>,
}

impl fmt::Debug for ProviderRouteSetupInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderRouteSetupInput")
            .field("provider", &self.provider)
            .field("server_url", &"[REDACTED]")
            .field("api_key", &"[REDACTED]")
            .finish()
    }
}

/// Opaque unsaved draft used to add exactly the model list that was just previewed.
#[derive(Clone)]
pub struct ProviderRouteDraftHandle {
    provider: ProviderRouteSetupKind,
    endpoint: String,
    api_key: Option<Arc<Secret>>,
    model_ids: HashSet<String>,
    route_id: String,
}

impl fmt::Debug for ProviderRouteDraftHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderRouteDraftHandle([REDACTED])")
    }
}

/// Explicit model-list preview from an unsaved provider draft.
#[derive(Debug)]
pub struct ProviderRouteModelPreview {
    pub model_ids: Vec<String>,
    pub completeness: ModelListCompleteness,
    pub handle: ProviderRouteDraftHandle,
}

/// Preview outcomes are safe to display and never include provider error details.
#[derive(Debug)]
pub enum ProviderRoutePreviewOutcome {
    Models(ProviderRouteModelPreview),
    CatalogLimit,
    Failed,
}

/// Result of explicitly adding a route.
/// Safe host provider route listing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderRouteSnapshot {
    pub routes: Vec<ProviderRouteSummary>,
}

/// Non-secret route details suitable for provider settings and confirmation surfaces.
#[derive(Clone, Eq, PartialEq)]
pub struct ProviderRouteSummary {
    pub route_id: hull_providers::RouteId,
    pub provider_name: &'static str,
    pub display_name: String,
    pub model_id: String,
    pub is_default: bool,
    pub credential_mode: ProviderRouteCredentialMode,
}

impl fmt::Debug for ProviderRouteSummary {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderRouteSummary")
            .field("provider_name", &self.provider_name)
            .field("display_name", &self.display_name)
            .field("model_id", &self.model_id)
            .field("is_default", &self.is_default)
            .field("credential_mode", &self.credential_mode)
            .finish()
    }
}

impl Runtime {
    /// Sets the default route while preserving the rest of the provider configuration.
    ///
    /// # Errors
    /// Returns an error if the route cannot be saved or refreshed.
    pub fn set_default_provider_route(
        &self,
        data_dir: &Path,
        route: &hull_providers::RouteId,
    ) -> Result<(), HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        crate::host_config::set_default_route(data_dir, route)?;
        self.refresh_host_provider_routes_admitted(data_dir)?;
        Ok(())
    }

    /// How much reasoning new seats start with.
    #[must_use]
    pub fn seat_preference(&self, data_dir: &Path) -> crate::SeatPreference {
        let _ = data_dir;
        self.route_registry_snapshot()
            .map(|registry| registry.seat_preference)
            .unwrap_or_default()
    }

    /// Saves how much reasoning new seats start with. Seats that already exist keep theirs.
    ///
    /// # Errors
    /// Returns an error if the configuration cannot be read or saved.
    pub fn set_seat_preference(
        &self,
        data_dir: &Path,
        preference: crate::SeatPreference,
    ) -> Result<(), HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        let mut editor = RouteEditor::open(data_dir)?;
        editor.document["seat_preference"] = preference.as_str().into();
        editor.save()?;
        self.refresh_host_provider_routes_admitted(data_dir)?;
        Ok(())
    }

    /// The percentage of a model's context window Hull may fill before automatic compaction.
    #[must_use]
    pub fn auto_compact_percent(&self) -> u8 {
        self.route_registry_snapshot()
            .map(|registry| registry.auto_compact_percent)
            .unwrap_or(crate::DEFAULT_AUTO_COMPACT_PERCENT)
    }

    /// Saves the shared automatic-compaction threshold for future requests.
    ///
    /// # Errors
    /// Returns an error when `percent` is outside 1 through 100, or the configuration cannot be
    /// read or saved.
    pub fn set_auto_compact_percent(
        &self,
        data_dir: &Path,
        percent: u8,
    ) -> Result<(), HostProviderConfigError> {
        if !(1..=100).contains(&percent) {
            return Err(HostProviderConfigError::Invalid);
        }
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        let mut editor = RouteEditor::open(data_dir)?;
        editor.document["auto_compact_percent"] = percent.into();
        editor.save()?;
        self.refresh_host_provider_routes_admitted(data_dir)?;
        Ok(())
    }

    /// Changes the reasoning effort of a seat running on `route`. When a saved route already is
    /// that model on the same account at `effort`, the seat moves to it; editing `route` instead
    /// would leave two copies of one route.
    ///
    /// # Errors
    /// Returns an error if the route cannot be edited, or the change cannot be saved or refreshed.
    pub async fn set_seat_effort(
        &self,
        data_dir: &Path,
        project: impl Into<Option<hull_core::ProjectId>>,
        seat: hull_core::SeatId,
        route: &crate::RouteId,
        effort: Option<crate::ProviderEffort>,
    ) -> Result<(), HostProviderConfigError> {
        let registry = self
            .route_registry_snapshot()
            .map_err(HostProviderConfigError::Runtime)?;
        let saved = registry
            .host_settings
            .as_ref()
            .and_then(|settings| saved_route_at(settings, route, effort.as_deref()));
        if let Some(saved) = saved {
            let project = project.into();
            // The same model on the same account, so the seat keeps its speed.
            let current = self
                .load_seat_model(project, seat)
                .await
                .map_err(HostProviderConfigError::Runtime)?
                .current;
            let target = hull_core::SeatModelRoute {
                route_id: saved.as_str().to_owned(),
                speed: current.and_then(|current| current.speed),
            };
            self.request_seat_model_change(project, seat, target)
                .await
                .map_err(HostProviderConfigError::Runtime)?;
            return Ok(());
        }
        let runtime = self.clone();
        let data_dir = data_dir.to_path_buf();
        let route = route.clone();
        tokio::task::spawn_blocking(move || {
            runtime.set_provider_route_effort(&data_dir, &route, effort)
        })
        .await
        .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?
    }

    /// Saves a single route's effort default and refreshes the active settings.
    ///
    /// # Errors
    /// Returns an error if the route cannot be edited or the settings cannot be saved or refreshed.
    fn set_provider_route_effort(
        &self,
        data_dir: &Path,
        route: &crate::RouteId,
        effort: Option<crate::ProviderEffort>,
    ) -> Result<(), HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        let mut editor = RouteEditor::open(data_dir)?;
        if !editor
            .file
            .routes
            .iter()
            .any(|entry| entry.id == route.as_str() && entry.provider.supports_effort())
        {
            return Err(HostProviderConfigError::Invalid);
        }
        let entry = editor
            .routes_mut()?
            .iter_mut()
            .find(|entry| {
                entry.get("id").and_then(serde_json::Value::as_str) == Some(route.as_str())
            })
            .and_then(serde_json::Value::as_object_mut)
            .ok_or(HostProviderConfigError::Invalid)?;
        if let Some(effort) = effort {
            entry.insert("effort".into(), effort.as_str().into());
        } else {
            entry.remove("effort");
        }
        editor.save()?;
        self.refresh_host_provider_routes_admitted(data_dir)?;
        Ok(())
    }

    /// Saves enabled models for a provider without removing routes used by seats.
    ///
    /// # Errors
    /// Returns an error if the provider or selection is invalid, or the config cannot be saved.
    pub fn save_provider_models(
        &self,
        data_dir: &Path,
        base: &hull_providers::RouteId,
        models: &[String],
    ) -> Result<(), HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        let mut editor = RouteEditor::open(data_dir)?;
        let default = editor
            .document
            .get("default_route")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let routes = editor.routes_mut()?;
        let source = routes
            .iter()
            .find(|route| {
                route.get("id").and_then(serde_json::Value::as_str) == Some(base.as_str())
                    && route
                        .get("credential_route")
                        .is_none_or(serde_json::Value::is_null)
            })
            .cloned()
            .ok_or(HostProviderConfigError::Invalid)?;
        for route in routes.iter_mut().filter(|route| {
            route.get("id").and_then(serde_json::Value::as_str) == Some(base.as_str())
                || route
                    .get("credential_route")
                    .and_then(serde_json::Value::as_str)
                    == Some(base.as_str())
        }) {
            let model = route
                .get("model")
                .and_then(serde_json::Value::as_str)
                .ok_or(HostProviderConfigError::Invalid)?;
            let enabled = models.iter().any(|item| item == model);
            if !enabled && route.get("id").and_then(serde_json::Value::as_str) == default.as_deref()
            {
                return Err(HostProviderConfigError::Invalid);
            }
            route["enabled"] = enabled.into();
        }
        for model in models {
            if routes.iter().any(|route| {
                (route.get("id").and_then(serde_json::Value::as_str) == Some(base.as_str())
                    || route
                        .get("credential_route")
                        .and_then(serde_json::Value::as_str)
                        == Some(base.as_str()))
                    && route.get("model").and_then(serde_json::Value::as_str) == Some(model)
            }) {
                continue;
            }
            let mut route = source.clone();
            // Enabling another model does not choose its reasoning level.
            route
                .as_object_mut()
                .ok_or(HostProviderConfigError::Invalid)?
                .remove("effort");
            let id = format!("catalog-{}", uuid::Uuid::now_v7());
            route["id"] = id.clone().into();
            route["provider_id"] = id.into();
            route["credential_route"] = base.as_str().into();
            route["model"] = model.clone().into();
            route["enabled"] = true.into();
            routes.push(route);
        }
        editor.save()?;
        self.refresh_host_provider_routes_admitted(data_dir)
            .map(|_| ())
            .map_err(|_| HostProviderConfigError::ModelsSavedRefreshFailed)
    }

    /// Lists configured routes without returning raw route IDs, provider IDs, endpoints, or keys.
    ///
    /// # Errors
    /// Returns an error when provider settings cannot be read or are invalid.
    pub fn provider_route_snapshot(
        &self,
        data_dir: &Path,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let Some(file) = read_host_provider_route_file(data_dir)? else {
            return Ok(ProviderRouteSnapshot { routes: Vec::new() });
        };
        snapshot_from_file(file)
    }

    /// Explicitly checks models for an unsaved provider draft without persisting its endpoint or key.
    /// The returned handle binds Add to the returned model list.
    ///
    /// # Errors
    /// Returns an error when cancelled.
    pub async fn preview_provider_route_models(
        &self,
        input: ProviderRouteSetupInput,
        cancellation: CancellationToken,
    ) -> Result<ProviderRoutePreviewOutcome, HostProviderConfigError> {
        if cancellation.is_cancelled() {
            return Err(HostProviderConfigError::Runtime(RuntimeError::Provider(
                ProviderError::Cancelled,
            )));
        }
        let setup_kind = input.provider;
        let (provider, endpoint, api_key) = resolve_setup(input)?;
        let credentials = api_key.as_ref().map(|secret| {
            Arc::new(DraftCredentialSource::new(Arc::clone(secret))) as Arc<dyn CredentialSource>
        });
        let (adapter, route) =
            resolve_model_discovery_probe(provider, endpoint.clone(), credentials)
                .map_err(|_| HostProviderConfigError::Invalid)?;
        let result = adapter.list_models(&route, cancellation.clone()).await;
        if cancellation.is_cancelled() {
            return Err(HostProviderConfigError::Runtime(RuntimeError::Provider(
                ProviderError::Cancelled,
            )));
        }
        match result {
            Ok(models) => {
                let model_ids: Vec<String> =
                    models.models.into_iter().map(|model| model.id).collect();
                Ok(ProviderRoutePreviewOutcome::Models(
                    ProviderRouteModelPreview {
                        completeness: models.completeness,
                        handle: ProviderRouteDraftHandle {
                            provider: setup_kind,
                            endpoint,
                            api_key,
                            model_ids: model_ids.iter().cloned().collect(),
                            route_id: uuid::Uuid::now_v7().to_string(),
                        },
                        model_ids,
                    },
                ))
            }
            Err(ProviderError::Cancelled) => Err(HostProviderConfigError::Runtime(
                RuntimeError::Provider(ProviderError::Cancelled),
            )),
            Err(ProviderError::ModelCatalogLimit) => Ok(ProviderRoutePreviewOutcome::CatalogLimit),
            Err(_) => Ok(ProviderRoutePreviewOutcome::Failed),
        }
    }

    /// Saves one explicitly selected model from a successful unsaved preview.
    ///
    /// The operation keeps the current default route and stores API keys only in the credential file.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the operation or the selected model is invalid.
    pub fn add_provider_route(
        &self,
        data_dir: &Path,
        draft: &ProviderRouteDraftHandle,
        selected_model_id: &str,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        if !draft.model_ids.contains(selected_model_id) {
            return Err(HostProviderConfigError::Invalid);
        }
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        self.apply_provider_route_add(data_dir, draft, selected_model_id)
    }

    /// Adds the subscription sign-in route for `provider` when it is not configured yet.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the operation or the route file cannot be saved.
    pub fn add_subscription_route(
        &self,
        data_dir: &Path,
        provider: crate::auth::AuthProvider,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        crate::initialize_host_provider_routes(data_dir)?;
        let mut editor = RouteEditor::open(data_dir)?;
        let route = crate::host_config::default_oauth_route(provider)?;
        let routes = editor.routes_mut()?;
        if !routes.iter().any(|existing| existing["id"] == route["id"]) {
            routes.push(route);
        }
        editor.save()?;
        self.refresh_host_provider_routes_admitted(data_dir)?;
        let file =
            read_host_provider_route_file(data_dir)?.ok_or(HostProviderConfigError::Invalid)?;
        snapshot_from_file(file)
    }

    fn apply_provider_route_add(
        &self,
        data_dir: &Path,
        draft: &ProviderRouteDraftHandle,
        selected_model_id: &str,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let mut editor = RouteEditor::open(data_dir)?;
        let previously_saved = insert_draft_route(&mut editor, draft, selected_model_id)?;
        let bytes = editor.prepare()?;
        let credentials = if previously_saved {
            None
        } else {
            let reference = draft
                .api_key
                .as_ref()
                .map(|_| CredentialRef::from(draft.route_id.as_str()));
            persist_route_add_credential(data_dir, reference.as_ref(), draft.api_key.as_ref())?
        };
        if let Err(error) = editor.write(&bytes) {
            if !previously_saved && !clear_route_add_credential(credentials) {
                tracing::warn!("provider credential could not be cleared after config save failed");
            }
            return Err(error);
        }
        self.refresh_host_provider_routes_admitted(data_dir)?;
        let file =
            read_host_provider_route_file(data_dir)?.ok_or(HostProviderConfigError::Invalid)?;
        snapshot_from_file(file)
    }
}

/// Another enabled route for `route`'s model and account that already runs at `effort`.
fn saved_route_at(
    settings: &crate::HostProviderRouteSettings,
    route: &crate::RouteId,
    effort: Option<&str>,
) -> Option<crate::RouteId> {
    let summaries = &settings.route_summaries;
    let current = summaries.iter().find(|summary| &summary.id == route)?;
    let account = |summary: &crate::ConfiguredRouteSummary| {
        summary
            .credential_route
            .clone()
            .unwrap_or_else(|| summary.id.clone())
    };
    let runs_at = |id: &crate::RouteId| {
        settings
            .request_defaults
            .iter()
            .find(|(candidate, _)| candidate == id)
            .and_then(|(_, defaults)| defaults.effort.as_deref())
    };
    summaries
        .iter()
        .find(|other| {
            other.id != current.id
                && other.enabled
                && other.model == current.model
                && account(other) == account(current)
                && runs_at(&other.id) == effort
        })
        .map(|other| other.id.clone())
}

/// Adds the previewed route unless an earlier attempt already saved it; returns whether it was.
fn insert_draft_route(
    editor: &mut RouteEditor,
    draft: &ProviderRouteDraftHandle,
    selected_model_id: &str,
) -> Result<bool, HostProviderConfigError> {
    let route_id = &draft.route_id;
    let route_value = serde_json::json!({
        "id": route_id,
        "provider_id": route_id,
        "credential_ref": draft.api_key.as_ref().map(|_| route_id),
        "provider": setup_provider_name(draft.provider),
        "endpoint": draft.endpoint,
        "model": selected_model_id,
        "api_key_env": null,
        "auth": "api_key",
    });
    let routes = editor.routes_mut()?;
    let previously_saved = routes
        .iter()
        .any(|route| route.get("id").and_then(serde_json::Value::as_str) == Some(route_id));
    if !previously_saved {
        routes.push(route_value);
    }
    Ok(previously_saved)
}

fn persist_route_add_credential(
    data_dir: &Path,
    reference: Option<&CredentialRef>,
    secret: Option<&Arc<Secret>>,
) -> Result<Option<(CredentialFileStore, CredentialRef)>, HostProviderConfigError> {
    match (reference, secret) {
        (None, None) => Ok(None),
        (Some(reference), Some(secret)) => {
            let store = CredentialFileStore::new(data_dir);
            store.set(reference, secret).map_err(|_| {
                HostProviderConfigError::Read(std::io::Error::other(
                    "could not save provider credential",
                ))
            })?;
            Ok(Some((store, reference.clone())))
        }
        _ => Err(HostProviderConfigError::Invalid),
    }
}

fn clear_route_add_credential(credentials: Option<(CredentialFileStore, CredentialRef)>) -> bool {
    credentials.is_none_or(|(store, reference)| store.clear(&reference).is_ok())
}

fn resolve_setup(
    input: ProviderRouteSetupInput,
) -> Result<(ProviderKind, String, Option<Arc<Secret>>), HostProviderConfigError> {
    let (provider, default_endpoint) = match input.provider {
        ProviderRouteSetupKind::OpenAiApiKey => (ProviderKind::Openai, DEFAULT_OPENAI_API_ENDPOINT),
        ProviderRouteSetupKind::AnthropicApiKey => {
            (ProviderKind::Anthropic, DEFAULT_ANTHROPIC_API_ENDPOINT)
        }
        ProviderRouteSetupKind::OpenRouterApiKey => {
            (ProviderKind::Openrouter, DEFAULT_OPENROUTER_API_ENDPOINT)
        }
        ProviderRouteSetupKind::OpenAiCompatible => {
            let endpoint = input.server_url.ok_or(HostProviderConfigError::Invalid)?;
            if !valid_endpoint(&endpoint) {
                return Err(HostProviderConfigError::Invalid);
            }
            let api_key = input
                .api_key
                .filter(|value| !value.trim().is_empty())
                .map(|value| Arc::new(Secret::new(value)));
            return Ok((ProviderKind::ChatCompletions, endpoint, api_key));
        }
    };
    if input.server_url.is_some() {
        return Err(HostProviderConfigError::Invalid);
    }
    let api_key = input
        .api_key
        .filter(|value| !value.trim().is_empty())
        .ok_or(HostProviderConfigError::Invalid)?;
    if !valid_endpoint(default_endpoint) {
        return Err(HostProviderConfigError::Invalid);
    }
    Ok((
        provider,
        default_endpoint.to_owned(),
        Some(Arc::new(Secret::new(api_key))),
    ))
}

fn setup_provider_name(provider: ProviderRouteSetupKind) -> &'static str {
    match provider {
        ProviderRouteSetupKind::OpenAiApiKey => "openai",
        ProviderRouteSetupKind::AnthropicApiKey => "anthropic",
        ProviderRouteSetupKind::OpenRouterApiKey => "openrouter",
        ProviderRouteSetupKind::OpenAiCompatible => "chat_completions",
    }
}

fn provider_name(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Openai => "OpenAI",
        ProviderKind::Anthropic => "Anthropic",
        ProviderKind::Openrouter => "OpenRouter",
        ProviderKind::ChatCompletions => "OpenAI-compatible",
    }
}

fn snapshot_from_file(file: RouteFile) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
    let RouteFile {
        default_route,
        routes: entries,
        ..
    } = file;
    let mut ordinals = BTreeMap::new();
    let routes = entries
        .into_iter()
        .map(|entry| {
            let provider_name = provider_name(entry.provider);
            let ordinal = ordinals
                .get(provider_name)
                .copied()
                .unwrap_or(0_usize)
                .checked_add(1)
                .ok_or(HostProviderConfigError::Invalid)?;
            ordinals.insert(provider_name, ordinal);
            let credential_mode = credential_mode(&entry);
            let is_default = entry.id == default_route;
            Ok(ProviderRouteSummary {
                route_id: hull_providers::RouteId::from(entry.id.as_str()),
                provider_name,
                display_name: format!("{provider_name} {ordinal}"),
                model_id: entry.model,
                is_default,
                credential_mode,
            })
        })
        .collect::<Result<Vec<_>, HostProviderConfigError>>()?;
    Ok(ProviderRouteSnapshot { routes })
}

fn credential_mode(entry: &RouteEntry) -> ProviderRouteCredentialMode {
    match (entry.provider, entry.auth.unwrap_or(RouteAuth::ApiKey)) {
        (ProviderKind::ChatCompletions, RouteAuth::ApiKey)
            if entry.api_key_env.is_none() && entry.credential_ref.is_none() =>
        {
            ProviderRouteCredentialMode::Keyless
        }
        (_, RouteAuth::ApiKey) => ProviderRouteCredentialMode::ApiKey,
        _ => ProviderRouteCredentialMode::Subscription,
    }
}

#[cfg(test)]
mod tests;
