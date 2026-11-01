use super::*;
use crate::auth::{AuthProvider, OAuthCredentialObservationState};

fn missing_session(
    provider: AuthProvider,
    route_id: String,
) -> crate::auth::OAuthProfileCredentialObservation {
    crate::auth::OAuthProfileCredentialObservation {
        route_id,
        provider,
        observed_at_unix_seconds: 42,
        state: OAuthCredentialObservationState::NoSavedSession,
    }
}

fn route_settings(oauth_provider: Option<AuthProvider>) -> HostProviderRouteSettings {
    let route_id = RouteId::from("scripted-route");
    let source = SourceRevision::new(
        ProjectRelativePath::new("host/provider-routes.json").unwrap(),
        ContentHash::sha256(b"credential observation fixture"),
    );
    HostProviderRouteSettings {
        default_route: Some(route_id.clone()),
        route_source: Some(source),
        configured_routes: vec![route_id.clone()],
        route_summaries: vec![ConfiguredRouteSummary {
            id: route_id,
            provider_id: "scripted".to_owned(),
            model: "fixture-model".to_owned(),
            provider_name: "Scripted",
            oauth_provider,
            has_credential_metadata: true,
        }],
        ..HostProviderRouteSettings::default()
    }
}





#[tokio::test]
async fn non_oauth_route_is_unknown_instead_of_inferred_signed_out_or_ready() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    runtime
        .set_initial_host_provider_route_settings(route_settings(None))
        .unwrap();

    let observation = runtime
        .observe_seat_model_credentials(root.path(), project, seat)
        .await
        .unwrap();

    assert!(matches!(
        observation.status,
        SeatModelCredentialStatus::Unknown {
            reason: SeatModelCredentialUnknownReason::UnsupportedAuth { ref provider_id }
        } if provider_id == "scripted"
    ));
}

#[tokio::test]
async fn unavailable_route_is_reported_without_inspecting_credentials() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings::default())
        .unwrap();

    let observation = runtime
        .observe_seat_model_credentials(root.path(), project, seat)
        .await
        .unwrap();

    assert_eq!(
        observation.status,
        SeatModelCredentialStatus::RouteUnavailable {
            reason: SeatModelUnavailableReason::HostRouteSettingsUnavailable,
        }
    );
}



#[tokio::test]
async fn route_configuration_change_discards_local_credential_observation() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    let settings = route_settings(Some(AuthProvider::OpenAi));
    let original_source = settings.route_source.clone();
    runtime
        .set_initial_host_provider_route_settings(settings.clone())
        .unwrap();

    let inspection_runtime = &runtime;
    let observation = runtime
        .observe_seat_credentials_with(project, seat, |provider, route_id| async move {
            let mut changed = settings;
            changed.route_source = Some(SourceRevision::new(
                ProjectRelativePath::new("host/provider-routes.json").unwrap(),
                ContentHash::sha256(b"changed during local inspection"),
            ));
            inspection_runtime
                .set_initial_host_provider_route_settings(changed)
                .unwrap();
            missing_session(provider, route_id)
        })
        .await
        .unwrap();

    assert_eq!(
        observation.status,
        SeatModelCredentialStatus::StaleRouteConfiguration
    );
    assert_eq!(observation.route_source, original_source);
    assert_eq!(observation.observed_at_unix_seconds, 42);
}
