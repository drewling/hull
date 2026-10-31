use super::*;
use futures_util::stream;
use hull_core::{
    AttemptRouteSnapshot, ContentBlock, Message, Role, RunContext, Timestamp, TodoItem, TodoItemId,
    TodoStatus, TokenUsage, ToolCall, ToolOutcome, ToolResult,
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

#[path = "context_compaction_runtime/crash_interruption.rs"]
mod crash_interruption;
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
}

struct LegacyRetryCompactionProvider {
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
        _request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                Err(ProviderError::Cancelled)
            } else {
                Ok(1)
            }
        })
    }

    fn stream(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        Box::pin(async move {
            assert!(request.messages().iter().all(|message| {
                message.content().iter().all(|block| {
                    !matches!(block, ContentBlock::Text { text } if text.contains("Hull instruction warning:"))
                })
            }), "display-only instruction warnings must not enter summary input");
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(
                    "Retain the user's goal, key decision, and next action.".to_owned(),
                )),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for LegacyRetryCompactionProvider {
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
                    ContentBlock::ToolCall(call) => call.arguments().to_string().chars().count(),
                    ContentBlock::ToolResult(result) => match result.outcome() {
                        ToolOutcome::Success { content } => content
                            .iter()
                            .map(|part| match part {
                                ContentBlock::Text { text } => text.chars().count(),
                                ContentBlock::Image { .. } => 32,
                            })
                            .sum(),
                        _ => 32,
                    },
                    ContentBlock::Image { .. } => 32,
                })
                .sum::<usize>();
            Ok(u32::try_from(characters).unwrap_or(u32::MAX))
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
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            observed_requests.lock().unwrap().push(messages.clone());
            calls.fetch_add(1, Ordering::SeqCst);
            let is_summary = messages.iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
                })
            });
            let answer = if is_summary {
                "Objective: continue the interrupted work. Decisions: preserve source history. Done: earlier calls. In progress: retry. Blockers: none. Next steps: answer. Relevant files: none."
            } else {
                "retry completed after legacy-call projection"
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
                                ContentBlock::Image { .. } => 32,
                            })
                            .sum(),
                        _ => 32,
                    },
                    ContentBlock::Image { .. } => 32,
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
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let setup_operation_ref = operation_ref.clone();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), run_context, &setup_operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                seed_attempt,
                route_snapshot,
                lease.fence,
                &setup_operation_ref,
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
                operation_ref.clone(),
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
                &operation_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                run,
                RunState::Interrupted,
                lease.fence,
                &operation_ref,
            )?;
            store.release_owner(lease.fence, &holder, &operation_ref)?;
            Ok(())
        })
        .await
        .unwrap();
    drop(operation);
    runtime.reconcile_startup(project, 100).await.unwrap();
    run
}

struct LegacyRetryCompactionFixture {
    run: RunId,
    completed_call: ToolCall,
    unresolved_call: ToolCall,
    source_snapshot: hull_store::ContextTranscriptSnapshot,
}

async fn seed_legacy_retry_compaction_fixture(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> LegacyRetryCompactionFixture {
    let completed_call = ToolCall::new(
        hull_core::ToolCallId::new(),
        "web_search",
        serde_json::json!({"query": "completed before interruption"}),
    )
    .unwrap();
    let unresolved_call = ToolCall::new(
        hull_core::ToolCallId::new(),
        "web_fetch",
        serde_json::json!({"url": "https://example.invalid/uncertain"}),
    )
    .unwrap();
    let completed_result = ToolResult::new(
        completed_call.id(),
        hull_core::EffectId::new(),
        ToolOutcome::Success {
            content: vec![ContentBlock::Text {
                text: "durable completed search result".into(),
            }],
        },
    );
    let mut retained_history = vec![
        Message::new(
            MessageId::new(),
            Role::Assistant,
            vec![
                ContentBlock::ToolCall(completed_call.clone()),
                ContentBlock::ToolCall(unresolved_call.clone()),
            ],
        ),
        Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(completed_result)],
        ),
    ];
    retained_history.extend((0..18).map(|index| {
        Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: format!("retained source block {index}: {}", "x".repeat(800)),
            }],
        )
    }));
    let run = seed_interrupted_compaction_run_with_history(
        runtime,
        project,
        seat,
        task,
        retained_history,
        false,
    )
    .await;
    let source_snapshot = runtime
        .store_call(move |store| store.context_transcript_snapshot(run))
        .await
        .unwrap();

    LegacyRetryCompactionFixture {
        run,
        completed_call,
        unresolved_call,
        source_snapshot,
    }
}

