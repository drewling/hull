//! Vendor API implementations behind Hull's provider contract.

const MAX_ERROR_BODY_BYTES: usize = 8 * 1024;

async fn consume_error_body_prefix(response: &mut reqwest::Response) {
    let mut consumed = 0;
    while consumed < MAX_ERROR_BODY_BYTES {
        match response.chunk().await {
            Ok(Some(chunk)) => consumed += chunk.len().min(MAX_ERROR_BODY_BYTES - consumed),
            Ok(None) | Err(_) => break,
        }
    }
}

mod anthropic;
mod credentials;
mod openai;

#[cfg(test)]
mod tests;

pub use anthropic::AnthropicAdapter;
pub use credentials::{
    AuthError, CredentialSource, EnvCredentialSource, JcodeAnthropicOAuthCredentialSource,
    JcodeOpenAiOAuthCredentialSource, Secret,
};
pub use openai::OpenAiAdapter;
