use std::path::Path;

use thiserror::Error;

use crate::auth::AuthProvider;
use crate::host_config::set_default_route;
use crate::{
    HostProviderConfigError, HostProviderRouteSettings, RouteId, RouteRegistry, Runtime,
    RuntimeError, auth, configured_oauth_profiles, initialize_host_provider_routes,
    load_host_provider_routes,
};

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

/// Outcome after an explicit OAuth reconnect that does not change the selected route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderReconnectOutcome {
    SignInCompleted {
        route_id: RouteId,
    },
    SignInCompletedButRefreshFailed {
        route_id: RouteId,
        initial_default: Option<RouteId>,
        reason: &'static str,
    },
}

#[derive(Debug, Error)]
pub enum ProviderConnectionError {
    #[error(transparent)]
    Authentication(#[from] auth::AuthError),
    #[error("could not update provider authentication metadata")]
    MetadataSave {
        provider: AuthProvider,
        credential: hull_providers::CredentialRef,
        initial_default: Option<RouteId>,
        #[source]
        source: Box<auth::AuthError>,
    },
    #[error(transparent)]
    Configuration(#[from] HostProviderConfigError),
    #[error(
        "The selected provider profile is no longer configured. Refresh provider settings and try again."
    )]
    ProfileUnavailable,
    #[error("Provider settings could not be updated safely. Refresh and try again.")]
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

impl HostProviderRouteSettings {
    /// Reports configured route facts without claiming that a provider request will succeed.
    #[must_use]
    pub fn provider_recovery_status(&self) -> ProviderRecoveryStatus {
        if self.provider_config_unavailable {
            return ProviderRecoveryStatus::Unavailable {
                reason: PROVIDER_CHECK_FAILED_MESSAGE,
            };
        }
        let Some(route_id) = self.default_route.as_ref() else {
            return ProviderRecoveryStatus::NoRoute;
        };
        let Some(route) = self
            .route_summaries
            .iter()
            .find(|route| &route.id == route_id)
        else {
            return ProviderRecoveryStatus::Unavailable {
                reason: "The selected model is unavailable. Refresh provider settings and try again.",
            };
        };
        if let Some(provider) = route.oauth_provider
            && !route.has_credential_metadata
        {
            return ProviderRecoveryStatus::CredentialsMissing {
                route_id: route
                    .credential_route
                    .clone()
                    .unwrap_or_else(|| route.id.clone()),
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
        let has_default = settings.default_route.is_some();
        registry.host_settings = Some(settings);
        drop(registry);
        if has_default && tokio::runtime::Handle::try_current().is_ok() {
            self.resume_away_triage();
        }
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

    /// Reconnects an OAuth provider and selects it only when the host default is unusable.
    /// Re-sign-in preserves any usable existing default.
    ///
    /// # Errors
    /// Returns a redacted login or profile error. A post-login refresh problem is returned as a
    /// partial-success outcome because credentials may already be stored.
    pub async fn reconnect_provider(
        &self,
        data_dir: &Path,
        route_id: RouteId,
        import_claude_code: bool,
    ) -> Result<ProviderReconnectOutcome, ProviderConnectionError> {
        let profile = find_profile(data_dir, &route_id)?;
        let initial_default = load_host_provider_routes(data_dir)?
            .settings()
            .default_route;
        if let Err(error) = auth::login(
            data_dir,
            profile.provider,
            &profile.route_id,
            import_claude_code,
        )
        .await
        {
            return Err(match error {
                auth::AuthError::MetadataSave {
                    provider,
                    credential,
                    source,
                } => ProviderConnectionError::MetadataSave {
                    provider,
                    credential,
                    initial_default,
                    source,
                },
                error => ProviderConnectionError::Authentication(error),
            });
        }
        Ok(self.finish_provider_connection(data_dir, route_id, initial_default))
    }

    fn finish_provider_connection(
        &self,
        data_dir: &Path,
        route_id: RouteId,
        initial_default: Option<RouteId>,
    ) -> ProviderReconnectOutcome {
        let updated = (|| {
            self.invalidate_catalog_refusal(&route_id).ok()?;
            let _guard = self.inner.provider_config_writes.lock().ok()?;
            let routes = load_host_provider_routes(data_dir).ok()?;
            select_connected_route(
                data_dir,
                &route_id,
                routes.settings().default_route == initial_default,
            )
            .ok()?;
            self.refresh_host_provider_routes_locked(data_dir).ok()?;
            Some(())
        })();
        if updated.is_some() {
            ProviderReconnectOutcome::SignInCompleted { route_id }
        } else {
            ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id,
                initial_default,
                reason: "Provider settings could not be updated.",
            }
        }
    }

    /// Retries only the metadata write for a previously completed sign-in.
    ///
    /// # Errors
    /// Returns an error if the profile changed, Runtime is shutting down, or the write fails.
    pub async fn retry_provider_metadata(
        &self,
        data_dir: &Path,
        route_id: &RouteId,
        retry: (AuthProvider, hull_providers::CredentialRef, Option<RouteId>),
    ) -> Result<ProviderReconnectOutcome, ProviderConnectionError> {
        let (provider, credential, initial_default) = retry;
        let _operation = self
            .begin_public_operation()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?;
        let profile = find_profile(data_dir, route_id)?;
        if profile.provider != provider {
            return Err(ProviderConnectionError::ProfileUnavailable);
        }
        auth::set_credential_async(data_dir, provider, &profile.route_id, &credential).await?;
        Ok(self.finish_provider_connection(data_dir, route_id.clone(), initial_default))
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
        let profile = find_profile(data_dir, &route_id)?;
        let sign_out_result = auth::logout(data_dir, profile.provider, &profile.route_id).await;
        let _guard = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let refresh_result = self.refresh_host_provider_routes_locked(data_dir);
        sign_out_result?;
        refresh_result
            .map(|_| ())
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)
    }

    /// Retries route setup after credentials were saved but the initial route refresh failed.
    /// This never starts OAuth again.
    ///
    /// # Errors
    /// Returns an error if the saved profile or credential reference is unavailable, updating the
    /// default route fails, or the host route configuration cannot be refreshed.
    pub fn retry_provider_routes(
        &self,
        data_dir: &Path,
        route_id: &RouteId,
        initial_default: Option<RouteId>,
    ) -> Result<HostProviderRouteSettings, ProviderConnectionError> {
        let _guard = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let current_default = load_host_provider_routes(data_dir)?
            .settings()
            .default_route;
        select_connected_route(data_dir, route_id, current_default == initial_default)?;
        self.refresh_host_provider_routes_locked(data_dir)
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
        let _guard = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        self.refresh_host_provider_routes_locked(data_dir)
    }

    fn refresh_host_provider_routes_locked(
        &self,
        data_dir: &Path,
    ) -> Result<HostProviderRouteSettings, HostProviderConfigError> {
        let _operation = self
            .begin_public_operation()
            .map_err(HostProviderConfigError::Runtime)?;
        self.refresh_host_provider_routes_admitted(data_dir)
    }

    pub(crate) fn refresh_host_provider_routes_admitted(
        &self,
        data_dir: &Path,
    ) -> Result<HostProviderRouteSettings, HostProviderConfigError> {
        let loaded = load_host_provider_routes(data_dir)?;
        let mut registry = RouteRegistry::default();
        registry.catalog_identities = loaded.catalog_identities.iter().cloned().collect();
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
        self.inner
            .catalog_refusals
            .lock()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?
            .retain(|(known, _)| {
                registry
                    .catalog_identities
                    .values()
                    .any(|identity| identity == known)
            });
        registry.host_settings = Some(settings.clone());
        let mut current = self
            .inner
            .route_registry
            .write()
            .map_err(|_| HostProviderConfigError::Runtime(RuntimeError::StoreWorkerFailed))?;
        *current = registry;
        drop(current);
        self.inner.routine_scheduler_changed.notify_one();
        if settings.default_route.is_some() && tokio::runtime::Handle::try_current().is_ok() {
            self.resume_away_triage();
        }
        Ok(settings)
    }
}

fn profiles_for_connection(
    data_dir: &Path,
) -> Result<Vec<crate::OAuthRouteProfile>, HostProviderConfigError> {
    initialize_host_provider_routes(data_dir)?;
    configured_oauth_profiles(data_dir)
}

fn find_profile(
    data_dir: &Path,
    route_id: &RouteId,
) -> Result<crate::OAuthRouteProfile, ProviderConnectionError> {
    profiles_for_connection(data_dir)?
        .into_iter()
        .find(|profile| profile.route_id == route_id.as_str())
        .ok_or(ProviderConnectionError::ProfileUnavailable)
}

fn provider_name(provider: AuthProvider) -> &'static str {
    match provider {
        AuthProvider::OpenAi => "OpenAI",
        AuthProvider::Anthropic => "Anthropic",
    }
}

fn select_connected_route(
    data_dir: &Path,
    route_id: &RouteId,
    may_select: bool,
) -> Result<(), ProviderConnectionError> {
    let profile = find_profile(data_dir, route_id)?;
    if auth::route_credential_reference(data_dir, profile.provider, &profile.route_id)?.is_none() {
        return Err(ProviderConnectionError::ProfileUnavailable);
    }
    let routes = load_host_provider_routes(data_dir)?;
    if may_select
        && !matches!(
            routes.settings().provider_recovery_status(),
            ProviderRecoveryStatus::Configured { .. }
        )
    {
        set_default_route(data_dir, route_id).map_err(ProviderConnectionError::Configuration)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
