use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use hull_core::ContentHash;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::auth::AuthProvider;
use crate::host_config::initialize_host_provider_routes_unlocked;
use crate::{
    HostProviderConfigError, HostProviderRouteSettings, RouteId, RouteRegistry, Runtime,
    RuntimeError, auth, configured_oauth_profiles, host_provider_routes_path,
    load_host_provider_routes,
};

const DEFAULT_STATE_FILE: &str = "provider-route-default-state.json";
const CONFIG_LOCK_FILE: &str = ".provider-routes.lock";
const MAX_CONFIG_BYTES: usize = 1_048_576;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// A configured Hull-managed OAuth profile the person may explicitly connect.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderConnectionOption {
    pub route_id: RouteId,
    pub provider: AuthProvider,
    pub provider_name: &'static str,
    pub selected: bool,
}

/// Current route configuration facts. Credential metadata does not guarantee provider connectivity
/// or predict whether the next request will succeed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderRecoveryStatus {
    NoRoute,
    CredentialsMissing {
        route_id: RouteId,
        provider: AuthProvider,
        provider_name: &'static str,
    },
    Configured {
        route_id: RouteId,
        provider_name: &'static str,
        has_credential_metadata: bool,
    },
    Unavailable {
        reason: &'static str,
    },
}

/// Outcome after OAuth completes. A configured route still does not guarantee the provider will
/// accept a future request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderConnectOutcome {
    ConfiguredRouteSelected {
        route_id: RouteId,
    },
    ConnectedButNotSelected {
        connected_route: RouteId,
        selected_route: Option<RouteId>,
    },
    ConnectedButProfileChanged {
        connected_route: RouteId,
        selected_route: Option<RouteId>,
    },
    ConnectedButRefreshFailed {
        connected_route: RouteId,
        reason: &'static str,
    },
}

/// Outcome after an explicit OAuth reconnect that does not change the generated default route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderReconnectOutcome {
    SignInCompleted {
        route_id: RouteId,
    },
    SignInCompletedButCredentialMetadataChanged {
        route_id: RouteId,
        selected_route: Option<RouteId>,
    },
    SignInCompletedButSettingsChanged {
        route_id: RouteId,
        selected_route: Option<RouteId>,
    },
    SignInCompletedButRefreshFailed {
        route_id: RouteId,
        reason: &'static str,
    },
}

/// Result of an explicit route selection. Saving and live registry refresh are reported separately.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderRouteSelectionOutcome {
    Selected {
        route_id: RouteId,
    },
    SelectionChanged {
        requested_route: RouteId,
        selected_route: Option<RouteId>,
    },
    SavedButRefreshFailed {
        route_id: RouteId,
        reason: &'static str,
    },
}

#[derive(Debug, Error)]
pub enum ProviderConnectionError {
    #[error(transparent)]
    Authentication(#[from] auth::AuthError),
    #[error(transparent)]
    Configuration(#[from] HostProviderConfigError),
    #[error(
        "The selected provider profile is no longer configured. Refresh provider settings and try again."
    )]
    ProfileUnavailable,
    #[error("Provider route settings could not be updated safely. Refresh and try again.")]
    SafeUpdateUnavailable,
    #[error("Hull is unavailable. Reopen the project and try again.")]
    RuntimeUnavailable,
}

