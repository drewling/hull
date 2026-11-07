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

#[path = "context_compaction_runtime/generation.rs"]
mod generation;
#[path = "context_compaction_runtime/manual.rs"]
mod manual;
#[path = "context_compaction_runtime/precompact.rs"]
mod precompact;
#[path = "context_compaction_runtime/retry.rs"]
mod retry;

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
