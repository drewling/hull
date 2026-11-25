use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    path::Path,
    sync::Arc,
};

use hull_core::SourceRevision;
use hull_providers::{
    CredentialRef, DEFAULT_ANTHROPIC_API_ENDPOINT, DEFAULT_OPENAI_API_ENDPOINT,
    DEFAULT_OPENROUTER_API_ENDPOINT, ModelListCompleteness, ProviderError, ProviderKind, RouteAuth,
    RouteEntry, RouteFile,
    adapters::{CredentialSource, DraftCredentialSource, KeychainCredentialStore, Secret},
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
    Failed,
}

/// Result of explicitly adding a route.
#[derive(Debug)]
pub enum ProviderRouteAddOutcome {
    Added {
        snapshot: ProviderRouteSnapshot,
    },
    Stale {
        current_revision: Option<SourceRevision>,
    },
}

/// Safe host provider route listing and its exact source revision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderRouteSnapshot {
    pub revision: Option<SourceRevision>,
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
        let Some((_, mut document, _)) = read_host_provider_route_document(data_dir)? else {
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
        self.refresh_host_provider_routes_admitted(data_dir)?;
        Ok(())
    }

    /// Lists configured routes without returning raw route IDs, provider IDs, endpoints, or keys.
    ///
    /// # Errors
    /// Returns an error when provider settings cannot be read or are invalid.
    pub fn provider_route_snapshot(
        &self,
        data_dir: &Path,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let Some((file, revision)) = read_host_provider_route_file(data_dir)? else {
            return Ok(ProviderRouteSnapshot {
                revision: None,
                routes: Vec::new(),
            });
        };
        snapshot_from_file(file, Some(revision))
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
                let model_ids = models.model_ids;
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
            Err(_) => Ok(ProviderRoutePreviewOutcome::Failed),
        }
    }

    /// Saves one explicitly selected model from a successful unsaved preview.
    ///
    /// The operation keeps the current default route and stores API keys only in Keychain.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the operation or the selected model is invalid.
    pub fn add_provider_route(
        &self,
        data_dir: &Path,
        draft: &ProviderRouteDraftHandle,
        selected_model_id: &str,
    ) -> Result<ProviderRouteAddOutcome, HostProviderConfigError> {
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
        let Some((_file, document, revision)) = read_host_provider_route_document(data_dir)? else {
            return Ok(ProviderRouteAddOutcome::Stale {
                current_revision: None,
            });
        };
        self.apply_provider_route_add(data_dir, draft, selected_model_id, (document, revision))
    }

    fn apply_provider_route_add(
        &self,
        data_dir: &Path,
        draft: &ProviderRouteDraftHandle,
        selected_model_id: &str,
        document_and_revision: (serde_json::Value, SourceRevision),
    ) -> Result<ProviderRouteAddOutcome, HostProviderConfigError> {
        let (document, revision) = document_and_revision;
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
            persist_route_add_credential(prepared.credential_ref.as_ref(), draft.api_key.as_ref())?
        };
        let Some((_file, _document, current_revision)) =
            read_host_provider_route_document(data_dir)?
        else {
            if !previously_saved {
                clear_route_add_credential(credentials);
            }
            return Ok(ProviderRouteAddOutcome::Stale {
                current_revision: None,
            });
        };
        if revision != current_revision {
            if !previously_saved {
                clear_route_add_credential(credentials);
            }
            return Ok(ProviderRouteAddOutcome::Stale {
                current_revision: Some(current_revision),
            });
        }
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
        let (file, revision) =
            read_host_provider_route_file(data_dir)?.ok_or(HostProviderConfigError::Invalid)?;
        let snapshot = snapshot_from_file(file, Some(revision))?;
        Ok(ProviderRouteAddOutcome::Added { snapshot })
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
    reference: Option<&CredentialRef>,
    secret: Option<&Arc<Secret>>,
) -> Result<Option<(KeychainCredentialStore, CredentialRef)>, HostProviderConfigError> {
    match (reference, secret) {
        (None, None) => Ok(None),
        (Some(reference), Some(secret)) => {
            let store = KeychainCredentialStore::open().map_err(|_| {
                HostProviderConfigError::Read(std::io::Error::other(
                    "could not save provider credential",
                ))
            })?;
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

fn clear_route_add_credential(
    credentials: Option<(KeychainCredentialStore, CredentialRef)>,
) -> bool {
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

fn snapshot_from_file(
    file: RouteFile,
    revision: Option<SourceRevision>,
) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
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
    Ok(ProviderRouteSnapshot { revision, routes })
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
mod tests {
    use super::*;
    use crate::{ShutdownMode, Store};

    #[tokio::test]
    async fn provider_route_snapshot_keeps_ids_and_endpoints_opaque() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        let runtime = Runtime::new_with_tools(
            Store::open(data_dir.join("store.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let model = hull_providers::DEFAULT_OPENAI_MODEL;
        let config = serde_json::json!({
            "future_root": {"kept": true},
            "default_route": "private-route-ref",
            "routes": [{
                "id": "private-route-ref",
                "provider_id": "private-provider-ref",
                "provider": "openai",
                "endpoint": "https://example.invalid/private",
                "model": model,
                "future_route": {"kept": true}
            }]
        });
        std::fs::write(
            crate::host_provider_routes_path(data_dir),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();

        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();

        assert_eq!(snapshot.routes.len(), 1);
        assert!(snapshot.revision.is_some());
        let route = snapshot.routes.first().expect("one configured route");
        assert_eq!(route.provider_name, "OpenAI");
        assert_eq!(route.display_name, "OpenAI 1");
        assert_eq!(route.model_id, model);
        assert!(route.is_default);
        assert_eq!(route.credential_mode, ProviderRouteCredentialMode::ApiKey);
        let diagnostic = format!("{snapshot:?}");
        assert!(!diagnostic.contains("private-route-ref"));
        assert!(!diagnostic.contains("private-provider-ref"));
        assert!(!diagnostic.contains("https://example.invalid/private"));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn model_preview_works_without_a_provider_config_file() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let response_body = r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#;
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let runtime = new_runtime(data_dir);
        std::fs::remove_file(crate::host_provider_routes_path(data_dir)).unwrap();
        let endpoint = format!("http://127.0.0.1:{port}/v1");

        let outcome = runtime
            .preview_provider_route_models(
                ProviderRouteSetupInput {
                    provider: ProviderRouteSetupKind::OpenAiCompatible,
                    server_url: Some(endpoint.clone()),
                    api_key: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let ProviderRoutePreviewOutcome::Models(preview) = outcome else {
            panic!("synthetic model endpoint should return a model list");
        };
        assert_eq!(preview.model_ids, ["model-a", "model-b"]);
        assert_eq!(preview.completeness, ModelListCompleteness::Incomplete);
        let diagnostic = format!("{preview:?}");
        assert!(!diagnostic.contains(&endpoint));
        server.await.unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn add_provider_route_does_not_create_a_missing_route_file() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        let path = crate::host_provider_routes_path(data_dir);
        let runtime = new_runtime(data_dir);
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        assert!(snapshot.routes.is_empty());
        assert!(snapshot.revision.is_none());
        assert!(!path.exists());

        let draft = preview_keyless_compatible_route(&runtime).await;
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();
        let outcome = runtime
            .add_provider_route(data_dir, &draft, &selected_model)
            .unwrap();

        assert!(matches!(
            outcome,
            ProviderRouteAddOutcome::Stale {
                current_revision: None
            }
        ));
        assert!(!path.exists());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn add_provider_route_reports_stale_when_previewed_file_disappears() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let runtime = new_runtime(data_dir);
        let draft = preview_keyless_compatible_route(&runtime).await;
        std::fs::remove_file(&path).unwrap();
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();

        let outcome = runtime
            .add_provider_route(data_dir, &draft, &selected_model)
            .unwrap();

        assert!(matches!(
            outcome,
            ProviderRouteAddOutcome::Stale {
                current_revision: None
            }
        ));
        assert!(!path.exists());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn add_provider_route_preserves_a_file_created_after_missing_preview() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        let path = crate::host_provider_routes_path(data_dir);
        let runtime = new_runtime(data_dir);
        let draft = preview_keyless_compatible_route(&runtime).await;
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let before = std::fs::read(&path).unwrap();
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();

        let outcome = runtime
            .add_provider_route(data_dir, &draft, &selected_model)
            .unwrap();

        assert!(matches!(outcome, ProviderRouteAddOutcome::Added { .. }));
        assert_ne!(std::fs::read(&path).unwrap(), before);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn add_provider_route_preserves_default_and_unknown_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        document["future_root"] = serde_json::json!({"kept": true});
        std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
        let runtime = new_runtime(data_dir);
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiCompatible,
            endpoint: "https://compatible.example/v1".to_owned(),
            api_key: None,
            model_ids: HashSet::from(["selected-model".to_owned()]),
            route_id: uuid::Uuid::now_v7().to_string(),
        };

        let outcome = runtime
            .add_provider_route(data_dir, &draft, "selected-model")
            .unwrap();
        let ProviderRouteAddOutcome::Added { snapshot } = outcome else {
            panic!("valid draft should add the selected route");
        };
        assert_eq!(snapshot.routes.len(), 3);
        assert_eq!(
            snapshot
                .routes
                .iter()
                .filter(|route| route.is_default)
                .count(),
            1
        );
        let added = snapshot
            .routes
            .iter()
            .find(|route| route.provider_name == "OpenAI-compatible")
            .expect("the new compatible route is listed");
        assert_eq!(added.display_name, "OpenAI-compatible 1");
        assert_eq!(added.model_id, "selected-model");
        assert_eq!(added.credential_mode, ProviderRouteCredentialMode::Keyless);

        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["default_route"], "openai_siwc");
        assert_eq!(saved["future_root"]["kept"], true);
        assert_eq!(saved["routes"].as_array().unwrap().len(), 3);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn retry_provider_save_preserves_concurrent_changes_without_duplicate_routes() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let runtime = new_runtime(data_dir);
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        document["default_route"] = "anthropic_subscription_oauth".into();
        std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiCompatible,
            endpoint: "https://compatible.example/v1".to_owned(),
            api_key: None,
            model_ids: HashSet::from(["selected-model".to_owned()]),
            route_id: uuid::Uuid::now_v7().to_string(),
        };

        let outcome = runtime
            .add_provider_route(data_dir, &draft, "selected-model")
            .unwrap();
        assert!(matches!(outcome, ProviderRouteAddOutcome::Added { .. }));
        let mut edited: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        edited["external_change"] = true.into();
        let route = edited["routes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|route| route["id"] == draft.route_id)
            .unwrap();
        route["model"] = "externally-edited-model".into();
        std::fs::write(&path, serde_json::to_vec_pretty(&edited).unwrap()).unwrap();
        let retry = runtime
            .add_provider_route(data_dir, &draft, "selected-model")
            .unwrap();
        assert!(matches!(retry, ProviderRouteAddOutcome::Added { .. }));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["routes"].as_array().unwrap().len(), 3);
        assert_eq!(saved["default_route"], "anthropic_subscription_oauth");
        assert_eq!(saved["external_change"], true);
        let route = saved["routes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|route| route["id"] == draft.route_id)
            .unwrap();
        assert_eq!(route["model"], "externally-edited-model");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn route_add_clears_api_key_after_a_real_definitive_file_write_failure() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let (_file, document, _source_revision) = read_host_provider_route_document(data_dir)
            .unwrap()
            .unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            route_id: uuid::Uuid::now_v7().to_string(),
        };
        let prepared = prepare_route_add(document, &draft, "selected-model").unwrap();
        let reference = prepared.credential_ref.as_ref().unwrap();
        let (store, observer) =
            hull_providers::testing::memory_provider_credential_store_pair().unwrap();
        store
            .set(reference, draft.api_key.as_ref().unwrap())
            .unwrap();
        let credentials = Some((store, reference.clone()));
        assert!(observer.contains(reference).unwrap());

        let data_dir_permissions = std::fs::metadata(data_dir).unwrap().permissions();
        let mut denied = data_dir_permissions.clone();
        denied.set_mode(0o500);
        std::fs::set_permissions(data_dir, denied).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let outcome = crate::host_config::write_route_config_atomically(&path, &prepared.bytes);
        std::fs::set_permissions(data_dir, data_dir_permissions).unwrap();

        assert!(outcome.is_err());
        assert!(clear_route_add_credential(credentials));
        assert!(!observer.contains(reference).unwrap());
    }

    #[tokio::test]
    async fn route_add_rejects_serialized_config_over_reader_limit_before_persisting_key() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let base_size = serde_json::to_vec_pretty(&document).unwrap().len();
        let filler_length = crate::MAX_PROJECT_FILE_BYTES - base_size - 96;
        document["future_root"] = "x".repeat(filler_length).into();
        let before = serde_json::to_vec_pretty(&document).unwrap();
        assert!(before.len() <= crate::MAX_PROJECT_FILE_BYTES);
        assert!(before.len() + 200 > crate::MAX_PROJECT_FILE_BYTES);
        std::fs::write(&path, &before).unwrap();

        let runtime = new_runtime(data_dir);
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            route_id: uuid::Uuid::now_v7().to_string(),
        };
        let outcome = runtime.add_provider_route(data_dir, &draft, "selected-model");

        assert!(matches!(outcome, Err(HostProviderConfigError::Invalid)));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn setup_input_debug_redacts_server_url_and_api_key() {
        let input = ProviderRouteSetupInput {
            provider: ProviderRouteSetupKind::OpenAiCompatible,
            server_url: Some("https://user:private@example.invalid/v1?token=private".to_owned()),
            api_key: Some("synthetic-private-key".to_owned()),
        };
        let diagnostic = format!("{input:?}");
        assert!(!diagnostic.contains("example.invalid"));
        assert!(!diagnostic.contains("synthetic-private-key"));
        assert!(diagnostic.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn saving_provider_models_keeps_disabled_routes_for_saved_seats() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        std::fs::write(crate::host_provider_routes_path(data_dir), r#"{"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","model":"model-a"},{"id":"old","provider_id":"old","provider":"chat_completions","preset":"lmstudio","credential_route":"base","model":"model-b"}]}"#).unwrap();
        let runtime = new_runtime(data_dir);
        let base = hull_providers::RouteId::from("base");
        runtime
            .save_provider_models(data_dir, &base, &["model-a".into(), "model-c".into()])
            .unwrap();
        let settings = runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap();
        assert!(
            settings
                .route_summaries
                .iter()
                .any(|route| route.id.as_str() == "old" && !route.enabled)
        );
        let saved =
            hull_core::SeatModelTarget::Explicit(hull_core::SeatModelRoute::new("old").unwrap());
        assert!(matches!(
            crate::seat_model::resolve_target_status(
                &runtime.route_registry_snapshot().unwrap(),
                &saved
            ),
            crate::SeatModelRouteStatus::Unavailable {
                reason: crate::SeatModelUnavailableReason::RouteDisabled
            }
        ));
        assert!(
            settings
                .route_summaries
                .iter()
                .any(|route| route.model == "model-c" && route.enabled)
        );
        assert_eq!(settings.default_route.as_ref(), Some(&base));
        assert!(
            runtime
                .save_provider_models(data_dir, &base, &["model-c".into()])
                .is_err()
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn changing_default_model_preserves_routes_and_refreshes_selection() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let runtime = new_runtime(data_dir);
        let route = hull_providers::RouteId::from("anthropic_subscription_oauth");

        runtime
            .set_default_provider_route(data_dir, &route)
            .unwrap();
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        assert!(
            snapshot
                .routes
                .iter()
                .any(|item| item.is_default && item.provider_name == "Anthropic")
        );
        assert_eq!(
            runtime
                .active_host_provider_route_settings()
                .unwrap()
                .unwrap()
                .default_route,
            Some(route)
        );
        assert!(
            runtime
                .set_default_provider_route(data_dir, &hull_providers::RouteId::from("missing"))
                .is_err()
        );
        assert!(
            runtime
                .provider_route_snapshot(data_dir)
                .unwrap()
                .routes
                .iter()
                .any(|item| item.is_default && item.provider_name == "Anthropic")
        );
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    async fn preview_keyless_compatible_route(runtime: &Runtime) -> ProviderRouteDraftHandle {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let response_body = r#"{"data":[{"id":"test-model"}]}"#;
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let endpoint = format!("http://127.0.0.1:{port}/v1");
        let outcome = runtime
            .preview_provider_route_models(
                ProviderRouteSetupInput {
                    provider: ProviderRouteSetupKind::OpenAiCompatible,
                    server_url: Some(endpoint),
                    api_key: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        server.await.unwrap();
        let ProviderRoutePreviewOutcome::Models(preview) = outcome else {
            panic!("synthetic model endpoint should return a model list");
        };
        assert_eq!(preview.model_ids, ["test-model"]);
        preview.handle
    }

    fn new_runtime(data_dir: &Path) -> Runtime {
        Runtime::new_with_tools(
            Store::open(data_dir.join("store.sqlite")).unwrap(),
            data_dir.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap()
    }
}