impl ProviderConnectionError {
    /// Whether sign-in stopped because the user declined OAuth consent.
    #[must_use]
    pub fn is_user_cancelled(&self) -> bool {
        matches!(self, Self::Authentication(auth::AuthError::SignInCancelled))
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DefaultMode {
    Generated,
    Explicit,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DefaultState {
    version: u8,
    mode: DefaultMode,
    config_sha256: String,
}

/// Holds the shared cross-process lock for provider route and credential metadata updates.
pub(crate) fn lock_provider_routes(data_dir: &Path) -> std::io::Result<File> {
    fs::create_dir_all(data_dir)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join(CONFIG_LOCK_FILE))?;
    lock.lock()?;
    Ok(lock)
}

impl HostProviderRouteSettings {
    /// Reports configured route facts without claiming that a provider request will succeed.
    #[must_use]
    pub fn provider_recovery_status(&self) -> ProviderRecoveryStatus {
        let Some(route_id) = self.default_route.as_ref() else {
            return ProviderRecoveryStatus::NoRoute;
        };
        let Some(route) = self
            .route_summaries
            .iter()
            .find(|route| &route.id == route_id)
        else {
            return ProviderRecoveryStatus::Unavailable {
                reason: "The selected provider route is unavailable. Refresh provider settings and try again.",
            };
        };
        if let Some(provider) = route.oauth_provider
            && !route.has_credential_metadata
        {
            return ProviderRecoveryStatus::CredentialsMissing {
                route_id: route.id.clone(),
                provider,
                provider_name: route.provider_name,
            };
        }
        ProviderRecoveryStatus::Configured {
            route_id: route.id.clone(),
            provider_name: route.provider_name,
            has_credential_metadata: route.has_credential_metadata,
        }
    }
}

/// Guidance for provider states Hull could not inspect.
pub const PROVIDER_CHECK_FAILED_MESSAGE: &str =
    "Couldn't check your providers. Open Settings > Providers.";

impl Runtime {
    /// Lists configured OAuth connection choices without accessing Keychain or starting login.
    ///
    /// # Errors
    /// Returns an error if the provider route configuration cannot be read or parsed.
    pub fn provider_connection_options(
        &self,
        data_dir: &Path,
    ) -> Result<Vec<ProviderConnectionOption>, ProviderConnectionError> {
        let profiles = profiles_for_connection(data_dir)?;
        let routes = load_host_provider_routes(data_dir)?;
        let selected_route = match self
            .active_host_provider_route_settings()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
        {
            Some(settings) => settings.default_route,
            None => routes.default_route,
        };
        Ok(profiles
            .into_iter()
            .map(|profile| {
                let provider_name = provider_name(profile.provider);
                ProviderConnectionOption {
                    selected: selected_route
                        .as_ref()
                        .is_some_and(|route| route.as_str() == profile.route_id.as_str()),
                    route_id: RouteId::from(profile.route_id.as_str()),
                    provider: profile.provider,
                    provider_name,
                }
            })
            .collect())
    }

    /// Reads the saved credential state for one configured OAuth profile.
    ///
    /// This is a local, read-only observation. It does not refresh credentials or establish that a
    /// future provider request will succeed.
    pub async fn observe_provider_profile_credentials(
        &self,
        data_dir: &Path,
        option: &ProviderConnectionOption,
    ) -> auth::OAuthProfileCredentialObservation {
        auth::observe_oauth_profile_credentials(data_dir, option.provider, option.route_id.as_str())
            .await
    }

    /// Installs host selection metadata into the same snapshot as its routes and adapters.
    ///
    /// # Errors
    /// Returns an error if the route registry lock is unavailable.
    pub fn set_initial_host_provider_route_settings(
        &self,
        settings: HostProviderRouteSettings,
    ) -> Result<(), RuntimeError> {
        let mut registry = self
            .inner
            .route_registry
            .write()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        registry.host_settings = Some(settings);
        Ok(())
    }

    /// Returns the host route snapshot currently used for new admissions.
    ///
    /// # Errors
    /// Returns an error if the route registry lock is unavailable.
    pub fn active_host_provider_route_settings(
        &self,
    ) -> Result<Option<HostProviderRouteSettings>, RuntimeError> {
        Ok(self.route_registry_snapshot()?.host_settings)
    }

    /// Returns the current route configuration and credential-reference state.
    /// This is metadata-backed and does not validate a credential against a provider.
    #[must_use]
    pub fn provider_recovery_status(&self, data_dir: &Path) -> ProviderRecoveryStatus {
        match self.active_host_provider_route_settings() {
            Ok(Some(settings)) => settings.provider_recovery_status(),
            Ok(None) => match load_host_provider_routes(data_dir) {
                Ok(routes) => routes.settings().provider_recovery_status(),
                Err(_) => ProviderRecoveryStatus::Unavailable {
                    reason: PROVIDER_CHECK_FAILED_MESSAGE,
                },
            },
            Err(_) => ProviderRecoveryStatus::Unavailable {
                reason: PROVIDER_CHECK_FAILED_MESSAGE,
            },
        }
    }

    /// Runs the existing provider OAuth flow, then refreshes the in-memory route registry.
    ///
    /// A new generated default follows the provider that was just connected. Markerless legacy
    /// configuration is treated as explicit and is never changed implicitly.
    ///
    /// # Errors
    /// Returns a redacted login or profile error. A post-login configuration refresh problem is
    /// returned as a partial-success outcome because credentials may already be stored.
    pub async fn connect_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<ProviderConnectOutcome, ProviderConnectionError> {
        let profile = profiles_for_connection(data_dir)?
            .into_iter()
            .find(|profile| profile.route_id == route_id.as_str())
            .ok_or(ProviderConnectionError::ProfileUnavailable)?;
        auth::login(data_dir, profile.provider, &profile.route_id).await?;

        match set_default_after_connect(data_dir, &route_id, profile.provider, true) {
            Ok(_) => {}
            Err(ProviderConnectionError::ProfileUnavailable) => {
                let settings = self
                    .refresh_host_provider_routes(data_dir)
                    .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable);
                return match settings {
                    Ok(settings) => Ok(ProviderConnectOutcome::ConnectedButProfileChanged {
                        connected_route: route_id,
                        selected_route: settings.default_route,
                    }),
                    Err(_) => Ok(ProviderConnectOutcome::ConnectedButRefreshFailed {
                        connected_route: route_id,
                        reason: "Provider sign-in completed, but the route profile changed and settings could not be refreshed. Refresh settings and review the provider route.",
                    }),
                };
            }
            Err(_) => {
                return Ok(ProviderConnectOutcome::ConnectedButRefreshFailed {
                    connected_route: route_id,
                    reason: "Provider sign-in completed, but settings could not be refreshed. Refresh settings and retry.",
                });
            }
        }
        let Ok(settings) = self.refresh_host_provider_routes(data_dir) else {
            return Ok(ProviderConnectOutcome::ConnectedButRefreshFailed {
                connected_route: route_id,
                reason: "Provider sign-in completed, but Hull could not refresh. Refresh settings and retry.",
            });
        };
        if settings.default_route.as_ref() == Some(&route_id) {
            Ok(ProviderConnectOutcome::ConfiguredRouteSelected { route_id })
        } else {
            Ok(ProviderConnectOutcome::ConnectedButNotSelected {
                connected_route: route_id,
                selected_route: settings.default_route,
            })
        }
    }

    /// Reconnects an OAuth provider, selecting it only when no default route exists.
    ///
    /// After sign-in, Runtime refreshes its in-memory route snapshot. If the model settings changed
    /// independently while login was in progress, the outcome reports that fact and the current
    /// selected route instead of overwriting those settings. An existing default route is never
    /// changed.
    ///
    /// Reconnect commits its credential mapping only if the metadata revision and route reference
    /// still match the pre-login snapshot. Changed metadata is preserved and reported as partial
    /// success because provider credentials may already have been saved.
    ///
    /// # Errors
    /// Returns a redacted login or profile error. A post-login refresh problem is returned as a
    /// partial-success outcome because credentials may already be stored.
    pub async fn reconnect_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<ProviderReconnectOutcome, ProviderConnectionError> {
        let (profile, before, routes_file_existed) = {
            let _config_lock = lock_provider_routes(data_dir)
                .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
            let routes_file_existed = host_provider_routes_path(data_dir).exists();
            let profile = profiles_for_connection(data_dir)?
                .into_iter()
                .find(|profile| profile.route_id == route_id.as_str())
                .ok_or(ProviderConnectionError::ProfileUnavailable)?;
            let settings = load_host_provider_routes(data_dir)?.settings();
            (profile, settings, routes_file_existed)
        };

        match auth::login(data_dir, profile.provider, &profile.route_id).await {
            Ok(()) => {}
            Err(auth::AuthError::CredentialChanged) => {
                return match self.refresh_host_provider_routes(data_dir) {
                    Ok(settings) => Ok(
                        ProviderReconnectOutcome::SignInCompletedButCredentialMetadataChanged {
                            route_id,
                            selected_route: settings.default_route,
                        },
                    ),
                    Err(_) => Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                        route_id,
                        reason: "Sign-in completed, but provider settings changed and could not be refreshed. Review the selected route.",
                    }),
                };
            }
            Err(error) => return Err(error.into()),
        }

