use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// One saved reconnect; stale or consumed receipts cannot clear catalog refusals.
#[derive(Clone)]
pub struct ProviderReconnectReceipt(Arc<ReconnectReceipt>);

pub(super) struct PendingReconnect {
    data_dir: std::path::PathBuf,
    route_id: RouteId,
    provider: AuthProvider,
    pub(super) initial_default: Option<RouteId>,
    pub(super) auth: auth::AuthReceipt,
    key: crate::seat_model::CatalogKey,
    gate: Arc<crate::seat_model::CatalogGate>,
    denial: Option<crate::seat_model::CatalogDenial>,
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
    denial: Option<crate::seat_model::CatalogDenial>,
    consumed: AtomicBool,
}
impl PendingReconnect {
    pub(super) fn saved(
        self,
        credential: hull_providers::CredentialRef,
    ) -> ProviderReconnectReceipt {
        ProviderReconnectReceipt(Arc::new(ReconnectReceipt {
            data_dir: self.data_dir,
            route_id: self.route_id,
            provider: self.provider,
            credential,
            initial_default: self.initial_default,
            auth: self.auth,
            key: self.key,
            gate: self.gate,
            denial: self.denial,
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

impl Runtime {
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

    pub(super) async fn begin_reconnect(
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
                    denial: std::sync::Mutex::new(None),
                    recent: std::sync::Mutex::new(None),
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
        let denial = *gate
            .denial
            .lock()
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        let credential_denied = self
            .catalog_credential_denied(&key)
            .map_err(|_| ProviderConnectionError::SafeUpdateUnavailable)?;
        drop(admission);
        if credential_denied {
            return Err(ProviderConnectionError::SafeUpdateUnavailable);
        }
        Ok(PendingReconnect {
            data_dir: data_dir.to_owned(),
            route_id,
            provider: profile.provider,
            initial_default,
            auth,
            key,
            gate,
            denial,
        })
    }

    pub(super) async fn finish_provider_connection(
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
                let mut denial = receipt.0.gate.denial.lock().ok()?;
                if receipt.0.consumed.load(Ordering::Acquire) || *denial != receipt.0.denial {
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
                *denial = None;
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
}