fn assert_legacy_retry_provider_projection(
    requests: &[Vec<Message>],
    fixture: &LegacyRetryCompactionFixture,
) {
    let completed_call_id = fixture.completed_call.id().to_string();
    let unresolved_call_id = fixture.unresolved_call.id().to_string();
    assert!(
        requests.iter().any(|request| {
            request.iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
                })
            })
        }),
        "the compaction summary is generated from the interrupted run"
    );
    assert!(
        requests.iter().any(|request| {
            request
                .iter()
                .flat_map(Message::content)
                .any(|block| match block {
                    ContentBlock::ToolCall(call) => call.id() == fixture.completed_call.id(),
                    ContentBlock::Text { text } => text.contains(completed_call_id.as_str()),
                    _ => false,
                })
        }),
        "completed legacy calls remain eligible for provider context"
    );
    assert!(
        requests.iter().all(|request| {
            request
                .iter()
                .flat_map(Message::content)
                .all(|block| match block {
                    ContentBlock::ToolCall(call) => call.id() != fixture.unresolved_call.id(),
                    ContentBlock::Text { text } => !text.contains(unresolved_call_id.as_str()),
                    _ => true,
                })
        }),
        "the uncertain legacy call is not replayed to the provider during retry or compaction"
    );
    assert!(
        requests.iter().any(|request| {
            let is_summary = request.iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
                })
            });
            !is_summary
                && request.iter().any(|message| {
                    message.role() == Role::System
                        && message.content().iter().any(|block| {
                            matches!(block, ContentBlock::Text { text } if text.contains("outcome may be unknown"))
                        })
                })
        }),
        "the final retry receives the uncertainty notice after compaction"
    );
}

#[tokio::test]
async fn interrupted_retry_projects_legacy_calls_without_rewriting_checkpoint_source() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(LegacyRetryCompactionProvider {
            calls: calls.clone(),
            observed_requests: observed_requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let fixture = seed_legacy_retry_compaction_fixture(&runtime, project, seat, task).await;

    runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run: fixture.run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue without replaying the uncertain fetch".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await
        .unwrap();

    assert!(
        calls.load(Ordering::SeqCst) >= 2,
        "the large interrupted history must be summarized before the retry answer"
    );
    assert_legacy_retry_provider_projection(&observed_requests.lock().unwrap(), &fixture);

    let durable_history = runtime.load_transcript_history(fixture.run).await.unwrap();
    assert!(
        durable_history.iter().any(|message| {
            message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.id() == fixture.unresolved_call.id())
        })
        }),
        "retry must preserve the unresolved call in durable transcript history"
    );
    assert!(durable_history.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result) if result.call_id() == fixture.completed_call.id())
        })
    }), "the completed legacy result remains durable");

    let admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(admissions.len(), 1, "compaction crosses Store admission");
    assert_eq!(
        admissions[0].source_transcript_fingerprint, fixture.source_snapshot.fingerprint,
        "checkpoint admission is anchored to the full pre-retry transcript, including the unresolved call"
    );
    assert_eq!(
        admissions[0].source_high_water, fixture.source_snapshot.high_water,
        "checkpoint admission retains the authoritative transcript high-water mark"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn explicit_compaction_excludes_warnings_and_replays_the_saved_summary() {
    let root = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: calls.clone(),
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
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "finish the migration plan".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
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
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let setup_operation = operation_ref.clone();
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
            store.begin_run(CommandId::new(), run_context, &setup_operation)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &setup_operation,
            )?;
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
            vec![ContentBlock::Text { text: text.into() }],
        )
    })
    .collect::<Vec<_>>();
    let mut durable_history = source_history.clone();
    durable_history.insert(
        1,
        Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "Hull instruction warning: project instructions (AGENTS.md) was truncated at the combined 32 KiB instruction budget.".into(),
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
                operation_ref.clone(),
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
                &operation_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                run,
                RunState::Completed,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    operation.bind_generation(run, attempt).unwrap();
    operation.complete_generation(&runtime).await.unwrap();

    let input = CompactContextInput {
        command_id: CommandId::new(),
        project,
        seat,
        owner: lease.fence,
        route: RouteId::from("scripted-route"),
        what_to_keep: Some("Preserve the decision and next action".into()),
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    let receipt = runtime.compact_context(input.clone()).await.unwrap();
    assert_eq!(receipt.revision, 1);
    assert_eq!(receipt.source_run, run);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let manual_references = runtime
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(manual_references.len(), 1);
    assert_eq!(
        manual_references[0].checkpoint_hash,
        receipt.checkpoint_hash
    );

    let replay = runtime.compact_context(input).await.unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "receipt replay must not summarize again"
    );

    let history = runtime.load_transcript_history(run).await.unwrap();
    assert_eq!(
        history, durable_history,
        "compaction preserves the durable warning"
    );
    let history = generation_activation::transcript_without_builtin_prompt(&history);
    assert_eq!(history, source_history);
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let state = runtime
        .load_summary_candidate_for_generation(context_compaction::LoadSummaryCandidateRequest {
            project,
            seat,
            authority_run: run,
            authority_attempt: attempt,
            fence: lease.fence,
            history,
            finalization: Arc::new(tokio::sync::Mutex::new(())),
            cancellation: CancellationToken::new(),
            operation: operation.reference(),
        })
        .await
        .unwrap();
    let candidate = state
        .candidate
        .expect("manual summary is available to later generation");
    assert_eq!(candidate.content_hash, receipt.checkpoint_hash);
    assert!(candidate.checkpoint.covers_prefix(&source_history));
    operation
        .complete_without_generation(&runtime)
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

fn assert_retry_requests(observed_requests: &Mutex<Vec<Vec<Message>>>) {
    let requests = observed_requests.lock().unwrap();
    assert!(requests[1].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
        })
    }));
    assert!(requests[2].iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
        })
    }));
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
    assert!(requests[2].iter().any(|message| {
        message.role() == Role::User
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
            })
    }));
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