        let Ok(after) = self.refresh_host_provider_routes(data_dir) else {
            return Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id,
                reason: "Sign-in completed, but model options could not be refreshed. Try again.",
            });
        };
        if !same_model_settings(&before, &after) {
            return Ok(
                ProviderReconnectOutcome::SignInCompletedButSettingsChanged {
                    route_id,
                    selected_route: after.default_route,
                },
            );
        }

        let profile_still_matches = after.route_summaries.iter().any(|summary| {
            summary.id == route_id && summary.oauth_provider == Some(profile.provider)
        });
        if routes_file_existed && !profile_still_matches {
            return Ok(
                ProviderReconnectOutcome::SignInCompletedButSettingsChanged {
                    route_id,
                    selected_route: after.default_route,
                },
            );
        }

        if before.default_route.is_none() {
            if set_default_after_connect(
                data_dir,
                &route_id,
                profile.provider,
                !routes_file_existed,
            )
            .is_err()
            {
                return match self.refresh_host_provider_routes(data_dir) {
                    Ok(settings) => Ok(
                        ProviderReconnectOutcome::SignInCompletedButSettingsChanged {
                            route_id,
                            selected_route: settings.default_route,
                        },
                    ),
                    Err(_) => Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                        route_id,
                        reason: "Sign-in completed, but provider settings could not be refreshed. Review the selected route.",
                    }),
                };
            }
            if self.refresh_host_provider_routes(data_dir).is_err() {
                return Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                    route_id,
                    reason: "Sign-in completed, but the selected provider route could not be refreshed. Try again.",
                });
            }
        }
        Ok(ProviderReconnectOutcome::SignInCompleted { route_id })
    }

    /// Signs out only the selected configured OAuth profile without changing route selection.
    ///
    /// Runtime routes are refreshed whether local sign-out succeeds or reports a partial failure,
    /// because provider authentication may already have removed the local credential reference.
    ///
    /// # Errors
    /// Returns a redacted authentication, configuration, profile, or route-refresh error.
    pub async fn logout_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<(), ProviderConnectionError> {
        let profile = profiles_for_connection(data_dir)?
            .into_iter()
            .find(|profile| profile.route_id == route_id.as_str())
            .ok_or(ProviderConnectionError::ProfileUnavailable)?;

        let sign_out_result = auth::logout(data_dir, profile.provider, &profile.route_id).await;
        let refresh_result = self.refresh_host_provider_routes(data_dir);

        if let Err(error) = sign_out_result {
            return Err(error.into());
        }
        refresh_result
            .map(|_| ())
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)
    }

    /// Explicitly selects a connected OAuth route for future generation requests.
    ///
    /// The route and credential reference are revalidated under the shared route-file lock before
    /// settings are changed. Existing requests retain the route and adapter already captured at
    /// admission.
    ///
    /// # Errors
    /// Returns a redacted error when the route is no longer configured, lacks a credential
    /// reference, or cannot be updated without racing another Hull route writer.
    pub fn use_provider_route(
        &self,
        data_dir: &Path,
        route_id: RouteId,
    ) -> Result<ProviderRouteSelectionOutcome, ProviderConnectionError> {
        let profile = profiles_for_connection(data_dir)?
            .into_iter()
            .find(|profile| profile.route_id == route_id.as_str())
            .ok_or(ProviderConnectionError::ProfileUnavailable)?;
        if auth::route_credential_reference(data_dir, profile.provider, &profile.route_id)?
            .is_none()
        {
            return Err(ProviderConnectionError::ProfileUnavailable);
        }
        set_explicit_default(data_dir, &route_id, profile.provider)?;
        match self.refresh_host_provider_routes(data_dir) {
            Ok(settings) if settings.default_route.as_ref() == Some(&route_id) => {
                Ok(ProviderRouteSelectionOutcome::Selected { route_id })
            }
            Ok(settings) => Ok(ProviderRouteSelectionOutcome::SelectionChanged {
                requested_route: route_id,
                selected_route: settings.default_route,
            }),
            Err(_) => Ok(ProviderRouteSelectionOutcome::SavedButRefreshFailed {
                route_id,
                reason: "The route was saved, but Hull could not refresh. Refresh settings and try again.",
            }),
        }
    }

    /// Retries route setup after credentials were saved but the initial route refresh failed.
    ///
    /// This never starts OAuth again. It applies the same guarded default selection as sign-in,
    /// updating only generated defaults and preserving explicit user choices.
    ///
    /// # Errors
    /// Returns an error if the saved profile or credential reference is unavailable, updating the
    /// default route fails, or the host route configuration cannot be refreshed.
    pub fn retry_provider_routes(
        &self,
        data_dir: &Path,
        route_id: &RouteId,
    ) -> Result<HostProviderRouteSettings, ProviderConnectionError> {
        let profile = profiles_for_connection(data_dir)?
            .into_iter()
            .find(|profile| profile.route_id == route_id.as_str())
            .ok_or(ProviderConnectionError::ProfileUnavailable)?;
        if auth::route_credential_reference(data_dir, profile.provider, &profile.route_id)?
            .is_none()
        {
            return Err(ProviderConnectionError::ProfileUnavailable);
        }
        set_default_after_connect(data_dir, &route_id, profile.provider, true)?;
        self.refresh_host_provider_routes(data_dir)
            .map_err(ProviderConnectionError::Configuration)
    }

    /// Reloads host routes atomically for future admissions. Active generations keep their cloned
    /// route and provider adapter snapshots.
    ///
    /// # Errors
    /// Returns an error when configuration is invalid, Runtime is shutting down, or the registry
    /// lock is unavailable.
    pub fn refresh_host_provider_routes(
        &self,
        data_dir: &Path,
    ) -> Result<HostProviderRouteSettings, HostProviderConfigError> {
        let _config_lock = lock_provider_routes(data_dir).map_err(HostProviderConfigError::Read)?;
        let loaded = load_host_provider_routes(data_dir)?;
        let mut registry = RouteRegistry::default();
        for route in loaded.routes.iter().cloned() {
            if registry.routes.insert(route.id.clone(), route).is_some() {
                return Err(HostProviderConfigError::Invalid);
            }
        }
        for provider in loaded.providers.iter().cloned() {
            if registry
                .providers
                .insert(provider.id.clone(), provider)
                .is_some()
            {
                return Err(HostProviderConfigError::Invalid);
            }
        }
        let settings = loaded.settings();
        registry.host_settings = Some(settings.clone());
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        let mut current = self
            .inner
            .route_registry
            .write()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        *current = registry;
        Ok(settings)
    }
}

