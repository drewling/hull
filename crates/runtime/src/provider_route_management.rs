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
    host_config::{read_host_provider_route_document, read_host_provider_route_file},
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

    /// Saves a single route's effort default and refreshes the active settings.
    ///
    /// # Errors
    /// Returns an error if the route cannot be edited or the settings cannot be saved or refreshed.
    pub fn set_provider_route_effort(
        &self,
        data_dir: &Path,
        route: &crate::RouteId,
        effort: Option<crate::ProviderEffort>,
    ) -> Result<crate::HostProviderRouteSettings, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let _writes = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        let (file, mut config) =
            read_host_provider_route_document(data_dir)?.ok_or(HostProviderConfigError::Invalid)?;
        if !file
            .routes
            .iter()
            .any(|entry| entry.id == route.as_str() && entry.provider.supports_effort())
        {
            return Err(HostProviderConfigError::Invalid);
        }
        let entry = config
            .get_mut("routes")
            .and_then(serde_json::Value::as_array_mut)
            .and_then(|routes| {
                routes.iter_mut().find(|entry| {
                    entry.get("id").and_then(serde_json::Value::as_str) == Some(route.as_str())
                })
            })
            .and_then(serde_json::Value::as_object_mut)
            .ok_or(HostProviderConfigError::Invalid)?;
        if let Some(effort) = effort {
            entry.insert("effort".into(), effort.as_str().into());
        } else {
            entry.remove("effort");
        }
        let bytes =
            serde_json::to_vec_pretty(&config).map_err(HostProviderConfigError::InvalidJson)?;
        crate::host_config::write_route_config_atomically(
            &crate::host_provider_routes_path(data_dir),
            &bytes,
        )
        .map_err(HostProviderConfigError::Read)?;
        self.refresh_host_provider_routes_admitted(data_dir)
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
        let Some((_, mut document)) = read_host_provider_route_document(data_dir)? else {
            return Err(HostProviderConfigError::Invalid);
        };
        let default = document
            .get("default_route")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let routes = document
            .get_mut("routes")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or(HostProviderConfigError::Invalid)?;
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
            let id = format!("catalog-{}", uuid::Uuid::now_v7());
            route["id"] = id.clone().into();
            route["provider_id"] = id.into();
            route["credential_route"] = base.as_str().into();
            route["model"] = model.clone().into();
            route["enabled"] = true.into();
            routes.push(route);
        }
        let mut validated: RouteFile = serde_json::from_value(document.clone())
            .map_err(HostProviderConfigError::InvalidJson)?;
        validated
            .prepare()
            .map_err(|_| HostProviderConfigError::Invalid)?;
        let bytes =
            serde_json::to_vec_pretty(&document).map_err(HostProviderConfigError::InvalidJson)?;
        crate::host_config::write_route_config_atomically(
            &crate::host_provider_routes_path(data_dir),
            &bytes,
        )
        .map_err(HostProviderConfigError::Read)?;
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
        let Some((_file, document)) = read_host_provider_route_document(data_dir)? else {
            return Err(HostProviderConfigError::Invalid);
        };
        self.apply_provider_route_add(data_dir, draft, selected_model_id, document)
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
        let Some((_file, mut document)) = read_host_provider_route_document(data_dir)? else {
            return Err(HostProviderConfigError::Invalid);
        };
        let route = crate::host_config::default_oauth_route(provider)?;
        let routes = document["routes"]
            .as_array_mut()
            .ok_or(HostProviderConfigError::Invalid)?;
        if !routes.iter().any(|existing| existing["id"] == route["id"]) {
            routes.push(route);
        }
        let bytes =
            serde_json::to_vec_pretty(&document).map_err(HostProviderConfigError::InvalidJson)?;
        crate::host_config::write_route_config_atomically(
            &crate::host_provider_routes_path(data_dir),
            &bytes,
        )
        .map_err(HostProviderConfigError::Read)?;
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
        document: serde_json::Value,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let previously_saved = document
            .get("routes")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|routes| {
                routes.iter().any(|route| {
                    route.get("id").and_then(serde_json::Value::as_str) == Some(&draft.route_id)
                })
            });
        let prepared = prepare_route_add(document, draft, selected_model_id)?;
        let credentials = if previously_saved {
            None
        } else {
            persist_route_add_credential(
                data_dir,
                prepared.credential_ref.as_ref(),
                draft.api_key.as_ref(),
            )?
        };
        let path = crate::host_provider_routes_path(data_dir);
        if let Err(error) =
            crate::host_config::write_route_config_atomically(&path, &prepared.bytes)
        {
            if !previously_saved && !clear_route_add_credential(credentials) {
                tracing::warn!("provider credential could not be cleared after config save failed");
            }
            return Err(HostProviderConfigError::Read(error));
        }
        self.refresh_host_provider_routes_admitted(data_dir)?;
        let file =
            read_host_provider_route_file(data_dir)?.ok_or(HostProviderConfigError::Invalid)?;
        let snapshot = snapshot_from_file(file)?;
        Ok(snapshot)
    }
}

struct PreparedRouteAdd {
    credential_ref: Option<CredentialRef>,
    bytes: Vec<u8>,
}

fn prepare_route_add(
    mut document: serde_json::Value,
    draft: &ProviderRouteDraftHandle,
    selected_model_id: &str,
) -> Result<PreparedRouteAdd, HostProviderConfigError> {
    let route_id = &draft.route_id;
    let provider_id = &draft.route_id;
    let credential_ref = draft.api_key.as_ref().map(|_| draft.route_id.clone());
    let route_value = serde_json::json!({
        "id": route_id.clone(),
        "provider_id": provider_id.clone(),
        "credential_ref": credential_ref.clone(),
        "provider": setup_provider_name(draft.provider),
        "endpoint": draft.endpoint,
        "model": selected_model_id,
        "api_key_env": null,
        "auth": "api_key",
    });
    let Some(routes) = document
        .get_mut("routes")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return Err(HostProviderConfigError::Invalid);
    };
    if !routes
        .iter()
        .any(|route| route.get("id").and_then(serde_json::Value::as_str) == Some(route_id))
    {
        routes.push(route_value);
    }
    let mut validated: RouteFile =
        serde_json::from_value(document.clone()).map_err(HostProviderConfigError::InvalidJson)?;
    validated
        .prepare()
        .map_err(|_| HostProviderConfigError::Invalid)?;
    let bytes =
        serde_json::to_vec_pretty(&document).map_err(HostProviderConfigError::InvalidJson)?;
    if bytes.len() > crate::MAX_PROJECT_FILE_BYTES {
        return Err(HostProviderConfigError::Invalid);
    }
    Ok(PreparedRouteAdd {
        credential_ref: credential_ref.as_deref().map(CredentialRef::from),
        bytes,
    })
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
