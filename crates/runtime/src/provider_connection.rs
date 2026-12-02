use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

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

/// One saved reconnect; stale or consumed receipts cannot clear catalog refusals.
#[derive(Clone)]
pub struct ProviderReconnectReceipt(Arc<ReconnectReceipt>);

struct PendingReconnect {
    data_dir: std::path::PathBuf,
    route_id: RouteId,
    provider: AuthProvider,
    initial_default: Option<RouteId>,
    auth: auth::AuthReceipt,
    key: crate::seat_model::CatalogKey,
    gate: Arc<crate::seat_model::CatalogGate>,
    refused: bool,
}

struct ReconnectReceipt {
    data_dir: std::path::PathBuf,
    route_id: RouteId,
    provider: AuthProvider,
    credential: hull_providers::CredentialRef,
    initial_default: Option<RouteId>,
    auth: auth::AuthReceipt,
    key: crate::seat_model::CatalogKey,
    gate: Arc<crate::seat_model::CatalogGate>,
    refused: bool,
    consumed: AtomicBool,
}
impl PendingReconnect {
    fn saved(self, credential: hull_providers::CredentialRef) -> ProviderReconnectReceipt {
        ProviderReconnectReceipt(Arc::new(ReconnectReceipt {
            data_dir: self.data_dir,
            route_id: self.route_id,
            provider: self.provider,
            credential,
            initial_default: self.initial_default,
            auth: self.auth,
            key: self.key,
            gate: self.gate,
            refused: self.refused,
            consumed: AtomicBool::new(false),
        }))
    }
}

impl std::fmt::Debug for ProviderReconnectReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProviderReconnectReceipt([REDACTED])")
    }
}
impl PartialEq for ProviderReconnectReceipt {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ProviderReconnectReceipt {}

/// Outcome after an explicit OAuth reconnect that does not change the selected route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderReconnectOutcome {
    SignInCompleted {
        route_id: RouteId,
        reset_picker: bool,
    },
    SignInCompletedButRefreshFailed {
        route_id: RouteId,
        receipt: ProviderReconnectReceipt,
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
        receipt: ProviderReconnectReceipt,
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
        let pending = self.begin_reconnect(data_dir, route_id, &profile).await?;
        let (credential, metadata_error) = match auth::login_with_receipt(
            data_dir,
            profile.provider,
            &profile.route_id,
            import_claude_code,
            &pending.auth,
        )
        .await
        {
            Ok(credential) => (credential, None),
            Err(auth::AuthError::MetadataSave {
                credential, source, ..
            }) => (credential, Some(source)),
            Err(error) => return Err(ProviderConnectionError::Authentication(error)),
        };
        let receipt = pending.saved(credential.clone());
        if let Some(source) = metadata_error {
            return Err(ProviderConnectionError::MetadataSave {
                provider: profile.provider,
                credential,
                receipt,
                source,
            });
        }
        Ok(self.finish_provider_connection(data_dir, receipt).await)
    }

    async fn begin_reconnect(
        &self,
        data_dir: &Path,
        route_id: RouteId,
        profile: &crate::OAuthRouteProfile,
    ) -> Result<PendingReconnect, ProviderConnectionError> {
        let initial_default = load_host_provider_routes(data_dir)?
            .settings()
            .default_route;
        let auth = auth::begin_auth_receipt(data_dir, &profile.route_id)?;
        let registry = self
            .route_registry_snapshot()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let key = crate::seat_model::catalog_key(&registry, &route_id)
            .ok_or(ProviderConnectionError::ProfileUnavailable)?;
        let gate = {
            let mut gates = self
                .inner
                .catalog_refusals
                .lock()
                .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
            if let Some((_, gate)) = gates.iter().find(|(known, _)| known == &key) {
                gate.clone()
            } else {
                let gate = Arc::new(crate::seat_model::CatalogGate {
                    admission: Arc::new(tokio::sync::Semaphore::new(1)),
                    refused: AtomicBool::new(false),
                });
                gates.push((key.clone(), gate.clone()));
                gate
            }
        };
        let admission = gate
            .admission
            .acquire()
            .await
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let refused = gate.refused.load(Ordering::Acquire);
        drop(admission);
        Ok(PendingReconnect {
            data_dir: data_dir.to_owned(),
            route_id,
            provider: profile.provider,
            initial_default,
            auth,
            key,
            gate,
            refused,
        })
    }