fn same_model_settings(
    before: &HostProviderRouteSettings,
    after: &HostProviderRouteSettings,
) -> bool {
    before.default_route == after.default_route
        && before.route_source == after.route_source
        && before.request_defaults == after.request_defaults
        && before.configured_routes == after.configured_routes
}

fn profiles_for_connection(
    data_dir: &Path,
) -> Result<Vec<crate::OAuthRouteProfile>, HostProviderConfigError> {
    if host_provider_routes_path(data_dir).exists() {
        return configured_oauth_profiles(data_dir);
    }
    Ok(vec![
        crate::OAuthRouteProfile {
            provider: AuthProvider::OpenAi,
            route_id: "openai_siwc".to_owned(),
        },
        crate::OAuthRouteProfile {
            provider: AuthProvider::Anthropic,
            route_id: "anthropic_subscription_oauth".to_owned(),
        },
    ])
}

fn provider_name(provider: AuthProvider) -> &'static str {
    match provider {
        AuthProvider::OpenAi => "OpenAI",
        AuthProvider::Anthropic => "Anthropic",
    }
}

fn set_default_after_connect(
    data_dir: &Path,
    route_id: &RouteId,
    expected_provider: AuthProvider,
    allow_generated_change: bool,
) -> Result<bool, ProviderConnectionError> {
    let _lock = lock_provider_routes(data_dir)
        .map_err(HostProviderConfigError::Read)
        .map_err(ProviderConnectionError::Configuration)?;
    initialize_host_provider_routes_unlocked(data_dir)
        .map_err(ProviderConnectionError::Configuration)?;
    let path = host_provider_routes_path(data_dir);
    let original = read_config(&path)
        .map_err(HostProviderConfigError::Read)
        .map_err(ProviderConnectionError::Configuration)?;
    let mut value: serde_json::Value = serde_json::from_slice(&original)
        .map_err(HostProviderConfigError::InvalidJson)
        .map_err(ProviderConnectionError::Configuration)?;
    ensure_route_exists(&value, route_id).map_err(ProviderConnectionError::Configuration)?;
    let profile_still_matches = configured_oauth_profiles(data_dir)
        .map_err(ProviderConnectionError::Configuration)?
        .iter()
        .any(|profile| {
            profile.provider == expected_provider && profile.route_id == route_id.as_str()
        });
    if !profile_still_matches {
        return Err(ProviderConnectionError::ProfileUnavailable);
    }
    let generated_default = is_generated_for(&original, data_dir);
    let current_default = value
        .get("default_route")
        .and_then(serde_json::Value::as_str);
    if current_default.is_some() && !(allow_generated_change && generated_default) {
        return Ok(false);
    }
    set_default(&mut value, route_id).map_err(ProviderConnectionError::Configuration)?;
    let updated = serde_json::to_vec_pretty(&value)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    let mode = if generated_default {
        DefaultMode::Generated
    } else {
        DefaultMode::Explicit
    };
    write_default_state(data_dir, mode, &updated)
        .map_err(HostProviderConfigError::Read)
        .map_err(ProviderConnectionError::Configuration)?;
    atomic_replace_if_unchanged(&path, &original, &updated)
        .map_err(HostProviderConfigError::Read)
        .map_err(ProviderConnectionError::Configuration)?;
    Ok(true)
}

