use super::*;
use hull_store::{CreateWorkInput, QueueItemState};

struct HandoffProvider {
    calls: Arc<AtomicUsize>,
    result: Arc<Mutex<Option<hull_core::ToolOutcome>>>,
    received: Arc<Mutex<Vec<Message>>>,
    arguments: serde_json::Value,
    fragment: String,
}

impl Provider for HandoffProvider {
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
        *self.received.lock().unwrap() = request.messages().to_vec();
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        if invocation > 0 {
            let outcome = request
                .messages()
                .iter()
                .flat_map(Message::content)
                .find_map(|block| match block {
                    ContentBlock::ToolResult(result) => Some(result.outcome().clone()),
                    _ => None,
                });
            *self.result.lock().unwrap() = outcome;
            return Box::pin(async {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        let provider_call_id = ProviderCallId::new("handoff-call-1").unwrap();
        let fragment = self.fragment.clone();
        let arguments = self.arguments.clone();
        let Some(name) = request
            .tools()
            .iter()
            .find(|tool| tool.name == "project.handoff_work")
            .map(|tool| tool.name.clone())
        else {
            return Box::pin(async { Err(ProviderError::Transient) });
        };
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name,
                    arguments,
                }),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn worker_can_hand_off_active_work_with_context() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let from = SeatId::new();
    let to = SeatId::new();
    let intermediate = SeatId::new();
    let task = TaskId::new();
    let source = QueueItemId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_result = Arc::new(Mutex::new(None));
    let received = Arc::new(Mutex::new(Vec::new()));
    let arguments = serde_json::json!({
        "to_owner": to.to_string(),
        "summary": "The first pass found the key issue.",
        "next_action": "Implement the smallest safe fix.",
        "evidence": []
    });
    let fragment = serde_json::to_string(&arguments).unwrap();
    let provider = Arc::new(HandoffProvider {
        calls: provider_calls.clone(),
        result: tool_result.clone(),
        received: received.clone(),
        arguments,
        fragment,
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_handoff_work(project)],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Contextual handoff".into(),
            root: None,
        })
        .await
        .unwrap();
    for (seat, name) in [(from, "From"), (to, "To"), (intermediate, "Intermediate")] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: name.into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Finish the implementation".into(),
                outcome: "A completed implementation".into(),
                done_condition: "The next action is complete".into(),
                first_obligation: source,
                owner: from,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let authored_input = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Complete the approved work and report the result.".into(),
        }],
    );
    let input_artifact = runtime
        .write_work_execution_input_artifact(project, task, vec![authored_input.clone()])
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::SetWorkExecutionInput {
            command_id: CommandId::new(),
            project,
            task,
            actor: Actor::User,
            expected_revision: 0,
            input: input_artifact,
        })
        .await
        .unwrap();

    let generation = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            from,
            MessageId::new(),
            "Continue the approved project work",
            Some(64),
        ))
        .await;
    assert!(
        generation.is_ok(),
        "generation failed: {generation:?}; provider calls: {}; tool result: {:?}",
        provider_calls.load(Ordering::SeqCst),
        *tool_result.lock().unwrap(),
    );

    let snapshot = runtime.work_snapshot(project, task, 32).await.unwrap();
    let successor = snapshot
        .obligations
        .iter()
        .find(|obligation| obligation.owner == to)
        .unwrap();
    let handed_off_source = snapshot
        .obligations
        .iter()
        .find(|obligation| obligation.id == source)
        .unwrap();
    assert_eq!(handed_off_source.state, QueueItemState::HandedOff);
    assert_eq!(successor.state, QueueItemState::Pending);
    let handoff = successor.handoff.as_ref().unwrap();
    assert_eq!(handoff.task, task);
    assert_eq!(handoff.source, source);
    assert_eq!(handoff.successor, successor.id);
    assert_eq!(handoff.from_owner, from);
    assert_eq!(handoff.to_owner, to);
    assert_eq!(
        handoff.context.summary,
        "The first pass found the key issue."
    );
    assert_eq!(
        handoff.context.next_action,
        "Implement the smallest safe fix."
    );
    assert_eq!(handoff.context.evidence, [] as [hull_core::ArtifactRef; 0]);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(matches!(
        tool_result.lock().unwrap().as_ref(),
        Some(hull_core::ToolOutcome::Success { .. })
    ));
    assert_eq!(
        runtime
            .pending_wakes_due(project, Timestamp::from_utc(chrono::Utc::now()), 8)
            .await
            .unwrap()
            .iter()
            .filter(|wake| wake.target == to)
            .count(),
        1
    );

    let wake = runtime
        .pending_wakes_due(project, Timestamp::from_utc(chrono::Utc::now()), 8)
        .await
        .unwrap()
        .into_iter()
        .find(|wake| wake.target == to)
        .unwrap();
    let original_successor = successor.id;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let runtime = test_runtime_with_tools(
        root.path(),
        provider.clone(),
        vec![ToolRegistration::project_handoff_work(project)],
    );
    // Reopen the Runtime through its normal startup-recovery path before delivering the wake.
    runtime.reconcile_startup(project, 100).await.unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let runtime_for_hook = runtime.clone();
    let first_interleaved_successor = QueueItemId::new();
    let final_successor = QueueItemId::new();
    let first_context = hull_core::WorkHandoffContext {
        summary: "The first recipient began, then handed work onward.".into(),
        next_action: "Continue through the intermediate seat.".into(),
        evidence: Vec::new(),
    };
    let final_context = hull_core::WorkHandoffContext {
        summary: "The intermediate recipient returned the work.".into(),
        next_action: "Resume using the latest handoff context.".into(),
        evidence: Vec::new(),
    };
    let operation_first_context = first_context.clone();
    let operation_final_context = final_context.clone();
    *runtime.inner.wake_after_claim_hook.lock().unwrap() =
        Some(Box::new(move |operation, target_fence| {
            Box::pin(async move {
                let handoff_operation = operation.clone();
                runtime_for_hook
                    .store_call(move |store| {
                        store.handoff_with_context_and_permit(
                            CommandId::new(),
                            task,
                            original_successor,
                            first_interleaved_successor,
                            to,
                            intermediate,
                            target_fence,
                            &operation_first_context,
                            &handoff_operation,
                        )
                    })
                    .await
                    .unwrap();
                let acquire_operation = operation.clone();
                let intermediate_lease = runtime_for_hook
                    .store_call(move |store| {
                        store.acquire_owner(
                            intermediate,
                            "handoff-race-intermediate",
                            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(2)),
                            &acquire_operation,
                        )
                    })
                    .await
                    .unwrap();
                runtime_for_hook
                    .store_call(move |store| {
                        store.handoff_with_context_and_permit(
                            CommandId::new(),
                            task,
                            first_interleaved_successor,
                            final_successor,
                            intermediate,
                            to,
                            intermediate_lease.fence,
                            &operation_final_context,
                            &operation,
                        )
                    })
                    .await
                    .unwrap();
            })
        }));
    let events_before = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let generation_events_before = events_before
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.event,
                hull_core::DomainEvent::RunTransitioned { .. }
                    | hull_core::DomainEvent::AttemptTransitioned { .. }
            )
        })
        .count();
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/handoff-test.toml").unwrap(),
                ContentHash::sha256(b"handoff route"),
            )),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let stale_dispatch = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: format!("runtime:wake:{}", wake.id),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1)),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/handoff-test.toml").unwrap(),
                ContentHash::sha256(b"handoff route"),
            )),
            effort: Some(hull_providers::ProviderEffort::Low),
            max_output_tokens: Some(32),
        })
        .await;
    assert!(
        matches!(
            stale_dispatch,
            Err(RuntimeError::Store(StoreError::WakeNotEligible))
        ),
        "stale handoff dispatch returned {stale_dispatch:?}"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    let events_after = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    let generation_events_after = events_after
        .events
        .iter()
        .filter(|event| {
            matches!(
                &event.event,
                hull_core::DomainEvent::RunTransitioned { .. }
                    | hull_core::DomainEvent::AttemptTransitioned { .. }
            )
        })
        .count();
    assert_eq!(generation_events_after, generation_events_before);
    let pending_after_mismatch = runtime
        .pending_wakes_due(project, Timestamp::from_utc(chrono::Utc::now()), 16)
        .await
        .unwrap();
    assert!(
        pending_after_mismatch
            .iter()
            .any(|pending| pending.id == wake.id)
    );
    let current_snapshot = runtime.work_snapshot(project, task, 32).await.unwrap();
    let current_successor = current_snapshot
        .obligations
        .iter()
        .find(|obligation| obligation.id == final_successor)
        .unwrap();
    assert_eq!(
        current_successor.handoff.as_ref().unwrap().context,
        final_context
    );

    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let retry_now = Timestamp::from_utc(chrono::Utc::now());
    let dispatch = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: format!("runtime:wake:{}", wake.id),
            now: retry_now,
            expires_at: Timestamp::from_utc(retry_now.as_utc() + chrono::Duration::seconds(30)),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/handoff-test.toml").unwrap(),
                ContentHash::sha256(b"handoff route"),
            )),
            effort: Some(hull_providers::ProviderEffort::Low),
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(matches!(
        dispatch,
        WakeDispatchOutcome::Dispatched { wake: dispatched, .. } if dispatched == wake.id
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 3);
    let received = received.lock().unwrap().clone();
    assert!(received.contains(&authored_input));
    assert!(received.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text }
                    if text.starts_with("Trusted handoff framing:")
                        && !text.contains("The intermediate recipient returned the work.")
                        && !text.contains("Resume using the latest handoff context."))
            })
    }));
    assert!(received.iter().any(|message| {
        message.role() == Role::User
            && message.content().iter().any(|content| {
                matches!(content, ContentBlock::Text { text }
                    if text.contains("The intermediate recipient returned the work.")
                        && text.contains("Resume using the latest handoff context.")
                        && !text.contains("The first recipient began, then handed work onward."))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
