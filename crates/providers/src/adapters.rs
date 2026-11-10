//! Vendor API implementations behind Hull's provider contract.

mod anthropic;
mod credentials;
mod keychain;
mod oauth_callback;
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
pub use credentials::{AuthError, CredentialSource, EnvCredentialSource, Secret};

pub use openai::OpenAiAdapter;
pub use openai_siwc::{
    KeychainOpenAiSiwcStore, OpenAiSiwcError, OpenAiSiwcSessionManager, OpenAiSiwcSignInAttempt,
    RevocationOutcome,
};