fn set_explicit_default(
    data_dir: &Path,
    route_id: &RouteId,
    expected_provider: AuthProvider,
) -> Result<(), ProviderConnectionError> {
    let _lock = lock_provider_routes(data_dir)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    let profile = configured_oauth_profiles(data_dir)?
        .into_iter()
        .find(|profile| {
            profile.provider == expected_provider && profile.route_id == route_id.as_str()
        })
        .ok_or(ProviderConnectionError::ProfileUnavailable)?;
    if auth::route_credential_reference(data_dir, profile.provider, &profile.route_id)?.is_none() {
        return Err(ProviderConnectionError::ProfileUnavailable);
    }
    let path = host_provider_routes_path(data_dir);
    let original =
        read_config(&path).map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    let mut value: serde_json::Value = serde_json::from_slice(&original)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    ensure_route_exists(&value, route_id)
        .map_err(|_| ProviderConnectionError::ProfileUnavailable)?;
    set_default(&mut value, route_id)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    let updated = serde_json::to_vec_pretty(&value)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    write_default_state(data_dir, DefaultMode::Explicit, &updated)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
    atomic_replace_if_unchanged(&path, &original, &updated)
        .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)
}

pub(crate) fn mark_generated_default_state(
    data_dir: &Path,
    contents: &[u8],
) -> std::io::Result<()> {
    write_default_state(data_dir, DefaultMode::Generated, contents)
}

