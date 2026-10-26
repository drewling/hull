//! Vendor API implementations behind Hull's provider contract.

const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

async fn consume_error_body_prefix(response: &mut reqwest::Response) -> Vec<u8> {
    let mut consumed = 0;
    let mut body = Vec::with_capacity(MAX_ERROR_BODY_BYTES);
    while consumed < MAX_ERROR_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_ERROR_BODY_BYTES - consumed;
                let count = chunk.len().min(remaining);
                body.extend_from_slice(&chunk[..count]);
                consumed += count;
            }
            Ok(None) | Err(_) => break,
        }
    }
    body
}

mod anthropic;
mod anthropic_oauth;
mod credentials;
mod keychain;
mod oauth_file_lock;
mod openai;
mod openai_siwc;

#[cfg(test)]
mod tests;

pub use anthropic::AnthropicAdapter;
pub use anthropic_oauth::{
    AnthropicOAuthError, AnthropicOAuthSessionManager, AnthropicOAuthSignInAttempt,
    KeychainAnthropicOAuthStore,
};
pub use credentials::{AuthError, CredentialSource, EnvCredentialSource, Secret};
pub use keychain::{CredentialStoreError, KeychainCredentialStore};
pub use openai::OpenAiAdapter;
pub use openai_siwc::{
    KeychainOpenAiSiwcStore, OpenAiSiwcError, OpenAiSiwcSessionManager, OpenAiSiwcSignInAttempt,
    RevocationOutcome,
};
