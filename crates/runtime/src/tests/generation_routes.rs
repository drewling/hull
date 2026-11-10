use super::*;
use crate::is_route_fallback_error;

#[test]
fn max_tokens_failure_is_eligible_for_effect_free_route_fallback() {
    assert!(is_route_fallback_error(&RuntimeError::Provider(
        ProviderError::MaxTokens {
            max_output_tokens: 256,
        }
    )));
    assert!(!is_route_fallback_error(&RuntimeError::Provider(
        ProviderError::ContextWindowExceeded
    )));
}

#[tokio::test]
async fn provider_failure_is_persisted_without_a_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![vec![Err(
            ProviderError::Transient,
        )]])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: Vec::new(),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Transient))
    ));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: RunState::Failed,
            ..
        } if event_run == run
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::UsageRecorded { ref usage, .. }
            if usage.run == run && usage.status == UsageStatus::Unknown
    )));
    assert!(events.events.iter().any(|event| matches!(
        &event.event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            state: AttemptState::Failed,
            failure_detail: Some(detail),
            ..
        } if *event_run == run
            && detail == "The provider could not complete the request. Try again in a moment."
    )));
    assert!(!events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider::new(vec![with_usage(
            vec![Ok(ProviderEvent::Incomplete)],
            7,
            3,
        )])),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run,
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: Vec::new(),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: RunState::Failed,
            ..
        } if event_run == run
    )));
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::UsageRecorded { ref usage, .. }
            if usage.run == run
                && usage.status == UsageStatus::ProviderReported
                && usage.tokens.is_some_and(|tokens| {
                    tokens.input == 7 && tokens.output == 3
                })
    )));
    assert!(!events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn unconfigured_route_is_rejected_before_provider_dispatch_or_run_creation() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let before = runtime.snapshot(project).await.unwrap().cursor;
    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("not-configured"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: Vec::new(),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await;
    assert!(matches!(result, Err(RuntimeError::UnknownRoute)));
    assert_eq!(provider.request_count(), 0);
    let after = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(after, before);
}

#[tokio::test]
async fn refreshed_route_source_rejects_generation_before_dispatch_or_run_creation() {
    let root = tempfile::tempdir().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![durable_answer()]));
    let runtime = test_runtime_with(root.path(), provider.clone());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let before = runtime.snapshot(project).await.unwrap().cursor;
    let old_source = SourceRevision::new(
        ProjectRelativePath::new("routes.toml").unwrap(),
        ContentHash::sha256(b"old route settings"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes.toml").unwrap(),
                ContentHash::sha256(b"refreshed route settings"),
            )),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: old_source,
            messages: Vec::new(),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await;

    assert!(matches!(
        result,
        Err(RuntimeError::ProviderRouteSettingsChanged)
    ));
    assert_eq!(provider.request_count(), 0);
    let after = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(after, before);
}
