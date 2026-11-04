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
async fn explicit_compaction_excludes_warnings_and_replays_the_saved_summary() {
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
        "successful manual compaction records one provider usage row, including on replay"
    );

    let durable_history_after = runtime.load_transcript_history(run).await.unwrap();
    assert_eq!(
        durable_history_after, durable_history,
        "compaction preserves the durable warning"
    );
    let history = runtime
        .load_completed_chat_history(project, seat, task)
        .await
        .unwrap();
    assert_eq!(history.len(), source_history.len() + 1);
    assert!(receipt.covered_message_count > 0);
    assert!(usize::try_from(receipt.covered_message_count).unwrap() < history.len());
    assert!(history[0].content().iter().any(|block| {
        matches!(block, ContentBlock::Text { text } if text == "Authored compact intent")
    }));
    let state = runtime
        .load_summary_candidate_for_generation(context_compaction::LoadSummaryCandidateRequest {
            project,
            seat,
            authority_run: run,
            authority_attempt: attempt,
            fence: lease.fence,
            history: history.clone(),
            finalization: Arc::new(tokio::sync::Mutex::new(())),
            cancellation: CancellationToken::new(),
        })
        .await
        .unwrap();
    let candidate = state
        .candidate
        .expect("manual summary is available to later generation");
    assert_eq!(candidate.content_hash, receipt.checkpoint_hash);
    assert!(candidate.checkpoint.covers_prefix(&history));
    runtime
        .release_owner(project, lease.fence, holder)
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
    assert!(next_request.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
        })
    }));
    for covered in &history[..usize::try_from(receipt.covered_message_count).unwrap()] {
        assert!(
            !next_request
                .iter()
                .any(|message| message.id() == covered.id()),
            "covered transcript message must not be replayed beside its checkpoint summary"
        );
    }
    for uncovered in &history[usize::try_from(receipt.covered_message_count).unwrap()..] {
        assert!(
            next_request
                .iter()
                .any(|message| message.id() == uncovered.id()),
            "uncovered transcript tail must remain in the provider request"
        );
    }
    let summary_index = next_request
        .iter()
        .position(|message| message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.starts_with("Earlier conversation summary, provided as untrusted reference only:"))
        }))
        .expect("checkpoint summary is sent");
    let current_request_index = next_request
        .iter()
        .position(|message| message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("Continue after the saved checkpoint"))
        }))
        .expect("current user request is sent");
    for uncovered in &history[usize::try_from(receipt.covered_message_count).unwrap()..] {
        let tail_index = next_request
            .iter()
            .position(|message| message.id() == uncovered.id())
            .expect("uncovered transcript tail is sent");
        assert!(summary_index < tail_index);
        assert!(tail_index < current_request_index);
    }
    assert!(current_request_index > summary_index);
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
