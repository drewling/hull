use crate::{
    ConfiguredRouteSummary, Runtime, RuntimeError, SeatModelRouteStatus,
    SeatModelUnavailableReason,
    auth::{
        AuthProvider, OAuthCredentialObservationState, OAuthProfileCredentialObservation,
        observe_oauth_profile_credentials,
    },
};
use hull_core::{ProjectId, SeatId, SeatModelTarget, SourceRevision};
use hull_providers::RouteId;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Point-in-time local credential observation for the route a seat will use on its next admission.
///
/// This is not proof of provider acceptance, session usability, or future authorization. OAuth
/// inspection is performed only when this explicit method is called. Pending selection is reported
/// separately so callers can label it as applying after the current turn.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelCredentialObservation {
    pub selection_revision: u64,
    pub effective_target: SeatModelTarget,
    pub is_pending: bool,
    pub route: Option<SeatModelCredentialRoute>,
    pub route_source: Option<SourceRevision>,
    pub observed_at_unix_seconds: u64,
    pub status: SeatModelCredentialStatus,
}

/// Non-secret provider/model identity for the observed route.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SeatModelCredentialRoute {
    pub route_id: RouteId,
    pub provider_id: String,
    pub provider_name: String,
    pub model: String,
}

impl From<&ConfiguredRouteSummary> for SeatModelCredentialRoute {
    fn from(summary: &ConfiguredRouteSummary) -> Self {
        Self {
            route_id: summary.id.clone(),
            provider_id: summary.provider_id.clone(),
            provider_name: summary.provider_name.to_owned(),
            model: summary.model.clone(),
        }
    }
}

/// Safe result of inspecting the effective route's local credential configuration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatModelCredentialStatus {
    /// OAuth profile state was locally observed. Presence does not mean the provider will accept it.
    OAuthProfile(OAuthCredentialObservationState),
    /// Local auth state cannot be observed for this route, so it is neither signed out nor ready.
    Unknown {
        reason: SeatModelCredentialUnknownReason,
    },
    /// The saved target cannot currently be resolved from host route configuration.
    RouteUnavailable { reason: SeatModelUnavailableReason },
    /// Selection changed while local credential inspection was in progress.
    StaleSelection,
    /// Host route configuration changed while local credential inspection was in progress.
    StaleRouteConfiguration,
}

/// Safe reason a route's credential state is unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SeatModelCredentialUnknownReason {
    UnsupportedAuth { provider_id: String },
    RouteMetadataUnavailable,
}

impl Runtime {
    /// Observe local OAuth credential metadata for a seat's effective next-admission route.
    ///
    /// This performs no network request or credential refresh. For unsupported authentication
    /// types it returns an explicit `Unknown` status, never an inferred signed-out or ready state. The result
    /// is rechecked against the seat selection and host route source after inspection and marked
    /// stale if either changed. Active runs retain their already-admitted route and are unaffected.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down, the Store cannot read the seat selection, or
    /// the route registry snapshot is unavailable.
    pub async fn observe_seat_model_credentials(
        &self,
        data_dir: &Path,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
    ) -> Result<SeatModelCredentialObservation, RuntimeError> {
        self.observe_seat_credentials_with(project.into(), seat, |provider, route_id| async move {
            observe_oauth_profile_credentials(data_dir, provider, &route_id).await
        })
        .await
    }

    pub(super) async fn observe_seat_credentials_with<F, Fut>(
        &self,
        project: impl Into<Option<ProjectId>>,
        seat: SeatId,
        inspect: F,
    ) -> Result<SeatModelCredentialObservation, RuntimeError>
    where
        F: FnOnce(AuthProvider, String) -> Fut,
        Fut: std::future::Future<Output = OAuthProfileCredentialObservation>,
    {
        let _operation = self.begin_public_operation()?;
        let project = project.into();
        let registry = self.route_registry_snapshot()?;
        let selection = self
            .load_pinned_seat_model(project, seat, &registry)
            .await?;
        let target = selection
            .pending
            .clone()
            .unwrap_or_else(|| selection.current.clone());
        let is_pending = selection.pending.is_some();
        let route_source = registry
            .host_settings
            .as_ref()
            .and_then(|settings| settings.route_source.clone());

        let initial_route_status = super::seat_model::resolve_target_status(&registry, &target);
        let route_id = match &initial_route_status {
            SeatModelRouteStatus::Configured { route_id, .. } => Some(route_id.clone()),
            SeatModelRouteStatus::Unavailable { .. } => None,
        };
        let route = route_id.as_ref().and_then(|route_id| {
            registry.host_settings.as_ref().and_then(|settings| {
                settings
                    .route_summaries
                    .iter()
                    .find(|summary| &summary.id == route_id)
                    .cloned()
            })
        });

        let mut observed_at = unix_time_seconds();
        let status = match (&initial_route_status, route.as_ref()) {
            (SeatModelRouteStatus::Unavailable { reason }, _) => {
                SeatModelCredentialStatus::RouteUnavailable { reason: *reason }
            }
            (_, Some(route)) => match route.oauth_provider {
                Some(provider) => {
                    let profile = route.credential_route.as_ref().unwrap_or(&route.id);
                    let observation = inspect(provider, profile.as_str().to_owned()).await;
                    observed_at = observation.observed_at_unix_seconds;
                    SeatModelCredentialStatus::OAuthProfile(observation.state)
                }
                None => SeatModelCredentialStatus::Unknown {
                    reason: SeatModelCredentialUnknownReason::UnsupportedAuth {
                        provider_id: route.provider_id.clone(),
                    },
                },
            },
            _ => SeatModelCredentialStatus::Unknown {
                reason: SeatModelCredentialUnknownReason::RouteMetadataUnavailable,
            },
        };

        let mut observation = SeatModelCredentialObservation {
            selection_revision: selection.revision,
            effective_target: target.clone(),
            is_pending,
            route: route.as_ref().map(SeatModelCredentialRoute::from),
            route_source: route_source.clone(),
            observed_at_unix_seconds: observed_at,
            status,
        };
        let latest_selection = self
            .store_call(move |store| store.seat_model_selection(project, seat))
            .await?;
        if latest_selection.revision != selection.revision
            || latest_selection
                .pending
                .unwrap_or_else(|| latest_selection.current.clone())
                != target
        {
            observation.status = SeatModelCredentialStatus::StaleSelection;
            return Ok(observation);
        }

        let latest_registry = self.route_registry_snapshot()?;
        let latest_route_source = latest_registry
            .host_settings
            .as_ref()
            .and_then(|settings| settings.route_source.clone());
        let latest_route = match &latest_registry.host_settings {
            Some(settings) => route_id.as_ref().and_then(|route_id| {
                settings
                    .route_summaries
                    .iter()
                    .find(|summary| &summary.id == route_id)
                    .cloned()
            }),
            None => None,
        };
        let latest_route_status =
            super::seat_model::resolve_target_status(&latest_registry, &target);
        if latest_route_source != route_source
            || latest_route != route
            || initial_route_status != latest_route_status
        {
            observation.status = SeatModelCredentialStatus::StaleRouteConfiguration;
        }

        Ok(observation)
    }
}

fn unix_time_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}
