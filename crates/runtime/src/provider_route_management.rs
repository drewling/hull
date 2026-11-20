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
    RouteEntry, RouteFile, RouteId,
    adapters::{CredentialSource, DraftCredentialSource, KeychainCredentialStore, Secret},
    resolve_model_discovery_probe, valid_endpoint,
};
use tokio_util::sync::CancellationToken;

use crate::{
    HostProviderConfigError, Runtime, RuntimeError,
    host_config::{read_host_provider_route_document, read_host_provider_route_file},
};

/// Opaque, revision-bound reference to a configured provider route.
///
/// The route identifier is private and deliberately omitted from diagnostics and UI data.
#[derive(Clone, Eq, PartialEq)]
pub struct ProviderRouteHandle {
    route_id: RouteId,
    source_revision: Option<SourceRevision>,
}

impl fmt::Debug for ProviderRouteHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderRouteHandle([REDACTED])")
    }
}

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
pub struct ProviderRouteDraftHandle {
    provider: ProviderRouteSetupKind,
    endpoint: String,
    api_key: Option<Arc<Secret>>,
    model_ids: HashSet<String>,
    source_revision: Option<SourceRevision>,
}

impl fmt::Debug for ProviderRouteDraftHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderRouteDraftHandle([REDACTED])")
    }
}

/// Explicit model-list preview from an unsaved provider draft.
#[derive(Debug)]
pub struct ProviderRouteModelPreview {
    pub source_revision: Option<SourceRevision>,
    pub model_ids: Vec<String>,
    pub completeness: ModelListCompleteness,
    pub handle: ProviderRouteDraftHandle,
}

/// Preview outcomes are safe to display and never include provider error details.
#[derive(Debug)]
pub enum ProviderRoutePreviewOutcome {
    Models(ProviderRouteModelPreview),
    Stale {
        current_revision: Option<SourceRevision>,
    },
    Failed,
}

/// Result of the explicit Add mutation. Unknown outcomes must not be automatically retried.
#[derive(Debug)]
pub enum ProviderRouteAddOutcome {
    Added {
        snapshot: ProviderRouteSnapshot,
    },
    Stale {
        current_revision: Option<SourceRevision>,
    },
    NotApplied,
    Partial {
        snapshot: ProviderRouteSnapshot,
    },
    Unknown {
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderRouteSummary {
    pub handle: ProviderRouteHandle,
    pub provider_name: &'static str,
    pub display_name: String,
    pub model_id: String,
    pub is_default: bool,
    pub credential_mode: ProviderRouteCredentialMode,
}

impl Runtime {
    /// Lists configured routes without returning raw route IDs, provider IDs, endpoints, or keys.
    /// The handles can be used only with the matching `revision`.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the operation or provider settings are invalid.
    pub fn provider_route_snapshot(
        &self,
        data_dir: &Path,
    ) -> Result<ProviderRouteSnapshot, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let Some((file, revision)) = read_host_provider_route_file(data_dir)? else {
            return Ok(ProviderRouteSnapshot {
                revision: None,
                routes: Vec::new(),
            });
        };
        snapshot_from_file(file, Some(revision))
    }

    /// Explicitly checks models for an unsaved provider draft without persisting its endpoint or key.
    /// The returned handle binds Add to this exact file revision and returned model list.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the request or route settings cannot be read.
    pub async fn preview_provider_route_models(
        &self,
        data_dir: &Path,
        expected_revision: Option<SourceRevision>,
        input: ProviderRouteSetupInput,
        cancellation: CancellationToken,
    ) -> Result<ProviderRoutePreviewOutcome, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        if cancellation.is_cancelled() {
            return Err(HostProviderConfigError::Runtime(RuntimeError::Provider(
                ProviderError::Cancelled,
            )));
        }
        let current_revision =
            read_host_provider_route_file(data_dir)?.map(|(_file, revision)| revision);
        if current_revision != expected_revision {
            return Ok(ProviderRoutePreviewOutcome::Stale { current_revision });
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
                        source_revision: current_revision.clone(),
                        completeness: models.completeness,
                        handle: ProviderRouteDraftHandle {
                            provider: setup_kind,
                            endpoint,
                            api_key,
                            model_ids: model_ids.iter().cloned().collect(),
                            source_revision: current_revision,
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

    /// Persists one explicitly selected model from a successful unsaved preview.
    ///
    /// The operation keeps the current default route, stores API keys only in Keychain, and
    /// classifies uncertain file or Keychain outcomes without retrying them.
    ///
    /// # Errors
    /// Returns an error when Runtime cannot admit the operation or the selected model is invalid.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Consuming the non-cloneable secret-bearing preview prevents reuse after an uncertain Add."
    )]
    pub fn add_provider_route(
        &self,
        data_dir: &Path,
        draft: ProviderRouteDraftHandle,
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
            return Ok(if draft.source_revision.is_some() {
                ProviderRouteAddOutcome::Stale {
                    current_revision: None,
                }
            } else {
                ProviderRouteAddOutcome::NotApplied
            });
        };
        if draft.source_revision.as_ref() != Some(&revision) {
            return Ok(ProviderRouteAddOutcome::Stale {
                current_revision: Some(revision),
            });
        }
        self.apply_provider_route_add(data_dir, &draft, selected_model_id, (document, revision))
    }