fn is_generated_for(contents: &[u8], data_dir: &Path) -> bool {
    let state = fs::read(data_dir.join(DEFAULT_STATE_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<DefaultState>(&bytes).ok());
    state.is_some_and(|state| {
        state.version == 1
            && state.mode == DefaultMode::Generated
            && state.config_sha256 == ContentHash::sha256(contents).as_str()
    })
}

fn write_default_state(data_dir: &Path, mode: DefaultMode, contents: &[u8]) -> std::io::Result<()> {
    let state = DefaultState {
        version: 1,
        mode,
        config_sha256: ContentHash::sha256(contents).as_str().to_owned(),
    };
    let bytes = serde_json::to_vec(&state).map_err(std::io::Error::other)?;
    atomic_replace(&data_dir.join(DEFAULT_STATE_FILE), &bytes)
}

fn ensure_route_exists(
    value: &serde_json::Value,
    route_id: &RouteId,
) -> Result<(), HostProviderConfigError> {
    let routes = value
        .get("routes")
        .and_then(serde_json::Value::as_array)
        .ok_or(HostProviderConfigError::Invalid)?;
    if routes
        .iter()
        .any(|route| route.get("id").and_then(serde_json::Value::as_str) == Some(route_id.as_str()))
    {
        Ok(())
    } else {
        Err(HostProviderConfigError::Invalid)
    }
}

fn set_default(
    value: &mut serde_json::Value,
    route_id: &RouteId,
) -> Result<(), HostProviderConfigError> {
    let object = value
        .as_object_mut()
        .ok_or(HostProviderConfigError::Invalid)?;
    object.insert(
        "default_route".to_owned(),
        serde_json::Value::String(route_id.as_str().to_owned()),
    );
    Ok(())
}

fn read_config(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "provider route configuration exceeds the size limit",
        ));
    }
    Ok(bytes)
}

