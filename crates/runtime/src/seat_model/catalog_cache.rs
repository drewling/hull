use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;

use super::{CatalogKey, RouteModelDiscovery, RouteModels, catalog_key};
use crate::{Runtime, RuntimeError};
use hull_providers::{
    ProviderError, ProviderKind, ProviderModelList as ModelList, RouteAuth, RouteId,
};

const MAX_CACHE_BYTES: u64 = 4 * 1024 * 1024;
const LOG_HOSTS: &[&str] = &[
    "chatgpt.com",
    "api.openai.com",
    "api.anthropic.com",
    "openrouter.ai",
];
const OAUTH_CODES: &[&str] = &[
    "invalid_grant",
    "invalid_client",
    "invalid_request",
    "unauthorized_client",
    "access_denied",
];

pub(super) async fn log_fetch(
    root: &Path,
    key: &CatalogKey,
    result: &Result<ModelList, ProviderError>,
) {
    let (CatalogKey::Host(identity), Some(parent)) = (key, root.parent()) else {
        return;
    };
    let provider = provider_name(identity.provider);
    let auth = auth_name(identity.auth);
    let (host, status, count, code) = match result {
        Ok(list) => (
            list.source_host
                .as_deref()
                .filter(|host| LOG_HOSTS.contains(host))
                .unwrap_or(list.source_host.as_ref().map_or("unknown", |_| "custom")),
            list.http_status
                .map_or_else(|| "unknown".to_owned(), |status| status.to_string()),
            list.models.len(),
            "none",
        ),
        Err(ProviderError::HttpResponse {
            status, message, ..
        }) => (
            "unknown",
            status.to_string(),
            0,
            message
                .as_deref()
                .filter(|code| OAUTH_CODES.contains(code))
                .unwrap_or("none"),
        ),
        Err(error) => (
            "unknown",
            "unknown".to_owned(),
            0,
            match error {
                ProviderError::MissingOAuthProfile => "no_saved_sign_in",
                ProviderError::CredentialStateUnavailable => "credential_state_unavailable",
                ProviderError::CodexAccountUnavailable => "codex_account_id_unavailable",
                ProviderError::Protocol => "response_protocol",
                ProviderError::Cancelled => "cancelled",
                ProviderError::Caused {
                    kind: hull_providers::FailureKind::Authentication,
                    ..
                } => "credential_or_refresh",
                ProviderError::Caused {
                    kind: hull_providers::FailureKind::Transient,
                    ..
                }
                | ProviderError::Transient
                | ProviderError::TimedOut { .. } => "transport",
                _ => "local_error",
            },
        ),
    };
    let path = parent.join("model-lists.log");
    let line = format!(
        "provider={provider} auth={auth} host={host} status={status} count={count} error={code}\n"
    );
    let result = async {
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await?;
        file.write_all(line.as_bytes()).await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%error, "model list diagnostic write failed");
    }
}

fn provider_name(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Openai => "openai",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Openrouter => "openrouter",
        ProviderKind::ChatCompletions => "chat_completions",
    }
}

fn auth_name(auth: RouteAuth) -> &'static str {
    match auth {
        RouteAuth::ApiKey => "api_key",
        RouteAuth::OpenaiSiwc => "openai_siwc",
        RouteAuth::AnthropicSubscriptionOauth => "anthropic_subscription_oauth",
    }
}

#[derive(Deserialize, Serialize)]
struct CachedModels {
    models: Vec<hull_providers::ProviderModel>,
    complete: bool,
}

