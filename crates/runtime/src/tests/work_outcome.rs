use super::*;

struct LandingRequestProbe {
    inner: ConfigurableToolProvider,
    landing_tools_empty: Arc<AtomicBool>,
    propose_tool_on_landing: bool,
    propose_second_tool_on_completion: bool,
    count_calls: Arc<AtomicUsize>,
    force_landing_compaction: bool,
}

struct LandingRequestProbeConfig {
    arguments: serde_json::Value,
    landing_tools_empty: Arc<AtomicBool>,
    count_calls: Arc<AtomicUsize>,
    propose_tool_on_landing: bool,
    propose_second_tool_on_completion: bool,
    force_landing_compaction: bool,
}

impl Provider for LandingRequestProbe {
    fn capabilities(&self, route: &Route) -> CapabilityAvailability {
        self.inner.capabilities(route)
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        let count_calls = self.count_calls.clone();
        let force_landing_compaction = self.force_landing_compaction
            && request.messages().iter().any(|message| {
                message
                    .content()
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolResult(_)))
            });
        Box::pin(async move {
            count_calls.fetch_add(1, Ordering::SeqCst);
            Ok(if force_landing_compaction {
                u32::MAX
            } else {
                0
            })
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        if self.propose_second_tool_on_completion && self.inner.calls.load(Ordering::SeqCst) == 0 {
            let calls = self.inner.calls.clone();
            let completion_arguments = self.inner.arguments.clone();
            return Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                let completion_call_id = ProviderCallId::new("completion-call").unwrap();
                let second_call_id = ProviderCallId::new("after-completion-call").unwrap();
                let completion_name = "project.complete_work".to_owned();
                let second_name = "after_completion.unknown".to_owned();
                let completion_fragment = serde_json::to_string(&completion_arguments).unwrap();
                let second_arguments = serde_json::json!({"unused": true});
                let second_fragment = serde_json::to_string(&second_arguments).unwrap();
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: completion_call_id.clone(),
                        name: completion_name.clone(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: completion_fragment,
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id: completion_call_id,
                        name: completion_name,
                        arguments: completion_arguments,
                    }),
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 1,
                        provider_call_id: second_call_id.clone(),
                        name: second_name.clone(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 1,
                        fragment: second_fragment,
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 1,
                        provider_call_id: second_call_id,
                        name: second_name,
                        arguments: second_arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        if self.inner.calls.load(Ordering::SeqCst) > 0 {
            if request.messages().iter().any(|message| {
                message
                    .content()
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolResult(_)))
            }) {
                self.inner.saw_tool_result.store(true, Ordering::SeqCst);
            }
            self.landing_tools_empty
                .store(request.tools().is_empty(), Ordering::SeqCst);
            if self.propose_tool_on_landing {
                let calls = self.inner.calls.clone();
                return Box::pin(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    let provider_call_id = ProviderCallId::new("landing-proposal").unwrap();
                    let name = "project.complete_work".to_owned();
                    let arguments = serde_json::json!({"result": "must not run", "evidence": []});
                    let fragment = serde_json::to_string(&arguments).unwrap();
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
                });
            }
        }
        self.inner.stream(request, cancellation)
    }
}

async fn assert_landing_wrote_final_turn(runtime: &Runtime, project: ProjectId, run: RunId) {
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::Assistant
            && message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::Text { text } if text == "done"))
    }));
    assert_eq!(
        runtime
            .run_record(project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );
}

fn landing_request_probe(
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    config: LandingRequestProbeConfig,
) -> LandingRequestProbe {
    LandingRequestProbe {
        inner: ConfigurableToolProvider {
            calls,
            saw_tool_result,
            tool_name: "project.complete_work",
            fragment: serde_json::to_string(&config.arguments).unwrap(),
            arguments: config.arguments,
        },
        landing_tools_empty: config.landing_tools_empty,
        propose_tool_on_landing: config.propose_tool_on_landing,
        propose_second_tool_on_completion: config.propose_second_tool_on_completion,
        count_calls: config.count_calls,
        force_landing_compaction: config.force_landing_compaction,
    }
}

struct CompletionFixture {
    root: tempfile::TempDir,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
    runtime: Runtime,
    saw_result: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    landing_tools_empty: Arc<AtomicBool>,
    count_calls: Arc<AtomicUsize>,
    command_id: CommandId,
    attempt: AttemptId,
    message_id: MessageId,
}

