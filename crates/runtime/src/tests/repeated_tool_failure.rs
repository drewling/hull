use super::*;

struct ScriptedToolProvider {
    calls: Arc<AtomicUsize>,
    observed_messages: Arc<std::sync::Mutex<Vec<Vec<Message>>>>,
    targets: Vec<&'static str>,
}

impl Provider for ScriptedToolProvider {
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
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        self.observed_messages
            .lock()
            .unwrap()
            .push(request.messages().to_vec());
        let Some(target) = self.targets.get(invocation).copied() else {
            return Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("completed".to_owned())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        };
        let Some(tool) = request.tools().iter().find(|tool| tool.name == "flaky") else {
            return Box::pin(async { Err(ProviderError::Transient) });
        };
        let name = tool.name.clone();
        let arguments = serde_json::json!({"target": target});
        let index = 0;
        let provider_call_id = ProviderCallId::new(format!("scripted-tool-{invocation}"))
            .expect("fixture call ID is valid");
        let events = vec![
            Ok(ProviderEvent::ToolCallStarted {
                index,
                provider_call_id: provider_call_id.clone(),
                name: name.clone(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta {
                index,
                fragment: arguments.to_string(),
            }),
            Ok(ProviderEvent::ToolCallComplete {
                index,
                provider_call_id,
                name,
                arguments,
            }),
            Ok(ProviderEvent::Completed),
        ];
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

struct LoopTestTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
    succeeds: bool,
}

fn failure_targets(stop_after_repeated_block: bool) -> Vec<&'static str> {
    let mut targets = (0..9)
        .map(|invocation| {
            if invocation % 2 == 0 {
                "same-item"
            } else {
                "different-item"
            }
        })
        .collect::<Vec<_>>();
    targets.push("same-item");
    targets.push(if stop_after_repeated_block {
        "same-item"
    } else {
        "different-item"
    });
    targets
}

fn loop_test_tool(calls: Arc<AtomicUsize>, succeeds: bool) -> ToolRegistration {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"target": {"type": "string"}},
        "required": ["target"],
        "additionalProperties": false
    });
    ToolRegistration::new(Arc::new(LoopTestTool {
        schema: ToolSchema {
            name: "flaky".to_owned(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
            schema,
        },
        calls,
        succeeds,
    }))
}

fn assert_repeated_failure_messages(messages: &[Vec<Message>]) -> hull_core::ToolCallId {
    assert!(messages[5].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("LOOP_PROTECTION_WARNING")
                        && text.contains("failed three times")
            )
        })
    }));
    let loop_call_id = messages[10]
        .iter()
        .flat_map(Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "loop_detected") =>
            {
                assert!(result.effect_id().is_none());
                Some(result.call_id())
            }
            _ => None,
        })
        .expect("loop-protected call result is present");
    assert!(messages[10].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("LOOP_PROTECTION_BLOCK")
                        && text.contains("rest of this user request")
            )
        })
    }));
    assert!(messages[11].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "temporarily_unavailable")
        ))
    }));
    loop_call_id
}

impl RuntimeTool for LoopTestTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let outcome = if self.succeeds {
            ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "operation completed".to_owned(),
                }],
            }
        } else {
            ToolOutcome::Error {
                code: "temporarily_unavailable".to_owned(),
                message: "service unavailable".to_owned(),
            }
        };
        Box::pin(async move { Ok(outcome) })
    }
}

#[tokio::test]
async fn repeated_failures_warn_then_block_only_the_same_call_for_the_user_message() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedToolProvider {
            calls: provider_calls.clone(),
            observed_messages: observed_messages.clone(),
            targets: failure_targets(false),
        }),
        vec![loop_test_tool(tool_calls.clone(), false)],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let run = RunId::new();
    let attempt = AttemptId::new();

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "retry the same operation",
            Some(20),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 12);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 10);
    let loop_call_id = {
        let messages = observed_messages.lock().unwrap();
        assert_repeated_failure_messages(&messages)
    };
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::ToolCallNotDispatched {
            run: event_run,
            attempt: event_attempt,
            call: event_call,
            outcome: hull_core::ToolCallNoDispatchOutcome::NotDispatched,
            ..
        } if event_run == run && event_attempt == attempt && event_call == loop_call_id
    )));
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent { call: event_call, .. }
            if event_call == loop_call_id
    )));
}

#[tokio::test]
async fn repeating_a_blocked_call_after_feedback_stops_and_surfaces_one_inbox_item() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedToolProvider {
            calls: provider_calls.clone(),
            observed_messages: observed_messages.clone(),
            targets: failure_targets(true),
        }),
        vec![loop_test_tool(tool_calls.clone(), false)],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "retry the same operation",
            Some(20),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 11);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 9);
    let store = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let stopped = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(stopped.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        stopped.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            hull_store::DecisionInboxFilter::WaitingOnYou,
            None,
            20,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    let decision = &inbox.decisions[0].request;
    assert_eq!(
        decision.question_kind,
        hull_core::DecisionQuestionKind::Choose
    );
    assert!(decision.question.contains("does not resume the run"));
    assert_eq!(decision.response_options[0].label, "I reviewed this stop");

    let messages = observed_messages.lock().unwrap();
    assert!(messages[10].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, message } if code == "loop_detected" && message.contains("blocked this exact tool call"))
        ))
    }));
    assert!(!messages[10].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { message, .. } if message.contains("stopped this run"))
        ))
    }));
}

#[tokio::test]
async fn two_consecutive_successful_identical_calls_stop_and_surface_one_inbox_item() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedToolProvider {
            calls: provider_calls.clone(),
            observed_messages: observed_messages.clone(),
            targets: vec!["same-item"; 4],
        }),
        vec![loop_test_tool(tool_calls.clone(), true)],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "repeat the operation",
            Some(20),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 4);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 2);
    let store = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let stopped = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(stopped.run.unwrap().state, RunState::Interrupted);
    assert_eq!(
        stopped.requested_attempt.unwrap().state,
        AttemptState::Interrupted
    );
    let inbox = store
        .decision_inbox_page(
            Actor::User,
            &[project],
            hull_store::DecisionInboxFilter::WaitingOnYou,
            None,
            20,
        )
        .unwrap();
    assert_eq!(inbox.decisions.len(), 1);
    assert!(
        inbox.decisions[0]
            .request
            .question
            .contains("does not resume the run")
    );

    let messages = observed_messages.lock().unwrap();
    assert!(messages[2].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("LOOP_PROTECTION_BLOCK")
                        && text.contains("dispatched twice consecutively")
            )
        })
    }));
    assert!(messages[3].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "loop_detected")
        ))
    }));
}

#[tokio::test]
async fn different_arguments_do_not_trigger_the_consecutive_call_guard() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedToolProvider {
            calls: provider_calls.clone(),
            observed_messages: observed_messages.clone(),
            targets: vec!["same-item", "different-item"],
        }),
        vec![loop_test_tool(tool_calls.clone(), true)],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "run operations with different arguments",
            Some(20),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 3);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 2);
    let store = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .clone();
    let completed = store
        .generation_retry_snapshot(project, run, attempt)
        .unwrap();
    assert_eq!(completed.run.unwrap().state, RunState::Completed);
    assert_eq!(
        completed.requested_attempt.unwrap().state,
        AttemptState::Completed
    );
    let messages = observed_messages.lock().unwrap();
    assert!(!messages.iter().flatten().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::Text { text }
                if text.contains("LOOP_PROTECTION_BLOCK")
        ) || matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "loop_detected")
        ))
    }));
}
