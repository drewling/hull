use super::*;
use futures_util::stream;
use hull_core::{
    AttemptRouteSnapshot, ContentBlock, Message, Role, RunContext, Timestamp, TodoItem, TodoItemId,
    TodoStatus, TokenUsage, ToolCall,
};
use hull_providers::{ProviderError, ProviderFuture, ProviderRequest, ProviderStream};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

#[path = "context_compaction_runtime/precompact.rs"]
mod precompact;

struct CountingCompactionProvider {
    calls: Arc<AtomicUsize>,
    count_mode: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    options: CompactionProviderOptions,
}

struct CompactionProviderOptions {
    context_window_call: Option<usize>,
    fixed_input_tokens: Option<u32>,
    context_window_after_tool_start: bool,
    saved_plan: Option<Vec<TodoItem>>,
    plan_read_started: Arc<AtomicUsize>,
}

struct LargeOutputTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

struct ManualSummaryProvider {
    calls: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
}

impl CountingCompactionProvider {
    fn tool_call_stream(call_id: &str, name: &str, arguments: serde_json::Value) -> ProviderStream {
        let provider_call_id = ProviderCallId::new(call_id).unwrap();
        let fragment = serde_json::to_string(&arguments).unwrap();
        Box::pin(stream::iter(vec![
            Ok(ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: provider_call_id.clone(),
                name: name.into(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
            Ok(ProviderEvent::ToolCallComplete {
                index: 0,
                provider_call_id,
                name: name.into(),
                arguments,
            }),
            Ok(ProviderEvent::Completed),
        ]))
    }

    fn context_window_failure_stream(
        after_tool_start: bool,
    ) -> Result<ProviderStream, ProviderError> {
        if !after_tool_start {
            return Err(ProviderError::ContextWindowExceeded);
        }
        Ok(Box::pin(stream::iter(vec![
            Ok(ProviderEvent::ToolCallStarted {
                index: 0,
                provider_call_id: ProviderCallId::new("partial-context-call").unwrap(),
                name: "echo".into(),
            }),
            Ok(ProviderEvent::ToolCallArgumentsDelta {
                index: 0,
                fragment: "{\"text\":".into(),
            }),
            Err(ProviderError::ContextWindowExceeded),
        ])))
    }

    fn stream_for_invocation(
        &self,
        messages: &[Message],
        invocation: usize,
    ) -> Result<ProviderStream, ProviderError> {
        if self.options.context_window_call == Some(invocation) {
            return Self::context_window_failure_stream(
                self.options.context_window_after_tool_start,
            );
        }
        if invocation == 0
            && let Some(items) = &self.options.saved_plan
        {
            return Ok(Self::tool_call_stream(
                "saved-plan-replace",
                "todo",
                serde_json::json!({
                    "action": "replace",
                    "expected_revision": 0,
                    "items": items,
                }),
            ));
        }
        if invocation == 1 && self.options.saved_plan.is_some() {
            return Ok(Self::tool_call_stream(
                "compaction-large-output",
                "echo",
                serde_json::json!({"text": "inspect"}),
            ));
        }

        let verify_saved_plan = messages.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("verify saved plan after restart"))
            })
        });
        if verify_saved_plan && self.options.plan_read_started.swap(1, Ordering::SeqCst) == 0 {
            return Ok(Self::tool_call_stream(
                "saved-plan-read",
                "todo",
                serde_json::json!({"action": "read"}),
            ));
        }
        if invocation == 0 {
            // Keep native tool-call arguments small. Compaction prunes old tool results, not
            // historical call arguments, so this fixture stresses the intended path.
            return Ok(Self::tool_call_stream(
                "compaction-large-output",
                "echo",
                serde_json::json!({"text": "inspect"}),
            ));
        }

        let is_summary = messages.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        });
        let answer = if is_summary {
            if self.options.saved_plan.is_some() {
                "Objective: continue the fixture. Saved plan: every item is completed. Next steps: do not reload the plan."
            } else {
                "Objective: continue the fixture. Decisions: keep its source history. Done: prior work. In progress: compaction. Blockers: none. Next steps: answer. Relevant files: fixture.txt."
            }
        } else {
            "compacted answer"
        };
        Ok(Box::pin(stream::iter(vec![
            Ok(ProviderEvent::TextDelta(answer.to_owned())),
            Ok(ProviderEvent::Usage(TokenUsage {
                input: 7,
                output: 3,
                cache_read: Some(0),
                cache_write: Some(0),
                cache_write_details: None,
            })),
            Ok(ProviderEvent::Completed),
        ])))
    }
}

