use crate::route_config::{
    DEFAULT_CONNECT_TIMEOUT_SECONDS, DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS,
    configured_connect_timeout, configured_stream_idle_timeout,
};
use std::sync::Arc;

use crate::{
    CredentialRef, Provider, ProviderError, ProviderId, ProviderKind, Route, RouteAuth, RouteEntry,
    RouteId,
    adapters::{
        AnthropicAdapter, AnthropicOAuthSessionManager, AuthError, ChatCompletionsAdapter,
        CredentialSource, EnvCredentialSource, KeychainCredentialSource, OpenAiAdapter,
        OpenAiSiwcSessionManager, Secret,
    },
};

pub enum RouteSession {
    None,
    OpenAi(Arc<OpenAiSiwcSessionManager>),
    Anthropic(Arc<AnthropicOAuthSessionManager>),
}

struct UnavailableCredentials;

impl CredentialSource for UnavailableCredentials {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        Err(AuthError::unavailable())
    }
}

/// Builds an ephemeral adapter and route for an explicit model-list preview.
/// No configuration or credential store is read or changed by this constructor.
pub fn resolve_model_discovery_probe(
    provider: ProviderKind,
    endpoint: String,
    credentials: Option<Arc<dyn CredentialSource>>,
) -> Result<(Arc<dyn Provider>, Route), ProviderError> {
    let connect_timeout = configured_connect_timeout(DEFAULT_CONNECT_TIMEOUT_SECONDS)?;
    let idle_timeout = configured_stream_idle_timeout(Some(DEFAULT_STREAM_IDLE_TIMEOUT_SECONDS))?;
    let provider_id = ProviderId::from("hull-model-discovery");
    let route_id = RouteId::from("hull-model-discovery");
    let credential = credentials
        .as_ref()
        .map(|_| CredentialRef::from("hull-model-discovery"));
    let route = Route::new(
        route_id,
        provider_id.clone(),
        endpoint.clone(),
        "hull-model-discovery",
        credential,
    );
    let adapter: Arc<dyn Provider> = match provider {
        ProviderKind::Openai | ProviderKind::Openrouter => {
            Arc::new(OpenAiAdapter::new_with_timeouts(
                provider_id,
                endpoint,
                credentials.ok_or(ProviderError::InvalidRequest)?,
                connect_timeout,
                idle_timeout,
            ))
        }
        ProviderKind::Anthropic => Arc::new(AnthropicAdapter::new_with_timeouts(
            provider_id,
            endpoint,
            credentials.ok_or(ProviderError::InvalidRequest)?,
            connect_timeout,
            idle_timeout,
        )),
        ProviderKind::ChatCompletions => Arc::new(ChatCompletionsAdapter::new(
            provider_id,
            endpoint,
            credentials,
            connect_timeout,
            idle_timeout,
        )),
    };
    Ok((adapter, route))
}

pub fn resolve_route(
    entry: &RouteEntry,
    openrouter_credentials: &Arc<dyn CredentialSource>,
    session: RouteSession,
) -> Result<Arc<dyn Provider>, ProviderError> {
    let connect_timeout = configured_connect_timeout(entry.connect_timeout_seconds)?;
    let stream_idle_timeout = configured_stream_idle_timeout(entry.stream_idle_timeout_seconds)?;
    match entry.auth.unwrap_or(RouteAuth::ApiKey) {
        RouteAuth::ApiKey => resolve_api_key(
            entry,
            openrouter_credentials,
            session,
            (connect_timeout, stream_idle_timeout),
        ),
        RouteAuth::OpenaiSiwc | RouteAuth::AnthropicSubscriptionOauth => {
            resolve_oauth(entry, session, (connect_timeout, stream_idle_timeout))
        }
    }
}

