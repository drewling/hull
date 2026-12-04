use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{CatalogKey, IdentifiedRouteModelDiscovery, RouteModelDiscovery, catalog_key};
use crate::{Runtime, RuntimeError};
use hull_providers::{ProviderKind, RouteAuth, RouteId};

const MAX_CACHE_BYTES: u64 = 4 * 1024 * 1024;

pub(super) async fn log_fetch(
    artifact_root: &Path,
    key: &CatalogKey,
    result: &Result<hull_providers::ProviderModelList, hull_providers::ProviderError>,
) {
    let (CatalogKey::Host(identity), Some(parent)) = (key, artifact_root.parent()) else {
        return;
    };
    let provider = match identity.provider {
        ProviderKind::Openai => "openai",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Openrouter => "openrouter",
        ProviderKind::ChatCompletions => "openai-compatible",
    };
    let auth = match identity.auth {
        RouteAuth::ApiKey => "api-key",
        RouteAuth::OpenaiSiwc => "chatgpt-sign-in",
        RouteAuth::AnthropicSubscriptionOauth => "claude-sign-in",
    };
    let (host, status, count, code) = match result {
        Ok(list) => {
            let host = match list.source_host.as_deref() {
                Some(
                    host @ ("chatgpt.com" | "api.openai.com" | "api.anthropic.com"
                    | "openrouter.ai"),
                ) => host,
                Some(_) => "custom",
                None => "unknown",
            };
            (
                host,
                list.http_status
                    .map_or_else(|| "unknown".to_owned(), |status| status.to_string()),
                list.models.len(),
                "none",
            )
        }
        Err(hull_providers::ProviderError::HttpResponse {
            status, message, ..
        }) => {
            let code = message
                .as_deref()
                .filter(|code| {
                    matches!(
                        *code,
                        "invalid_grant"
                            | "invalid_client"
                            | "invalid_request"
                            | "unauthorized_client"
                            | "access_denied"
                    )
                })
                .unwrap_or("none");
            ("unknown", status.to_string(), 0, code)
        }
        Err(hull_providers::ProviderError::MissingOAuthProfile) => {
            ("unknown", "unknown".to_owned(), 0, "no_saved_sign_in")
        }
        Err(hull_providers::ProviderError::KeychainAccessDenied) => {
            ("unknown", "unknown".to_owned(), 0, "keychain_access_denied")
        }
        Err(_) => (
            "unknown",
            "unknown".to_owned(),
            0,
            "local_or_transport_error",
        ),
    };
    let path = parent.join("model-lists.log");
    let line = format!(
        "provider={provider} auth={auth} host={host} status={status} count={count} error={code}\n"
    );
    match tokio::task::spawn_blocking(move || {
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "model list diagnostic write failed"),
        Err(error) => tracing::warn!(%error, "model list diagnostic worker failed"),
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
    // Credentials can be replaced outside Hull without changing their reference.
    if !key.keyless() {
        return None;
    }
    let provider = match identity.provider {
        ProviderKind::Openai => "openai",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Openrouter => "openrouter",
        ProviderKind::ChatCompletions => "chat_completions",
    };
    let auth = match identity.auth {
        RouteAuth::ApiKey => "api_key",
        RouteAuth::OpenaiSiwc => "openai_siwc",
        RouteAuth::AnthropicSubscriptionOauth => "anthropic_subscription_oauth",
    };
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
    let digest: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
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
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<Option<IdentifiedRouteModelDiscovery>, RuntimeError> {
        let Some(key) = catalog_key(&self.route_registry_snapshot()?, &route_id) else {
            return Ok(None);
        };
        let Some(path) = cache_path(data_dir, &key) else {
            return Ok(None);
        };
        {
            let gates = self
                .inner
                .catalog_refusals
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if let Some((_, gate)) = gates.iter().find(|(known, _)| known == &key) {
                let recent = gate
                    .recent
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                if let Some((_, result)) = recent.as_ref()
                    && matches!(
                        &result.outcome,
                        RouteModelDiscovery::Complete { .. }
                            | RouteModelDiscovery::Incomplete { .. }
                    )
                {
                    let mut result = result.clone();
                    result.cached = true;
                    return Ok(Some(result));
                }
            }
        }
        let cached = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(path).ok()?;
            let mut bytes = Vec::new();
            file.take(MAX_CACHE_BYTES + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() as u64 > MAX_CACHE_BYTES {
                return None;
            }
            serde_json::from_slice::<CachedModels>(&bytes).ok()
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if catalog_key(&self.route_registry_snapshot()?, &route_id).as_ref() != Some(&key) {
            return Ok(None);
        }
        Ok(cached.map(|cached| IdentifiedRouteModelDiscovery {
            identity: Some(super::CatalogRequestIdentity(key)),
            outcome: if cached.complete {
                RouteModelDiscovery::Complete {
                    models: cached.models,
                }
            } else {
                RouteModelDiscovery::Incomplete {
                    models: cached.models,
                }
            },
            built_in: false,
            cached: true,
            credential_denied: false,
            refused: false,
        }))
    }

    /// Persists only successful live results whose route identity is still current.
    ///
    /// # Errors
    /// Returns an error if the registry or cache write fails.
    pub async fn cache_route_models(
        &self,
        data_dir: &Path,
        route_id: RouteId,
        discovered: &IdentifiedRouteModelDiscovery,
    ) -> Result<(), RuntimeError> {
        if discovered.built_in || discovered.refused {
            return Ok(());
        }
        let Some(key) = catalog_key(&self.route_registry_snapshot()?, &route_id) else {
            return Ok(());
        };
        if discovered.identity.as_ref().map(|identity| &identity.0) != Some(&key) {
            return Ok(());
        }
        let Some(path) = cache_path(data_dir, &key) else {
            return Ok(());
        };
        let (models, complete) = match &discovered.outcome {
            RouteModelDiscovery::Complete { models } => (models, true),
            RouteModelDiscovery::Incomplete { models } => (models, false),
            RouteModelDiscovery::Failed { .. } => return Ok(()),
        };
        if models.iter().any(|model| {
            let id = &model.id;
            model
                .display_name
                .as_ref()
                .is_some_and(|name| name.contains("://"))
                || id.is_empty()
                || id.len() > 128
                || id.contains("://")
                || !id.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':')
                })
        }) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(&CachedModels {
            models: models.clone(),
            complete,
        })
        .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if bytes.len() as u64 > MAX_CACHE_BYTES {
            return Ok(());
        }
        tokio::task::spawn_blocking(move || crate::host_config::write_atomically(&path, &bytes))
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .map_err(|_| RuntimeError::StoreWorkerFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_config::CatalogIdentity;

    #[test]
    fn credentialed_routes_never_reuse_persistent_catalogs() {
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
        assert!(cache_path(root, &key(ProviderKind::Openai, None, None)).is_none());
        assert!(cache_path(root, &key(ProviderKind::Openrouter, None, None)).is_none());
        assert!(cache_path(root, &key(ProviderKind::Anthropic, None, None)).is_none());
        assert!(
            cache_path(
                root,
                &key(ProviderKind::ChatCompletions, Some("KEY".to_owned()), None)
            )
            .is_none()
        );
        assert!(
            cache_path(
                root,
                &key(ProviderKind::ChatCompletions, None, Some("profile".into()))
            )
            .is_none()
        );
        assert!(cache_path(root, &key(ProviderKind::ChatCompletions, None, None)).is_some());
    }
}
