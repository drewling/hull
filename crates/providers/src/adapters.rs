//! Vendor API implementations behind Hull's provider contract.

mod anthropic;
mod anthropic_oauth;
mod chat_completions;
mod credentials;
mod keychain;
mod model_list;
mod oauth_callback;
mod oauth_common;
mod oauth_file_lock;
mod openai;
mod openai_siwc;
mod shared;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests;

pub use anthropic::AnthropicAdapter;
pub use anthropic_oauth::{AnthropicOAuthSessionManager, AnthropicOAuthSignInAttempt};
pub use chat_completions::{ChatCompletionsAdapter, PRESETS, Preset};
pub(crate) use credentials::KeychainCredentialSource;
pub use credentials::{
    AuthError, CredentialSource, DraftCredentialSource, EnvCredentialSource,
    KeychainCredentialStore, Secret,
};

pub use oauth_common::{CredentialCommit, OAuthError};
pub use openai::OpenAiAdapter;
pub use openai_siwc::{OpenAiSiwcSessionManager, OpenAiSiwcSignInAttempt, RevocationOutcome};