    fn apply_provider_route_add(
        &self,
        data_dir: &Path,
        draft: &ProviderRouteDraftHandle,
        selected_model_id: &str,
        document_and_revision: (serde_json::Value, SourceRevision),
    ) -> Result<ProviderRouteAddOutcome, HostProviderConfigError> {
        let (document, revision) = document_and_revision;
        let prepared = prepare_route_add(document, draft, selected_model_id)?;
        let credentials = match persist_route_add_credential(
            prepared.credential_ref.as_ref(),
            draft.api_key.as_ref(),
        ) {
            RouteAddCredentialOutcome::Stored(credentials) => credentials,
            RouteAddCredentialOutcome::NotStored => {
                return Ok(ProviderRouteAddOutcome::NotApplied);
            }
            RouteAddCredentialOutcome::Unknown => {
                return Ok(ProviderRouteAddOutcome::Unknown {
                    current_revision: Some(revision),
                });
            }
        };
        let write_outcome = write_and_verify_route_add(data_dir, &prepared, &revision);
        self.finish_provider_route_add(data_dir, credentials, revision, write_outcome)
    }

    fn finish_provider_route_add(
        &self,
        data_dir: &Path,
        credentials: Option<(KeychainCredentialStore, CredentialRef)>,
        source_revision: SourceRevision,
        write_outcome: RouteAddWriteOutcome,
    ) -> Result<ProviderRouteAddOutcome, HostProviderConfigError> {
        match write_outcome {
            RouteAddWriteOutcome::Saved { file, revision } => {
                let refreshed = self.refresh_host_provider_routes_admitted(data_dir).is_ok();
                let Ok(snapshot) = snapshot_from_file(file, Some(revision.clone())) else {
                    return Ok(ProviderRouteAddOutcome::Unknown {
                        current_revision: Some(revision),
                    });
                };
                Ok(if refreshed {
                    ProviderRouteAddOutcome::Added { snapshot }
                } else {
                    ProviderRouteAddOutcome::Partial { snapshot }
                })
            }
            RouteAddWriteOutcome::NotApplied => {
                if clear_route_add_credential(credentials) {
                    Ok(ProviderRouteAddOutcome::NotApplied)
                } else {
                    Ok(ProviderRouteAddOutcome::Unknown {
                        current_revision: Some(source_revision),
                    })
                }
            }
            RouteAddWriteOutcome::Stale { current_revision } => {
                if clear_route_add_credential(credentials) {
                    Ok(ProviderRouteAddOutcome::Stale { current_revision })
                } else {
                    Ok(ProviderRouteAddOutcome::Unknown { current_revision })
                }
            }
            RouteAddWriteOutcome::Unknown { current_revision } => {
                Ok(ProviderRouteAddOutcome::Unknown { current_revision })
            }
        }
    }
}

struct PreparedRouteAdd {
    route_id: String,
    provider_id: String,
    credential_ref: Option<CredentialRef>,
    bytes: Vec<u8>,
}

