//! Vendor API implementations behind Hull's provider contract.

mod anthropic;
mod credentials;

#[cfg(test)]
mod tests;

pub use anthropic::AnthropicAdapter;
pub use credentials::{AuthError, CredentialSource, EnvCredentialSource, Secret};
