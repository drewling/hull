use super::*;
use futures_util::stream;
use hull_core::{
    AttemptRouteSnapshot, ContentBlock, Message, Role, RunContext, Timestamp, TokenUsage,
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

struct CountingCompactionProvider {
    calls: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    context_window_call: Option<usize>,
    fixed_input_tokens: Option<u32>,
    context_window_after_tool_start: bool,
}

struct LargeOutputTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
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
            if let Some(tokens) = self.fixed_input_tokens {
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
        let calls = self.calls.clone();
        let observed_requests = self.observed_requests.clone();
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let messages = request.messages().to_vec();
            let invocation = calls.fetch_add(1, Ordering::SeqCst);
            observed_requests.lock().unwrap().push(messages.clone());
            if self.context_window_call == Some(invocation) {
                if self.context_window_after_tool_start {
                    return Ok(Box::pin(stream::iter(vec![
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
                    ])) as ProviderStream);
                }
                return Err(ProviderError::ContextWindowExceeded);
            }
            if invocation == 0 {
                let provider_call_id = ProviderCallId::new("compaction-large-output").unwrap();
                // Keep the native tool-call arguments small. Compaction prunes old tool results,
                // not historical call arguments, so the fixture must stress the intended path.
                let arguments = serde_json::json!({"text": "inspect"});
                let fragment = serde_json::to_string(&arguments).unwrap();
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "echo".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let is_summary = messages.iter().any(|message| {
                message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("Summarize the supplied conversation"))
                })
            });
            let answer = if is_summary {
                "Objective: continue the fixture. Decisions: keep its source history. Done: prior work. In progress: compaction. Blockers: none. Next steps: answer. Relevant files: fixture.txt."
            } else {
                "compacted answer"
            };
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(answer.to_owned())),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 7,
                    output: 3,
                    cache_read: 0,
                    cache_write: 0,
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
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
) -> (Runtime, Arc<AtomicUsize>) {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root,
        Arc::new(CountingCompactionProvider {
            calls,
            observed_requests,
            context_window_call,
            fixed_input_tokens,
            context_window_after_tool_start,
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
    (runtime, tool_calls)
}

async fn generate_with_compaction_fixture(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) -> Result<CommandReceipt, RuntimeError> {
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
    let lease = runtime
        .acquire_owner(seat, holder.clone(), expiry)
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
    runtime
        .persist_transcript(
            project,
            run,
            seed_attempt,
            1,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "prior durable partial answer".into(),
                }],
            ),
            lease.fence,
        )
        .await
        .unwrap();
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
            store.release_owner(lease.fence, &holder)?;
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
    let (runtime, tool_calls) = compaction_runtime_with_tool(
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
            observed_requests: observed_requests.clone(),
            context_window_call: Some(1),
            fixed_input_tokens: Some(100),
            context_window_after_tool_start: false,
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
            observed_requests: observed_requests.clone(),
            context_window_call: Some(0),
            fixed_input_tokens: Some(100),
            context_window_after_tool_start: true,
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
    let (runtime, tool_calls) = compaction_runtime_with_tool(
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
    let compaction_history = reopened_history
        .iter()
        .filter(|message| message.role() != Role::System)
        .cloned()
        .collect::<Vec<_>>();
    let recovered = reopened
        .load_summary_candidate(project, seat, &compaction_history)
        .await
        .unwrap();
    assert!(
        recovered.candidate.is_some(),
        "committed checkpoint admission and artifact should recover after Runtime reopen"
    );
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn public_generation_does_not_admit_checkpoint_after_published_path_is_swapped() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls) = compaction_runtime_with_tool(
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
    let recovered = reopened
        .load_summary_candidate(project, seat, &[])
        .await
        .unwrap();
    assert!(recovered.candidate.is_none());
    assert_eq!(recovered.revision, 0);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn post_verify_path_swap_commits_unreachable_admission_and_loader_fails_closed() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_requests = Arc::new(Mutex::new(Vec::new()));
    let (runtime, tool_calls) = compaction_runtime_with_tool(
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

    let artifact_root = root.path().join("artifacts");
    let continuity = artifact_root.join(format!("seats/{project}/{seat}/continuity"));
    let moved = outside.path().join("continuity");
    *runtime.inner.checkpoint_after_verify_hook.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&continuity, &moved).expect("move verified checkpoint outside root");
        symlink(&moved, &continuity).expect("replace verified path with symlink");
    }));

    assert!(
        generate_with_compaction_fixture(&runtime, project, seat, task)
            .await
            .is_ok()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3, "proposal, summary, answer");
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

    let admissions = runtime
        .store_call(move |store| store.context_checkpoint_admissions(project, seat))
        .await
        .unwrap();
    assert_eq!(
        admissions.len(),
        1,
        "Store admission committed after the swap"
    );
    assert!(
        runtime
            .load_summary_candidate(project, seat, &[])
            .await
            .is_err(),
        "loader must fail closed for the unreachable admitted artifact"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
