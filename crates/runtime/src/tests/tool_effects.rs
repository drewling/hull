use super::*;

#[tokio::test]
async fn traversal_project_write_is_rejected_before_any_effect_or_file_change() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            tool_name: "project.write_file",
            arguments: serde_json::json!({
                "path": "../outside.txt",
                "content": "must not escape",
                "expected_hash": null
            }),
            fragment:
                r#"{"path":"../outside.txt","content":"must not escape","expected_hash":null}"#
                    .into(),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "write outside",
            Some(64),
        ))
        .await;
    assert!(
        result.is_ok(),
        "invalid arguments are returned as a tool error"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_tool_arguments"))
        })
    }));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    assert!(!project_root.parent().unwrap().join("outside.txt").exists());
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectIntent {
            run: event_run,
            tool_name: ref name,
            ..
        } if event_run == run && name == "project.write_file"
    )));
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::FileWriteIntent { .. }
    )));
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::FileWriteSettled { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn malformed_tool_argument_fragments_never_create_an_effect() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: calls.clone(),
            saw_tool_result: saw_result,
            tool_name: "echo",
            arguments: serde_json::json!({"text": "hello"}),
            fragment: "{".into(),
        }),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "malformed tool arguments",
            Some(32),
        ))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
    )));
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::ToolCallNotDispatched { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn tool_schema_min_length_is_enforced_before_effect_intent() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string", "minLength": 3}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_tool_result.clone(),
            tool_name: "echo",
            arguments: serde_json::json!({"text": ""}),
            fragment: r#"{"text":""}"#.into(),
        }),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "invoke with invalid schema value",
            Some(32),
        ))
        .await;
    assert!(result.is_ok());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_tool_result.load(Ordering::SeqCst));
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
    )));
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::ToolCallNotDispatched {
            run: event_run,
            attempt: event_attempt,
            category: hull_core::ToolActivityCategory::Other,
            outcome: hull_core::ToolCallNoDispatchOutcome::Error,
            ..
        } if event_run == run && event_attempt == attempt
    )));
}

struct UnknownToolProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_error: Arc<AtomicBool>,
}

impl Provider for UnknownToolProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let call_index = self.calls.fetch_add(1, Ordering::SeqCst);
        let saw_tool_error = self.saw_tool_error.clone();
        Box::pin(async move {
            if call_index > 0 {
                saw_tool_error.store(
                    request.messages().iter().any(|message| {
                        message.content().iter().any(|block| matches!(
                            block,
                            ContentBlock::ToolResult(result)
                                if matches!(result.outcome(), ToolOutcome::Error { code, message }
                                    if code == "tool_unavailable"
                                        && message.contains("echo")
                                        && !message.contains("unregistered_tool"))
                        ))
                    }),
                    Ordering::SeqCst,
                );
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("recovered".to_owned())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let provider_call_id = ProviderCallId::new("unknown-tool-call").unwrap();
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: "unregistered_tool".to_owned(),
                }),
                Ok(ProviderEvent::ToolCallNotRequested { index: 0 }),
                Ok(ProviderEvent::ToolCallArgumentsDelta {
                    index: 0,
                    fragment: "{}".to_owned(),
                }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: "unregistered_tool".to_owned(),
                    arguments: serde_json::json!({}),
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
async fn unknown_tool_call_returns_error_and_continues_without_an_effect_intent() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_error = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(UnknownToolProvider {
            calls: provider_calls.clone(),
            saw_tool_error: saw_tool_error.clone(),
        }),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: Arc::new(AtomicUsize::new(0)),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "call an unavailable tool",
            Some(32),
        ))
        .await;
    assert!(result.is_ok());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_tool_error.load(Ordering::SeqCst));

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let unknown_call = events
        .iter()
        .find_map(|event| match event.event {
            hull_core::DomainEvent::ToolCallNotDispatched {
                run: event_run,
                attempt: event_attempt,
                call,
                category: hull_core::ToolActivityCategory::Other,
                outcome: hull_core::ToolCallNoDispatchOutcome::Error,
            } if event_run == run && event_attempt == attempt => Some(call),
            _ => None,
        })
        .expect("unknown tool no-dispatch event is present");
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent { call, .. } if call == unknown_call
    )));
}

#[tokio::test]
async fn duplicate_provider_call_ids_reject_the_complete_proposal_set_before_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let project = ProjectId::new();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(DuplicateNativeIdProvider {
            calls: provider_calls.clone(),
        }),
        vec![ToolRegistration::new(Arc::new(EchoTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "ambiguous native IDs",
            Some(32),
        ))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::Provider(ProviderError::Protocol))
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(!events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectIntent { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn cancelled_tool_after_dispatch_is_persisted_as_uncertain() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result,
            tool_name: "echo",
            arguments: serde_json::json!({"text": "hello"}),
            fragment: r#"{"text":"hello"}"#.into(),
        }),
        vec![ToolRegistration::new(Arc::new(CancelledTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
        }))],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "invoke tool",
            Some(32),
        ))
        .await;
    assert!(matches!(result, Err(RuntimeError::EffectOutcomeUncertain)));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::EffectSettled {
            outcome: ToolOutcome::Unknown { .. },
            ..
        }
    )));
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: RunState::Uncertain,
        } if event_run == run
    )));
}

#[tokio::test]
async fn failed_start_attempt_is_terminalized_releases_owner_and_keeps_seat() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let scope = Scope::new(project, None, None).unwrap();
    let failed_run = RunId::new();
    let failed_attempt = AttemptId::new();
    let holder = format!("hull-runtime:{failed_run}");
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let expires_at =
        Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let admission = runtime
        .store_call(move |store| {
            store.admit_generate(
                CommandId::new(),
                &GeneratePayloadHashV1(ContentHash::sha256(b"admitted-generate")),
                failed_run,
                failed_attempt,
                task,
                &scope,
                vec![source],
                seat,
                &holder,
                expires_at,
            )
        })
        .await;
    let admission = admission.unwrap();
    assert!(admission.newly_admitted);

    runtime
        .cleanup_failed_attempt_admission(
            project,
            failed_run,
            failed_attempt,
            admission.context.owner,
            format!("hull-runtime:{failed_run}"),
        )
        .await
        .unwrap();

    let after_failure = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert_eq!(
        after_failure.seats.len(),
        1,
        "failed start admission keeps the project's native seat"
    );

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|envelope| matches!(
        envelope.event,
        hull_core::DomainEvent::RunTransitioned {
            run,
            state: RunState::Failed,
        } if run == failed_run
    )));

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "following run",
            Some(16),
        ))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
