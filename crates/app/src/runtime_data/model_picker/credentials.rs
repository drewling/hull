//! Local session observations are informational, never model-admission authority.
use hull_runtime::{
    HostProviderRouteSettings, SeatModelCredentialObservation, SeatModelCredentialStatus,
    SeatModelSelectionView, auth::OAuthCredentialObservationState,
};

pub(super) fn notice(
    observation: Result<&SeatModelCredentialObservation, &String>,
    selection: &SeatModelSelectionView,
    settings: &HostProviderRouteSettings,
) -> String {
    let Ok(observation) = observation else {
        return "Local session: Unknown (lookup unavailable)".to_owned();
    };
    let target = selection
        .selection
        .pending
        .as_ref()
        .unwrap_or(&selection.selection.current);
    if observation.selection_revision != selection.selection.revision
        || &observation.effective_target != target
        || observation.route_source != settings.route_source
        || observation.is_pending != selection.selection.pending.is_some()
    {
        return "Local session: Unknown (selection or configuration changed)".to_owned();
    }
    let status = match &observation.status {
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::NoSavedSession,
        ) => "No saved OAuth session found",
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::SavedSession {
                access_token_expired: true,
                ..
            },
        ) => "Saved OAuth session found; access token expired",
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::SavedSession { .. },
        ) => "Saved OAuth session found; provider access not verified",
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::LookupUnavailable { .. }
            | OAuthCredentialObservationState::Uninspectable { .. },
        ) => "Unknown (local lookup unavailable)",
        SeatModelCredentialStatus::Unknown { .. } => {
            "Unknown (authentication cannot be inspected locally)"
        }
        SeatModelCredentialStatus::RouteUnavailable { .. } => "Unknown (saved route unavailable)",
        SeatModelCredentialStatus::StaleSelection
        | SeatModelCredentialStatus::StaleRouteConfiguration => {
            "Unknown (selection or configuration changed)"
        }
    };
    let scope = if observation.is_pending {
        "Next-turn local session"
    } else {
        "Local session"
    };
    format!("{scope}: {status}. Checked locally when this menu opened.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hull_core::{ProjectId, SeatId, SeatModelSelection, SeatModelTarget};
    use hull_runtime::{
        SeatModelCredentialUnknownReason, SeatModelRouteStatus, SeatModelUnavailableReason,
    };

    #[test]
    fn stale_or_unsupported_session_observation_stays_unknown() {
        let selection = SeatModelSelectionView {
            selection: SeatModelSelection {
                project: ProjectId::new(),
                seat: SeatId::new(),
                revision: 2,
                current: SeatModelTarget::HostDefault,
                pending: None,
                outcome: None,
            },
            current_route: SeatModelRouteStatus::Unavailable {
                reason: SeatModelUnavailableReason::NoHostDefault,
            },
            pending_route: None,
        };
        let settings = HostProviderRouteSettings::default();
        let mut observation = SeatModelCredentialObservation {
            selection_revision: 1,
            effective_target: SeatModelTarget::HostDefault,
            is_pending: false,
            route: None,
            route_source: None,
            observed_at_unix_seconds: 1,
            status: SeatModelCredentialStatus::OAuthProfile(
                OAuthCredentialObservationState::SavedSession {
                    access_token_expires_at_unix_seconds: 2,
                    access_token_expired: false,
                },
            ),
        };
        assert!(notice(Ok(&observation), &selection, &settings).contains("Unknown"));
        observation.selection_revision = 2;
        let saved = notice(Ok(&observation), &selection, &settings);
        assert!(saved.contains("provider access not verified"));
        observation.status = SeatModelCredentialStatus::Unknown {
            reason: SeatModelCredentialUnknownReason::UnsupportedAuth {
                provider_id: "custom".to_owned(),
            },
        };
        assert!(notice(Ok(&observation), &selection, &settings).contains("Unknown"));
        observation.status = SeatModelCredentialStatus::StaleRouteConfiguration;
        assert!(notice(Ok(&observation), &selection, &settings).contains("Unknown"));
    }
}
