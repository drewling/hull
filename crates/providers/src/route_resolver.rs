use crate::route_config::{configured_connect_timeout, configured_stream_idle_timeout};
use std::sync::Arc;

use crate::{
    CredentialRef, Provider, ProviderError, ProviderId, ProviderKind, RouteAuth, RouteEntry,
    adapters::{
        AnthropicAdapter, AnthropicOAuthSessionManager, AuthError, ChatCompletionsAdapter,
        CredentialSource, EnvCredentialSource, OpenAiAdapter, OpenAiSiwcSessionManager, Secret,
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
                Arc::new(EnvCredentialSource::openai()),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::Anthropic, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(AnthropicAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                Arc::new(EnvCredentialSource::anthropic()),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::Openrouter, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(OpenAiAdapter::new_with_timeouts(
                provider_id,
                entry.endpoint.clone(),
                Arc::clone(openrouter_credentials),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        (ProviderKind::ChatCompletions, RouteAuth::ApiKey, RouteSession::None) => {
            Arc::new(ChatCompletionsAdapter::new(
                provider_id,
                entry.endpoint.clone(),
                entry.api_key_env.clone().map(|variable| {
                    Arc::new(EnvCredentialSource::named(variable)) as Arc<dyn CredentialSource>
                }),
                connect_timeout,
                stream_idle_timeout,
            ))
        }
        _ => return Err(ProviderError::InvalidRequest),
    };
    Ok(adapter)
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