impl Provider for ManualSummaryProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let characters = request
                .messages()
                .iter()
                .flat_map(Message::content)
                .map(|block| match block {
                    ContentBlock::Text { text } => text.chars().count(),
                    _ => 32,
                })
                .sum::<usize>();
            Ok(u32::try_from(characters.div_ceil(4)).unwrap_or(u32::MAX))
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        let observed_requests = self.observed_requests.clone();
        let messages = request.messages().to_vec();
        let is_summary = messages.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        });
        Box::pin(async move {
            if is_summary {
                assert!(messages.iter().all(|message| {
                    message.content().iter().all(|block| {
                        !matches!(block, ContentBlock::Text { text } if text.contains("Hull instruction warning:"))
                    })
                }), "display-only instruction warnings must not enter summary input");
                assert!(messages.iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.contains("Authored compact intent"))
                    })
                }), "the pinned chat task input must be included in compact history");
                assert_eq!(
                    messages
                        .iter()
                        .flat_map(Message::content)
                        .filter(|block| matches!(block, ContentBlock::Text { text } if text.contains("Authored compact intent")))
                        .count(),
                    1,
                    "the task input must not be repeated for each completed run"
                );
                assert!(messages.iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.contains("Earlier completed run transcript"))
                    })
                }), "transcript records from an earlier run of the task must be included");
            }
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            observed_requests.lock().unwrap().push(messages);
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(if is_summary {
                    "Retain the user's goal, key decision, and next action.".to_owned()
                } else {
                    "compacted answer".to_owned()
                })),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 7,
                    output: 3,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl RuntimeTool for LargeOutputTool {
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
            Ok(hull_core::ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "older tool output ".repeat(3_500),
                }],
            })
        })
    }
}

impl Provider for CountingCompactionProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            match self.count_mode.load(Ordering::SeqCst) {
                1 if self
                    .count_mode
                    .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok() =>
                {
                    return Ok(u32::MAX);
                }
                2 => return Err(ProviderError::UnsupportedCapability),
                _ => {}
            }
            if let Some(tokens) = self.options.fixed_input_tokens {
                return Ok(tokens);
            }
            let characters = request
                .messages()
                .iter()
                .flat_map(Message::content)
                .map(|block| match block {
                    ContentBlock::Text { text } => text.chars().count(),
                    ContentBlock::ToolResult(result) => match result.outcome() {
                        hull_core::ToolOutcome::Success { content } => content
                            .iter()
                            .map(|part| match part {
                                ContentBlock::Text { text } => text.chars().count(),
                                _ => 32,
                            })
                            .sum(),
                        _ => 32,
                    },
                    _ => 32,
                })
                .sum::<usize>();
            Ok(u32::try_from(characters / 4).unwrap_or(u32::MAX))
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let messages = request.messages().to_vec();
            let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
            self.observed_requests
                .lock()
                .unwrap()
                .push(messages.clone());
            self.stream_for_invocation(&messages, invocation)
        })
    }
}

fn compaction_runtime_with_tool(
    root: &Path,
    calls: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    context_window_call: Option<usize>,
    fixed_input_tokens: Option<u32>,
    context_window_after_tool_start: bool,
) -> (Runtime, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    compaction_runtime_with_plan(
        root,
        calls,
        observed_requests,
        CompactionProviderOptions {
            context_window_call,
            fixed_input_tokens,
            context_window_after_tool_start,
            saved_plan: None,
            plan_read_started: Arc::new(AtomicUsize::new(0)),
        },
    )
}

fn compaction_runtime_with_plan(
    root: &Path,
    calls: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    options: CompactionProviderOptions,
) -> (Runtime, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let count_mode = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root,
        Arc::new(CountingCompactionProvider {
            calls,
            count_mode: count_mode.clone(),
            observed_requests,
            options,
        }),
        vec![ToolRegistration::new(Arc::new(LargeOutputTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
                schema,
            },
            calls: tool_calls.clone(),
        }))],
    );
    (runtime, tool_calls, count_mode)
}