async fn completion_fixture(
    propose_tool_on_landing: bool,
    propose_second_tool_on_completion: bool,
    track_post_tool_hook: bool,
) -> CompletionFixture {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let saw_result = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let landing_tools_empty = Arc::new(AtomicBool::new(false));
    let count_calls = Arc::new(AtomicUsize::new(0));
    let arguments = serde_json::json!({"result": "Recorded explicit completion", "evidence": []});
    let provider = Arc::new(landing_request_probe(
        calls.clone(),
        saw_result.clone(),
        LandingRequestProbeConfig {
            arguments,
            landing_tools_empty: landing_tools_empty.clone(),
            count_calls: count_calls.clone(),
            propose_tool_on_landing,
            propose_second_tool_on_completion,
            force_landing_compaction: true,
        },
    ));
    let tools = vec![ToolRegistration::project_complete_work(project)];
    let runtime = if track_post_tool_hook {
        let marker = root.path().join("post-tool-hook-ran");
        let config = serde_json::json!({
            "hooks": {
                "PostToolUse": [{
                    "matcher": "after_completion.unknown",
                    "hooks": [{
                        "type": "command",
                        "command": format!("touch '{}'", marker.display()),
                    }]
                }]
            }
        });
        std::fs::write(
            root.path().join("hooks.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        test_runtime_with_hooks_and_tools(root.path(), root.path(), root.path(), provider, tools)
            .await
    } else {
        test_runtime_with_tools(root.path(), provider, tools)
    };
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Completion tool".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Explicit task completion".into(),
                outcome: "An attributed recorded result".into(),
                done_condition: "Declare the result".into(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();
    CompletionFixture {
        root,
        project,
        seat,
        task,
        run,
        runtime,
        saw_result,
        calls,
        landing_tools_empty,
        count_calls,
        command_id: CommandId::new(),
        attempt: AttemptId::new(),
        message_id: MessageId::new(),
    }
}

#[tokio::test]
async fn cancellation_tool_records_work_without_closing_assignment_or_stopping_run() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let arguments = serde_json::json!({
        "reason": "The source material is no longer available",
        "evidence": []
    });
    let provider = Arc::new(ConfigurableToolProvider {
        calls: Arc::new(AtomicUsize::new(0)),
        saw_tool_result: Arc::new(AtomicBool::new(false)),
        tool_name: "project.cancel_work",
        fragment: serde_json::to_string(&arguments).unwrap(),
        arguments,
    });
    let runtime = test_runtime_with_tools(
        root.path(),
        provider,
        vec![ToolRegistration::project_cancel_work(project)],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Cancellation tool".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: hull_store::CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: Scope::new(project, None, None).unwrap(),
                title: "Canceled task".into(),
                outcome: "A durable cancellation reason".into(),
                done_condition: "Declare the cancellation".into(),
                first_obligation: QueueItemId::new(),
                owner: seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Cancel this work",
            Some(64),
        ))
        .await
        .unwrap();

    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let cancellation = snapshot.cancellation.clone().unwrap();
    assert_eq!(
        cancellation.reason,
        "The source material is no longer available"
    );
    assert!(snapshot.completion.is_none());
    assert_eq!(snapshot.obligations.len(), 1);
    assert_eq!(
        snapshot.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
    assert_eq!(
        runtime
            .run_record(project, run)
            .await
            .unwrap()
            .unwrap()
            .state,
        RunState::Completed
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.cancellation, Some(cancellation));
    assert_eq!(
        reopened.obligations[0].state,
        hull_store::QueueItemState::Pending
    );
}

#[tokio::test]
async fn completion_tool_settles_effect_and_finishes_run_before_restart() {
    let CompletionFixture {
        root,
        project,
        seat,
        task,
        run,
        runtime,
        saw_result,
        calls,
        landing_tools_empty,
        count_calls,
        command_id: generation_command_id,
        attempt: generation_attempt,
        message_id: user_message_id,
    } = completion_fixture(false, false, false).await;
    let generation_result = runtime
        .submit(generate_command(
            generation_command_id,
            run,
            generation_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            user_message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await;
    if let Err(error) = generation_result {
        let run_record = runtime.run_record(project, run).await;
        let work = runtime.work_snapshot(project, task, 16).await;
        panic!("generation failed: {error:?}; run={run_record:?}; work={work:?}");
    }
    let snapshot = runtime.work_snapshot(project, task, 16).await.unwrap();
    let completion = snapshot.completion.unwrap();
    assert_eq!(completion.result, "Recorded explicit completion");
    assert_eq!(completion.actor, hull_core::Actor::Seat(seat));
    assert!(!completion.accepted);
    assert_eq!(completion.evidence, [] as [hull_core::ArtifactRef; 0]);
    assert!(saw_result.load(Ordering::SeqCst));
    assert!(landing_tools_empty.load(Ordering::SeqCst));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(count_calls.load(Ordering::SeqCst), 1);
    assert_landing_wrote_final_turn(&runtime, project, run).await;
    runtime
        .submit(generate_command(
            generation_command_id,
            run,
            generation_attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            user_message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    let reopened = store.work_snapshot(project, task, 16).unwrap();
    assert_eq!(reopened.completion, Some(completion));
}

#[tokio::test]
async fn completed_work_landing_rejects_proposed_tools_without_dispatch() {
    let fixture = completion_fixture(true, false, false).await;
    let result = fixture
        .runtime
        .submit(generate_command(
            fixture.command_id,
            fixture.run,
            fixture.attempt,
            fixture.task,
            Scope::new(fixture.project, None, None).unwrap(),
            fixture.seat,
            fixture.message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await;
    assert!(matches!(result, Err(RuntimeError::TextOnlyToolCall)));

    let snapshot = fixture
        .runtime
        .work_snapshot(fixture.project, fixture.task, 16)
        .await
        .unwrap();
    assert_eq!(
        snapshot.completion.unwrap().result,
        "Recorded explicit completion"
    );
    assert!(fixture.saw_result.load(Ordering::SeqCst));
    assert!(fixture.landing_tools_empty.load(Ordering::SeqCst));
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.count_calls.load(Ordering::SeqCst), 1);
    let transcript = fixture
        .runtime
        .load_transcript_history(fixture.run)
        .await
        .unwrap();
    assert!(transcript.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text }
                    if text.contains("Work was completed before this final landing turn")
                        && text.contains("none were dispatched"))
            })
    }));
    assert!(!transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Unattended turn limit reached"))
        })
    }));
}

