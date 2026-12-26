//! Vendor API implementations behind Hull's provider contract.

mod anthropic;
mod anthropic_oauth;
mod chat_completions;
mod credential_file;
mod credentials;
mod model_list;
mod oauth_callback;
mod oauth_common;
mod openai;
mod openai_siwc;
mod shared;

/// An HTTP/2 connection that leaves a ping unanswered is closed, so a connection that died with a
/// network change costs seconds, and the retry opens a new one. A ping waits behind the upload
/// already in flight, up to the server's 128 KiB window, so a shorter timeout cuts off a slow
/// line that is still sending. A stuck upload has its own check in `shared::send_upload`.
const KEEP_ALIVE_PING_AFTER: std::time::Duration = std::time::Duration::from_secs(15);
const KEEP_ALIVE_PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn provider_client(
    connect_timeout: std::time::Duration,
    idle_timeout: Option<std::time::Duration>,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, crate::ProviderError> {
    client_builder(connect_timeout, idle_timeout, user_agent)
        .build()
        .map_err(|error| crate::ProviderError::with_source(crate::FailureKind::Transient, error))
}

fn client_builder(
    connect_timeout: std::time::Duration,
    idle_timeout: Option<std::time::Duration>,
    user_agent: Option<&str>,
) -> reqwest::ClientBuilder {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout)
        .http2_keep_alive_interval(KEEP_ALIVE_PING_AFTER)
        .http2_keep_alive_timeout(KEEP_ALIVE_PING_TIMEOUT)
        .http2_keep_alive_while_idle(true);
    if let Some(user_agent) = user_agent {
        builder = builder.user_agent(user_agent);
    }
    if let Some(idle_timeout) = idle_timeout {
        builder = builder.read_timeout(idle_timeout);
    }
    builder
}

/// The client an adapter sends on. An upload that gets stuck replaces it, because the old one's
/// pool still holds the stuck connection.
struct PooledClient {
    current: std::sync::Mutex<Result<reqwest::Client, crate::ProviderError>>,
    connect_timeout: std::time::Duration,
    idle_timeout: Option<std::time::Duration>,
    user_agent: Option<&'static str>,
}

impl PooledClient {
    fn new(
        connect_timeout: std::time::Duration,
        idle_timeout: Option<std::time::Duration>,
        user_agent: Option<&'static str>,
    ) -> Self {
        Self {
            // Building can fail while initializing the TLS backend. Keep adapter creation
            // infallible, and report the redacted failure from provider operations.
            current: std::sync::Mutex::new(provider_client(
                connect_timeout,
                idle_timeout,
                user_agent,
            )),
            connect_timeout,
            idle_timeout,
            user_agent,
        }
    }

    fn get(&self) -> Result<reqwest::Client, crate::ProviderError> {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn renew(&self) -> Result<reqwest::Client, crate::ProviderError> {
        let client = provider_client(self.connect_timeout, self.idle_timeout, self.user_agent)?;
        *self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Ok(client.clone());
        Ok(client)
    }
}

/// A client for connections that upgrade to a WebSocket, which needs HTTP/1.1.
fn upgrade_client(
    connect_timeout: std::time::Duration,
) -> Result<reqwest::Client, crate::ProviderError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout)
        .http1_only()
        .build()
        .map_err(|error| crate::ProviderError::with_source(crate::FailureKind::Transient, error))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests;

pub use anthropic::{AnthropicAdapter, SUBSCRIPTION_BILLING_HEADER};
pub use anthropic_oauth::{
    AnthropicOAuthSessionManager, AnthropicOAuthSignInAttempt, PastedCodeSender,
};
pub use chat_completions::{ChatCompletionsAdapter, PRESETS, Preset};
pub use credentials::{
    AuthError, CredentialFileStore, CredentialSource, DraftCredentialSource, EnvCredentialSource,
    Secret,
};
pub use model_list::{ordered_efforts, valid_effort};

pub use oauth_common::{CredentialCommit, OAuthError};
pub use openai::{CHATGPT_FALLBACK_INSTRUCTIONS, OpenAiAdapter};
pub use openai_siwc::{OpenAiSiwcSessionManager, OpenAiSiwcSignInAttempt, RevocationOutcome};
