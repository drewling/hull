//! Hull-owned provider authentication orchestration for the command line.
//!
//! OAuth tokens remain in the provider managers' dedicated Keychain namespaces. This module
//! stores only the opaque credential reference associated with a configured route.

use hull_providers::{
    CredentialRef,
    adapters::{AnthropicOAuthSessionManager, OpenAiSiwcSessionManager},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;

const AUTH_FILE: &str = "provider-auth.json";
const AUTH_FILE_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthProvider {
    OpenAi,
    Anthropic,
}

impl AuthProvider {
    /// Parse a supported Hull OAuth provider name.
    ///
    /// # Errors
    /// Returns `UnsupportedProvider` for all other names.
    pub fn parse(value: &str) -> Result<Self, AuthError> {
        match value {
            "openai" => Ok(Self::OpenAi),
            "anthropic" => Ok(Self::Anthropic),
            _ => Err(AuthError::UnsupportedProvider),
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthStatus {
    pub provider: AuthProvider,
    pub signed_in: bool,
    pub expires_at_unix_seconds: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuthCommand {
    Login {
        provider: AuthProvider,
        route: Option<String>,
    },
    Status,
    Logout {
        provider: AuthProvider,
        route: Option<String>,
    },
}

/// Parses only the `hull auth` command family. Provider selection is exact and never infers
/// credentials from a shell environment variable.
///
/// # Errors
/// Returns an error when the command does not match the supported auth grammar.
pub fn parse_args(args: &[String]) -> Result<AuthCommand, AuthError> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["auth", "status"] => Ok(AuthCommand::Status),
        ["auth", "login", provider] => Ok(AuthCommand::Login {
            provider: AuthProvider::parse(provider)?,
            route: None,
        }),
        ["auth", "login", provider, "--route", route] => Ok(AuthCommand::Login {
            provider: AuthProvider::parse(provider)?,
            route: Some((*route).to_owned()),
        }),
        ["auth", "logout", provider] => Ok(AuthCommand::Logout {
            provider: AuthProvider::parse(provider)?,
            route: None,
        }),
        ["auth", "logout", provider, "--route", route] => Ok(AuthCommand::Logout {
            provider: AuthProvider::parse(provider)?,
            route: Some((*route).to_owned()),
        }),
        _ => Err(AuthError::UnsupportedProvider),
    }
}

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("unsupported provider; choose openai or anthropic")]
    UnsupportedProvider,
    #[error("provider authentication failed; check Keychain access and try again")]
    Provider,
    #[error("could not open the system browser")]
    Browser,
    #[error("provider route profile is not configured")]
    ProfileNotConfigured,
    #[error("provider authentication metadata is invalid")]
    InvalidMetadata,
    #[error("provider authentication metadata is invalid")]
    InvalidMetadataJson(#[source] serde_json::Error),
    #[error("provider authentication metadata is invalid")]
    SerializeMetadata(#[source] serde_json::Error),
    #[error("could not update provider authentication metadata")]
    MetadataIo,
    #[error("could not update provider authentication metadata")]
    MetadataIoCause(#[source] std::io::Error),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthMetadata {
    version: u32,
    profiles: BTreeMap<String, AuthProfile>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthProfile {
    provider: String,
    credential_ref: String,
}

fn metadata_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AUTH_FILE)
}

fn read_metadata(data_dir: &Path) -> Result<AuthMetadata, AuthError> {
    match fs::read(metadata_path(data_dir)) {
        Ok(bytes) => {
            let metadata: AuthMetadata =
                serde_json::from_slice(&bytes).map_err(AuthError::InvalidMetadataJson)?;
            if metadata.version != AUTH_FILE_VERSION {
                return Err(AuthError::InvalidMetadata);
            }
            Ok(metadata)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(AuthMetadata {
            version: AUTH_FILE_VERSION,
            profiles: BTreeMap::new(),
        }),
        Err(error) => Err(AuthError::MetadataIoCause(error)),
    }
}

fn profile_key(route_profile: &str) -> Result<&str, AuthError> {
    if route_profile.is_empty()
        || route_profile.len() > 128
        || !route_profile
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(AuthError::ProfileNotConfigured);
    }
    Ok(route_profile)
}

fn credential_for(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<Option<CredentialRef>, AuthError> {
    let key = profile_key(route_profile)?;
    let metadata = read_metadata(data_dir)?;
    let Some(profile) = metadata.profiles.get(key) else {
        return Ok(None);
    };
    if profile.provider != provider.key() || profile.credential_ref.trim().is_empty() {
        return Err(AuthError::InvalidMetadata);
    }
    Ok(Some(CredentialRef::from(profile.credential_ref.as_str())))
}

/// Resolve only the opaque Hull profile reference for a configured OAuth route.
///
/// This is crate-private so host route loading can select the provider adapter without exposing
/// credential material or inventing a second credential resolver.
pub(crate) fn route_credential_reference(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<Option<CredentialRef>, AuthError> {
    credential_for(data_dir, provider, route_profile)
}

fn set_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
    credential_ref: &CredentialRef,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?.to_owned();
    let mut metadata = read_metadata(data_dir)?;
    metadata.profiles.insert(
        key,
        AuthProfile {
            provider: provider.key().to_owned(),
            credential_ref: credential_ref.as_str().to_owned(),
        },
    );
    let bytes = serde_json::to_vec(&metadata).map_err(AuthError::SerializeMetadata)?;
    fs::create_dir_all(data_dir).map_err(AuthError::MetadataIoCause)?;
    let destination = metadata_path(data_dir);
    let temporary = data_dir.join(format!(
        ".{AUTH_FILE}.tmp-{}-{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write_result = (|| {
        let mut file = options
            .open(&temporary)
            .map_err(AuthError::MetadataIoCause)?;
        file.write_all(&bytes).map_err(AuthError::MetadataIoCause)?;
        file.sync_all().map_err(AuthError::MetadataIoCause)?;
        fs::rename(&temporary, &destination).map_err(AuthError::MetadataIoCause)?;
        Ok::<(), AuthError>(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    write_result
}

fn remove_credential(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    let key = profile_key(route_profile)?.to_owned();
    let mut metadata = read_metadata(data_dir)?;
    if metadata
        .profiles
        .get(&key)
        .is_some_and(|profile| profile.provider != provider.key())
    {
        return Err(AuthError::InvalidMetadata);
    }
    metadata.profiles.remove(&key);
    let bytes = serde_json::to_vec(&metadata).map_err(AuthError::SerializeMetadata)?;
    fs::create_dir_all(data_dir).map_err(AuthError::MetadataIoCause)?;
    let destination = metadata_path(data_dir);
    let temporary = data_dir.join(format!(
        ".{AUTH_FILE}.tmp-{}-{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options
            .open(&temporary)
            .map_err(AuthError::MetadataIoCause)?;
        file.write_all(&bytes).map_err(AuthError::MetadataIoCause)?;
        file.sync_all().map_err(AuthError::MetadataIoCause)?;
        fs::rename(&temporary, &destination).map_err(AuthError::MetadataIoCause)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// Run the provider-owned OAuth browser flow, then atomically bind the resulting reference to a
/// route profile. The authorization URL and all tokens are intentionally never printed.
///
/// # Errors
/// Returns a redacted error for Keychain, provider, browser, profile, or metadata failures.
pub async fn login(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    let existing = credential_for(data_dir, provider, route_profile)?;
    let credential = match provider {
        AuthProvider::OpenAi => {
            let sessions = Arc::new(
                OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                    .map_err(|_| AuthError::Provider)?,
            );
            let attempt = sessions
                .begin_sign_in(existing)
                .await
                .map_err(|_| AuthError::Provider)?;
            open_browser(attempt.authorization_url().as_str())?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| AuthError::Provider)?
        }
        AuthProvider::Anthropic => {
            let sessions = Arc::new(
                AnthropicOAuthSessionManager::new_with_lock_root(
                    data_dir.join("oauth-refresh-locks"),
                )
                .map_err(|_| AuthError::Provider)?,
            );
            let reference = existing.unwrap_or_else(|| CredentialRef::from(route_profile));
            let attempt = sessions
                .begin_sign_in(reference.clone())
                .await
                .map_err(|_| AuthError::Provider)?;
            open_browser(attempt.authorization_url().as_str())?;
            sessions
                .complete_sign_in(attempt)
                .await
                .map_err(|_| AuthError::Provider)?;
            reference
        }
    };
    set_credential(data_dir, provider, route_profile, &credential)
}

/// Read local session expiry without refreshing or printing account/token data.
///
/// # Errors
/// Returns a redacted error for Keychain, provider, profile, or metadata failures.
pub async fn status(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<AuthStatus, AuthError> {
    let credential = credential_for(data_dir, provider, route_profile)?;
    let expires_at_unix_seconds = match (provider, credential.as_ref()) {
        (AuthProvider::OpenAi, Some(reference)) => Some(
            OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .session_expires_at(reference)
                .await
                .map_err(|_| AuthError::Provider)?,
        )
        .flatten(),
        (AuthProvider::Anthropic, Some(reference)) => Some(
            AnthropicOAuthSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .session_expires_at(reference)
                .await
                .map_err(|_| AuthError::Provider)?,
        )
        .flatten(),
        (_, None) => None,
    };
    Ok(AuthStatus {
        provider,
        signed_in: expires_at_unix_seconds.is_some(),
        expires_at_unix_seconds,
    })
}

/// Sign out only the selected route profile and remove its opaque local reference.
///
/// # Errors
/// Returns a redacted error for Keychain, provider, profile, or metadata failures.
pub async fn logout(
    data_dir: &Path,
    provider: AuthProvider,
    route_profile: &str,
) -> Result<(), AuthError> {
    let Some(reference) = credential_for(data_dir, provider, route_profile)? else {
        return Ok(());
    };
    match provider {
        AuthProvider::OpenAi => {
            OpenAiSiwcSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .sign_out(&reference)
                .await
                .map_err(|_| AuthError::Provider)?;
        }
        AuthProvider::Anthropic => {
            AnthropicOAuthSessionManager::new_with_lock_root(data_dir.join("oauth-refresh-locks"))
                .map_err(|_| AuthError::Provider)?
                .sign_out(&reference)
                .await
                .map_err(|_| AuthError::Provider)?;
        }
    }
    remove_credential(data_dir, provider, route_profile)
}

fn open_browser(url: &str) -> Result<(), AuthError> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32.exe");
        command.arg("url.dll,FileProtocolHandler");
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    let status = command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| AuthError::Browser)?;
    if status.success() {
        Ok(())
    } else {
        Err(AuthError::Browser)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AuthCommand, AuthError, AuthProvider, credential_for, parse_args, read_metadata,
        set_credential,
    };
    use hull_providers::CredentialRef;

    #[test]
    fn provider_parser_accepts_only_supported_names() {
        assert_eq!(AuthProvider::parse("openai").unwrap(), AuthProvider::OpenAi);
        assert_eq!(
            AuthProvider::parse("anthropic").unwrap(),
            AuthProvider::Anthropic
        );
        assert!(matches!(
            AuthProvider::parse("other"),
            Err(AuthError::UnsupportedProvider)
        ));
    }

    #[test]
    fn auth_command_parser_handles_login_status_logout_and_route_selection() {
        assert_eq!(
            parse_args(&["auth".into(), "login".into(), "openai".into()]).unwrap(),
            AuthCommand::Login {
                provider: AuthProvider::OpenAi,
                route: None,
            }
        );
        assert_eq!(
            parse_args(&[
                "auth".into(),
                "login".into(),
                "anthropic".into(),
                "--route".into(),
                "claude-main".into(),
            ])
            .unwrap(),
            AuthCommand::Login {
                provider: AuthProvider::Anthropic,
                route: Some("claude-main".into()),
            }
        );
        assert_eq!(
            parse_args(&["auth".into(), "status".into()]).unwrap(),
            AuthCommand::Status
        );
        assert!(parse_args(&["auth".into(), "login".into(), "unknown".into()]).is_err());
        assert!(parse_args(&["auth".into(), "status".into(), "openai".into()]).is_err());
    }

    #[test]
    fn auth_metadata_keeps_opaque_refs_per_route_profile() {
        let directory = tempfile::tempdir().unwrap();
        let reference = CredentialRef::from("opaque-client-ref");
        set_credential(
            directory.path(),
            AuthProvider::OpenAi,
            "route-a",
            &reference,
        )
        .unwrap();
        assert_eq!(
            credential_for(directory.path(), AuthProvider::OpenAi, "route-a")
                .unwrap()
                .unwrap()
                .as_str(),
            "opaque-client-ref"
        );
        assert!(credential_for(directory.path(), AuthProvider::Anthropic, "route-a").is_err());
        assert!(
            credential_for(directory.path(), AuthProvider::OpenAi, "route-b")
                .unwrap()
                .is_none()
        );
        let bytes = std::fs::read(directory.path().join("provider-auth.json")).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(!text.contains("access_token"));
        assert!(!text.contains("refresh_token"));
    }

    #[test]
    fn missing_metadata_is_empty_and_unknown_versions_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        assert!(read_metadata(directory.path()).unwrap().profiles.is_empty());
        std::fs::write(
            directory.path().join("provider-auth.json"),
            r#"{"version":9,"profiles":{}}"#,
        )
        .unwrap();
        assert!(matches!(
            read_metadata(directory.path()),
            Err(AuthError::InvalidMetadata)
        ));
    }

    #[test]
    fn malformed_auth_metadata_retains_parse_cause_without_changing_message() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("provider-auth.json"), b"not json").unwrap();

        let Err(error) = read_metadata(directory.path()) else {
            panic!("malformed auth metadata should be rejected");
        };
        assert_eq!(
            error.to_string(),
            "provider authentication metadata is invalid"
        );
        assert!(
            error
                .source()
                .is_some_and(|source| { source.downcast_ref::<serde_json::Error>().is_some() })
        );
    }

    #[test]
    fn auth_metadata_io_retains_cause_without_changing_message() {
        use std::error::Error as _;

        let directory = tempfile::tempdir().unwrap();
        let not_a_directory = directory.path().join("file");
        std::fs::write(&not_a_directory, b"file").unwrap();

        let Err(error) = read_metadata(&not_a_directory) else {
            panic!("a file used as the data directory should fail");
        };
        assert_eq!(
            error.to_string(),
            "could not update provider authentication metadata"
        );
        assert!(
            error
                .source()
                .is_some_and(|source| source.downcast_ref::<std::io::Error>().is_some())
        );
    }
}
