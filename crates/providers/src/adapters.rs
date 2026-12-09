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
pub(crate) mod shared;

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