fn cache_path(data_dir: &Path, key: &CatalogKey) -> Option<PathBuf> {
    let CatalogKey::Host(identity) = key else {
        return None;
    };
    let provider = provider_name(identity.provider);
    let auth = auth_name(identity.auth);
    let mut hash = Sha256::new();
    for part in [
        provider,
        auth,
        identity.endpoint.as_str(),
        identity.api_key_env.as_deref().unwrap_or(""),
        identity
            .credential
            .as_ref()
            .map_or("", |credential| credential.as_str()),
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    let digest = hull_core::ContentHash::from_sha256_digest(hash.finalize().into());
    Some(
        data_dir
            .join("model-catalogs")
            .join(format!("{digest}.json")),
    )
}

impl Runtime {
    /// Reads a previously successful live catalog for this exact host route identity.
    /// The returned IDs are last recorded, not a current provider entitlement.
    ///
    /// # Errors
    /// Returns an error if the route registry or cache worker cannot be read.
    pub async fn cached_route_models(
        &self,
        route_id: RouteId,
    ) -> Result<Option<RouteModels>, RuntimeError> {
        let Some(data_dir) = self.inner.data_dir.as_deref() else {
            return Ok(None);
        };
        let Some(key) = catalog_key(&self.route_registry_snapshot()?, &route_id) else {
            return Ok(None);
        };
        let Some(path) = cache_path(data_dir, &key) else {
            return Ok(None);
        };
        let cached = tokio::task::spawn_blocking(move || read_complete_catalog(&path))
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if catalog_key(&self.route_registry_snapshot()?, &route_id).as_ref() != Some(&key) {
            return Ok(None);
        }
        Ok(cached.map(|models| RouteModels {
            outcome: RouteModelDiscovery::Complete { models },
            cached: true,
            authentication_required: false,
            refused: false,
        }))
    }

    /// The model's entry in the route's saved list, if there is one.
    pub(crate) async fn listed_model(
        &self,
        route: &RouteId,
        model: &str,
    ) -> Option<hull_providers::ProviderModel> {
        match self.cached_route_models(route.clone()).await {
            Ok(Some(RouteModels {
                outcome: RouteModelDiscovery::Complete { models },
                ..
            })) => models.into_iter().find(|listed| listed.id == model),
            _ => None,
        }
    }

    /// Deletes the saved model list for one route, e.g. after signing in as a different account.
    ///
    /// # Errors
    /// Returns an error if the registry or cache worker cannot be read, or the file cannot be removed.
    pub(crate) async fn clear_cached_route_models(
        &self,
        route_id: &RouteId,
    ) -> Result<(), crate::ProviderConnectionError> {
        let Some(data_dir) = self.inner.data_dir.as_deref() else {
            return Ok(());
        };
        let registry = self
            .route_registry_snapshot()
            .map_err(|_| crate::ProviderConnectionError::SafeUpdateUnavailable)?;
        let Some(path) =
            catalog_key(&registry, route_id).and_then(|key| cache_path(data_dir, &key))
        else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(crate::ProviderConnectionError::CatalogCache)
            }
            _ => Ok(()),
        })
        .await
        .map_err(|_| crate::ProviderConnectionError::RuntimeUnavailable)?
    }

    /// Persists only complete live results for the route's current configuration.
    ///
    /// # Errors
    /// Returns an error if the registry or cache write fails.
    pub(crate) async fn store_route_models(
        &self,
        route_id: &RouteId,
        discovered: &RouteModels,
    ) -> Result<(), RuntimeError> {
        let Some(data_dir) = self.inner.data_dir.as_deref() else {
            return Ok(());
        };
        let Some(key) = catalog_key(&self.route_registry_snapshot()?, route_id) else {
            return Ok(());
        };
        let Some(path) = cache_path(data_dir, &key) else {
            return Ok(());
        };
        let RouteModelDiscovery::Complete { models } = &discovered.outcome else {
            return Ok(());
        };
        let bytes = serde_json::to_vec(&CachedModels {
            models: models.clone(),
            complete: true,
        })
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Ok(());
        }
        let runtime = self.clone();
        let data_dir = data_dir.to_owned();
        tokio::task::spawn_blocking(move || {
            crate::host_config::write_atomically(&path, &bytes)
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            runtime
                .refresh_host_provider_routes(&data_dir)
                .map(|_| ())
                .map_err(|_| RuntimeError::StoreWorkerFailed)
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)??;

        // Keep the measured count, but use the same refreshed capacity as the next request.
        let registry = self.route_registry_snapshot()?;
        let mut changed = false;
        let mut readings = self
            .inner
            .context_usage
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        for (_, usage) in readings.values_mut() {
            if let crate::ContextUsageState::Reported(reading) = usage
                && catalog_key(&registry, &reading.route).as_ref() == Some(&key)
            {
                let listed = models.iter().find(|model| model.id == reading.model);
                let limits =
                    crate::context_compaction::resolve_model_limits(&reading.model, listed);
                let request_output = registry
                    .routes
                    .get(&reading.route)
                    .and_then(|route| registry.providers.get(&route.provider))
                    .and_then(|provider| {
                        provider.adapter.request_output_limit(
                            crate::generation_setup::request_settings(
                                &registry,
                                &reading.route,
                                &crate::ProviderRequestDefaults::default(),
                            )
                            .max_output_tokens,
                            limits.and_then(|limits| limits.max_output),
                        )
                    });
                let window = limits.map(|limits| limits.context_window);
                if reading.context_window_tokens != window
                    || reading.request_output != request_output
                {
                    let reading = std::sync::Arc::make_mut(reading);
                    reading.context_window_tokens = window;
                    reading.request_output = request_output;
                    changed = true;
                }
            }
        }
        drop(readings);
        if changed {
            drop(self.inner.changes.send(crate::RuntimeChange::Data {
                project: None,
                decision: None,
            }));
        }
        Ok(())
    }
}

pub(crate) fn complete_cached_models(
    data_dir: &Path,
    identity: &crate::host_config::CatalogIdentity,
) -> Option<Vec<hull_providers::ProviderModel>> {
    let path = cache_path(data_dir, &CatalogKey::Host(identity.clone()))?;
    read_complete_catalog(&path)
}