fn resolve_api_key(
    entry: &RouteEntry,
    openrouter_credentials: &Arc<dyn CredentialSource>,
    session: RouteSession,
    timeouts: (std::time::Duration, Option<std::time::Duration>),
) -> Result<Arc<dyn Provider>, ProviderError> {
    let provider_id = ProviderId::from(entry.provider_id.as_str());
    let (connect_timeout, stream_idle_timeout) = timeouts;
    let adapter: Arc<dyn Provider> = match (
        entry.provider,
        entry.auth.unwrap_or(RouteAuth::ApiKey),
        session,
    ) {
        (ProviderKind::Openai, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(OpenAiAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                configured_credentials(
                    entry,
                    Arc::new(EnvCredentialSource::openai()),
                    Arc::new(KeychainCredentialSource::new()),
                ),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::Anthropic, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(AnthropicAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                configured_credentials(
                    entry,
                    Arc::new(EnvCredentialSource::anthropic()),
                    Arc::new(KeychainCredentialSource::new()),
                ),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::Openrouter, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(OpenAiAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                configured_credentials(
                    entry,
                    Arc::clone(openrouter_credentials),
                    Arc::new(KeychainCredentialSource::new()),
                ),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::ChatCompletions, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(ChatCompletionsAdapter::new(
                provider_id,
                entry.endpoint.clone(),
                chat_completions_credentials(entry),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        _ => return Err(ProviderError::InvalidRequest),
    };
    Ok(adapter)
}

fn configured_credentials(
    entry: &RouteEntry,
    fallback: Arc<dyn CredentialSource>,
    keychain: Arc<dyn CredentialSource>,
) -> Arc<dyn CredentialSource> {
    if entry.credential_ref.is_some() {
        keychain
    } else {
        fallback
    }
}

fn chat_completions_credentials(entry: &RouteEntry) -> Option<Arc<dyn CredentialSource>> {
    let fallback = entry.api_key_env.clone().map(|variable| {
        Arc::new(EnvCredentialSource::named(variable)) as Arc<dyn CredentialSource>
    });
    match (entry.credential_ref.is_some(), fallback) {
        (true, _) => Some(Arc::new(KeychainCredentialSource::new())),
        (false, Some(fallback)) => Some(fallback),
        (false, None) => None,
    }
}

fn resolve_oauth(
    entry: &RouteEntry,
    session: RouteSession,
    timeouts: (std::time::Duration, Option<std::time::Duration>),
) -> Result<Arc<dyn Provider>, ProviderError> {
    let provider_id = ProviderId::from(entry.provider_id.as_str());
    let (connect_timeout, stream_idle_timeout) = timeouts;
    let adapter: Arc<dyn Provider> = match (
        entry.provider,
        entry.auth.unwrap_or(RouteAuth::ApiKey),
        session,
    ) {
        (ProviderKind::Openai, RouteAuth::OpenaiSiwc, RouteSession::OpenAi(sessions)) => {
            Arc::new(OpenAiAdapter::with_siwc_and_timeouts(
                provider_id,
                sessions,
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::Openai, RouteAuth::OpenaiSiwc, RouteSession::None) => {
            Arc::new(OpenAiAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                Arc::new(UnavailableCredentials),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (
            ProviderKind::Anthropic,
            RouteAuth::AnthropicSubscriptionOauth,
            RouteSession::Anthropic(sessions),
        ) => Arc::new(AnthropicAdapter::with_subscription_oauth_and_timeouts(
            provider_id,
            sessions,
            connect_timeout,
            stream_idle_timeout,
        )),
        (ProviderKind::Anthropic, RouteAuth::AnthropicSubscriptionOauth, RouteSession::None) => {
            Arc::new(AnthropicAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                Arc::new(UnavailableCredentials),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        _ => return Err(ProviderError::InvalidRequest),
    };
    Ok(adapter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FixtureCredentials {
        calls: Arc<AtomicUsize>,
        identity: &'static str,
    }

    impl CredentialSource for FixtureCredentials {
        fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Secret::new(self.identity))
        }
    }

    struct UnavailableCredentials {
        calls: Arc<AtomicUsize>,
    }

    impl CredentialSource for UnavailableCredentials {
        fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(AuthError::unavailable())
        }
    }

    fn openrouter_entry(credential_ref: Option<&str>) -> RouteEntry {
        let mut entry = serde_json::json!({
            "id": "fixture-route",
            "provider_id": "fixture-provider",
            "provider": "openrouter",
            "endpoint": "https://openrouter.ai/api/v1",
            "model": "fixture-model",
            "auth": "api_key"
        });
        if let Some(reference) = credential_ref {
            entry["credential_ref"] = reference.into();
        }
        serde_json::from_value(entry).unwrap()
    }

    #[test]
    fn route_without_keychain_reference_uses_its_configured_credential_source() {
        let entry = openrouter_entry(None);
        let calls = Arc::new(AtomicUsize::new(0));
        let configured: Arc<dyn CredentialSource> = Arc::new(FixtureCredentials {
            calls: Arc::clone(&calls),
            identity: "synthetic-configured-identity",
        });
        let keychain: Arc<dyn CredentialSource> = Arc::new(UnavailableCredentials {
            calls: Arc::new(AtomicUsize::new(0)),
        });
        let selected = configured_credentials(&entry, Arc::clone(&configured), keychain);

        assert!(Arc::ptr_eq(&selected, &configured));
        let resolved = selected
            .resolve(&CredentialRef::from("synthetic-provider-reference"))
            .unwrap();
        assert_eq!(resolved.expose(), "synthetic-configured-identity");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn explicit_keychain_reference_uses_its_identity_without_the_configured_fallback() {
        let entry = openrouter_entry(Some("synthetic-keychain-reference"));
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let keychain_calls = Arc::new(AtomicUsize::new(0));
        let configured: Arc<dyn CredentialSource> = Arc::new(FixtureCredentials {
            calls: Arc::clone(&fallback_calls),
            identity: "synthetic-wrong-fallback-identity",
        });
        let keychain: Arc<dyn CredentialSource> = Arc::new(FixtureCredentials {
            calls: Arc::clone(&keychain_calls),
            identity: "synthetic-keychain-identity",
        });
        let selected = configured_credentials(&entry, configured, keychain);

        let resolved = selected
            .resolve(&CredentialRef::from("synthetic-keychain-reference"))
            .unwrap();
        assert_eq!(resolved.expose(), "synthetic-keychain-identity");
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);
        assert_eq!(keychain_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_keychain_lookup_never_uses_the_configured_fallback() {
        let entry = openrouter_entry(Some("synthetic-keychain-reference"));
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let keychain_calls = Arc::new(AtomicUsize::new(0));
        let configured: Arc<dyn CredentialSource> = Arc::new(FixtureCredentials {
            calls: Arc::clone(&fallback_calls),
            identity: "synthetic-wrong-fallback-identity",
        });
        let keychain: Arc<dyn CredentialSource> = Arc::new(UnavailableCredentials {
            calls: Arc::clone(&keychain_calls),
        });
        let selected = configured_credentials(&entry, configured, keychain);

        assert!(
            selected
                .resolve(&CredentialRef::from("synthetic-keychain-reference"))
                .is_err()
        );
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);
        assert_eq!(keychain_calls.load(Ordering::SeqCst), 1);
    }
}