async fn generate_with_compaction_fixture(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> Result<CommandReceipt, RuntimeError> {
    generate_with_compaction_fixture_for_run(runtime, project, seat, task, RunId::new()).await
}

async fn generate_with_compaction_fixture_for_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> Result<CommandReceipt, RuntimeError> {
    runtime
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
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "inspect the large output and finish".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await
}

async fn seed_interrupted_compaction_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> RunId {
    seed_interrupted_compaction_run_with_history(
        runtime,
        project,
        seat,
        task,
        vec![Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "prior durable partial answer".into(),
            }],
        )],
        false,
    )
    .await
}

async fn seed_interrupted_compaction_run_with_history(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    history: Vec<Message>,
    create_seat: bool,
) -> RunId {
    if create_seat {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "Builder".into(),
                role: "assistant".into(),
            })
            .await
            .unwrap();
    }
    let run = RunId::new();
    let seed_attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let holder = format!("compaction-seed:{run}");
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    runtime.reconcile_startup(project, 100).await.unwrap();
    let lease = runtime
        .acquire_owner(project, seat, holder.clone(), expiry)
        .await
        .unwrap();
    let run_context = RunContext::new(run, task, scope, lease.fence, vec![route_source.clone()]);
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), run_context)?;
            store.start_attempt(
                CommandId::new(),
                run,
                seed_attempt,
                route_snapshot,
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for (index, message) in history.into_iter().enumerate() {
        runtime
            .persist_transcript(
                project,
                run,
                seed_attempt,
                u64::try_from(index + 1).unwrap(),
                message,
                lease.fence,
                project,
            )
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                seed_attempt,
                AttemptState::Interrupted,
                lease.fence,
            )?;
            store.transition_run(CommandId::new(), run, RunState::Interrupted, lease.fence)?;
            store.release_owner(project, lease.fence, &holder)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime.reconcile_startup(project, 100).await.unwrap();
    run
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn explicit_compaction_saves_summary_and_projects_transcript_history() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: calls.clone(),
            observed_requests: observed_requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "manual-compaction".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "Builder".into(),
            role: "assistant".into(),
        })
        .await
        .unwrap();
    let authored_input = runtime
        .write_task_execution_input_artifact(
            project,
            task,
            vec![
                Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: "System context from authored input".into(),
                    }],
                ),
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: "Authored compact intent".into(),
                    }],
                ),
            ],
        )
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "finish the migration plan".into(),
            queue_item: None,
            owner: seat,
            input: authored_input,
        })
        .await
        .unwrap();

    let run = RunId::new();
    let attempt = AttemptId::new();
    let holder = format!("manual-compaction-source:{run}");
    let now = Timestamp::from_utc(chrono::Utc::now());
    let expires_at =
        Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let lease = runtime
        .acquire_owner(project, seat, holder.clone(), expires_at)
        .await
        .unwrap();
    let earlier_run = RunId::new();
    let earlier_attempt = AttemptId::new();
    let earlier_scope = Scope::new(project, None, None).unwrap();
    let earlier_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    runtime
        .store_call(move |store| {
            store.begin_run(
                CommandId::new(),
                RunContext::new(
                    earlier_run,
                    task,
                    earlier_scope,
                    lease.fence,
                    vec![earlier_revision.clone()],
                ),
            )?;
            store.start_attempt(
                CommandId::new(),
                earlier_run,
                earlier_attempt,
                AttemptRouteSnapshot {
                    provider: "scripted".into(),
                    route: "scripted-route".into(),
                    model: "test-model".into(),
                    source_revision: earlier_revision,
                    credential_ref: None,
                },
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .persist_transcript(
            project,
            earlier_run,
            earlier_attempt,
            1,
            Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Earlier completed run transcript: preserve the staged cutover decision."
                        .into(),
                }],
            ),
            lease.fence,
            project,
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                earlier_run,
                earlier_attempt,
                AttemptState::Completed,
                lease.fence,
            )?;
            store.transition_run(
                CommandId::new(),
                earlier_run,
                RunState::Completed,
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    let run_context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![source_revision.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), run_context)?;
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
            Ok(())
        })
        .await
        .unwrap();
    let source_history = [
        "The migration must remain reversible.",
        "The team chose a staged cutover.",
        "Next, verify rollback against the staging snapshot.",
    ]
    .into_iter()
    .map(|text| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("{text} {}", "historical detail ".repeat(900)),
            }],
        )
    })
    .collect::<Vec<_>>();
    let mut durable_history = source_history.clone();
    let durable_warning = "Hull instruction warning: project instructions (AGENTS.md) was truncated at the combined 32 KiB instruction budget.";
    durable_history.insert(
        1,
        Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: durable_warning.into(),
            }],
        ),
    );
    for (index, message) in durable_history.iter().cloned().enumerate() {
        runtime
            .persist_transcript(
                project,
                run,
                attempt,
                u64::try_from(index + 1).unwrap(),
                message,
                lease.fence,
                project,
            )
            .await
            .unwrap();
    }
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                lease.fence,
            )?;
            store.transition_run(CommandId::new(), run, RunState::Completed, lease.fence)?;
            Ok(())
        })
        .await
        .unwrap();
    runtime
        .release_owner(project, lease.fence, holder.clone())
        .await
        .unwrap();
    let compactor_holder = format!("manual-compaction:{run}");
    let compactor_lease = runtime
        .acquire_owner(
            project,
            seat,
            compactor_holder.clone(),
            Timestamp::from_utc(
                chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
            ),
        )
        .await
        .unwrap();
    let input = CompactContextInput {
        command_id: CommandId::new(),
        project,
        seat,
        owner: compactor_lease.fence,
        route: RouteId::from("scripted-route"),
        what_to_keep: Some("Preserve the decision and next action".into()),
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    let covered_message_count = runtime.compact_context(input).await.unwrap();
    assert!(covered_message_count > 0);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_eq!(
        events.events
            .iter()
            .filter(|event| matches!(
                event.event,
                hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                    if usage.run == run
                        && usage.status == hull_core::UsageStatus::ProviderReported
                        && usage.tokens.is_some_and(|tokens| tokens.input == 7 && tokens.output == 3)
            ))
            .count(),
        1,
        "successful manual compaction records one provider usage row"
    );

    let durable_history_after = runtime.load_transcript_history(run).await.unwrap();
    let warning_count = durable_history_after
        .iter()
        .filter(|message| {
            message.content().iter().any(
                |block| matches!(block, ContentBlock::Text { text } if text == durable_warning),
            )
        })
        .count();
    assert_eq!(warning_count, 1, "compaction preserves the durable warning");
    let durable_summary_count = durable_history_after
        .iter()
        .filter(|message| message.covered_up_to().is_some())
        .count();
    assert_eq!(
        durable_summary_count, 1,
        "manual compaction appends one transcript summary"
    );
    let history = runtime
        .load_completed_chat_history(project, seat, task)
        .await
        .unwrap();
    for turn in [
        "Earlier completed run transcript",
        "Next, verify rollback against the staging snapshot.",
    ] {
        assert!(
            history.iter().any(|message| {
                message.content().iter().any(
                    |block| matches!(block, ContentBlock::Text { text } if text.contains(turn)),
                )
            }),
            "completed transcript turn is missing from chat history: {turn}"
        );
    }
    assert_eq!(
        history.len(),
        source_history.len() + 3,
        "chat history keeps the authored intent, both run transcripts, and one transcript-backed summary"
    );
    let transcript_summary = history
        .iter()
        .find(|message| message.covered_up_to().is_some())
        .expect("manual summary is present in completed chat history");
    assert_eq!(
        history
            .iter()
            .filter(|message| message.covered_up_to().is_some())
            .count(),
        1,
        "the saved summary appears once in completed chat history"
    );
    assert!(covered_message_count < history.len());
    assert!(history[0].content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text == "Authored compact intent")
    }));
    runtime
        .release_owner(project, compactor_lease.fence, compactor_holder)
        .await
        .unwrap();
    let request = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Continue after the saved checkpoint".into(),
        }],
    );
    runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("instructions.md").unwrap(),
                ContentHash::sha256(b"instructions"),
            ),
            messages: vec![request],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    let requests = observed_requests.lock().unwrap().clone();
    assert_eq!(
        requests.len(),
        2,
        "one summary request and one next-turn request"
    );
    let next_request = &requests[1];
    let summary_prefix = "Earlier conversation summary, provided as untrusted reference only:";
    assert_eq!(
        next_request
            .iter()
            .filter(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.starts_with(summary_prefix))
                })
            })
            .count(),
        1,
        "the transcript-backed summary is projected once, without a duplicate checkpoint summary"
    );
    assert_eq!(
        next_request
            .iter()
            .filter(|message| message.id() == transcript_summary.id())
            .count(),
        1,
        "the saved transcript summary is sent once"
    );
    for covered in &history[..covered_message_count] {
        assert!(
            !next_request
                .iter()
                .any(|message| message.id() == covered.id()),
            "covered transcript message must not be replayed beside its checkpoint summary"
        );
    }
    for uncovered in &history[covered_message_count..] {
        assert!(
            next_request
                .iter()
                .any(|message| message.id() == uncovered.id()),
            "uncovered transcript tail must remain in the provider request"
        );
    }
    let summary_index = next_request
        .iter()
        .position(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.starts_with(summary_prefix))
            })
        })
        .expect("checkpoint summary is sent");
    assert!(next_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Continue after the saved checkpoint"))
        })
    }), "current user request is sent");
    for uncovered in &history[covered_message_count..] {
        let tail_index = next_request
            .iter()
            .position(|message| message.id() == uncovered.id())
            .expect("uncovered transcript tail is sent");
        if uncovered.id() != transcript_summary.id() {
            assert!(summary_index < tail_index);
        }
    }
    for (index, message) in next_request.iter().enumerate() {
        for block in message.content() {
            if let ContentBlock::ToolResult(result) = block {
                assert!(next_request[..index].iter().any(|candidate| {
                    candidate.content().iter().any(|candidate_block| {
                        matches!(candidate_block, ContentBlock::ToolCall(call) if call.id() == result.call_id())
                    })
                }), "tool result must follow its matching tool call");
            }
        }
    }
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn assert_retry_requests(observed_requests: &Mutex<Vec<Vec<Message>>>) {
    let requests = observed_requests.lock().unwrap();
    assert!(requests[1].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
        })
    }));
    assert!(
        requests[2]
            .iter()
            .any(|message| message.covered_up_to().is_some())
    );
}