fn atomic_replace_if_unchanged(
    path: &Path,
    expected: &[u8],
    contents: &[u8],
) -> std::io::Result<()> {
    let current = read_config(path)?;
    if current != expected {
        return Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "provider route settings changed during update",
        ));
    }
    atomic_replace(path, contents)
}

fn atomic_replace(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "route config has no parent",
        )
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "route config name is invalid",
            )
        })?;
    let temporary = loop {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{file_name}.{}.{sequence}.tmp",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
                    let _ = fs::remove_file(&candidate);
                    return Err(error);
                }
                break candidate;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(temporary);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_preserves_generated_defaults_and_explicit_selection() {
        let directory = tempfile::tempdir().unwrap();
        crate::initialize_host_provider_routes(directory.path()).unwrap();
        let path = host_provider_routes_path(directory.path());
        let original = fs::read(&path).unwrap();
        assert!(is_generated_for(&original, directory.path()));

        let anthropic = RouteId::from("anthropic_subscription_oauth");
        assert!(
            set_default_after_connect(directory.path(), &anthropic, AuthProvider::Anthropic, true,)
                .unwrap()
        );
        assert_eq!(
            load_host_provider_routes(directory.path())
                .unwrap()
                .default_route,
            Some(anthropic.clone())
        );

        let generated = fs::read(&path).unwrap();
        mark_generated_default_state(directory.path(), &generated).unwrap();
        let openai = RouteId::from("openai_siwc");
        assert!(
            !set_default_after_connect(directory.path(), &openai, AuthProvider::OpenAi, false,)
                .unwrap()
        );
        assert_eq!(
            load_host_provider_routes(directory.path())
                .unwrap()
                .default_route,
            Some(anthropic.clone())
        );

        let mut edited: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edited["default_route"] = serde_json::Value::String("openai_siwc".to_owned());
        let edited_bytes = serde_json::to_vec_pretty(&edited).unwrap();
        fs::write(&path, &edited_bytes).unwrap();
        assert!(!is_generated_for(&edited_bytes, directory.path()));

        assert!(
            !set_default_after_connect(
                directory.path(),
                &anthropic,
                AuthProvider::Anthropic,
                true,
            )
            .unwrap()
        );
        assert_eq!(
            load_host_provider_routes(directory.path())
                .unwrap()
                .default_route,
            Some(openai.clone())
        );
    }

    #[test]
    fn first_sign_in_initializes_routes_and_selects_connected_provider() {
        let directory = tempfile::tempdir().unwrap();
        let path = host_provider_routes_path(directory.path());
        assert!(!path.exists());

        let anthropic = RouteId::from("anthropic_subscription_oauth");
        assert!(
            set_default_after_connect(directory.path(), &anthropic, AuthProvider::Anthropic, true,)
                .unwrap()
        );

        let routes = load_host_provider_routes(directory.path()).unwrap();
        assert_eq!(routes.default_route, Some(anthropic));
        assert!(
            routes
                .routes
                .iter()
                .any(|route| route.id.as_str() == "anthropic_subscription_oauth")
        );
    }

    #[test]
    fn stale_default_provenance_never_authorizes_generated_overwrite() {
        let directory = tempfile::tempdir().unwrap();
        let original = br#"{"default_route":"openai_siwc","routes":[]}"#;
        write_default_state(directory.path(), DefaultMode::Generated, original).unwrap();
        assert!(is_generated_for(original, directory.path()));
        assert!(!is_generated_for(
            br#"{"default_route":"custom","routes":[]}"#,
            directory.path()
        ));
    }

    #[tokio::test]
    async fn refresh_replaces_the_authoritative_route_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        crate::initialize_host_provider_routes(&data_dir).unwrap();
        let runtime = Runtime::new_with_tools(
            crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
        .unwrap();

        let first = runtime.refresh_host_provider_routes(&data_dir).unwrap();
        let mut config: serde_json::Value =
            serde_json::from_slice(&fs::read(host_provider_routes_path(&data_dir)).unwrap())
                .unwrap();
        config["default_route"] =
            serde_json::Value::String("anthropic_subscription_oauth".to_owned());
        fs::write(
            host_provider_routes_path(&data_dir),
            serde_json::to_vec_pretty(&config).unwrap(),
        )
        .unwrap();

        let refreshed = runtime.refresh_host_provider_routes(&data_dir).unwrap();

        assert_ne!(first.default_route, refreshed.default_route);
        assert_eq!(
            runtime
                .active_host_provider_route_settings()
                .unwrap()
                .and_then(|settings| settings.default_route),
            refreshed.default_route
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[test]
    fn route_update_refuses_config_bytes_changed_before_replace() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("provider-routes.json");
        fs::write(&path, b"original").unwrap();
        fs::write(&path, b"external edit").unwrap();

        let error = atomic_replace_if_unchanged(&path, b"original", b"new config").unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(fs::read(path).unwrap(), b"external edit");
    }

    #[test]
    fn missing_or_invalid_default_provenance_is_legacy_explicit() {
        let directory = tempfile::tempdir().unwrap();
        assert!(!is_generated_for(b"{}", directory.path()));
        fs::write(directory.path().join(DEFAULT_STATE_FILE), b"not json").unwrap();
        assert!(!is_generated_for(b"{}", directory.path()));
    }
}