    async fn finish_provider_connection(
        &self,
        data_dir: &Path,
        receipt: ProviderReconnectReceipt,
    ) -> ProviderReconnectOutcome {
        let route_id = receipt.0.route_id.clone();
        match self.retry_saved_reconnect(data_dir, &receipt).await {
            Ok(reset_picker) => ProviderReconnectOutcome::SignInCompleted {
                route_id,
                reset_picker,
            },
            Err(_) => ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id,
                receipt,
                reason: "Provider settings could not be updated.",
            },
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
        receipt: ProviderReconnectReceipt,
    ) -> Result<ProviderReconnectOutcome, ProviderConnectionError> {
        let _operation = self
            .begin_public_operation()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?;
        let profile = find_profile(data_dir, route_id)?;
        if profile.provider != receipt.0.provider || *route_id != receipt.0.route_id {
            return Err(ProviderConnectionError::ProfileUnavailable);
        }
        auth::set_credential_async(
            data_dir,
            profile.provider,
            &profile.route_id,
            &receipt.0.credential,
            &receipt.0.auth,
        )
        .await?;
        Ok(self.finish_provider_connection(data_dir, receipt).await)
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

    /// Completes a saved reconnect without repeating sign-in or credential writes.
    ///
    /// # Errors
    /// Returns an error if the receipt is stale, already consumed, or the refresh fails.
    pub async fn retry_saved_reconnect(
        &self,
        data_dir: &Path,
        receipt: &ProviderReconnectReceipt,
    ) -> Result<bool, ProviderConnectionError> {
        if data_dir != receipt.0.data_dir {
            return Err(ProviderConnectionError::ProfileUnavailable);
        }
        let operation = self
            .begin_public_operation()
            .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?;
        let admission = receipt
            .0
            .gate
            .admission
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let runtime = self.clone();
        let data_dir = data_dir.to_owned();
        let receipt = receipt.clone();
        tokio::task::spawn_blocking(move || {
            let _operation = operation;
            let _admission = admission;
            runtime.commit_saved_reconnect(&data_dir, &receipt)
        })
        .await
        .map_err(|_| ProviderConnectionError::RuntimeUnavailable)?
    }

    fn commit_saved_reconnect(
        &self,
        data_dir: &Path,
        receipt: &ProviderReconnectReceipt,
    ) -> Result<bool, ProviderConnectionError> {
        let _guard = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        auth::with_saved_receipt(
            &receipt.0.auth,
            receipt.0.provider,
            &receipt.0.credential,
            || {
                let before = self.route_registry_snapshot().ok()?;
                let key = crate::seat_model::catalog_key(&before, &receipt.0.route_id)?;
                if key != receipt.0.key
                    && !receipt
                        .0
                        .key
                        .matches_saved_transition(&key, &receipt.0.credential)
                {
                    return None;
                }
                if receipt.0.consumed.load(Ordering::Acquire)
                    || receipt.0.gate.refused.load(Ordering::Acquire) != receipt.0.refused
                {
                    return None;
                }
                self.retry_provider_routes_locked(
                    data_dir,
                    &receipt.0.route_id,
                    receipt.0.initial_default.clone(),
                )
                .ok()?;
                let after = self.route_registry_snapshot().ok()?;
                let key = crate::seat_model::catalog_key(&after, &receipt.0.route_id)?;
                if !receipt
                    .0
                    .key
                    .matches_saved_transition(&key, &receipt.0.credential)
                {
                    return None;
                }
                receipt.0.consumed.store(true, Ordering::Release);
                receipt.0.gate.refused.store(false, Ordering::Release);
                Some(key == receipt.0.key)
            },
        )
        .ok_or(ProviderConnectionError::SafeUpdateUnavailable)
    }

    pub(crate) fn retry_provider_routes_locked(
        &self,
        data_dir: &Path,
        route_id: &RouteId,
        initial_default: Option<RouteId>,
    ) -> Result<HostProviderRouteSettings, ProviderConnectionError> {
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
        let mut registry = RouteRegistry {
            catalog_identities: loaded.catalog_identities.iter().cloned().collect(),
            ..RouteRegistry::default()
        };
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
