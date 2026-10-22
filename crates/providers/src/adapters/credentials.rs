use crate::CredentialRef;
use std::{
    env, fmt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Resolves a local credential reference without exposing the underlying value in diagnostics.
pub trait CredentialSource: Send + Sync {
    /// Resolve a credential reference into a secret value.
    ///
    /// # Errors
    /// Returns [`AuthError`] when the credential is unavailable.
    fn resolve(&self, reference: &CredentialRef) -> Result<Secret, AuthError>;
}

/// An API credential whose contents are intentionally absent from `Debug` and `Display`.
pub struct Secret(String);

impl Secret {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

/// A credential lookup failure that never contains provider or secret material.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("credential unavailable (key_REDACTED)")]
pub struct AuthError;

/// Development/test credential lookup through an explicitly selected environment variable.
pub struct EnvCredentialSource {
    variable: &'static str,
}

impl EnvCredentialSource {
    #[must_use]
    pub const fn anthropic() -> Self {
        Self {
            variable: "ANTHROPIC_API_KEY",
        }
    }

    #[must_use]
    pub const fn openai() -> Self {
        Self {
            variable: "OPENAI_API_KEY",
        }
    }
}

impl CredentialSource for EnvCredentialSource {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        env::var(self.variable)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(Secret::new)
            .ok_or(AuthError)
    }
}

impl fmt::Debug for EnvCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("EnvCredentialSource([REDACTED])")
    }
}

/// Read-only access to the active Anthropic OAuth token stored by Jcode.
///
/// The source does not refresh tokens or modify the auth file. Expired tokens are rejected so
/// Jcode remains the sole owner of OAuth refresh and persistence.
pub struct JcodeAnthropicOAuthCredentialSource {
    auth_file: Option<PathBuf>,
}

impl JcodeAnthropicOAuthCredentialSource {
    /// Reads the default Jcode auth file when resolving credentials.
    #[must_use]
    pub fn new() -> Self {
        let auth_file = env::var_os("JCODE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".jcode")))
            .map(|home| home.join("auth.json"));
        Self { auth_file }
    }

    /// Reads an explicitly selected Jcode-compatible auth file, primarily for isolated setups.
    #[must_use]
    pub fn from_auth_file(path: impl AsRef<Path>) -> Self {
        Self {
            auth_file: Some(path.as_ref().to_owned()),
        }
    }
}

impl Default for JcodeAnthropicOAuthCredentialSource {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialSource for JcodeAnthropicOAuthCredentialSource {
    fn resolve(&self, _reference: &CredentialRef) -> Result<Secret, AuthError> {
        let path = self.auth_file.as_ref().ok_or(AuthError)?;
        let contents = std::fs::read(path).map_err(|_| AuthError)?;
        let auth: serde_json::Value = serde_json::from_slice(&contents).map_err(|_| AuthError)?;

        let active_label = auth
            .get("active_anthropic_account")
            .and_then(serde_json::Value::as_str);
        let accounts = auth
            .get("anthropic_accounts")
            .and_then(serde_json::Value::as_array)
            .ok_or(AuthError)?;
        let account = active_label
            .and_then(|label| {
                accounts.iter().find(|account| {
                    account.get("label").and_then(serde_json::Value::as_str) == Some(label)
                })
            })
            .or_else(|| accounts.first())
            .ok_or(AuthError)?;
        let access = account
            .get("access")
            .and_then(serde_json::Value::as_str)
            .filter(|access| !access.trim().is_empty())
            .ok_or(AuthError)?;
        let expires = account
            .get("expires")
            .and_then(serde_json::Value::as_i64)
            .ok_or(AuthError)?;
        let now_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthError)?
            .as_millis();
        let now_millis = i64::try_from(now_millis).map_err(|_| AuthError)?;
        if expires <= now_millis {
            return Err(AuthError);
        }

        Ok(Secret::new(access))
    }
}

impl fmt::Debug for JcodeAnthropicOAuthCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JcodeAnthropicOAuthCredentialSource([REDACTED])")
    }
}

/// Read-only access to the active `OpenAI` OAuth account stored by Jcode.
/// The source never refreshes or writes credentials.
pub struct JcodeOpenAiOAuthCredentialSource {
    auth_file: PathBuf,
}

pub struct OpenAiOAuthCredentials {
    pub(crate) access_token: Secret,
    pub(crate) account_id: Option<String>,
}