fn assert_checkpoint_reference_path(
    reference: &ContextCheckpointReference,
    project: ProjectId,
    seat: SeatId,
) {
    assert!(reference.path.is_file());
    let expected_suffix = Path::new("seats")
        .join(project.to_string())
        .join(seat.to_string())
        .join("continuity")
        .join(format!("{}.json", reference.checkpoint_hash));
    assert!(reference.path.ends_with(expected_suffix));
    assert_eq!(
        ContentHash::sha256(&fs::read(&reference.path).unwrap()),
        reference.checkpoint_hash
    );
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
    create_project_and_task(&runtime, project, seat, task).await;
    let source_message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "inspect the large output and finish".into(),
        }],
    );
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

    let transcript_path =
        transcript_path_for_run(&runtime, project, run, Path::new(root.path())).await;
    let transcript: Message = serde_json::from_slice(&fs::read(transcript_path).unwrap()).unwrap();
    assert!(!transcript.content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
    }));
    let references = runtime
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(references.len(), 1);
    assert_checkpoint_reference_path(&references[0], project, seat);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime(root.path());
    let reopened_references = reopened
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(reopened_references, references);
    let reopened_history = reopened.load_transcript_history(run).await.unwrap();
    assert_eq!(reopened_history, durable_history);
    assert_checkpoint_reference_path(&reopened_references[0], project, seat);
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
    let references = runtime
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(references.len(), 1);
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
    assert_eq!(
        reopened
            .context_checkpoint_references(project, seat)
            .await
            .unwrap(),
        references
    );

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
#[allow(clippy::too_many_lines)]
async fn automatic_checkpoint_can_extend_manual_checkpoint_lineage() {
    let root = tempfile::tempdir().unwrap();
    let manual_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: manual_calls.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let source_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "mixed-checkpoint-lineage".into(),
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
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: source_task,
            title: "seed manual checkpoint".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let source_run = RunId::new();
    let source_attempt = AttemptId::new();
    let holder = format!("manual-lineage-source:{source_run}");
    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            holder.clone(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    let run_context = RunContext::new(
        source_run,
        source_task,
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
    let setup_operation = operation_ref.clone();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), run_context, &setup_operation)?;
            store.start_attempt(
                CommandId::new(),
                source_run,
                source_attempt,
                route_snapshot,
                lease.fence,
                &setup_operation,
            )?;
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
            vec![ContentBlock::Text { text: text.into() }],
        )
    })
    .collect::<Vec<_>>();
    for (index, message) in source_history.iter().cloned().enumerate() {
        runtime
            .persist_transcript(
                project,
                source_run,
                source_attempt,
                u64::try_from(index + 1).unwrap(),
                message,
                lease.fence,
                operation_ref.clone(),
            )
            .await
            .unwrap();
    }
    let finish_operation = operation_ref.clone();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                source_run,
                source_attempt,
                AttemptState::Completed,
                lease.fence,
                &finish_operation,
            )?;
            store.transition_run(
                CommandId::new(),
                source_run,
                RunState::Completed,
                lease.fence,
                &finish_operation,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    operation
        .bind_generation(source_run, source_attempt)
        .unwrap();
    operation.complete_generation(&runtime).await.unwrap();
    drop(operation_ref);
    drop(operation);

    let manual = runtime
        .compact_context(CompactContextInput {
            command_id: CommandId::new(),
            project,
            seat,
            owner: lease.fence,
            route: RouteId::from("scripted-route"),
            what_to_keep: Some("Preserve the decision and next action".into()),
            effort: None,
            max_output_tokens: None,
            cancellation: CancellationToken::new(),
        })
        .await
        .unwrap();
    assert_eq!(manual.revision, 1);
    assert_eq!(manual_calls.load(Ordering::SeqCst), 1);
    let release_operation = runtime.begin_project_operation(project).await.unwrap();
    let release_operation_ref = release_operation.reference();
    let release_ref = release_operation_ref.clone();
    runtime
        .store_call(move |store| store.release_owner(lease.fence, &holder, &release_ref))
        .await
        .unwrap();
    release_operation
        .complete_without_generation(&runtime)
        .await
        .unwrap();
    drop(release_operation_ref);
    drop(release_operation);

    let automatic_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: automatic_task,
            title: "extend manual checkpoint".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let automatic_run = RunId::new();
    let automatic_attempt = AttemptId::new();
    let automatic_holder = format!("automatic-lineage:{automatic_run}");
    let automatic_now = Timestamp::from_utc(chrono::Utc::now());
    let automatic_lease = runtime
        .acquire_owner(
            project,
            seat,
            automatic_holder.clone(),
            Timestamp::from_utc(
                automatic_now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
            ),
        )
        .await
        .unwrap();
    let automatic_source = SourceRevision::new(
        ProjectRelativePath::new("instructions.md").unwrap(),
        ContentHash::sha256(b"keep the migration reversible"),
    );
    let automatic_operation = runtime.begin_project_operation(project).await.unwrap();
    let automatic_operation_ref = automatic_operation.reference();
    let setup_ref = automatic_operation_ref.clone();
    let automatic_context = RunContext::new(
        automatic_run,
        automatic_task,
        Scope::new(project, None, None).unwrap(),
        automatic_lease.fence,
        vec![automatic_source.clone()],
    );
    let automatic_route = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: automatic_source,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), automatic_context, &setup_ref)?;
            store.start_attempt(
                CommandId::new(),
                automatic_run,
                automatic_attempt,
                automatic_route,
                automatic_lease.fence,
                &setup_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for (index, message) in source_history.iter().cloned().enumerate() {
        runtime
            .persist_transcript(
                project,
                automatic_run,
                automatic_attempt,
                u64::try_from(index + 1).unwrap(),
                message,
                automatic_lease.fence,
                automatic_operation_ref.clone(),
            )
            .await
            .unwrap();
    }
    automatic_operation
        .bind_generation(automatic_run, automatic_attempt)
        .unwrap();
    let transcript_snapshot = runtime
        .store_call(move |store| store.context_transcript_snapshot(automatic_run))
        .await
        .unwrap();
    let automatic_checkpoint = context_compaction::SummaryCheckpoint::new(
        context_compaction::NewCheckpointInput {
            project,
            seat,
            source_run: automatic_run,
            source_attempt: automatic_attempt,
            source_high_water: transcript_snapshot.high_water,
            source_transcript_fingerprint: transcript_snapshot.fingerprint,
            owner_generation: automatic_lease.fence.generation,
            source_prefix: &source_history[..1],
            parent_checkpoint_hash: Some(manual.checkpoint_hash.clone()),
            model: "test-model".into(),
            summary: Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "Objective: continue the migration. Decisions: staged cutover. Done: reversible plan. In progress: verification. Blockers: none. Next steps: verify rollback. Relevant files: instructions.md.".into(),
                }],
            ),
            summary_usage: None,
        },
    )
    .unwrap();
    let finalization = Arc::new(tokio::sync::Mutex::new(()));
    let automatic_candidate = runtime
        .save_summary_candidate(context_compaction::SaveSummaryCandidateRequest {
            checkpoint: automatic_checkpoint,
            authority_run: automatic_run,
            authority_attempt: automatic_attempt,
            expected_revision: manual.revision,
            fence: automatic_lease.fence,
            finalization: &finalization,
            cancellation: CancellationToken::new(),
            operation: automatic_operation_ref.clone(),
        })
        .await
        .unwrap();
    let finish_ref = automatic_operation_ref.clone();
    runtime
        .store_call(move |store| {
            store.transition_attempt(
                CommandId::new(),
                automatic_run,
                automatic_attempt,
                AttemptState::Completed,
                automatic_lease.fence,
                &finish_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                automatic_run,
                RunState::Completed,
                automatic_lease.fence,
                &finish_ref,
            )?;
            store.release_owner(automatic_lease.fence, &automatic_holder, &finish_ref)?;
            Ok(())
        })
        .await
        .unwrap();
    automatic_operation
        .complete_generation(&runtime)
        .await
        .unwrap();
    drop(automatic_operation_ref);
    drop(automatic_operation);

    let references = runtime
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(
        references.len(),
        2,
        "manual and automatic admissions are listed"
    );
    assert_eq!(references[0].revision, 1);
    assert_eq!(references[0].checkpoint_hash, manual.checkpoint_hash);
    assert_eq!(references[1].revision, 2);
    assert_eq!(
        references[1].checkpoint_hash,
        automatic_candidate.content_hash
    );
    let automatic_child: context_compaction::SummaryCheckpoint =
        serde_json::from_slice(&std::fs::read(&references[1].path).unwrap()).unwrap();
    assert_eq!(
        automatic_child.parent_checkpoint_hash,
        Some(manual.checkpoint_hash.clone()),
        "automatic compaction must retain its manual parent"
    );
    assert_eq!(automatic_child.covered_message_count, 1);

    let followup_holder = format!("manual-after-automatic:{automatic_run}");
    let followup_now = Timestamp::from_utc(chrono::Utc::now());
    let followup_lease = runtime
        .acquire_owner(
            project,
            seat,
            followup_holder.clone(),
            Timestamp::from_utc(
                followup_now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
            ),
        )
        .await
        .unwrap();
    let followup_input = CompactContextInput {
        command_id: CommandId::new(),
        project,
        seat,
        owner: followup_lease.fence,
        route: RouteId::from("scripted-route"),
        what_to_keep: Some("Preserve the decision and next action".into()),
        effort: None,
        max_output_tokens: None,
        cancellation: CancellationToken::new(),
    };
    let followup = runtime
        .compact_context(followup_input.clone())
        .await
        .unwrap();
    assert_eq!(followup.revision, 3);
    assert_eq!(followup.source_run, automatic_run);
    assert_eq!(manual_calls.load(Ordering::SeqCst), 2);

    let release_operation = runtime.begin_project_operation(project).await.unwrap();
    let release_ref = release_operation.reference();
    runtime
        .store_call(move |store| {
            store.release_owner(followup_lease.fence, &followup_holder, &release_ref)
        })
        .await
        .unwrap();
    release_operation
        .complete_without_generation(&runtime)
        .await
        .unwrap();
    drop(release_operation);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime_with(
        root.path(),
        Arc::new(ManualSummaryProvider {
            calls: manual_calls.clone(),
        }),
    );
    let replayed_followup = reopened.compact_context(followup_input).await.unwrap();
    assert_eq!(replayed_followup, followup);
    assert_eq!(
        manual_calls.load(Ordering::SeqCst),
        2,
        "restart retry replays the durable receipt without summarizing again"
    );
    let reopened_references = reopened
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(reopened_references.len(), 3);
    let manual_child: context_compaction::SummaryCheckpoint =
        serde_json::from_slice(&std::fs::read(&reopened_references[2].path).unwrap()).unwrap();
    assert_eq!(
        manual_child.parent_checkpoint_hash,
        Some(automatic_candidate.content_hash.clone()),
        "manual compaction after automatic compaction must retain its automatic parent"
    );
    assert_eq!(manual_child.covered_message_count, 1);
    assert!(manual_child.owner_generation > automatic_child.owner_generation);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This regression asserts cancellation, detached Store-worker, dispatch, and orphan-artifact ordering together."
)]
async fn cancellation_after_dropped_finalizer_leaves_checkpoint_artifact_unadmitted() {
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
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *runtime.inner.checkpoint_after_verify_hook.lock().unwrap() = Some(Box::new(move || {
        entered_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    }));
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(RuntimeCommand::Generate {
                    command_id: CommandId::new(),
                    run,
                    attempt,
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
        })
    };
    tokio::task::spawn_blocking(move || {
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("Store worker paused after verifying the published artifact");
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "proposal and summary only");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

    let (cancel_started_tx, cancel_started_rx) = tokio::sync::oneshot::channel();
    let mut cancellation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            let _ = cancel_started_tx.send(());
            runtime
                .submit(RuntimeCommand::Cancel {
                    command_id: CommandId::new(),
                    run,
                })
                .await
        })
    };
    cancel_started_rx.await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut cancellation)
            .await
            .is_err(),
        "cancellation waits for the generation's finalization guard"
    );

    generation.abort();
    assert!(generation.await.unwrap_err().is_cancelled());
    tokio::time::timeout(std::time::Duration::from_secs(3), cancellation)
        .await
        .expect("cancellation uses its captured active-run authority after caller drop")
        .unwrap()
        .unwrap();
    release_tx.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while runtime.inner.store_workers.in_flight() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("detached Store worker finishes after the caller was aborted");

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned {
            run: event_run,
            state: RunState::Cancelled,
            ..
        } if event_run == run
    )));
    assert!(events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::AttemptTransitioned {
            run: event_run,
            attempt: event_attempt,
            state: AttemptState::Cancelled,
        } if event_run == run && event_attempt == attempt
    )));
    let admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(
        admissions,
        Vec::new(),
        "cancelled authority cannot admit the late checkpoint"
    );
    let continuity = root
        .path()
        .join("artifacts")
        .join(format!("seats/{project}/{seat}/continuity"));
    assert_eq!(
        std::fs::read_dir(continuity).unwrap().count(),
        1,
        "the published summary is retained as an unreferenced orphan, not deleted"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "no answer request was dispatched"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn public_generation_does_not_admit_checkpoint_after_published_path_is_swapped() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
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
    let artifact_root = root.path().join("artifacts");
    let continuity = artifact_root.join(format!("seats/{project}/{seat}/continuity"));
    let moved = continuity.with_file_name("continuity-detached");
    let outside_path = outside.path().to_path_buf();
    *runtime.inner.checkpoint_after_write_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&continuity, &moved).expect("detach published checkpoint directory");
        symlink(&outside_path, &continuity).expect("replace checkpoint path with symlink");
    }));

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
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(references, Vec::new());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let reopened = test_runtime(root.path());
    let reopened_references = reopened
        .context_checkpoint_references(project, seat)
        .await
        .unwrap();
    assert_eq!(reopened_references, Vec::new());
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn post_verify_path_swap_invalidates_unreachable_checkpoint_before_reusing_history() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls, count_mode) = compaction_runtime_with_tool(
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
    create_project_and_task(&runtime, project, seat, task).await;
    let artifact_root = root.path().join("artifacts");
    let continuity = artifact_root.join(format!("seats/{project}/{seat}/continuity"));
    let hook_continuity = continuity.clone();
    let moved = outside.path().join("continuity");
    *runtime.inner.checkpoint_after_verify_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&hook_continuity, &moved).expect("move verified checkpoint outside root");
        symlink(&moved, &hook_continuity).expect("replace verified path with symlink");
    }));

    assert!(
        generate_with_compaction_fixture(&runtime, project, seat, task)
            .await
            .is_ok()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3, "proposal, summary, answer");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

    let second_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: second_task,
            title: "recover compacted context".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let retained_history = (0..18)
        .map(|index| {
            Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: format!("retained block {index}: {}", "x".repeat(3_000)),
                }],
            )
        })
        .collect::<Vec<_>>();
    let recovery_run = seed_interrupted_compaction_run_with_history(
        &runtime,
        project,
        seat,
        second_task,
        retained_history.clone(),
        false,
    )
    .await;

    let unreachable_admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(
        unreachable_admissions.len(),
        1,
        "the deterministic race leaves the verified artifact admitted before its path swap"
    );
    assert!(
        runtime
            .context_checkpoint_references(project, seat)
            .await
            .is_err(),
        "the ordinary discovery path must fail closed on the unreachable file"
    );
    let detached_root = root.path().join("artifacts-detached");
    std::fs::rename(&artifact_root, &detached_root).expect("temporarily hide artifact root");
    assert!(
        runtime
            .context_checkpoint_references(project, seat)
            .await
            .is_err()
    );
    let still_admitted = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(
        still_admitted.len(),
        1,
        "transient root absence is not invalidity"
    );
    std::fs::rename(&detached_root, &artifact_root).expect("restore artifact root");

    std::fs::remove_file(&continuity).expect("remove swapped symlink before recovery");
    let generation_result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run: recovery_run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue after recovering the retained context".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await;
    assert!(
        generation_result.is_ok(),
        "generation should invalidate the missing checkpoint and compact retained history; result={generation_result:?} calls={} requests={}",
        calls.load(Ordering::SeqCst),
        observed_requests.lock().unwrap().len(),
    );

    let active_admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(active_admissions.len(), 1);
    assert!(
        !runtime
            .store_call(move |store| store.context_checkpoint_recovery_required(project, seat))
            .await
            .unwrap(),
        "a later admitted, counted reconstruction resolves prior invalidation state"
    );
    let latest_revision = runtime
        .store_call(move |store| store.context_checkpoint_revision(project, seat))
        .await
        .unwrap();
    assert_eq!(latest_revision, 2, "invalidation must not rewind revisions");
    assert_ne!(
        active_admissions[0].checkpoint_hash, unreachable_admissions[0].checkpoint_hash,
        "the unusable hash must not remain the active checkpoint"
    );
    assert!(
        calls.load(Ordering::SeqCst) >= 5,
        "recovery must summarize retained history and then answer"
    );
    assert!(
        observed_requests.lock().unwrap().iter().any(|request| {
            request.iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
                })
            })
        }),
        "the retained transcript must be compacted instead of silently omitted"
    );

    let active_reference = runtime
        .context_checkpoint_references(project, seat)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("the recovered checkpoint is discoverable");
    std::fs::remove_file(&active_reference.path).expect("remove current checkpoint artifact");
    let third_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: third_task,
            title: "fail closed when recovery cannot be counted".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let uncountable_run = seed_interrupted_compaction_run_with_history(
        &runtime,
        project,
        seat,
        third_task,
        retained_history,
        false,
    )
    .await;
    count_mode.store(1, Ordering::SeqCst);
    let provider_calls_before = calls.load(Ordering::SeqCst);
    let uncountable_result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run: uncountable_run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "continue only if the compacted request can be counted".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await;
    assert!(
        matches!(
            &uncountable_result,
            Err(RuntimeError::ContextCheckpointRecoveryRequired)
        ),
        "invalidated history with an unavailable recount must require recovery: {uncountable_result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        provider_calls_before,
        "do not dispatch a provider request when recovery cannot prove a fitting projection"
    );
    let no_active_admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(no_active_admissions, Vec::new());
    assert!(
        runtime
            .store_call(move |store| store.context_checkpoint_recovery_required(project, seat))
            .await
            .unwrap(),
        "failed reconstruction keeps durable recovery-required state"
    );

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    let (runtime, _retry_tool_calls, retry_count_mode) = compaction_runtime_with_tool(
        root.path(),
        calls.clone(),
        observed_requests.clone(),
        None,
        None,
        false,
    );
    retry_count_mode.store(2, Ordering::SeqCst);

    let retry_task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task: retry_task,
            title: "retry after unavailable recovery count".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let retry_run = seed_interrupted_compaction_run_with_history(
        &runtime,
        project,
        seat,
        retry_task,
        (0..18)
            .map(|index| {
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: format!("retry block {index}: {}", "x".repeat(3_000)),
                    }],
                )
            })
            .collect(),
        false,
    )
    .await;
    let retry_provider_calls_before = calls.load(Ordering::SeqCst);
    let retry_result = runtime
        .submit(RuntimeCommand::RetryInterrupted {
            command_id: CommandId::new(),
            project,
            run: retry_run,
            attempt: AttemptId::new(),
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "retry only if a fitting projection can be proven".into(),
                }],
            )],
            max_output_tokens: Some(1024),
        })
        .await;
    assert!(
        matches!(
            &retry_result,
            Err(RuntimeError::ContextCheckpointRecoveryRequired)
        ),
        "a fresh attempt must remember the durable invalidation: {retry_result:?}"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        retry_provider_calls_before,
        "an unavailable initial count after prior invalidation must not dispatch"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
