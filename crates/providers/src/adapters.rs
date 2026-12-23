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

pub use anthropic::AnthropicAdapter;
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
pub use openai::OpenAiAdapter;
pub use openai_siwc::{OpenAiSiwcSessionManager, OpenAiSiwcSignInAttempt, RevocationOutcome};