enum RouteAddCredentialOutcome {
    Stored(Option<(KeychainCredentialStore, CredentialRef)>),
    NotStored,
    Unknown,
}

enum RouteAddWriteOutcome {
    Saved {
        file: RouteFile,
        revision: SourceRevision,
    },
    NotApplied,
    Stale {
        current_revision: Option<SourceRevision>,
    },
    Unknown {
        current_revision: Option<SourceRevision>,
    },
}

fn prepare_route_add(
    mut document: serde_json::Value,
    draft: &ProviderRouteDraftHandle,
    selected_model_id: &str,
) -> Result<PreparedRouteAdd, HostProviderConfigError> {
    let route_id = uuid::Uuid::now_v7().to_string();
    let provider_id = uuid::Uuid::now_v7().to_string();
    let credential_ref = draft
        .api_key
        .as_ref()
        .map(|_| uuid::Uuid::now_v7().to_string());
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
    routes.push(route_value);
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
        route_id,
        provider_id,
        credential_ref: credential_ref.as_deref().map(CredentialRef::from),
        bytes,
    })
}

fn persist_route_add_credential(
    reference: Option<&CredentialRef>,
    secret: Option<&Arc<Secret>>,
) -> RouteAddCredentialOutcome {
    match (reference, secret) {
        (None, None) => RouteAddCredentialOutcome::Stored(None),
        (Some(reference), Some(secret)) => {
            // Save first so Keychain denial cannot leave a configured route without its key.
            let Ok(store) = KeychainCredentialStore::open() else {
                return RouteAddCredentialOutcome::NotStored;
            };
            if store.set(reference, secret).is_ok() {
                return RouteAddCredentialOutcome::Stored(Some((store, reference.clone())));
            }
            if store.clear(reference).is_ok() {
                RouteAddCredentialOutcome::NotStored
            } else {
                RouteAddCredentialOutcome::Unknown
            }
        }
        _ => RouteAddCredentialOutcome::NotStored,
    }
}

fn clear_route_add_credential(
    credentials: Option<(KeychainCredentialStore, CredentialRef)>,
) -> bool {
    credentials.is_none_or(|(store, reference)| store.clear(&reference).is_ok())
}

