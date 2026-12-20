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

fn provider_client(
    connect_timeout: std::time::Duration,
    idle_timeout: Option<std::time::Duration>,
    user_agent: Option<&str>,
) -> Result<reqwest::Client, crate::ProviderError> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(connect_timeout);
    if let Some(user_agent) = user_agent {
        builder = builder.user_agent(user_agent);
    }
    if let Some(idle_timeout) = idle_timeout {
        builder = builder.read_timeout(idle_timeout);
    }
    builder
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
