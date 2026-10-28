use super::*;

struct RepeatingFailureProvider {
    calls: Arc<AtomicUsize>,
    observed_messages: Arc<std::sync::Mutex<Vec<Vec<Message>>>>,
}

impl Provider for RepeatingFailureProvider {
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
        if invocation == 6 {
            return Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("recovered".to_owned())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        let Some(tool) = request.tools().iter().find(|tool| tool.name == "flaky") else {
            return Box::pin(async { Err(ProviderError::Transient) });
        };
        let name = tool.name.clone();
        let target = if invocation == 5 {
            "different-item"
        } else {
            "same-item"
        };
        let arguments = serde_json::json!({"target": target});
        let call_count = if invocation == 0 { 2 } else { 1 };
        let events = (0..call_count)
            .flat_map(|index| {
                let provider_call_id =
                    ProviderCallId::new(format!("repeated-failure-{invocation}-{index}"))
                        .expect("fixture call ID is valid");
                let call_name = name.clone();
                let call_arguments = arguments.clone();
                [
                    Ok(ProviderEvent::ToolCallStarted {
                        index,
                        provider_call_id: provider_call_id.clone(),
                        name: call_name.clone(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index,
                        fragment: call_arguments.to_string(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index,
                        provider_call_id,
                        name: call_name,
                        arguments: call_arguments,
                    }),
                ]
            })
            .chain(std::iter::once(Ok(ProviderEvent::Completed)))
            .collect::<Vec<Result<_, ProviderError>>>();
        Box::pin(async move { Ok(Box::pin(stream::iter(events)) as ProviderStream) })
    }
}

struct FailingTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

impl RuntimeTool for FailingTool {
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
        Box::pin(async {
            Ok(ToolOutcome::Error {
                code: "temporarily_unavailable".to_owned(),
                message: "service unavailable".to_owned(),
            })
        })
    }
}

#[tokio::test]
async fn repeated_failures_warn_then_block_only_the_same_call_for_the_user_message() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let observed_messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"target": {"type": "string"}},
        "required": ["target"],
        "additionalProperties": false
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(RepeatingFailureProvider {
            calls: provider_calls.clone(),
            observed_messages: observed_messages.clone(),
        }),
        vec![ToolRegistration::new(Arc::new(FailingTool {
            schema: ToolSchema {
                name: "flaky".to_owned(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
                schema,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "retry the same operation",
            Some(20),
        ))
        .await
        .unwrap();

    let messages = observed_messages.lock().unwrap();
    assert_eq!(provider_calls.load(Ordering::SeqCst), 7);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 6);
    assert!(messages[2].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("LOOP_PROTECTION_WARNING")
                        && text.contains("failed three times")
            )
        })
    }));
    assert!(messages[5].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "loop_detected")
        ))
    }));
    assert!(messages[5].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(
                block,
                ContentBlock::Text { text }
                    if text.contains("LOOP_PROTECTION_BLOCK")
                        && text.contains("rest of this user request")
            )
        })
    }));
    assert!(messages[6].iter().any(|message| {
        message.content().iter().any(|block| matches!(
            block,
            ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "temporarily_unavailable")
        ))
    }));
}