#[tokio::test]
async fn same_turn_completion_records_later_proposal_as_not_dispatched() {
    let fixture = completion_fixture(false, true, true).await;
    fixture
        .runtime
        .submit(generate_command(
            fixture.command_id,
            fixture.run,
            fixture.attempt,
            fixture.task,
            Scope::new(fixture.project, None, None).unwrap(),
            fixture.seat,
            fixture.message_id,
            "Complete the work explicitly",
            Some(64),
        ))
        .await
        .unwrap();

    let snapshot = fixture
        .runtime
        .work_snapshot(fixture.project, fixture.task, 16)
        .await
        .unwrap();
    assert_eq!(
        snapshot.completion.unwrap().result,
        "Recorded explicit completion"
    );
    let transcript = fixture
        .runtime
        .load_transcript_history(fixture.run)
        .await
        .unwrap();
    let second_call = transcript
        .iter()
        .flat_map(hull_core::Message::content)
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "after_completion.unknown" => {
                Some(call.id())
            }
            _ => None,
        })
        .expect("provider turn should contain the call proposed after completion");
    let events = fixture
        .runtime
        .events_after(fixture.project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let no_dispatch_event = events
        .iter()
        .find(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::ToolCallNotDispatched {
                    run,
                    attempt,
                    call,
                    outcome: hull_core::ToolCallNoDispatchOutcome::NotDispatched,
                    ..
                } if run == fixture.run && attempt == fixture.attempt && call == second_call
            )
        })
        .expect("the post-completion call should have a durable no-dispatch outcome");
    assert_eq!(
        no_dispatch_event.correlation,
        CommandId::from_uuid(second_call.as_uuid())
    );
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::EffectIntent { call, .. } if call == second_call
    )));
    assert!(
        !fixture.root.path().join("post-tool-hook-ran").exists(),
        "post-tool hooks must not run for a synthesized run_completed result"
    );
    assert_landing_wrote_final_turn(&fixture.runtime, fixture.project, fixture.run).await;
}
