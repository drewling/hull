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
        auth::login(
            data_dir,
            profile.provider,
            &profile.route_id,
            import_claude_code,
        )
        .await?;
        let Ok(_guard) = self.inner.provider_config_writes.lock() else {
            return Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id,
                reason: "Sign-in completed, but settings could not be updated. Refresh settings and try again.",
            });
        };
        let default_is_configured = load_host_provider_routes(data_dir).is_ok_and(|routes| {
            matches!(
                routes.settings().provider_recovery_status(),
                ProviderRecoveryStatus::Configured { .. }
            )
        });
        let selected = default_is_configured || select_connected_route(data_dir, &route_id).is_ok();
        if !selected || self.refresh_host_provider_routes_locked(data_dir).is_err() {
            return Ok(ProviderReconnectOutcome::SignInCompletedButRefreshFailed {
                route_id,
                reason: "Sign-in completed, but settings could not be updated. Refresh settings and try again.",
            });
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
    ) -> Result<HostProviderRouteSettings, ProviderConnectionError> {
        let _guard = self
            .inner
            .provider_config_writes
            .lock()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        select_connected_route(data_dir, route_id)?;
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
) -> Result<(), ProviderConnectionError> {
    let profile = find_profile(data_dir, route_id)?;
    if auth::route_credential_reference(data_dir, profile.provider, &profile.route_id)?.is_none() {
        return Err(ProviderConnectionError::ProfileUnavailable);
    }
    let routes = load_host_provider_routes(data_dir)?;
    if !matches!(
        routes.settings().provider_recovery_status(),
        ProviderRecoveryStatus::Configured { .. }
    ) {
        set_default_route(data_dir, route_id).map_err(ProviderConnectionError::Configuration)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_provider_routes_path;
    use std::fs;

    #[test]
    fn signed_out_alias_recovers_through_its_base_profile() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(host_provider_routes_path(directory.path()), r#"{"default_route":"alias","routes":[{"id":"base","provider_id":"openai-base","provider":"openai","endpoint":"https://api.openai.com/v1","model":"test-base","auth":"openai_siwc"},{"id":"alias","provider_id":"openai-alias","provider":"openai","endpoint":"https://api.openai.com/v1","model":"test-other","auth":"openai_siwc","credential_route":"base"}]}"#).unwrap();
        let auth = directory.path().join("provider-auth.json");
        fs::write(&auth, r#"{"version":1,"profiles":{"base":{"provider":"openai","credential_ref":"opaque-ref"}}}"#).unwrap();
        let before = load_host_provider_routes(directory.path())
            .unwrap()
            .settings();
        assert!(matches!(
            before.provider_recovery_status(),
            ProviderRecoveryStatus::Configured { .. }
        ));
        fs::remove_file(auth).unwrap();
        let after = load_host_provider_routes(directory.path())
            .unwrap()
            .settings();
        assert!(
            matches!(after.provider_recovery_status(), ProviderRecoveryStatus::CredentialsMissing { route_id, .. } if route_id == RouteId::from("base"))
        );
        let profiles = configured_oauth_profiles(directory.path()).unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].route_id, "base");
    }

    #[tokio::test]
    async fn route_retry_keeps_unrelated_provider_config_edits() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        initialize_host_provider_routes(&data_dir).unwrap();
        let path = host_provider_routes_path(&data_dir);
        let mut edited: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        edited["routes"][0]["model"] = serde_json::Value::String("edited-model".to_owned());
        fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();
        fs::write(
            data_dir.join("provider-auth.json"),
            r#"{"version":1,"profiles":{"anthropic_subscription_oauth":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#,
        )
        .unwrap();
        let runtime = Runtime::new_with_tools(
            crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();

        let anthropic = RouteId::from("anthropic_subscription_oauth");
        let settings = runtime
            .retry_provider_routes(&data_dir, &anthropic)
            .unwrap();

        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(settings.default_route, Some(anthropic));
        assert_eq!(saved["routes"][0]["model"], "edited-model");
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    async fn concurrent_fixture(
        directory: &std::path::Path,
    ) -> (
        Runtime,
        std::path::PathBuf,
        HostProviderRouteSettings,
        hull_core::ProjectId,
        hull_core::SeatId,
    ) {
        let data_dir = directory.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let document = serde_json::json!({"default_route":"unusable","routes":[
            {"id":"base","provider_id":"openai-base","provider":"openai","endpoint":"https://api.openai.com/v1","model":hull_providers::DEFAULT_OPENAI_MODEL},
            {"id":"anthropic","provider_id":"anthropic-base","provider":"anthropic","endpoint":"https://api.anthropic.com","model":hull_providers::DEFAULT_ANTHROPIC_MODEL,"auth":"anthropic_subscription_oauth"},
            {"id":"unusable","provider_id":"anthropic-unavailable","provider":"anthropic","endpoint":"https://api.anthropic.com","model":hull_providers::DEFAULT_ANTHROPIC_MODEL,"auth":"anthropic_subscription_oauth"}
        ]});
        fs::write(
            host_provider_routes_path(&data_dir),
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        fs::write(data_dir.join("provider-auth.json"), r#"{"version":1,"profiles":{"anthropic":{"provider":"anthropic","credential_ref":"opaque-ref"}}}"#).unwrap();
        let runtime = Runtime::new_with_tools(
            crate::Store::open(directory.join("store.sqlite")).unwrap(),
            directory.join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();
        let settings = runtime.refresh_host_provider_routes(&data_dir).unwrap();
        let project = hull_core::ProjectId::new();
        let seat = hull_core::SeatId::new();
        runtime
            .create_project(
                hull_core::CommandId::new(),
                project,
                "Concurrent".into(),
                directory.to_path_buf(),
            )
            .await
            .unwrap();
        runtime
            .create_seat(
                hull_core::CommandId::new(),
                project,
                seat,
                "Builder".into(),
                "worker".into(),
            )
            .await
            .unwrap();
        (runtime, data_dir, settings, project, seat)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn concurrent_catalog_and_retry_default_writes_preserve_both_changes() {
        let directory = tempfile::tempdir().unwrap();
        let (runtime, data_dir, settings, project, seat) =
            concurrent_fixture(directory.path()).await;
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = runtime.clone();
        let guard_thread = std::thread::spawn(move || {
            let _guard = holder.inner.provider_config_writes.lock().unwrap();
            ready_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let catalog_runtime = runtime.clone();
        let catalog_dir = data_dir.clone();
        let catalog = tokio::spawn(async move {
            catalog_runtime
                .request_catalog_model_change(
                    &catalog_dir,
                    crate::CatalogModelRequest {
                        project: Some(project),
                        seat,
                        expected_revision: 0,
                        source_route: RouteId::from("base"),
                        model: hull_providers::models_for_provider("openai")
                            .nth(1)
                            .unwrap()
                            .id
                            .to_owned(),
                        route_source: settings.route_source.unwrap(),
                    },
                )
                .await
        });
        tokio::task::yield_now().await;
        let default_runtime = runtime.clone();
        let default_dir = data_dir.clone();
        let change_default = tokio::task::spawn_blocking(move || {
            default_runtime.retry_provider_routes(&default_dir, &RouteId::from("anthropic"))
        });
        release_tx.send(()).unwrap();
        guard_thread.join().unwrap();
        catalog.await.unwrap().unwrap();
        change_default.await.unwrap().unwrap();
        let settings = runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap();
        assert_eq!(settings.default_route, Some(RouteId::from("anthropic")));
        assert_eq!(settings.route_summaries.len(), 4);
        let selection = runtime.seat_model_selection(project, seat).await.unwrap();
        assert!(
            matches!(selection.current_route, crate::SeatModelRouteStatus::Configured { ref model, .. } if model == hull_providers::models_for_provider("openai").nth(1).unwrap().id)
        );
        runtime.shutdown(crate::ShutdownMode::Drain).await.unwrap();
    }

    #[tokio::test]
    async fn refresh_replaces_the_authoritative_route_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = directory.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        initialize_host_provider_routes(&data_dir).unwrap();
        let runtime = Runtime::new_with_tools(
            crate::Store::open(directory.path().join("store.sqlite")).unwrap(),
            directory.path().join("artifacts"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
        )
        .unwrap();

        let first = runtime.refresh_host_provider_routes(&data_dir).unwrap();
        set_default_route(&data_dir, &RouteId::from("anthropic_subscription_oauth")).unwrap();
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
}
