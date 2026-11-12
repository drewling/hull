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
        ) => "No saved sign-in",
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::SavedSession { .. },
        ) => "Signed in",
        SeatModelCredentialStatus::OAuthProfile(
            OAuthCredentialObservationState::LookupUnavailable { .. }
            | OAuthCredentialObservationState::Uninspectable { .. },
        ) => "Unknown (local lookup unavailable)",
        SeatModelCredentialStatus::Unknown { .. } => {
            "Unknown (authentication cannot be inspected locally)"
        }
        SeatModelCredentialStatus::RouteUnavailable { .. } => "Unknown (saved model unavailable)",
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