fn assert_public_compaction_requests(
    observed_requests: &Mutex<Vec<Vec<Message>>>,
    source_id: MessageId,
) {
    let requests = observed_requests.lock().unwrap();
    assert!(requests[1].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
        })
    }));
    assert!(
        requests[2]
            .iter()
            .any(|message| message.covered_up_to().is_some())
    );
    assert!(
        requests
            .last()
            .unwrap()
            .iter()
            .any(|message| message.id() == source_id)
    );
    assert!(
        !requests
            .last()
            .unwrap()
            .iter()
            .any(|message| message.role() == Role::Tool)
    );
}

fn assert_large_tool_result_is_preserved(history: &[Message]) {
    assert!(history.iter().any(|message| {
        message.role() == Role::Tool
            && message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::ToolResult(result)
                        if matches!(
                            result.outcome(),
                            hull_core::ToolOutcome::Success { content }
                                if content.iter().any(|part| {
                                    matches!(part, ContentBlock::Text { text } if text.chars().count() > 50_000)
                                })
                        )
                )
            })
    }), "prompt pruning must not rewrite the durable tool result");
}

#[tokio::test]
async fn context_window_rejection_compacts_once_before_retrying_the_same_call_kind() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        Some(0),
        Some(100),
        false,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let run = seed_interrupted_compaction_run(&runtime, project, seat, task).await;
    let result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue from durable history".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await;
    assert!(
        result.is_ok(),
        "generation result: {result:?}; provider calls: {}; request count: {}",
        calls.load(Ordering::SeqCst),
        observed_requests.lock().unwrap().len()
    );

    assert_eq!(calls.load(Ordering::SeqCst), 3, "reject, summarize, retry");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);
    assert_retry_requests(&observed_requests);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn context_window_rejection_after_tool_dispatch_does_not_replay_or_compact() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(CountingCompactionProvider {
            calls: calls.clone(),
            count_mode: Arc::new(AtomicUsize::new(0)),
            observed_requests: observed_requests.clone(),
            options: CompactionProviderOptions {
                context_window_call: Some(1),
                fixed_input_tokens: Some(100),
                context_window_after_tool_start: false,
                saved_plan: None,
                plan_read_started: Arc::new(AtomicUsize::new(0)),
            },
        }),
        vec![ToolRegistration::new(Arc::new(LargeOutputTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "run the requested tool".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await;

    assert!(
        matches!(&result, Err(RuntimeError::Provider(error))
            if error.failure_kind() == hull_providers::FailureKind::ContextWindowExceeded),
        "the original context-window failure should be returned: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "do not retry after dispatch"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(observed_requests.lock().unwrap().iter().all(|request| {
        !request.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
            })
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn context_window_rejection_after_partial_tool_start_does_not_retry() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(CountingCompactionProvider {
            calls: calls.clone(),
            count_mode: Arc::new(AtomicUsize::new(0)),
            observed_requests: observed_requests.clone(),
            options: CompactionProviderOptions {
                context_window_call: Some(0),
                fixed_input_tokens: Some(100),
                context_window_after_tool_start: true,
                saved_plan: None,
                plan_read_started: Arc::new(AtomicUsize::new(0)),
            },
        }),
        vec![ToolRegistration::new(Arc::new(LargeOutputTool {
            schema: ToolSchema {
                name: "echo".into(),
                version: 1,
                schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
                schema: schema_value,
            },
            calls: tool_calls.clone(),
        }))],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let result = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "start a tool call".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await;

    assert!(
        matches!(&result, Err(RuntimeError::Provider(error))
            if error.failure_kind() == hull_providers::FailureKind::ContextWindowExceeded),
        "the original context-window failure should be returned: {result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "partial tool calls must not replay"
    );
    assert_eq!(
        tool_calls.load(Ordering::SeqCst),
        0,
        "incomplete calls are not dispatched"
    );
    assert_eq!(observed_requests.lock().unwrap().len(), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn public_generation_compacts_prompt_without_rewriting_durable_transcript() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        None,
        None,
        false,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "automatic-compaction-history".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "compaction-worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let source_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "inspect the large output and finish".into(),
        }],
    );
    let source_input = runtime
        .write_task_execution_input_artifact(project, task, vec![source_message.clone()])
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task,
            title: "inspect the large output and finish".into(),
            queue_item: None,
            owner: seat,
            input: source_input,
        })
        .await
        .unwrap();
    let source_id = source_message.id();
    let run = RunId::new();
    runtime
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
            messages: vec![source_message],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3, "proposal, summary, retry");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert_public_compaction_requests(&observed_requests, source_id);

    let durable_history = runtime.load_transcript_history(run).await.unwrap();
    assert_large_tool_result_is_preserved(&durable_history);
    assert!(
        durable_history.iter().any(|message| {
            message.role() == Role::Assistant
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text == "compacted answer")
                })
        }),
        "generation must resume and save an assistant answer after the summary"
    );

    let transcript_path =
        transcript_path_for_run(&runtime, project, run, Path::new(root.path())).await;
    let transcript: Message = serde_json::from_slice(&fs::read(transcript_path).unwrap()).unwrap();
    assert!(!transcript.content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
    }));
    assert!(durable_history.iter().any(|message| {
        message.covered_up_to().is_some()
            && message.role() == Role::User
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("Objective: continue the fixture"))
            })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (reopened, _, _) = compaction_runtime_with_tool(
        root.path(),
        calls,
        observed_requests.clone(),
        None,
        None,
        false,
    );
    let followup_task = TaskId::new();
    let followup_input = reopened
        .write_task_execution_input_artifact(
            project,
            followup_task,
            vec![Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: "Continue the accepted source work.".into(),
                }],
            )],
        )
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::CreateTaskWithInput {
            command_id: CommandId::new(),
            project,
            task: followup_task,
            title: "continue after summary restart".into(),
            queue_item: None,
            owner: seat,
            input: followup_input,
        })
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: followup_task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue the same conversation".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();
    {
        let requests = observed_requests.lock().unwrap();
        let continuation = requests.last().unwrap();
        assert!(
            continuation
                .iter()
                .any(|message| message.covered_up_to().is_some())
        );
        assert!(!continuation.iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::ToolResult(result)
                        if matches!(
                            result.outcome(),
                            hull_core::ToolOutcome::Success { content }
                                if content.iter().any(|part| {
                                    matches!(part, ContentBlock::Text { text } if text.chars().count() > 50_000)
                                })
                        )
                )
            })
        }));
    }
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn saved_plan_ids_and_statuses_are_reloaded_after_compaction_and_restart() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let plan_read_started = Arc::new(AtomicUsize::new(0));
    let items = vec![
        TodoItem {
            id: TodoItemId::new(),
            title: "retain the exact active item".into(),
            status: TodoStatus::InProgress,
            blocked_reason: None,
        },
        TodoItem {
            id: TodoItemId::new(),
            title: "keep the next item pending".into(),
            status: TodoStatus::Pending,
            blocked_reason: None,
        },
    ];
    let (runtime, tool_calls, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        CompactionProviderOptions {
            context_window_call: None,
            fixed_input_tokens: None,
            context_window_after_tool_start: false,
            saved_plan: Some(items.clone()),
            plan_read_started: plan_read_started.clone(),
        },
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    generate_with_compaction_fixture(&runtime, project, seat, task)
        .await
        .unwrap();

    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    let plan_before_restart = runtime
        .store_call(move |store| {
            store.get_seat_todo_plan(hull_core::Actor::Seat(seat), &[], project, seat)
        })
        .await
        .unwrap();
    assert_eq!(plan_before_restart.items, items);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let (reopened, _, _) = compaction_runtime_with_plan(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        CompactionProviderOptions {
            context_window_call: None,
            fixed_input_tokens: None,
            context_window_after_tool_start: false,
            saved_plan: Some(items.clone()),
            plan_read_started,
        },
    );
    let plan_after_restart = reopened
        .store_call(move |store| {
            store.get_seat_todo_plan(hull_core::Actor::Seat(seat), &[], project, seat)
        })
        .await
        .unwrap();
    assert_eq!(plan_after_restart.items, items);
    let request_start = observed_requests.lock().unwrap().len();
    let verify_task = TaskId::new();
    reopened
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: verify_task,
            title: "verify the saved plan after restart".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    reopened
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task: verify_task,
            scope: Scope::new(project, None, None).unwrap(),
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("route.toml").unwrap(),
                ContentHash::sha256(b"route"),
            ),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "verify saved plan after restart".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();

    {
        let requests = observed_requests.lock().unwrap();
        let reopened_dispatch = requests[request_start..]
            .iter()
            .find(|request| {
                request.iter().any(|message| {
                    message.role() == Role::User
                        && message.content().iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text == "verify saved plan after restart")
                        })
                })
            })
            .expect("the reopened provider dispatch includes the current user prompt");
        let saved_plan_nudges = reopened_dispatch
            .iter()
            .filter(|message| {
                message.role() == Role::System
                    && message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.starts_with("The saved work plan is at Store revision "))
                    })
            })
            .collect::<Vec<_>>();
        assert_eq!(saved_plan_nudges.len(), 1);
        let nudge_text = saved_plan_nudges[0]
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text { text } => Some(text),
                _ => None,
            })
            .expect("the saved-plan nudge contains text");
        assert!(nudge_text.contains(&format!("Store revision {}", plan_after_restart.revision)));
        assert!(nudge_text.contains(&format!(
            "- active [id={}]: {:?}",
            items[0].id, items[0].title
        )));
        assert!(nudge_text.contains(&format!(
            "- pending [id={}]: {:?}",
            items[1].id, items[1].title
        )));
    }

    let readback = observed_requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|messages| messages.iter())
        .flat_map(Message::content)
        .find_map(|block| {
            let ContentBlock::ToolResult(result) = block else {
                return None;
            };
            let hull_core::ToolOutcome::Success { content } = result.outcome() else {
                return None;
            };
            content.iter().find_map(|part| match part {
                ContentBlock::Text { text } if text.contains("retain the exact active item") => {
                    Some(text.clone())
                }
                _ => None,
            })
        })
        .expect("the restarted provider request includes the Store-backed todo read");
    assert!(readback.contains(&items[0].id.to_string()));
    assert!(readback.contains(&items[1].id.to_string()));
    assert!(readback.contains("in_progress"));
    assert!(readback.contains("pending"));
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn automatic_compaction_decline_preserves_generation_without_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, _count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests,
        None,
        None,
        false,
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let source_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "inspect the large output and finish".into(),
        }],
    );
    let run = RunId::new();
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
            messages: vec![source_message],
            effort: None,
            max_output_tokens: Some(1024),
        })
        .await;

    assert!(
        result.is_ok(),
        "automatic compaction decline preserves generation"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "proposal, summary, fallback"
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    let references = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(references, Vec::new());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime(root.path());
    let reopened_references = reopened
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(reopened_references, Vec::new());
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}
