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

struct PartialToolThenTransientProvider {
    calls: Arc<AtomicUsize>,
}

impl Provider for PartialToolThenTransientProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let events = if invocation == 0 {
                let provider_call_id = ProviderCallId::new("partial-call").unwrap();
                vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "echo".into(),
                        arguments: serde_json::json!({"text": "hello"}),
                    }),
                    Err(ProviderError::Transient),
                ]
            } else {
                vec![
                    Ok(ProviderEvent::TextDelta("fallback response".into())),
                    Ok(ProviderEvent::Completed),
                ]
            };
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn route_fallback_does_not_replay_a_partial_tool_call_after_stream_error() {
    let root = tempfile::tempdir().unwrap();
    let provider_id = ProviderId::from("scripted");
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let adapter: Arc<dyn Provider> = Arc::new(PartialToolThenTransientProvider {
        calls: provider_calls.clone(),
    });
    let capabilities = || RouteCapabilities {
        required: BTreeSet::from([Capability::Streaming]).into(),
        available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
    };
    let primary_route = RouteId::from("primary-route");
    let fallback_route = RouteId::from("fallback-route");
    let make_route = |id: RouteId| {
        Route::new(
            id,
            provider_id.clone(),
            "https://example.invalid",
            "test-model",
            None,
            capabilities(),
        )
    };
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![
            make_route(primary_route.clone()),
            make_route(fallback_route.clone()),
        ],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".into(),
            adapter,
        }],
    )
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(RuntimeCommand::GenerateRoutes {
            command_id: CommandId::new(),
            run: RunId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            routes: vec![
                (AttemptId::new(), primary_route),
                (AttemptId::new(), fallback_route),
            ],
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "call echo".into(),
                }],
            )],
            max_output_tokens: Some(64),
        })
        .await;

    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Transient))
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn provider_failure_is_persisted_without_a_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(root.path(), Arc::new(FailingProvider));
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
async fn replay_of_failed_generate_surfaces_the_persisted_failure() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(root.path(), Arc::new(FailingProvider));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;

    let command = || {
        generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "retry must not hide failure",
            Some(16),
        )
    };

    assert!(matches!(
        runtime.submit(command()).await,
        Err(RuntimeError::Provider(ProviderError::Transient))
    ));
    assert!(matches!(
        runtime.submit(command()).await,
        Err(RuntimeError::PreviousRunFailed)
    ));
}

#[tokio::test]
async fn incomplete_provider_event_preserves_reported_usage_without_transcript() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime_with(root.path(), Arc::new(IncompleteProvider));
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
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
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
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    let after = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(after, before);
}

#[tokio::test]
async fn refreshed_route_source_rejects_generation_before_dispatch_or_run_creation() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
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
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);
    let after = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(after, before);
}