impl JcodeOpenAiOAuthCredentialSource {
    #[must_use]
    pub fn new() -> Self {
        let directory = env::var_os("JCODE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".jcode")))
            .unwrap_or_else(|| PathBuf::from(".jcode"));
        Self {
            auth_file: directory.join("openai-auth.json"),
        }
    }

    pub(crate) fn resolve_active(&self) -> Result<OpenAiOAuthCredentials, AuthError> {
        let contents = std::fs::read(&self.auth_file).map_err(|_| AuthError)?;
        let auth: serde_json::Value = serde_json::from_slice(&contents).map_err(|_| AuthError)?;
        let accounts = auth
            .get("openai_accounts")
            .and_then(serde_json::Value::as_array)
            .ok_or(AuthError)?;
        let active = auth
            .get("active_openai_account")
            .and_then(serde_json::Value::as_str);
        let account = active
            .and_then(|label| {
                accounts.iter().find(|account| {
                    account.get("label").and_then(serde_json::Value::as_str) == Some(label)
                })
            })
            .or_else(|| accounts.first())
            .ok_or(AuthError)?;
        let access = account
            .get("access_token")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(AuthError)?;
        let now_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthError)?
            .as_millis();
        if account
            .get("expires_at")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|expiry| {
                u128::try_from(expiry).map_or(true, |expiry| expiry <= now_millis)
            })
        {
            return Err(AuthError);
        }
        let account_id = account
            .get("account_id")
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned);
        Ok(OpenAiOAuthCredentials {
            access_token: Secret::new(access),
            account_id,
        })
    }
}

impl Default for JcodeOpenAiOAuthCredentialSource {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for JcodeOpenAiOAuthCredentialSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("JcodeOpenAiOAuthCredentialSource([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CredentialSource, JcodeAnthropicOAuthCredentialSource, JcodeOpenAiOAuthCredentialSource,
    };
    use crate::CredentialRef;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    static NEXT_TEST_AUTH_FILE_ID: AtomicU64 = AtomicU64::new(0);

    struct TestAuthFile(PathBuf);

    impl TestAuthFile {
        fn new(contents: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let counter = NEXT_TEST_AUTH_FILE_ID.fetch_add(1, Ordering::Relaxed);
            let directory = std::env::temp_dir().join(format!(
                "hull-jcode-auth-{}-{unique}-{counter}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).expect("create auth fixture directory");
            let path = directory.join("auth.json");
            fs::write(&path, contents).expect("write auth fixture");
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TestAuthFile {
        fn drop(&mut self) {
            if let Some(directory) = self.0.parent() {
                let _ = fs::remove_dir_all(directory);
            }
        }
    }

    #[test]
    fn jcode_anthropic_source_reads_active_access_token_without_leaking_it() {
        let auth_file = TestAuthFile::new(
            r#"{
                "anthropic_accounts": [
                    {"label":"first","access":"fake-first-token","expires":4102444800000},
                    {"label":"active","access":"fake-active-token","expires":4102444800000}
                ],
                "active_anthropic_account":"active"
            }"#,
        );
        let source = JcodeAnthropicOAuthCredentialSource::from_auth_file(auth_file.path());
        let secret = source
            .resolve(&CredentialRef::from("jcode-anthropic-oauth"))
            .expect("active OAuth access token resolves");

        assert_eq!(secret.expose(), "fake-active-token");
        assert!(!format!("{source:?}").contains("fake-active-token"));
        let missing_file = TestAuthFile::new("{}");
        let missing_source =
            JcodeAnthropicOAuthCredentialSource::from_auth_file(missing_file.path());
        let missing = missing_source.resolve(&CredentialRef::from("missing"));
        assert!(missing.is_err());
        let rendered_error = missing
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(!rendered_error.contains("fake-active-token"));
    }

    #[test]
    fn jcode_anthropic_source_rejects_expired_token_without_mutating_auth_file() {
        let auth_contents = r#"{
            "anthropic_accounts": [
                {"label":"active","access":"fake-expired-token","expires":1}
            ],
            "active_anthropic_account":"active"
        }"#;
        let auth_file = TestAuthFile::new(auth_contents);
        let source = JcodeAnthropicOAuthCredentialSource::from_auth_file(auth_file.path());

        assert!(
            source
                .resolve(&CredentialRef::from("jcode-anthropic-oauth"))
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(auth_file.path()).expect("auth remains readable"),
            auth_contents
        );
    }

    #[test]
    fn jcode_openai_source_reads_active_account_read_only_and_rejects_expiry() {
        let auth_contents = r#"{
            "openai_accounts": [
                {"label":"first","access_token":"fake-first-token","expires_at":4102444800000,"account_id":"first-account"},
                {"label":"active","access_token":"fake-active-token","expires_at":4102444800000,"account_id":"active-account"}
            ],
            "active_openai_account":"active"
        }"#;
        let auth_file = TestAuthFile::new(auth_contents);
        let source = JcodeOpenAiOAuthCredentialSource {
            auth_file: auth_file.path().to_path_buf(),
        };
        let credentials = source
            .resolve_active()
            .expect("active OpenAI OAuth account resolves");

        assert_eq!(credentials.access_token.expose(), "fake-active-token");
        assert_eq!(credentials.account_id.as_deref(), Some("active-account"));
        assert!(!format!("{source:?}").contains("fake-active-token"));
        assert_eq!(
            fs::read_to_string(auth_file.path()).expect("auth remains readable"),
            auth_contents
        );

        let expired = TestAuthFile::new(
            r#"{"openai_accounts":[{"label":"expired","access_token":"fake-expired-token","expires_at":1}],"active_openai_account":"expired"}"#,
        );
        let expired_source = JcodeOpenAiOAuthCredentialSource {
            auth_file: expired.path().to_path_buf(),
        };
        assert!(expired_source.resolve_active().is_err());
        assert!(!format!("{expired_source:?}").contains("fake-expired-token"));
    }
}