fn read_complete_catalog(path: &Path) -> Option<Vec<hull_providers::ProviderModel>> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_CACHE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_CACHE_BYTES {
        return None;
    }
    let mut cached = serde_json::from_slice::<CachedModels>(&bytes).ok()?;
    for model in &mut cached.models {
        model.supported_efforts =
            hull_providers::adapters::ordered_efforts(std::mem::take(&mut model.supported_efforts));
    }
    cached.complete.then_some(cached.models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_config::CatalogIdentity;

    #[test]
    fn provider_routes_have_separate_persistent_catalogs() {
        let root = Path::new("/scratch");
        let key = |provider, api_key_env, credential| {
            CatalogKey::Host(CatalogIdentity {
                provider,
                auth: RouteAuth::ApiKey,
                endpoint: "http://127.0.0.1/v1".to_owned(),
                api_key_env,
                credential,
            })
        };
        let openai = cache_path(root, &key(ProviderKind::Openai, None, None));
        let anthropic = cache_path(root, &key(ProviderKind::Anthropic, None, None));
        let credentialed = cache_path(
            root,
            &key(ProviderKind::ChatCompletions, None, Some("profile".into())),
        );
        assert!(openai.is_some());
        assert!(anthropic.is_some());
        assert!(credentialed.is_some());
        assert_ne!(openai, anthropic);
        assert_ne!(openai, credentialed);
    }

    #[tokio::test]
    async fn reconnecting_clears_only_that_routes_saved_models() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path();
        crate::initialize_host_provider_routes(data_dir).unwrap();
        let runtime = Runtime::open_local(data_dir).await.unwrap();
        let route = RouteId::from("anthropic_subscription_oauth");
        let other = RouteId::from("openai_siwc");
        let receipt = crate::auth::begin_auth_receipt(data_dir, route.as_str()).unwrap();
        crate::auth::set_credential_async(
            data_dir,
            crate::auth::AuthProvider::Anthropic,
            route.as_str(),
            &hull_providers::CredentialRef::from("synthetic-reference"),
            &receipt,
        )
        .await
        .unwrap();
        let config_path = data_dir.join("provider-routes.json");
        let mut config: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        config["routes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["id"] == route.as_str())
            .unwrap()["max_output_tokens"] = 16_384.into();
        std::fs::write(&config_path, serde_json::to_vec(&config).unwrap()).unwrap();
        runtime.refresh_host_provider_routes(data_dir).unwrap();
        let seat = hull_core::SeatId::new();
        let reading = crate::ContextUsageSnapshot {
            route: other.clone(),
            model: "other-route-model".into(),
            tokens: hull_core::TokenUsage {
                context_total: Some(42_000),
                ..Default::default()
            },
            request_output: None,
            context_window_tokens: Some(272_000),
        };
        runtime.inner.context_usage.lock().unwrap().insert(
            seat,
            (
                hull_core::RunId::new(),
                crate::ContextUsageState::Reported(reading.into()),
            ),
        );
        let anthropic_seat = hull_core::SeatId::new();
        let anthropic_reading = crate::ContextUsageSnapshot {
            route: route.clone(),
            model: "old-account-model".into(),
            tokens: hull_core::TokenUsage {
                context_total: Some(42_000),
                ..Default::default()
            },
            request_output: None,
            context_window_tokens: Some(272_000),
        };
        runtime.inner.context_usage.lock().unwrap().insert(
            anthropic_seat,
            (
                hull_core::RunId::new(),
                crate::ContextUsageState::Reported(anthropic_reading.into()),
            ),
        );
        for (id, model) in [(&route, "old-account-model"), (&other, "other-route-model")] {
            let discovered = RouteModels {
                outcome: RouteModelDiscovery::Complete {
                    models: vec![hull_providers::ProviderModel {
                        speeds: Vec::new(),
                        accepts_images: None,
                        id: model.to_owned(),
                        display_name: None,
                        context_window_tokens: Some(872_000),
                        max_output_tokens: Some(128_000),
                        pricing: None,
                        supported_efforts: Vec::new(),
                    }],
                },
                cached: false,
                authentication_required: false,
                refused: false,
            };
            runtime.store_route_models(id, &discovered).await.unwrap();
            let expected = if id == &other { 872_000 } else { 272_000 };
            assert!(matches!(runtime.context_usage(seat),
                Some((_, crate::ContextUsageState::Reported(snapshot)))
                    if snapshot.context_window_tokens == Some(expected)
                        && snapshot.tokens.context_total == Some(42_000)));
            let Some((_, crate::ContextUsageState::Reported(snapshot))) =
                runtime.context_usage(anthropic_seat)
            else {
                panic!("missing Anthropic context reading");
            };
            assert_eq!(snapshot.context_window_tokens, Some(872_000));
            assert_eq!(snapshot.request_output, Some(16_384));
        }
        assert!(
            runtime
                .cached_route_models(route.clone())
                .await
                .unwrap()
                .is_some()
        );

        runtime
            .finish_reconnect(data_dir, route.clone(), None)
            .await
            .unwrap();

        assert!(runtime.cached_route_models(route).await.unwrap().is_none());
        assert!(runtime.cached_route_models(other).await.unwrap().is_some());
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }
}
