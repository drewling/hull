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
async fn finishing_active_generation_keeps_pending_route_observation_current() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(GatedProvider {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let settings = route_settings(Some(AuthProvider::OpenAi));
    let target = SeatModelTarget::Explicit(
        SeatModelRoute::new("scripted-route", settings.route_source.clone().unwrap()).unwrap(),
    );
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();
    let runner = runtime.clone();
    let generation = tokio::spawn(async move {
        runner
            .generate_with_seat_model_selection(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                vec![Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text { text: "hi".into() }],
                )],
                Some(32),
                None,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let selected = runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, target.clone())
        .await
        .unwrap();
    assert_eq!(selected.selection.pending, Some(target.clone()));

    let observation = runtime
        .observe_seat_credentials_with(project, seat, |provider, route_id| async move {
            release.notify_one();
            tokio::time::timeout(Duration::from_secs(5), generation)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            missing_session(provider, route_id)
        })
        .await
        .unwrap();

    assert!(observation.is_pending);
    assert_eq!(observation.effective_target, target);
    assert_eq!(
        observation.status,
        SeatModelCredentialStatus::OAuthProfile(OAuthCredentialObservationState::NoSavedSession)
    );
    let current = runtime
        .seat_model_selection(project, seat)
        .await
        .unwrap()
        .selection;
    assert_eq!(current.current, SeatModelTarget::HostDefault);
    assert_eq!(current.pending, Some(target));
    assert_eq!(current.revision, observation.selection_revision);
    assert_eq!(
        current.outcome,
        Some(hull_core::SeatModelSelectionOutcome::Pending)
    );
}

#[tokio::test]
async fn observes_missing_oauth_session_for_effective_next_admission_route() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    runtime
        .set_initial_host_provider_route_settings(route_settings(Some(AuthProvider::OpenAi)))
        .unwrap();

    let observation = runtime
        .observe_seat_model_credentials(root.path(), project, seat)
        .await
        .unwrap();

    assert_eq!(observation.effective_target, SeatModelTarget::HostDefault);
    assert!(!observation.is_pending);
    assert_eq!(observation.route_source, route_settings(None).route_source);
    assert!(matches!(
        observation.status,
        SeatModelCredentialStatus::OAuthProfile(OAuthCredentialObservationState::NoSavedSession)
    ));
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
async fn selection_revision_change_discards_observation_even_when_target_returns_to_original() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    create_project_and_task(&runtime, project, seat, TaskId::new()).await;
    let settings = route_settings(Some(AuthProvider::OpenAi));
    let source = settings.route_source.clone().unwrap();
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();

    let inspection_runtime = &runtime;
    let observation = runtime
        .observe_seat_credentials_with(project, seat, |provider, route_id| async move {
            let target =
                SeatModelTarget::Explicit(SeatModelRoute::new("scripted-route", source).unwrap());
            inspection_runtime
                .request_seat_model_change(CommandId::new(), project, seat, 0, target)
                .await
                .unwrap();
            inspection_runtime
                .request_seat_model_change(
                    CommandId::new(),
                    project,
                    seat,
                    1,
                    SeatModelTarget::HostDefault,
                )
                .await
                .unwrap();
            missing_session(provider, route_id)
        })
        .await
        .unwrap();

    assert_eq!(
        observation.status,
        SeatModelCredentialStatus::StaleSelection
    );
    assert_eq!(observation.selection_revision, 0);
    assert_eq!(observation.effective_target, SeatModelTarget::HostDefault);
    assert_eq!(
        runtime
            .seat_model_selection(project, seat)
            .await
            .unwrap()
            .selection
            .revision,
        2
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