fn write_and_verify_route_add(
    data_dir: &Path,
    prepared: &PreparedRouteAdd,
    source_revision: &SourceRevision,
) -> RouteAddWriteOutcome {
    let (_current_file, _current_document, current_revision) =
        match read_host_provider_route_document(data_dir) {
            Ok(Some(current)) => current,
            Ok(None) => {
                return RouteAddWriteOutcome::Stale {
                    current_revision: None,
                };
            }
            Err(_) => {
                return RouteAddWriteOutcome::Unknown {
                    current_revision: None,
                };
            }
        };
    if &current_revision != source_revision {
        return RouteAddWriteOutcome::Stale {
            current_revision: Some(current_revision),
        };
    }
    let path = crate::host_provider_routes_path(data_dir);
    let write_succeeded =
        crate::host_config::write_route_config_atomically(&path, &prepared.bytes).is_ok();
    let observed = read_host_provider_route_document(data_dir);
    let Some((file, _document, current_revision)) = (match observed {
        Ok(Some((file, document, revision))) => Some((file, document, revision)),
        Ok(None) | Err(_) => None,
    }) else {
        return RouteAddWriteOutcome::Unknown {
            current_revision: None,
        };
    };
    let route_was_saved = file
        .routes
        .iter()
        .any(|route| route.id == prepared.route_id && route.provider_id == prepared.provider_id);
    if route_was_saved {
        return RouteAddWriteOutcome::Saved {
            file,
            revision: current_revision,
        };
    }
    if !write_succeeded && current_revision == source_revision.clone() {
        RouteAddWriteOutcome::NotApplied
    } else {
        RouteAddWriteOutcome::Unknown {
            current_revision: Some(current_revision),
        }
    }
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
                handle: ProviderRouteHandle {
                    route_id: RouteId::from(entry.id.as_str()),
                    source_revision: revision.clone(),
                },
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
        assert_eq!(route.handle.source_revision, snapshot.revision);
        let diagnostic = format!("{snapshot:?}");
        assert!(!diagnostic.contains("private-route-ref"));
        assert!(!diagnostic.contains("private-provider-ref"));
        assert!(!diagnostic.contains("https://example.invalid/private"));
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn preview_provider_route_models_keeps_unsaved_endpoint_and_reports_incomplete() {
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
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        let endpoint = format!("http://127.0.0.1:{port}/v1");

        let outcome = runtime
            .preview_provider_route_models(
                data_dir,
                snapshot.revision.clone(),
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
        assert_eq!(preview.source_revision, snapshot.revision);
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

        let draft = preview_keyless_compatible_route(&runtime, data_dir, snapshot.revision).await;
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();
        let outcome = runtime
            .add_provider_route(data_dir, draft, &selected_model)
            .unwrap();

        assert!(matches!(outcome, ProviderRouteAddOutcome::NotApplied));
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
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        let draft =
            preview_keyless_compatible_route(&runtime, data_dir, snapshot.revision.clone()).await;
        std::fs::remove_file(&path).unwrap();
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();

        let outcome = runtime
            .add_provider_route(data_dir, draft, &selected_model)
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
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        let draft = preview_keyless_compatible_route(&runtime, data_dir, snapshot.revision).await;
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let before = std::fs::read(&path).unwrap();
        let selected_model = draft.model_ids.iter().next().expect("one model").clone();

        let outcome = runtime
            .add_provider_route(data_dir, draft, &selected_model)
            .unwrap();

        assert!(matches!(
            outcome,
            ProviderRouteAddOutcome::Stale {
                current_revision: Some(_)
            }
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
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
        let before = runtime.provider_route_snapshot(data_dir).unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiCompatible,
            endpoint: "https://compatible.example/v1".to_owned(),
            api_key: None,
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: before.revision.clone(),
        };

        let outcome = runtime
            .add_provider_route(data_dir, draft, "selected-model")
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
        assert_eq!(added.handle.source_revision, snapshot.revision);

        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["default_route"], "openai_siwc");
        assert_eq!(saved["future_root"]["kept"], true);
        assert_eq!(saved["routes"].as_array().unwrap().len(), 3);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn add_provider_route_refuses_a_stale_preview_without_writing() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let runtime = new_runtime(data_dir);
        let before = runtime.provider_route_snapshot(data_dir).unwrap();
        let mut document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        document["default_route"] = "anthropic_subscription_oauth".into();
        std::fs::write(&path, serde_json::to_vec_pretty(&document).unwrap()).unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiCompatible,
            endpoint: "https://compatible.example/v1".to_owned(),
            api_key: None,
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: before.revision,
        };

        let outcome = runtime
            .add_provider_route(data_dir, draft, "selected-model")
            .unwrap();
        assert!(matches!(outcome, ProviderRouteAddOutcome::Stale { .. }));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["routes"].as_array().unwrap().len(), 2);
        assert_eq!(saved["default_route"], "anthropic_subscription_oauth");
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn route_add_clears_api_key_after_a_real_definitive_file_write_failure() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let (_file, document, source_revision) = read_host_provider_route_document(data_dir)
            .unwrap()
            .unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: Some(source_revision.clone()),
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
        let outcome = write_and_verify_route_add(data_dir, &prepared, &source_revision);
        std::fs::set_permissions(data_dir, data_dir_permissions).unwrap();

        assert!(matches!(outcome, RouteAddWriteOutcome::NotApplied));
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
        let snapshot = runtime.provider_route_snapshot(data_dir).unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: snapshot.revision,
        };
        let outcome = runtime.add_provider_route(data_dir, draft, "selected-model");

        assert!(matches!(outcome, Err(HostProviderConfigError::Invalid)));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn route_add_refuses_a_concurrent_external_edit_before_writing() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let (_file, document, source_revision) = read_host_provider_route_document(data_dir)
            .unwrap()
            .unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: Some(source_revision.clone()),
        };
        let prepared = prepare_route_add(document, &draft, "selected-model").unwrap();
        let reference = prepared.credential_ref.as_ref().unwrap();
        let (store, observer) =
            hull_providers::testing::memory_provider_credential_store_pair().unwrap();
        store
            .set(reference, draft.api_key.as_ref().unwrap())
            .unwrap();

        let mut concurrent_edit: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        concurrent_edit["concurrent_edit"] = true.into();
        let concurrent_bytes = serde_json::to_vec_pretty(&concurrent_edit).unwrap();
        std::fs::write(&path, &concurrent_bytes).unwrap();
        let outcome = write_and_verify_route_add(data_dir, &prepared, &source_revision);

        assert!(matches!(outcome, RouteAddWriteOutcome::Stale { .. }));
        assert_eq!(std::fs::read(&path).unwrap(), concurrent_bytes);
        assert!(clear_route_add_credential(Some((store, reference.clone()))));
        assert!(!observer.contains(reference).unwrap());
    }

    #[tokio::test]
    async fn route_add_cleans_key_when_file_is_missing_at_prewrite_check() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let (_file, document, source_revision) = read_host_provider_route_document(data_dir)
            .unwrap()
            .unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: Some(source_revision.clone()),
        };
        let prepared = prepare_route_add(document, &draft, "selected-model").unwrap();
        let reference = prepared.credential_ref.as_ref().unwrap();
        let (store, observer) =
            hull_providers::testing::memory_provider_credential_store_pair().unwrap();
        store
            .set(reference, draft.api_key.as_ref().unwrap())
            .unwrap();
        assert!(observer.contains(reference).unwrap());

        std::fs::remove_file(&path).unwrap();
        let write_outcome = write_and_verify_route_add(data_dir, &prepared, &source_revision);
        assert!(matches!(
            &write_outcome,
            RouteAddWriteOutcome::Stale {
                current_revision: None
            }
        ));
        let runtime = new_runtime(data_dir);
        let outcome = runtime
            .finish_provider_route_add(
                data_dir,
                Some((store, reference.clone())),
                source_revision,
                write_outcome,
            )
            .unwrap();

        assert!(matches!(
            outcome,
            ProviderRouteAddOutcome::Stale {
                current_revision: None
            }
        ));
        assert!(!observer.contains(reference).unwrap());
        assert!(!path.exists());
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn route_add_keeps_key_when_prewrite_route_read_fails() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let path = crate::host_provider_routes_path(data_dir);
        let (_file, document, source_revision) = read_host_provider_route_document(data_dir)
            .unwrap()
            .unwrap();
        let draft = ProviderRouteDraftHandle {
            provider: ProviderRouteSetupKind::OpenAiApiKey,
            endpoint: DEFAULT_OPENAI_API_ENDPOINT.to_owned(),
            api_key: Some(Arc::new(Secret::new("synthetic-api-key"))),
            model_ids: HashSet::from(["selected-model".to_owned()]),
            source_revision: Some(source_revision.clone()),
        };
        let prepared = prepare_route_add(document, &draft, "selected-model").unwrap();
        let reference = prepared.credential_ref.as_ref().unwrap();
        let (store, observer) =
            hull_providers::testing::memory_provider_credential_store_pair().unwrap();
        store
            .set(reference, draft.api_key.as_ref().unwrap())
            .unwrap();
        std::fs::write(&path, b"{").unwrap();
        let write_outcome = write_and_verify_route_add(data_dir, &prepared, &source_revision);
        assert!(matches!(
            &write_outcome,
            RouteAddWriteOutcome::Unknown {
                current_revision: None
            }
        ));
        let runtime = new_runtime(data_dir);
        let outcome = runtime
            .finish_provider_route_add(
                data_dir,
                Some((store, reference.clone())),
                source_revision,
                write_outcome,
            )
            .unwrap();

        assert!(matches!(
            outcome,
            ProviderRouteAddOutcome::Unknown {
                current_revision: None
            }
        ));
        assert!(observer.contains(reference).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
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

    async fn preview_keyless_compatible_route(
        runtime: &Runtime,
        data_dir: &Path,
        expected_revision: Option<SourceRevision>,
    ) -> ProviderRouteDraftHandle {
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
                data_dir,
                expected_revision.clone(),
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
        assert_eq!(preview.source_revision, expected_revision);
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
