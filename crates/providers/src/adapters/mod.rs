//! Vendor API implementations behind Hull's provider contract.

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
