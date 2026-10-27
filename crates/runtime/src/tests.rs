use super::*;
use crate::commands::{CommandError, CommandKind, CommandScope};
use futures_util::stream;
use hull_core::{
    ContentHash, EffectId, HeldDeliveryId, MessageId, ProjectRelativePath, ProviderCallId,
    QueueItemCloseReason, Role, ToolCallId, ToolResult, ToolSchema,
};
use hull_providers::{
    CapabilityAvailability, CredentialRef, ProviderFuture, ProviderId, ProviderRateLimitWindow,
    RateLimitWindowKind, RouteCapabilities, RouteId,
};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize},
    },
};
use tokio::sync::Notify;

#[path = "tests/control_replay.rs"]
mod control_replay;
#[path = "tests/generation_routes.rs"]
mod generation_routes;
#[path = "tests/lifecycle.rs"]
mod lifecycle;
#[path = "tests/process_execution.rs"]
mod process_execution;
#[path = "tests/process_policy.rs"]
mod process_policy;
#[path = "tests/project_write_invalid_root.rs"]
mod project_write_invalid_root;
#[path = "tests/tool_effects.rs"]
mod tool_effects;
#[path = "tests/usage.rs"]
mod usage;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn user_seat_message_is_artifact_backed_and_held_replay_never_dispatches() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let route = Route::new(
        RouteId::from("seat-message-test"),
        ProviderId::from("openai"),
        "https://api.openai.com/v1",
        "fixture-model",
        None,
        RouteCapabilities {
            required: [Capability::Streaming].into_iter().collect(),
            available: [Capability::Streaming].into_iter().collect(),
        },
    );
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("openai"),
            name: "OpenAI fixture".into(),
            adapter: Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        }],
    )
    .unwrap();
    runtime
        .store_call(move |store| store.create_project(CommandId::new(), project, "Messages"))
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.create_seat(CommandId::new(), project, seat, "Builder", "builder")
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.create_task(
                CommandId::new(),
                project,
                task,
                "Review feedback",
                QueueItemId::new(),
                seat,
            )
        })
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                0,
                hull_core::DeliveryPolicy::Paused,
            )
        })
        .await
        .unwrap();

    let delivery = HeldDeliveryId::new();
    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the latest customer feedback".into(),
        }],
    );
    let input = DeliverSeatMessageInput {
        command_id: CommandId::new(),
        delivery,
        project,
        seat,
        expected_generation: None,
        expected_control_revision: 1,
        message,
        execution: SeatMessageExecution {
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope: Scope::new(project, None, None).unwrap(),
            route: RouteId::from("seat-message-test"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("provider-routes.json").unwrap(),
                ContentHash::sha256(b"fixture route"),
            ),
            max_output_tokens: Some(32),
        },
    };
    let result = runtime.deliver_seat_message(input.clone()).await.unwrap();
    let SeatMessageDelivery::Held { record, receipt } = result else {
        panic!("paused user message should be held");
    };
    assert_eq!(record.source.actor, Actor::User);
    assert_eq!(record.source.command, input.command_id);
    assert_eq!(record.id, delivery);
    let artifact_path = root
        .path()
        .join("artifacts")
        .join(record.payload.path.as_str());
    let artifact_bytes = std::fs::read(artifact_path).unwrap();
    assert_eq!(
        ContentHash::sha256(&artifact_bytes),
        record.payload.content_hash
    );
    assert_eq!(
        serde_json::from_slice::<Message>(&artifact_bytes).unwrap(),
        input.message
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

    runtime
        .store_call(move |store| {
            store.set_seat_delivery_policy(
                CommandId::new(),
                project,
                seat,
                None,
                1,
                hull_core::DeliveryPolicy::Automatic,
            )
        })
        .await
        .unwrap();
    let replay = runtime.deliver_seat_message(input.clone()).await.unwrap();
    assert_eq!(
        replay,
        SeatMessageDelivery::Held { record, receipt },
        "retry must return the original held disposition even after policy changes"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 0);

    let mut admitted_input = input;
    admitted_input.command_id = CommandId::new();
    admitted_input.delivery = HeldDeliveryId::new();
    admitted_input.expected_control_revision = 2;
    admitted_input.message = Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Review the latest customer feedback again".into(),
        }],
    );
    admitted_input.execution.run = RunId::new();
    admitted_input.execution.attempt = AttemptId::new();
    let admitted = runtime
        .deliver_seat_message(admitted_input.clone())
        .await
        .unwrap();
    assert!(matches!(
        admitted,
        SeatMessageDelivery::Submitted { run, .. } if run == admitted_input.execution.run
    ));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
}

struct ScriptedProvider {
    calls: Option<Arc<AtomicUsize>>,
}

struct RetryHistoryProvider {
    calls: Arc<AtomicUsize>,
    saw_committed_tool_history: Arc<AtomicBool>,
}

struct ToolLoopProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
}

struct TurnLimitProvider {
    calls: Arc<AtomicUsize>,
    tool_rounds: usize,
    final_call_had_no_tools: Arc<AtomicBool>,
}

struct ConfigurableToolProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    arguments: serde_json::Value,
    fragment: String,
}

struct ProjectReadThenEditProvider {
    calls: Arc<AtomicUsize>,
    saw_read_result: Arc<AtomicBool>,
    change_file_before_edit: Option<std::path::PathBuf>,
    saw_changed_file_error: Arc<AtomicBool>,
}

struct SkillToolProvider {
    calls: Arc<AtomicUsize>,
    saw_metadata_only_index: Arc<AtomicBool>,
    saw_loaded_body: Arc<AtomicBool>,
    loaded_bodies: Arc<Mutex<Vec<String>>>,
}

struct PromptCaptureProvider {
    requests: Arc<Mutex<Vec<Vec<Message>>>>,
}

struct PostToolFeedbackProvider {
    calls: Arc<AtomicUsize>,
    saw_feedback: Arc<AtomicBool>,
}

struct StopContinuationProvider {
    calls: Arc<AtomicUsize>,
    saw_reason: Arc<AtomicBool>,
}

impl Provider for PromptCaptureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let requests = self.requests.clone();
        let messages = request.messages().to_vec();
        Box::pin(async move {
            requests.lock().unwrap().push(messages);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("command accepted".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for StopContinuationProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let invocation = self.calls.fetch_add(1, Ordering::SeqCst);
        if invocation > 0 {
            self.saw_reason.store(
                request.messages().iter().any(|message| {
                    message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.contains("Finish the acceptance test."))
                    })
                }),
                Ordering::SeqCst,
            );
        }
        let text = if invocation == 0 {
            "Initial answer"
        } else {
            "Finished after the requested check"
        };
        Box::pin(async move {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta(text.into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for PostToolFeedbackProvider {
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
        if invocation == 0 {
            let provider_call_id = ProviderCallId::new("post-tool-call").unwrap();
            return Box::pin(async move {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: r#"{"text":"hello"}"#.into(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "echo".into(),
                        arguments: serde_json::json!({"text":"hello"}),
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        let saw_feedback = request.messages().iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains("POST_TOOL_FEEDBACK"))
                })
        });
        self.saw_feedback.store(saw_feedback, Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("done".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for SkillToolProvider {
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
        if invocation.is_multiple_of(2) {
            let index = request.messages().iter().any(|message| {
                message.role() == Role::System
                    && message.content().iter().any(|block| {
                        matches!(block, ContentBlock::Text { text } if text.contains("review-diff") && !text.contains("PRIVATE_SKILL_BODY"))
                    })
            });
            self.saw_metadata_only_index.store(index, Ordering::SeqCst);
            return Box::pin(async move {
                let provider_call_id =
                    ProviderCallId::new(format!("skill-call-{}", invocation / 2 + 1)).unwrap();
                let arguments = serde_json::json!({"name": "review-diff"});
                let fragment = serde_json::to_string(&arguments).unwrap();
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "skill".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "skill".into(),
                        arguments,
                    }),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            });
        }
        let body = request
            .messages()
            .iter()
            .flat_map(Message::content)
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => match result.outcome() {
                    hull_core::ToolOutcome::Success { content } => {
                        content.iter().find_map(|block| match block {
                            ContentBlock::Text { text } => Some(text.clone()),
                            _ => None,
                        })
                    }
                    _ => None,
                },
                _ => None,
            });
        let body_loaded = body.is_some();
        if let Some(body) = body {
            self.loaded_bodies.lock().unwrap().push(body);
        }
        self.saw_loaded_body.store(body_loaded, Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("skill loaded".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct DetachedChildCleanup(std::path::PathBuf);

impl Drop for DetachedChildCleanup {
    fn drop(&mut self) {
        let Ok(pid) = std::fs::read_to_string(&self.0) else {
            return;
        };
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status();
    }
}

struct DuplicateNativeIdProvider {
    calls: Arc<AtomicUsize>,
}

impl Provider for DuplicateNativeIdProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming, Capability::ToolCalls]
            .into_iter()
            .collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            let native_id = ProviderCallId::new("same-native-call").unwrap();
            let events = (0..2)
                .flat_map(|index| {
                    let native_id = native_id.clone();
                    [
                        Ok(ProviderEvent::ToolCallStarted {
                            index,
                            provider_call_id: native_id.clone(),
                            name: "echo".into(),
                        }),
                        Ok(ProviderEvent::ToolCallComplete {
                            index,
                            provider_call_id: native_id,
                            name: "echo".into(),
                            arguments: serde_json::json!({"text": "hello"}),
                        }),
                    ]
                })
                .chain([Ok(ProviderEvent::Completed)])
                .collect::<Vec<Result<ProviderEvent, ProviderError>>>();
            Ok(Box::pin(stream::iter(events)) as ProviderStream)
        })
    }
}

impl Provider for ProjectReadThenEditProvider {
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
        let saw_read_result = self.saw_read_result.clone();
        let change_file_before_edit = self.change_file_before_edit.clone();
        let saw_changed_file_error = self.saw_changed_file_error.clone();
        Box::pin(async move {
            if invocation == 1 {
                let read_was_returned = request.messages().iter().flat_map(Message::content).any(
                    |block| match block {
                        ContentBlock::ToolResult(result) => match result.outcome() {
                            hull_core::ToolOutcome::Success { content } => content.iter().any(
                                |block| matches!(block, ContentBlock::Text { text } if text == "before"),
                            ),
                            _ => false,
                        },
                        _ => false,
                    },
                );
                saw_read_result.store(read_was_returned, Ordering::SeqCst);
                if let Some(path) = change_file_before_edit {
                    std::fs::write(path, "external change")
                        .map_err(|_| ProviderError::Transient)?;
                }
            }
            if invocation == 2 {
                let changed_error =
                    request
                        .messages()
                        .iter()
                        .flat_map(Message::content)
                        .any(|block| match block {
                            ContentBlock::ToolResult(result) => matches!(
                                result.outcome(),
                                hull_core::ToolOutcome::Error { code, .. } if code == "file_changed"
                            ),
                            _ => false,
                        });
                saw_changed_file_error.store(changed_error, Ordering::SeqCst);
            }
            if invocation >= 2 {
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let (name, arguments) = if invocation == 0 {
                ("project.read_file", serde_json::json!({"path":"notes.txt"}))
            } else {
                (
                    "project.edit",
                    serde_json::json!({"path":"notes.txt","old_string":"before","new_string":"after"}),
                )
            };
            let provider_call_id = ProviderCallId::new(format!("project-file-call-{invocation}"))
                .map_err(|_| ProviderError::Transient)?;
            let fragment =
                serde_json::to_string(&arguments).map_err(|_| ProviderError::Transient)?;
            Ok(Box::pin(stream::iter(vec![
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
            ])) as ProviderStream)
        })
    }
}

impl Provider for ConfigurableToolProvider {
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
        let calls = self.calls.clone();
        let saw_tool_result = self.saw_tool_result.clone();
        let arguments = self.arguments.clone();
        let fragment = self.fragment.clone();
        Box::pin(async move {
            let invocation = calls.fetch_add(1, Ordering::SeqCst);
            if invocation > 0 {
                saw_tool_result.store(
                    request.messages().iter().any(|message| {
                        message
                            .content()
                            .iter()
                            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                    }),
                    Ordering::SeqCst,
                );
                return Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream);
            }
            let provider_call_id = ProviderCallId::new("file-call-1").unwrap();
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::ToolCallStarted {
                    index: 0,
                    provider_call_id: provider_call_id.clone(),
                    name: request.tools()[0].name.clone(),
                }),
                Ok(ProviderEvent::ToolCallArgumentsDelta { index: 0, fragment }),
                Ok(ProviderEvent::ToolCallComplete {
                    index: 0,
                    provider_call_id,
                    name: request.tools()[0].name.clone(),
                    arguments,
                }),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 5,
                    output: 2,
                    cache_read: 0,
                    cache_write: 0,
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for ToolLoopProvider {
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
        let calls = self.calls.clone();
        let saw_tool_result = self.saw_tool_result.clone();
        Box::pin(async move {
            let invocation = calls.fetch_add(1, Ordering::SeqCst);
            if invocation == 0 {
                assert!(request.tools().iter().any(|tool| tool.name == "echo"));
                let provider_call_id = ProviderCallId::new("provider-call-1").unwrap();
                let events = vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: "echo".into(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: r#"{"text":"hello"}"#.into(),
                    }),
                    Ok(ProviderEvent::ToolCallComplete {
                        index: 0,
                        provider_call_id,
                        name: "echo".into(),
                        arguments: serde_json::json!({"text":"hello"}),
                    }),
                    Ok(ProviderEvent::Usage(TokenUsage {
                        input: 3,
                        output: 1,
                        cache_read: 0,
                        cache_write: 0,
                        cache_write_details: None,
                    })),
                    Ok(ProviderEvent::Completed),
                ];
                Ok(Box::pin(stream::iter(events)) as ProviderStream)
            } else {
                saw_tool_result.store(
                    request.messages().iter().any(|message| {
                        message
                            .content()
                            .iter()
                            .any(|block| matches!(block, ContentBlock::ToolResult(_)))
                    }),
                    Ordering::SeqCst,
                );
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("done".into())),
                    Ok(ProviderEvent::Completed),
                ])) as ProviderStream)
            }
        })
    }
}

impl Provider for TurnLimitProvider {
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
        if invocation < self.tool_rounds {
            let Some(tool) = request.tools().first() else {
                return Box::pin(async { Err(ProviderError::Transient) });
            };
            let name = tool.name.clone();
            let provider_call_id = ProviderCallId::new(format!("turn-limit-call-{invocation}"))
                .expect("test provider call id is valid");
            let arguments = serde_json::json!({"text": format!("round-{invocation}")});
            return Box::pin(async move {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::ToolCallStarted {
                        index: 0,
                        provider_call_id: provider_call_id.clone(),
                        name: name.clone(),
                    }),
                    Ok(ProviderEvent::ToolCallArgumentsDelta {
                        index: 0,
                        fragment: serde_json::to_string(&arguments).unwrap(),
                    }),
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
        self.final_call_had_no_tools
            .store(request.tools().is_empty(), Ordering::SeqCst);
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("wrap up".into())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct EchoTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

struct CancelledTool {
    schema: ToolSchema,
}

impl RuntimeTool for EchoTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let value = call.arguments()["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Box::pin(async move {
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text { text: value }],
            })
        })
    }
}

impl RuntimeTool for CancelledTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        Box::pin(async { Ok(ToolOutcome::Cancelled) })
    }
}

impl Provider for ScriptedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        Box::pin(async move {
            if let Some(calls) = calls {
                calls.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("durable ".to_owned())),
                Ok(ProviderEvent::TextDelta("answer".to_owned())),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 4,
                    output: 2,
                    cache_read: 0,
                    cache_write: 0,
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for RetryHistoryProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let calls = self.calls.clone();
        let saw_committed_tool_history = self.saw_committed_tool_history.clone();
        Box::pin(async move {
            let messages = request.messages();
            let tool_call_position = messages.iter().position(|message| {
                message
                    .content()
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolCall(_)))
            });
            let tool_result_position = messages.iter().position(|message| {
                message
                    .content()
                    .iter()
                    .any(|block| matches!(block, ContentBlock::ToolResult(_)))
            });
            saw_committed_tool_history.store(
                matches!(
                    (tool_call_position, tool_result_position),
                    (Some(call), Some(result)) if call < result
                ),
                Ordering::SeqCst,
            );
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::TextDelta("retry completed".to_owned())),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

struct HangingProvider {
    started: Arc<Notify>,
}

impl Provider for HangingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        Box::pin(async move {
            started.notify_one();
            Ok(
                Box::pin(stream::pending::<Result<ProviderEvent, ProviderError>>())
                    as ProviderStream,
            )
        })
    }
}

struct FailingProvider;

impl Provider for FailingProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![Err(ProviderError::Transient)])) as ProviderStream)
        })
    }
}

struct IncompleteProvider;

impl Provider for IncompleteProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        Box::pin(async {
            Ok(Box::pin(stream::iter(vec![
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 7,
                    output: 3,
                    cache_read: 0,
                    cache_write: 0,
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Incomplete),
            ])) as ProviderStream)
        })
    }
}

struct GatedProvider {
    started: Arc<Notify>,
    release: Arc<Notify>,
}

impl Provider for GatedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            let events = stream::once(async move {
                release.notified().await;
                Ok(ProviderEvent::Completed)
            });
            Ok(Box::pin(events) as ProviderStream)
        })
    }
}

fn test_runtime(root: &Path) -> Runtime {
    test_runtime_with(root, Arc::new(ScriptedProvider { calls: None }))
}

fn test_runtime_with(root: &Path, adapter: Arc<dyn Provider>) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let route_id = RouteId::from("scripted-route");
    let provider_id = ProviderId::from("scripted");
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    Runtime::new(
        store,
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".to_owned(),
            adapter,
        }],
    )
    .unwrap()
}

fn test_runtime_with_tools(
    root: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let route_id = RouteId::from("scripted-route");
    let provider_id = ProviderId::from("scripted");
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming, Capability::ToolCalls]).into(),
        },
    );
    Runtime::new_with_tools(
        store,
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".to_owned(),
            adapter,
        }],
        tools,
    )
    .unwrap()
}

async fn test_runtime_with_hooks(
    root: &Path,
    project_root: &Path,
    user_data_dir: &Path,
    adapter: Arc<dyn Provider>,
) -> Runtime {
    test_runtime_with_hooks_and_tools(root, project_root, user_data_dir, adapter, Vec::new()).await
}

async fn test_runtime_with_hooks_and_tools(
    root: &Path,
    project_root: &Path,
    user_data_dir: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let route_id = RouteId::from("scripted-route");
    let provider_id = ProviderId::from("scripted");
    let available = if tools.is_empty() {
        BTreeSet::from([Capability::Streaming])
    } else {
        BTreeSet::from([Capability::Streaming, Capability::ToolCalls])
    };
    let route = Route::new(
        route_id,
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: available.into(),
        },
    );
    Runtime::new_with_mcp_servers_and_hooks(
        store,
        root.join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: provider_id,
            name: "scripted".to_owned(),
            adapter,
        }],
        tools,
        Vec::new(),
        Some(crate::hooks::HookConfigPaths {
            user_data_dir: user_data_dir.to_path_buf(),
            project_root: project_root.to_path_buf(),
        }),
    )
    .await
    .unwrap()
}

async fn run_hooked_project_write(
    root: &Path,
    initial_input: serde_json::Value,
    hook_command: &str,
) -> (
    Runtime,
    ProjectId,
    RunId,
    std::path::PathBuf,
    Result<CommandReceipt, RuntimeError>,
) {
    let project_root = root.join("project");
    let user_data_dir = root.join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let config = serde_json::json!({
        "hooks": {
            "PreToolUse": [{
                "hooks": [{"type": "command", "command": hook_command}]
            }]
        }
    });
    fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let fragment = serde_json::to_string(&initial_input).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_hooks_and_tools(
        root,
        &project_root,
        &user_data_dir,
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls,
            saw_tool_result: saw_result,
            arguments: initial_input,
            fragment,
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    )
    .await;
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let submission = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Write the requested file",
            Some(64),
        ))
        .await;
    (runtime, project, run, project_root, submission)
}

async fn create_project_and_task(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
) {
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "generate".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
}

#[path = "tests/hooks_acceptance.rs"]
mod hooks_acceptance;
#[path = "tests/stop_human_takeover.rs"]
mod stop_human_takeover;

#[tokio::test]
async fn architect_recovery_allows_new_generation_without_stale_recovery_lease() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "interrupted-recovery".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "interrupted recovery".into(),
            queue_item,
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("hull-runtime:{run}");
    let lease = runtime
        .acquire_owner(
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
            Ok(())
        })
        .await
        .unwrap();

    runtime.reconcile_startup(project, 100).await.unwrap();
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let recovered_run = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run)
        .unwrap();
    assert_eq!(recovered_run.state, RunState::Interrupted);
    let recovered_attempt = snapshot
        .attempts
        .iter()
        .find(|record| record.run == run && record.attempt == attempt)
        .unwrap();
    assert_eq!(recovered_attempt.state, AttemptState::Interrupted);
    let fresh = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "fresh work after recovery",
            Some(32),
        ))
        .await;
    assert!(
        fresh.is_ok(),
        "recovery must not leave a stale owner lease: {fresh:?}"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn latest_run_for_seat_uses_insertion_order_not_run_id_order() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "latest-run-lookup".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "latest run".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let lease = runtime
        .acquire_owner(
            seat,
            format!("hull-runtime:{}", RunId::new()),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let scope = Scope::new(project, None, None).unwrap();
    let inserted_first = RunId::from_uuid(uuid::Uuid::from_u128(u128::MAX));
    let inserted_last = RunId::from_uuid(uuid::Uuid::from_u128(1));
    for run in [inserted_first, inserted_last] {
        let context = RunContext::new(run, task, scope.clone(), lease.fence, Vec::new());
        runtime
            .store_call(move |store| store.begin_run(CommandId::new(), context))
            .await
            .unwrap();
    }

    assert_eq!(
        runtime.latest_run_for_seat(project, seat).await.unwrap(),
        Some(inserted_last)
    );
    assert_eq!(
        runtime
            .latest_run_for_seat(project, SeatId::new())
            .await
            .unwrap(),
        None
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_holds_exclusive_store_coordinator_while_open() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    assert!(matches!(
        Store::open(root.path().join("store.sqlite")),
        Err(StoreError::CoordinatorAlreadyRunning)
    ));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(Store::open(root.path().join("store.sqlite")).is_ok());
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime and real SQLite crash-window test verifies staged-file reconciliation and the no-redispatch gate together."
)]
async fn startup_reconciles_staged_file_before_blocking_unresolved_effect_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let effect = EffectId::new();
    let tool_call = ToolCallId::new();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(calls.clone()),
        }),
        vec![ToolRegistration::project_file_write(
            project,
            project_root.clone(),
        )],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "staged-startup-recovery".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "staged startup recovery".into(),
            queue_item,
            owner: seat,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let holder = format!("f5b-startup-recovery:{run}");
    let lease = runtime
        .acquire_owner(
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS)),
        )
        .await
        .unwrap();
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"scripted route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![route_source.clone()],
    );
    let route_snapshot = AttemptRouteSnapshot {
        provider: "scripted".into(),
        route: "scripted-route".into(),
        model: "test-model".into(),
        source_revision: route_source,
        credential_ref: None,
    };
    let project_root_for_store = project_root.clone();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context)?;
            store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)?;
            store.record_effect_intent(
                CommandId::new(),
                run,
                attempt,
                effect,
                tool_call,
                "project.write_file",
                ContentHash::sha256(b"write arguments"),
                lease.fence,
            )?;
            store.mark_effect_dispatched(CommandId::new(), effect, lease.fence)?;
            store.prepare_staged_write(
                CommandId::new(),
                project_root_for_store,
                project,
                run,
                ProjectRelativePath::new("recovered.txt")
                    .map_err(|_| StoreError::InvalidStagedWritePath)?,
                None,
                b"recovered durable write",
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "must not dispatch over unresolved startup state",
            Some(32),
        ))
        .await;
    assert!(matches!(
        result,
        Err(RuntimeError::StartupReconciliationRequired)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        fs::read(project_root.join("recovered.txt")).unwrap(),
        b"recovered durable write"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey checks durable wake backoff, human-control gating, concurrent claim exclusion, and delivery as one acceptance flow."
)]
async fn public_wake_backoff_is_durable_and_human_control_gates_claim() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let task = TaskId::new();
    let source = SeatId::new();
    let target = SeatId::new();
    let source_item = QueueItemId::new();
    let successor_item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "wake-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "wake target".into(),
            queue_item: source_item,
            owner: source,
        })
        .await
        .unwrap();
    let now = Timestamp::from_utc(chrono::Utc::now());
    let source_expiry =
        Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(OWNER_LEASE_SECONDS));
    let source_holder = "f5b-wake-source".to_owned();
    let source_lease = runtime
        .acquire_owner(source, source_holder, source_expiry)
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.handoff(
                CommandId::new(),
                task,
                source_item,
                successor_item,
                source,
                target,
                source_lease.fence,
            )
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let target_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200));
    let target_holder = "f5b-wake-target".to_owned();
    let target_lease = runtime
        .acquire_owner(target, target_holder.clone(), target_expiry)
        .await
        .unwrap();
    let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
    let backoff = WakeBackoffPolicy {
        base_delay: chrono::Duration::seconds(5),
        max_delay: chrono::Duration::seconds(30),
        max_attempts: 3,
    };
    let retry_command = CommandId::new();
    let retry_at = match runtime
        .defer_wake_failure(
            retry_command,
            wake.clone(),
            WakeFailure::Transient,
            now,
            backoff,
        )
        .await
        .unwrap()
    {
        WakeRetryDecision::RetryAt(retry_at) => retry_at,
        WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
    };
    let due = runtime
        .pending_wakes_due(project, retry_at, 16)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].attempts, 1);
    assert_eq!(due[0].revision, 1);
    assert_eq!(due[0].last_failure, Some(WakeFailure::Transient));

    let control_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(600));
    runtime
        .set_human_control_lease(
            CommandId::new(),
            project,
            target,
            0,
            Some(HumanControlLease {
                project,
                seat: target,
                generation: target_lease.fence.generation,
                control_revision: 1,
                expires_at: control_expiry,
            }),
        )
        .await
        .unwrap();
    let claim_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(400));
    let claim_expiry = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(700));
    let claim_command = CommandId::new();
    assert!(matches!(
        runtime
            .claim_wake(
                claim_command,
                project,
                wake.id,
                "f5b-wake-delivery".into(),
                claim_time,
                claim_expiry,
            )
            .await,
        Err(RuntimeError::Store(StoreError::HumanControlActive))
    ));
    runtime
        .set_human_control_lease(CommandId::new(), project, target, 1, None)
        .await
        .unwrap();
    runtime
        .release_owner(target_lease.fence, target_holder)
        .await
        .unwrap();
    let (first_claim, second_claim) = tokio::join!(
        runtime.claim_wake(
            claim_command,
            project,
            wake.id,
            "f5b-wake-delivery-a".into(),
            claim_time,
            claim_expiry,
        ),
        runtime.claim_wake(
            CommandId::new(),
            project,
            wake.id,
            "f5b-wake-delivery-b".into(),
            claim_time,
            claim_expiry,
        ),
    );
    let claims = [first_claim, second_claim];
    let successful_claims = claims.iter().filter(|result| result.is_ok()).count();
    assert_eq!(
        successful_claims, 1,
        "one wake must have one occupant; results: {claims:?}"
    );
    assert!(claims.iter().any(|result| matches!(
        result,
        Err(RuntimeError::Store(StoreError::WakeAlreadyClaimed))
    )));
    runtime.mark_wake_delivered(wake.id).await.unwrap();
    assert_eq!(
        runtime
            .pending_wakes_due(project, claim_time, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn exhausted_wake_stop_survives_runtime_reopen_and_is_excluded_from_due_work() {
    let root = tempfile::tempdir().unwrap();
    let fixture = make_wake_idle_fixture(root.path()).await;
    let stop_command = CommandId::new();
    let decision = fixture
        .runtime
        .defer_wake_failure(
            stop_command,
            fixture.wake.clone(),
            WakeFailure::Transient,
            fixture.now,
            WakeBackoffPolicy {
                base_delay: chrono::Duration::seconds(5),
                max_delay: chrono::Duration::seconds(30),
                max_attempts: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(decision, WakeRetryDecision::Stop);
    let history = fixture
        .runtime
        .wake_history(fixture.project, 16)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].state, WakeState::Stopped);
    assert_eq!(
        history[0].stop_reason,
        Some(WakeStopReason::AttemptsExhausted)
    );
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, fixture.now, 16)
            .await
            .unwrap()
            .len(),
        0
    );

    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(fixture.runtime);

    let reopened = test_runtime(root.path());
    assert_eq!(
        reopened
            .pending_wakes_due(fixture.project, fixture.now, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    let reopened_history = reopened.wake_history(fixture.project, 16).await.unwrap();
    assert_eq!(reopened_history, history);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

struct WakeIdleFixture {
    runtime: Runtime,
    project: ProjectId,
    target: SeatId,
    fence: OwnerFence,
    wake: WakeIntent,
    now: Timestamp,
    last_activity: Timestamp,
    source_revision: SourceRevision,
    policy: IdlePolicy,
}

async fn make_wake_idle_fixture(root: &Path) -> WakeIdleFixture {
    let runtime = test_runtime(root);
    let project = ProjectId::new();
    let task = TaskId::new();
    let source = SeatId::new();
    let target = SeatId::new();
    let source_item = QueueItemId::new();
    let successor_item = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "wake-idle-fixture".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "wake idle target".into(),
            queue_item: source_item,
            owner: source,
        })
        .await
        .unwrap();

    let now = Timestamp::from_utc(chrono::Utc::now());
    let source_lease = runtime
        .acquire_owner(
            source,
            "wake-idle-source".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
        )
        .await
        .unwrap();
    runtime
        .store_call(move |store| {
            store.handoff(
                CommandId::new(),
                task,
                source_item,
                successor_item,
                source,
                target,
                source_lease.fence,
            )
        })
        .await
        .unwrap();
    let target_lease = runtime
        .acquire_owner(
            target,
            "wake-idle-target".into(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1_200)),
        )
        .await
        .unwrap();
    let target_fence = target_lease.fence;
    runtime
        .store_call(move |store| {
            store.close_queue_item(
                CommandId::new(),
                task,
                successor_item,
                target,
                QueueItemCloseReason::Completed,
                target_fence,
            )
        })
        .await
        .unwrap();

    let wake = runtime.pending_wakes_due(project, now, 16).await.unwrap()[0].clone();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("seat.toml").unwrap(),
        ContentHash::sha256(b"wake idle policy"),
    );
    let last_activity = Timestamp::from_utc(now.as_utc() - chrono::Duration::minutes(1));
    let policy = IdlePolicy {
        enabled: true,
        idle_after: chrono::Duration::seconds(10),
    };
    WakeIdleFixture {
        runtime,
        project,
        target,
        fence: target_lease.fence,
        wake,
        now,
        last_activity,
        source_revision,
        policy,
    }
}

#[tokio::test]
async fn due_wake_blocks_idle_but_future_backoff_does_not() {
    let root = tempfile::tempdir().unwrap();
    let fixture = make_wake_idle_fixture(root.path()).await;
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision.clone(),
                fixture.now,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Awake,
        "a due wake must block dormancy"
    );

    let retry_at = match fixture
        .runtime
        .defer_wake_failure(
            CommandId::new(),
            fixture.wake,
            WakeFailure::Transient,
            fixture.now,
            WakeBackoffPolicy {
                base_delay: chrono::Duration::seconds(5),
                max_delay: chrono::Duration::seconds(30),
                max_attempts: 3,
            },
        )
        .await
        .unwrap()
    {
        WakeRetryDecision::RetryAt(retry_at) => retry_at,
        WakeRetryDecision::Stop => panic!("first transient failure should be retried"),
    };
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, fixture.now, 16)
            .await
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision.clone(),
                fixture.now,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Dormant,
        "a future-backoff wake must not block dormancy"
    );
    assert_eq!(
        fixture
            .runtime
            .pending_wakes_due(fixture.project, retry_at, 16)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fixture
            .runtime
            .reconcile_seat_idle(
                CommandId::new(),
                fixture.project,
                fixture.target,
                fixture.fence,
                fixture.source_revision,
                retry_at,
                Some(fixture.last_activity),
                fixture.policy,
                100,
            )
            .await
            .unwrap(),
        IdleDecision::Awake,
        "a retry due at its boundary must block dormancy again"
    );
    fixture.runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[allow(clippy::too_many_arguments)]
fn generate_command(
    command_id: CommandId,
    run: RunId,
    attempt: AttemptId,
    task: TaskId,
    scope: Scope,
    owner: SeatId,
    message_id: MessageId,
    message: &str,
    max_output_tokens: Option<u32>,
) -> RuntimeCommand {
    RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope,
        owner,
        route: RouteId::from("scripted-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        ),
        messages: vec![Message::new(
            message_id,
            Role::User,
            vec![ContentBlock::Text {
                text: message.to_owned(),
            }],
        )],
        effort: None,
        max_output_tokens,
    }
}

fn assert_cancelled_event_order(
    events: &[hull_core::EventEnvelope],
    run: RunId,
    attempt: AttemptId,
) {
    let run_cancel_index = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::RunTransitioned {
                    run: event_run,
                    state: RunState::Cancelled,
                    ..
                } if event_run == run
            )
        })
        .expect("atomic cancellation records a cancelled run");
    let attempt_cancel_index = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::AttemptTransitioned {
                    run: event_run,
                    attempt: event_attempt,
                    state: AttemptState::Cancelled,
                } if event_run == run && event_attempt == attempt
            )
        })
        .expect("atomic cancellation records its active attempt");
    let usage_index = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::UsageRecorded { ref usage, .. }
                    if usage.run == run && usage.status == UsageStatus::Unknown
            )
        })
        .expect("cancelled generation records unknown usage");
    assert!(run_cancel_index < attempt_cancel_index);
    assert!(attempt_cancel_index < usage_index);
    assert!(!events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::TranscriptCommitted { run: event_run, .. } if event_run == run
    )));
}

#[tokio::test]
async fn public_facade_persists_generation_usage_and_transcript_and_replays_cursor() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let mut output = runtime.subscribe_provisional();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let scope = Scope::new(project, None, None).unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"route"),
    );
    let first = runtime
        .submit(RuntimeCommand::Generate {
            command_id: CommandId::new(),
            run: RunId::new(),
            attempt: AttemptId::new(),
            task,
            scope,
            owner: seat,
            route: RouteId::from("scripted-route"),
            route_source: source,
            messages: vec![Message::new(
                MessageId::new(),
                Role::User,
                vec![ContentBlock::Text {
                    text: "question".into(),
                }],
            )],
            effort: None,
            max_output_tokens: Some(32),
        })
        .await
        .unwrap();
    assert!(first.last_cursor.is_some());
    let mut provisional = Vec::new();
    while let Ok(item) = output.try_recv() {
        provisional.push(item);
    }
    assert_eq!(
        provisional
            .iter()
            .map(|event| event.text.as_str())
            .collect::<String>(),
        "durable answer"
    );
    let snapshot = runtime.snapshot(project).await.unwrap();
    assert_eq!(snapshot.tasks.len(), 1);
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(events.events.iter().any(|event| matches!(
        event.event,
        hull_core::DomainEvent::RunTransitioned {
            state: RunState::Completed,
            ..
        }
    )));
    assert!(
        events
            .events
            .iter()
            .any(|event| matches!(event.event, hull_core::DomainEvent::UsageRecorded { .. }))
    );
    assert_eq!(first.first_cursor, first.last_cursor);
    assert!(first.last_cursor.unwrap() < events.next_cursor);
    let after_last = runtime
        .events_after(project, events.next_cursor)
        .await
        .unwrap();
    assert_eq!(after_last.events.len(), 0);
    assert_eq!(after_last.next_cursor, events.next_cursor);
    let report = runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert_eq!(report.still_running, 0);
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path acceptance test asserts ordering across provider, broker, Store and transcript."
)]
async fn public_tool_proposal_is_committed_executed_and_returned_before_next_generation() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let schema = ToolSchema {
        name: "echo".into(),
        version: 1,
        schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
        schema: schema_value,
    };
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema,
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ToolLoopProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_tool_result.clone(),
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;
    let receipt = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();

    assert!(receipt.last_cursor.is_some());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(saw_tool_result.load(Ordering::SeqCst));

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let proposal_commit = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    sequence: 1,
                    ..
                } if event_run == run
            )
        })
        .unwrap();
    let effect_intent = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let effect_settled = events
        .iter()
        .position(|event| matches!(event.event, hull_core::DomainEvent::EffectSettled { .. }))
        .unwrap();
    let result_commit = events
        .iter()
        .position(|event| {
            matches!(
                event.event,
                hull_core::DomainEvent::TranscriptCommitted {
                    run: event_run,
                    sequence: 2,
                    ..
                } if event_run == run
            )
        })
        .unwrap();
    assert!(proposal_commit < effect_intent);
    assert!(effect_intent < effect_settled);
    assert!(effect_settled < result_commit);

    let records = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap();
    assert_eq!(records.len(), 4);
    let system_prompt: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[0].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(system_prompt.role(), Role::System);
    let proposal: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[1].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    let persisted_call = proposal
        .content()
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        persisted_call.provider_call_id().unwrap().as_str(),
        "provider-call-1"
    );
    let result: Message = serde_json::from_slice(
        &fs::read(
            root.path()
                .join("artifacts")
                .join(records[2].artifact.path.as_str()),
        )
        .unwrap(),
    )
    .unwrap();
    let persisted_result = result
        .content()
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolResult(result) => Some(result),
            _ => None,
        })
        .unwrap();
    assert_eq!(persisted_result.call_id(), persisted_call.id());
    assert_eq!(receipt.last_cursor, receipt.first_cursor);

    let replay = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let reopened = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let replay_after_reopen = reopened
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "echo hello",
            Some(64),
        ))
        .await
        .unwrap();
    assert_eq!(replay_after_reopen, receipt);
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn configured_seat_turn_limit_runs_one_tools_off_landing_call() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let landing_call_had_no_tools = Arc::new(AtomicBool::new(false));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(TurnLimitProvider {
            calls: provider_calls.clone(),
            tool_rounds: 1,
            final_call_had_no_tools: landing_call_had_no_tools.clone(),
        }),
        vec![tool],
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
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    assert_eq!(
        runtime.seat_turn_limit(seat).await.unwrap(),
        Some(SeatTurnLimit::Limited(1))
    );

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "do one action",
            Some(64),
        ))
        .await;

    assert!(matches!(result, Err(RuntimeError::ToolRoundLimit)));
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert!(landing_call_had_no_tools.load(Ordering::SeqCst));
}

#[tokio::test]
async fn unattended_generation_runs_past_twenty_rounds_without_an_explicit_limit() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let final_call_had_no_tools = Arc::new(AtomicBool::new(true));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(TurnLimitProvider {
            calls: provider_calls.clone(),
            tool_rounds: 21,
            final_call_had_no_tools: final_call_had_no_tools.clone(),
        }),
        vec![tool],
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
    assert_eq!(runtime.seat_turn_limit(seat).await.unwrap(), None);

    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "continue working",
            Some(64),
        ))
        .await;

    assert!(result.is_ok());
    assert_eq!(provider_calls.load(Ordering::SeqCst), 22);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 21);
    assert!(!final_call_had_no_tools.load(Ordering::SeqCst));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public-path acceptance test checks staged filesystem writes and durable event ordering end to end."
)]
async fn public_project_write_uses_staged_store_protocol_and_returns_before_next_turn() {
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
            arguments: serde_json::json!({
                "path": "notes/output.txt",
                "content": "durable file",
                "expected_hash": null
            }),
            fragment:
                r#"{"path":"notes/output.txt","content":"durable file","expected_hash":null}"#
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
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "write notes/output.txt",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(project_root.join("notes/output.txt")).unwrap(),
        "durable file"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let proposal = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 1, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let effect_intent = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::EffectIntent { run: event_run, .. }
                    if event_run == run
            )
        })
        .unwrap();
    let file_intent = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::FileWriteIntent { .. }
            )
        })
        .unwrap();
    let file_settled = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::FileWriteSettled {
                    status: hull_core::FileWriteStatus::Installed,
                    ..
                }
            )
        })
        .unwrap();
    let effect_settled = events
        .iter()
        .position(|envelope| matches!(envelope.event, hull_core::DomainEvent::EffectSettled { .. }))
        .unwrap();
    let result = events
        .iter()
        .position(|envelope| {
            matches!(
                envelope.event,
                hull_core::DomainEvent::TranscriptCommitted { run: event_run, sequence: 2, .. }
                    if event_run == run
            )
        })
        .unwrap();
    assert!(proposal < effect_intent);
    assert!(effect_intent < file_intent);
    assert!(file_intent < file_settled);
    assert!(file_settled < effect_settled);
    assert!(effect_settled < result);
}

#[tokio::test]
async fn stale_project_write_hash_does_not_install_or_leave_a_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), b"current").unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let context = runtime
        .store_call(move |store| {
            store.create_project(CommandId::new(), project, "Mutation conflict")?;
            store.create_seat(CommandId::new(), project, seat, "Builder", "builder")?;
            store.create_task(
                CommandId::new(),
                project,
                task,
                "Guard a write",
                QueueItemId::new(),
                seat,
            )?;
            let fence = store
                .acquire_owner(
                    seat,
                    "project-mutation-conflict-test",
                    Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
                )?
                .fence;
            let context = RunContext::new(
                run,
                task,
                Scope::new(project, None, None).unwrap(),
                fence,
                Vec::new(),
            );
            store.begin_run(CommandId::new(), context.clone())?;
            Ok(context)
        })
        .await
        .unwrap();

    let result = runtime
        .write_project_file_for_turn(
            project,
            project_root,
            &super::project_mutation::ProjectMutationContext::new(context.clone(), 1).unwrap(),
            ProjectRelativePath::new("notes.txt").unwrap(),
            Some(ContentHash::sha256(b"stale")),
            b"replacement".to_vec(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(result.is_none());
    assert_eq!(
        fs::read(root.path().join("project/notes.txt")).unwrap(),
        b"current"
    );

    let fence = context.owner;
    let snapshots = runtime
        .store_call(move |store| store.project_mutation_snapshots(project, run, seat, 1, fence))
        .await
        .unwrap();
    assert_eq!(snapshots, Vec::new());
}

#[tokio::test]
async fn project_edit_accepts_a_read_from_the_same_run_in_the_previous_tool_round() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("notes.txt"), "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: None,
            saw_changed_file_error: saw_changed_file_error.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Replace before with after",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(!saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(
        fs::read_to_string(project_root.join("notes.txt")).unwrap(),
        "after"
    );
}

#[tokio::test]
async fn project_edit_rejects_a_file_changed_after_the_authorized_read() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let file_path = project_root.join("notes.txt");
    fs::write(&file_path, "before").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_read_result = Arc::new(AtomicBool::new(false));
    let saw_changed_file_error = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ProjectReadThenEditProvider {
            calls: calls.clone(),
            saw_read_result: saw_read_result.clone(),
            change_file_before_edit: Some(file_path.clone()),
            saw_changed_file_error: saw_changed_file_error.clone(),
        }),
        vec![
            ToolRegistration::project_file_read(project, project_root.clone()),
            ToolRegistration::project_edit(project, project_root.clone()),
        ],
    );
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
            "Edit the file only if it has not changed",
            Some(32),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(saw_read_result.load(Ordering::SeqCst));
    assert!(saw_changed_file_error.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(file_path).unwrap(), "external change");
}

#[tokio::test]
async fn public_project_read_returns_bounded_project_content_to_next_turn() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(project_root.join("docs")).unwrap();
    fs::write(project_root.join("docs/readme.txt"), "project content").unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            arguments: serde_json::json!({"path": "docs/readme.txt"}),
            fragment: r#"{"path":"docs/readme.txt"}"#.into(),
        }),
        vec![ToolRegistration::project_file_read(project, project_root)],
    );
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
            "read docs/readme.txt",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
}

async fn transcript_path_for_run(
    runtime: &Runtime,
    project: ProjectId,
    run: RunId,
    artifact_root: &std::path::Path,
) -> std::path::PathBuf {
    let artifact = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events
        .into_iter()
        .find_map(|event| match event.event {
            hull_core::DomainEvent::TranscriptCommitted {
                run: committed_run,
                artifact,
                sequence: 2,
            } if committed_run == run => Some(artifact),
            _ => None,
        })
        .unwrap();
    artifact_root.join("artifacts").join(artifact.path.as_str())
}

#[tokio::test]
async fn runtime_exposes_skill_metadata_then_loads_the_body_on_request() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_root = root.path().join("user");
    let skill_dir = project_root.join(".agents/skills/review-diff");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: review-diff\ndescription: Review project changes.\n---\nPRIVATE_SKILL_BODY",
    )
    .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let saw_index = Arc::new(AtomicBool::new(false));
    let saw_body = Arc::new(AtomicBool::new(false));
    let loaded_bodies = Arc::new(Mutex::new(Vec::new()));
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(SkillToolProvider {
            calls: calls.clone(),
            saw_metadata_only_index: saw_index.clone(),
            saw_loaded_body: saw_body.clone(),
            loaded_bodies: loaded_bodies.clone(),
        }),
        vec![ToolRegistration::skill(user_root)],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "skill fixture".into(),
            root: Some(project_root),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "load skill".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let first_run = RunId::new();
    runtime
        .submit(generate_command(
            CommandId::new(),
            first_run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Use the review-diff skill",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(saw_index.load(Ordering::SeqCst));
    assert!(saw_body.load(Ordering::SeqCst));

    let transcript_path = transcript_path_for_run(&runtime, project, first_run, root.path()).await;
    let transcript_before_refresh = fs::read(&transcript_path).unwrap();
    assert!(String::from_utf8_lossy(&transcript_before_refresh).contains("PRIVATE_SKILL_BODY"));

    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: review-diff\ndescription: Review refreshed project changes.\n---\nUPDATED_SKILL_BODY",
    )
    .unwrap();
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Use the refreshed review-diff skill",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let loaded_bodies = loaded_bodies.lock().unwrap();
    assert!(loaded_bodies[0].contains("PRIVATE_SKILL_BODY"));
    assert!(loaded_bodies[1].contains("UPDATED_SKILL_BODY"));
    assert_eq!(
        fs::read(transcript_path).unwrap(),
        transcript_before_refresh
    );
}

#[cfg(unix)]
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn runtime_command_registry_expands_context_safely_and_reports_name_collisions() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_root = root.path().join("user");
    let commands_root = project_root.join(".agents/commands");
    let skills_root = project_root.join(".agents/skills");
    fs::create_dir_all(&commands_root).unwrap();
    fs::create_dir_all(skills_root.join("review-diff")).unwrap();
    fs::create_dir_all(user_root.join(".claude/commands")).unwrap();

    fs::write(
        skills_root.join("review-diff/SKILL.md"),
        "---\nname: review-diff\ndescription: Review project changes.\n---\nSkill shortcut body.",
    )
    .unwrap();
    fs::write(
        commands_root.join("review-diff.md"),
        "---\ndescription: Review a request with bounded project context.\n---\nReview $1 in $2. Request: $ARGUMENTS. Notes: @notes.md",
    )
    .unwrap();
    fs::write(
        user_root.join(".claude/commands/review-diff.md"),
        "Lower-priority user command.",
    )
    .unwrap();
    fs::write(
        commands_root.join("help.md"),
        "---\ndescription: Conflicts with a built-in.\n---\nNot a replacement for the built-in.",
    )
    .unwrap();
    fs::write(commands_root.join("unsafe-context.md"), "Read @external.md").unwrap();
    fs::write(commands_root.join("large-context.md"), "Read @large.md").unwrap();
    fs::write(project_root.join("notes.md"), "SAFE_CONTEXT_MARKER").unwrap();
    let outside_file = root.path().join("outside.md");
    fs::write(&outside_file, "OUTSIDE_CONTEXT_MARKER").unwrap();
    std::os::unix::fs::symlink(&outside_file, project_root.join("external.md")).unwrap();
    fs::write(project_root.join("large.md"), "x".repeat(64 * 1024 + 1)).unwrap();
    std::os::unix::fs::symlink(&outside_file, commands_root.join("linked-command.md")).unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "Command acceptance".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Exercise project command".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let registry = runtime
        .command_registry(project, Some(&user_root))
        .await
        .unwrap();
    let review = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "review-diff")
        .unwrap();
    assert_eq!(review.kind, CommandKind::Custom);
    assert_eq!(review.scope, Some(CommandScope::Project));
    assert_eq!(
        review.source.as_deref(),
        Some(commands_root.join("review-diff.md").as_path())
    );
    assert!(
        review
            .shadowed_sources
            .iter()
            .any(|source| { source.ends_with(".agents/skills/review-diff/SKILL.md") })
    );
    assert!(
        review
            .shadowed_sources
            .iter()
            .any(|source| { source.ends_with(".claude/commands/review-diff.md") })
    );
    let help = registry
        .entries()
        .iter()
        .find(|entry| entry.name == "help")
        .unwrap();
    assert_eq!(help.kind, CommandKind::BuiltIn);
    assert!(
        help.shadowed_sources
            .iter()
            .any(|source| source.ends_with(".agents/commands/help.md"))
    );

    let original = "/review-diff \"login failure\" api additional context";
    let invocation = registry.parse(original).unwrap().unwrap();
    let expanded = registry.expand(&invocation, Some(&project_root)).unwrap();
    assert_eq!(expanded.original_message, original);
    assert!(
        expanded
            .instruction_layer
            .contains("Review login failure in api.")
    );
    assert!(
        expanded
            .instruction_layer
            .contains("Request: login failure api additional context.")
    );
    assert!(expanded.instruction_layer.contains("SAFE_CONTEXT_MARKER"));
    assert_eq!(
        registry.expand(
            &registry.parse("/unsafe-context").unwrap().unwrap(),
            Some(&project_root)
        ),
        Err(CommandError::ContextFile)
    );
    assert_eq!(
        registry.expand(
            &registry.parse("/large-context").unwrap().unwrap(),
            Some(&project_root)
        ),
        Err(CommandError::TooLarge)
    );
    assert_eq!(
        registry.expand(
            &registry.parse("/linked-command").unwrap().unwrap(),
            Some(&project_root)
        ),
        Err(CommandError::Changed)
    );

    let message = Message::new(
        MessageId::new(),
        Role::User,
        vec![
            ContentBlock::Text {
                text: expanded.instruction_layer,
            },
            ContentBlock::Text {
                text: expanded.original_message,
            },
        ],
    );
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
            messages: vec![message],
            max_output_tokens: Some(64),
            effort: None,
        })
        .await
        .unwrap();

    let requests = requests.lock().unwrap();
    let user_message = requests[0]
        .iter()
        .find(|message| message.role() == Role::User)
        .unwrap();
    assert!(matches!(
        &user_message.content()[0],
        ContentBlock::Text { text }
            if text.contains("SAFE_CONTEXT_MARKER") && text.contains("<hull-command name=\"/review-diff\"")
    ));
    assert!(matches!(
        &user_message.content()[1],
        ContentBlock::Text { text } if text == original
    ));
}

#[cfg(unix)]
#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey verifies hook execution, prompt context, and audit isolation together."
)]
async fn session_start_hook_runs_once_and_adds_context_without_exposing_audit_records() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("workspace");
    let user_data_dir = root.path().join("user");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    std::fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&serde_json::json!({
            "hooks": {
                "SessionStart": [{
                    "matcher": "startup",
                    "hooks": [{
                        "type": "command",
                        "command": "printf x >> .hook-count; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"SessionStart\",\"additionalContext\":\"HOOK_CONTEXT_MARKER\"}}'"
                    }]
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let route = Route::new(
        RouteId::from("scripted-route"),
        ProviderId::from("scripted"),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: BTreeSet::from([Capability::Streaming]).into(),
        },
    );
    let runtime = Runtime::new_with_mcp_servers_and_hooks(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![route],
        vec![ProviderRegistration {
            id: ProviderId::from("scripted"),
            name: "scripted".to_owned(),
            adapter: Arc::new(PromptCaptureProvider {
                requests: requests.clone(),
            }),
        }],
        Vec::new(),
        Vec::new(),
        Some(hooks::HookConfigPaths {
            user_data_dir,
            project_root: project_root.clone(),
        }),
    )
    .await
    .unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "SessionStart hooks".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Run startup hook".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Start work",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(project_root.join(".hook-count")).unwrap(),
        "x"
    );
    let requests = requests.lock().unwrap();
    assert!(requests[0].iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text == "HOOK_CONTEXT_MARKER")
            })
    }));
    assert!(!requests[0].iter().any(|message| {
        message.content().iter().any(|block| match block {
            ContentBlock::ToolCall(call) => call.name() == "hull_hook.SessionStart",
            ContentBlock::ToolResult(_) => true,
            _ => false,
        })
    }));
}

#[test]
fn host_tool_schema_keywords_are_rejected_at_registration() {
    let root = tempfile::tempdir().unwrap();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string", "pattern": "^[a-z]+$"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let registration = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: Arc::new(AtomicUsize::new(0)),
    }));
    let result = Runtime::new_with_tools(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        Vec::new(),
        Vec::new(),
        vec![registration],
    );
    assert!(matches!(result, Err(RuntimeError::InvalidToolRegistration)));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn public_generate_replay_returns_original_receipt_without_lease_leak() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let scope = Scope::new(project, None, None).unwrap();
    create_project_and_task(&runtime, project, seat, task).await;

    let first = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "same request",
            Some(32),
        ))
        .await
        .unwrap();
    let cursor_after_first = runtime.snapshot(project).await.unwrap().cursor;
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    // Reopening the same SQLite database proves replay state is durable, not an in-memory cache.
    let runtime = Runtime::new(
        Store::open(root.path().join("store.sqlite")).unwrap(),
        root.path().join("artifacts"),
        vec![],
        vec![],
    )
    .unwrap();
    let replay = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "same request",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    let changed_payload = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "changed request",
            Some(32),
        ))
        .await;
    assert!(matches!(
        changed_payload,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    let changed_limit = runtime
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            scope.clone(),
            seat,
            message_id,
            "same request",
            Some(33),
        ))
        .await;
    assert!(matches!(
        changed_limit,
        Err(RuntimeError::Store(StoreError::CommandPayloadConflict))
    ));
    assert_eq!(
        runtime.snapshot(project).await.unwrap().cursor,
        cursor_after_first
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 1);

    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(ScriptedProvider {
            calls: Some(provider_calls.clone()),
        }),
    );
    let next = runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            scope,
            seat,
            MessageId::new(),
            "next request",
            Some(32),
        ))
        .await;
    assert!(next.is_ok(), "subsequent run failed after replay: {next:?}");
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
}

#[tokio::test]
async fn public_cancel_persists_cancelled_run_and_unknown_usage() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(HangingProvider {
            started: started.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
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
                    messages: Vec::new(),
                    effort: None,
                    max_output_tokens: Some(16),
                })
                .await
        })
    };
    started.notified().await;
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap();
    let generation_result = generation.await.unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "generation result: {generation_result:?}"
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_cancelled_event_order(&events.events, run, attempt);
    assert_eq!(
        runtime
            .shutdown(ShutdownMode::Drain)
            .await
            .unwrap()
            .still_running,
        0
    );
}

#[tokio::test]
async fn drain_shutdown_waits_for_active_provider_generation() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(GatedProvider {
            started: started.clone(),
            release: release.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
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
                    messages: Vec::new(),
                    effort: None,
                    max_output_tokens: Some(16),
                })
                .await
        })
    };
    started.notified().await;
    let shutdown = {
        let runtime = runtime.clone();
        tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
    };
    tokio::task::yield_now().await;
    assert!(!shutdown.is_finished());
    release.notify_one();
    assert!(generation.await.unwrap().is_ok());
    let report = shutdown.await.unwrap().unwrap();
    assert_eq!(report.still_running, 0);
}

#[tokio::test]
async fn cancel_active_shutdown_waits_for_cancelled_provider_generation() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(HangingProvider {
            started: started.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(generate_command(
                    CommandId::new(),
                    RunId::new(),
                    AttemptId::new(),
                    task,
                    Scope::new(project, None, None).unwrap(),
                    seat,
                    MessageId::new(),
                    "cancel on shutdown",
                    Some(16),
                ))
                .await
        })
    };
    started.notified().await;

    let report = runtime.shutdown(ShutdownMode::CancelActive).await.unwrap();
    assert_eq!(report.cancelled, 1);
    assert_eq!(report.still_running, 0);
    assert!(matches!(
        generation.await.unwrap(),
        Err(RuntimeError::Provider(ProviderError::Cancelled))
    ));
}

#[tokio::test]
async fn shutdown_waits_for_in_flight_store_worker_before_returning() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let worker = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .store_call(move |_store| {
                    let _ = started_tx.send(());
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .await
        })
    };
    started_rx.await.expect("blocking Store worker started");

    let shutdown = {
        let runtime = runtime.clone();
        tokio::spawn(async move { runtime.shutdown(ShutdownMode::Drain).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !runtime.inner.shutting_down.load(Ordering::Acquire) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("shutdown begins accepting no further operations");
    tokio::task::yield_now().await;
    let shutdown_returned_early = shutdown.is_finished();
    release_tx.send(()).unwrap();
    worker.await.unwrap().unwrap();
    shutdown.await.unwrap().unwrap();
    assert!(
        !shutdown_returned_early,
        "shutdown returned while a Store worker still held a Store clone"
    );
    assert!(matches!(
        runtime.snapshot(ProjectId::new()).await,
        Err(RuntimeError::ShuttingDown)
    ));

    let reopened = Store::open(root.path().join("store.sqlite")).unwrap();
    drop(runtime);
    drop(reopened);
}

#[tokio::test]
async fn public_project_apply_patch_dispatch_installs_validated_files_and_undo_restores_them() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_result = Arc::new(AtomicBool::new(false));
    let project = ProjectId::new();
    let patch = "*** Begin Patch\n*** Add File: created.txt\n+from patch\n*** Add File: second.txt\n+second patch\n*** End Patch";
    let arguments = serde_json::json!({"patch": patch});
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ConfigurableToolProvider {
            calls: provider_calls.clone(),
            saw_tool_result: saw_result.clone(),
            fragment: serde_json::to_string(&arguments).unwrap(),
            arguments,
        }),
        vec![ToolRegistration::project_apply_patch(
            project,
            project_root.clone(),
        )],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "fixture".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "generate".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    runtime
        .submit(generate_command(
            CommandId::new(),
            RunId::new(),
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "create the file with a patch",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(
        fs::read_to_string(project_root.join("created.txt")).unwrap(),
        "from patch\n"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("second.txt")).unwrap(),
        "second patch\n"
    );
    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert!(saw_result.load(Ordering::SeqCst));
    assert_eq!(
        runtime
            .latest_project_undo_file_count(project, seat)
            .await
            .unwrap(),
        Some(2)
    );

    let undo = runtime
        .undo_latest_project_turn(project, seat, project_root.clone())
        .await
        .unwrap();
    assert_eq!(
        undo.restored_paths,
        vec![
            ProjectRelativePath::new("created.txt").unwrap(),
            ProjectRelativePath::new("second.txt").unwrap(),
        ],
        "undo result: {undo:?}"
    );
    assert!(!project_root.join("created.txt").exists());
    assert!(!project_root.join("second.txt").exists());
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This stress test repeats the complete public Runtime generate/shutdown/reopen path."
)]
async fn runtime_shutdown_reopens_coordinator_after_two_hundred_runs() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let provider_calls = Arc::new(AtomicUsize::new(0));

    for iteration in 0..200 {
        let runtime = test_runtime_with(
            root.path(),
            Arc::new(ScriptedProvider {
                calls: Some(provider_calls.clone()),
            }),
        );
        if iteration == 0 {
            create_project_and_task(&runtime, project, seat, task).await;
        }
        runtime
            .submit(generate_command(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
                task,
                Scope::new(project, None, None).unwrap(),
                seat,
                MessageId::new(),
                "stress coordinator shutdown",
                Some(8),
            ))
            .await
            .unwrap();
        runtime.shutdown(ShutdownMode::Drain).await.unwrap();
        drop(runtime);
        drop(Store::open(root.path().join("store.sqlite")).unwrap());
    }

    assert_eq!(provider_calls.load(Ordering::SeqCst), 200);
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey verifies scoped work routing, blocked state, durable evidence, acceptance, and replay ordering."
)]
async fn public_work_facade_routes_completes_and_accepts_with_replay_before_file_read() {
    use hull_core::{Actor, MissionId, SliceId};
    use hull_store::{CreateMissionInput, CreateSliceInput, CreateWorkInput};

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let first_seat = SeatId::new();
    let second_seat = SeatId::new();
    let task = TaskId::new();
    let mission = MissionId::new();
    let slice = SliceId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "workflow-facade".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    for seat in [first_seat, second_seat] {
        runtime
            .submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat,
                name: "workflow-owner".into(),
                role: "worker".into(),
            })
            .await
            .unwrap();
    }
    runtime
        .submit(RuntimeCommand::CreateMission {
            input: CreateMissionInput {
                command_id: CommandId::new(),
                project,
                mission,
                name: "slice-mission".into(),
            },
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSlice {
            input: CreateSliceInput {
                command_id: CommandId::new(),
                parent: Scope::new(project, Some(mission), None).unwrap(),
                slice,
                name: "implementation".into(),
            },
        })
        .await
        .unwrap();
    let scope = Scope::new(project, Some(mission), Some(slice)).unwrap();
    let first_obligation = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::CreateWork {
            input: CreateWorkInput {
                command_id: CommandId::new(),
                task,
                scope: scope.clone(),
                title: "Implement a workflow".into(),
                outcome: "A durable, reviewable result".into(),
                done_condition: "Evidence is attached and accepted".into(),
                first_obligation,
                owner: first_seat,
                source_revision: None,
            },
        })
        .await
        .unwrap();

    let first_holder = "workflow-first-owner".to_owned();
    let first_owner = runtime
        .acquire_owner(
            first_seat,
            first_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let successor = QueueItemId::new();
    runtime
        .submit(RuntimeCommand::HandoffWork {
            command_id: CommandId::new(),
            task,
            source: first_obligation,
            successor,
            from_owner: first_seat,
            to_owner: second_seat,
            fence: first_owner.fence,
        })
        .await
        .unwrap();
    runtime
        .release_owner(first_owner.fence, first_holder)
        .await
        .unwrap();
    let second_holder = "workflow-second-owner".to_owned();
    let second_owner = runtime
        .acquire_owner(
            second_seat,
            second_holder.clone(),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::minutes(5)),
        )
        .await
        .unwrap();
    let before_block = runtime.work_snapshot(project, task, 32).await.unwrap();
    assert_eq!(before_block.scope, scope);
    assert_eq!(before_block.obligations.len(), 2);
    let active = before_block
        .obligations
        .iter()
        .find(|obligation| obligation.id == successor)
        .unwrap();
    assert_eq!(active.owner, second_seat);
    assert_eq!(active.state, hull_store::QueueItemState::Pending);
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: second_owner.fence,
            reason: Some("waiting on review input".into()),
        })
        .await
        .unwrap();
    let blocked = runtime.work_snapshot(project, task, 32).await.unwrap();
    let active = blocked
        .obligations
        .iter()
        .find(|obligation| obligation.id == successor)
        .unwrap();
    assert_eq!(
        active.blocked_reason.as_deref(),
        Some("waiting on review input")
    );
    runtime
        .submit(RuntimeCommand::SetObligationBlocked {
            command_id: CommandId::new(),
            task,
            item: successor,
            expected_queue_version: active.queue_version,
            fence: second_owner.fence,
            reason: None,
        })
        .await
        .unwrap();

    let artifact_bytes = b"accepted workflow evidence";
    let artifact = ArtifactRef {
        path: ProjectRelativePath::new(format!("{project}/work/result.txt")).unwrap(),
        content_hash: ContentHash::sha256(artifact_bytes),
        media_type: Some("text/plain".into()),
    };
    let artifact_path = root.path().join("artifacts").join(artifact.path.as_str());
    fs::create_dir_all(artifact_path.parent().unwrap()).unwrap();
    fs::write(&artifact_path, artifact_bytes).unwrap();
    let complete_id = CommandId::new();
    let complete_command = || RuntimeCommand::CompleteWorkWithEvidence {
        command_id: complete_id,
        project,
        task,
        item: successor,
        expected_work_revision: 1,
        fence: second_owner.fence,
        evidence: vec![artifact.clone()],
    };
    let receipt = runtime.submit(complete_command()).await.unwrap();
    fs::remove_file(&artifact_path).unwrap();
    assert_eq!(runtime.submit(complete_command()).await.unwrap(), receipt);

    let completed = runtime.work_snapshot(project, task, 32).await.unwrap();
    assert_eq!(completed.revision, 2);
    assert_eq!(completed.evidence.len(), 1);
    assert_eq!(
        completed
            .obligations
            .iter()
            .find(|obligation| obligation.id == successor)
            .unwrap()
            .state,
        hull_store::QueueItemState::Completed
    );
    runtime
        .release_owner(second_owner.fence, second_holder)
        .await
        .unwrap();
    assert!(matches!(
        runtime
            .submit(RuntimeCommand::AcceptWork {
                command_id: CommandId::new(),
                task,
                actor: Actor::Seat(second_seat),
                expected_work_revision: completed.revision,
                evidence: vec![artifact.clone()],
            })
            .await,
        Err(RuntimeError::Store(StoreError::WrongOwner))
    ));
    runtime
        .submit(RuntimeCommand::AcceptWork {
            command_id: CommandId::new(),
            task,
            actor: Actor::User,
            expected_work_revision: completed.revision,
            evidence: vec![artifact],
        })
        .await
        .unwrap();
    assert!(
        runtime
            .work_snapshot(project, task, 32)
            .await
            .unwrap()
            .acceptance
            .is_some()
    );
}

#[tokio::test]
async fn scheduled_routine_admission_replays_the_same_work_after_advancing_its_due_projection() {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision,
    };

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "scheduled-routine".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "routine-target".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();

    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .unwrap();
    let now = Timestamp::now();
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply with hi".into(),
                    done_condition: "A short reply is recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff { at: now },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();

    let admission_time = Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1));
    let frozen = runtime
        .prepare_scheduled_occurrence(project, routine, admission_time)
        .await
        .unwrap()
        .expect("the one-off routine is due");
    let first = runtime
        .admit_scheduled_occurrence(project, frozen.clone())
        .await
        .unwrap();
    let replay = runtime
        .admit_scheduled_occurrence(project, frozen)
        .await
        .unwrap();

    assert!(first.newly_created);
    assert!(!replay.newly_created);
    assert_eq!(first.command_id, replay.command_id);
    assert_eq!(first.receipt, replay.receipt);
    assert_eq!(first.occurrence.id, replay.occurrence.id);
    assert!(first.occurrence.task.is_some());
    assert!(first.occurrence.wake.is_some());
    assert_eq!(
        runtime
            .routine(project, routine)
            .await
            .unwrap()
            .unwrap()
            .definition
            .next_due,
        None
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises the Runtime timer, durable scheduled admission, and wake projection together."
)]
async fn scheduler_admits_a_due_routine_once_and_advances_its_projection() {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision,
    };
    use std::{future::Future, pin::Pin, time::Duration};

    struct FixedClock(Timestamp);

    impl SchedulerClock for FixedClock {
        fn now(&self) -> Timestamp {
            self.0
        }

        fn sleep_until<'a>(
            &'a self,
            _: Timestamp,
        ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
            Box::pin(std::future::pending())
        }
    }

    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "scheduler-integration".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "scheduled-worker".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
    let now = Timestamp::now();
    let holder = "routine-scheduler-test-target".to_owned();
    let owner = runtime
        .acquire_owner(
            seat,
            holder.clone(),
            Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(20)),
        )
        .await
        .unwrap();
    let dormant = runtime
        .reconcile_seat_idle(
            CommandId::new(),
            project,
            seat,
            owner.fence,
            SourceRevision::new(
                ProjectRelativePath::new("seat.toml").unwrap(),
                ContentHash::sha256(b"routine target idle policy"),
            ),
            now,
            Some(Timestamp::from_utc(
                now.as_utc() - chrono::Duration::minutes(1),
            )),
            crate::lifecycle::IdlePolicy {
                enabled: true,
                idle_after: chrono::Duration::seconds(10),
            },
            100,
        )
        .await
        .unwrap();
    assert_eq!(dormant, crate::lifecycle::IdleDecision::Dormant);
    runtime.release_owner(owner.fence, holder).await.unwrap();
    let now = Timestamp::now();

    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .unwrap();

    let due = Timestamp::from_utc(now.as_utc() - chrono::Duration::seconds(1));
    let routine = RoutineId::new();
    runtime
        .create_routine(CreateRoutineInput {
            command_id: CommandId::new(),
            scheduled_at: now,
            definition: RoutineDefinition {
                id: routine,
                revision: RoutineRevision::FIRST,
                scope: Scope::new(project, None, None).unwrap(),
                target: seat,
                work: PinnedRoutineWork {
                    outcome: "Reply with hi".into(),
                    done_condition: "A short reply is recorded".into(),
                    payload: authored.payload,
                    source_revision: authored.source_revision,
                },
                recurrence: Recurrence::OneOff { at: due },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();

    let clock = Arc::new(FixedClock(now));
    runtime
        .start_routine_scheduler_with_clock(clock.clone())
        .unwrap();
    assert_eq!(runtime.scheduler_now().unwrap(), now);
    let admitted = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if runtime
                .routine(project, routine)
                .await
                .unwrap()
                .unwrap()
                .definition
                .next_due
                .is_none()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    let wakes = runtime.pending_wakes_due(project, now, 10).await.unwrap();
    assert_eq!(wakes.len(), 1);
    let wake = wakes[0].clone();
    let dispatch = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "routine-scheduler-test".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
            route: RouteId::from("scripted-route"),
            route_source: SourceRevision::new(
                ProjectRelativePath::new("routes/test.toml").unwrap(),
                ContentHash::sha256(b"scheduled routine test route"),
            ),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await
        .unwrap();
    assert!(matches!(dispatch, WakeDispatchOutcome::Dispatched { wake: id, .. } if id == wake.id));
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert!(
        events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                state: RunState::Running,
                ..
            }
        )),
        "scheduled wake must start a run for its task"
    );
    assert!(
        events.events.iter().any(|event| matches!(
            event.event,
            hull_core::DomainEvent::RunTransitioned {
                state: RunState::Completed,
                ..
            }
        )),
        "the scripted provider should complete the admitted scheduled run"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    assert!(
        admitted,
        "scheduler durably admitted the one-off occurrence"
    );
}

#[cfg(unix)]
mod shell_background;

#[tokio::test]
async fn session_start_hook_context_is_recorded_and_not_replayed_on_runtime_restart() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let stdin_path = root.path().join("session-start-stdin.json");
    let marker_path = root.path().join("session-start-count");
    let additional_context = "SessionStart context from the fixture";
    let output = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": additional_context,
        }
    })
    .to_string();
    let command = format!(
        "cat > '{}'; printf x >> '{}'; printf '%s' '{}'",
        stdin_path.display(),
        marker_path.display(),
        output
    );
    let config = serde_json::json!({
        "hooks": {
            "SessionStart": [{
                "matcher": "startup",
                "hooks": [{"type": "command", "command": command}]
            }]
        }
    });
    std::fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = Arc::new(PromptCaptureProvider {
        requests: requests.clone(),
    });
    let runtime =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter.clone()).await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Use startup context",
            Some(32),
        ))
        .await
        .unwrap();

    let input: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&stdin_path).unwrap()).unwrap();
    assert_eq!(input["session_id"], run.to_string());
    assert_eq!(input["cwd"], project_root.to_string_lossy().as_ref());
    assert_eq!(input["hook_event_name"], "SessionStart");
    assert_eq!(std::fs::read_to_string(&marker_path).unwrap(), "x");
    assert!(requests.lock().unwrap().iter().any(|request| {
        request.iter().any(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text.contains(additional_context))
                })
        })
    }));
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.name() == "hull_hook.SessionStart")
        })
    }));
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.starts_with("hull_hook.SessionStartComplete:"))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);

    let restarted =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter).await;
    assert_eq!(
        std::fs::read_to_string(&marker_path).unwrap(),
        "x",
        "opening a Runtime must not replay an already recorded hook"
    );
    restarted.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_prompt_submit_exit_two_prevents_provider_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{"type": "command", "command": "exit 2"}]
            }]
        }
    });
    std::fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    )
    .await;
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
            "This prompt must be vetoed",
            Some(32),
        ))
        .await
        .unwrap();

    assert!(
        requests.lock().unwrap().is_empty(),
        "exit 2 from UserPromptSubmit must veto before the model provider is called"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pre_tool_use_transform_reaches_file_write_after_schema_and_path_checks() {
    let root = tempfile::tempdir().unwrap();
    let initial = serde_json::json!({
        "path": "original.txt",
        "content": "original",
        "expected_hash": null
    });
    let transformed = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "path": "rewritten.txt",
                "content": "rewritten by hook",
                "expected_hash": null
            }
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{transformed}'");
    let (runtime, _project, run, project_root, submission) =
        Box::pin(run_hooked_project_write(root.path(), initial, &command)).await;
    assert!(
        submission.is_ok(),
        "safe transformed input should dispatch: {submission:?}"
    );
    assert_eq!(
        fs::read_to_string(project_root.join("rewritten.txt")).unwrap(),
        "rewritten by hook"
    );
    assert!(!project_root.join("original.txt").exists());
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Success { .. }))
        })
    }));
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn pre_tool_use_rejects_invalid_transforms_and_returns_veto_as_tool_error() {
    let initial = serde_json::json!({
        "path": "original.txt",
        "content": "original",
        "expected_hash": null
    });
    let root = tempfile::tempdir().unwrap();
    let invalid = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {"path": "missing-content.txt"}
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{invalid}'");
    let (runtime, _project, run, project_root, submission) = Box::pin(run_hooked_project_write(
        root.path(),
        initial.clone(),
        &command,
    ))
    .await;
    assert!(
        submission.is_ok(),
        "schema rejection should be returned as a tool result: {submission:?}"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Error { code, .. } if code == "invalid_hook_input"))
        })
    }));
    assert!(!project_root.join("missing-content.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let root = tempfile::tempdir().unwrap();
    let (runtime, _project, run, project_root, submission) = Box::pin(run_hooked_project_write(
        root.path(),
        initial.clone(),
        "cat >/dev/null; exit 2",
    ))
    .await;
    assert!(
        submission.is_ok(),
        "veto should be returned as a tool result: {submission:?}"
    );
    let transcript = runtime.load_transcript_history(run).await.unwrap();
    assert!(transcript.iter().any(|message| {
        message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolResult(result)
                if matches!(result.outcome(), ToolOutcome::Denied { .. }))
        })
    }));
    assert!(!project_root.join("original.txt").exists());
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let root = tempfile::tempdir().unwrap();
    let traversal = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {
                "path": "../outside-from-hook.txt",
                "content": "must stay inside the project",
                "expected_hash": null
            }
        }
    })
    .to_string()
    .replace('\'', "'\\''");
    let command = format!("cat >/dev/null; printf '%s' '{traversal}'");
    let (runtime, _project, _run, project_root, submission) =
        Box::pin(run_hooked_project_write(root.path(), initial, &command)).await;
    assert!(matches!(
        submission,
        Err(RuntimeError::InvalidToolArguments)
    ));
    assert!(
        !project_root
            .parent()
            .unwrap()
            .join("outside-from-hook.txt")
            .exists()
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn user_prompt_submit_is_not_replayed_when_same_run_reopens() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    fs::create_dir_all(&project_root).unwrap();
    fs::create_dir_all(&user_data_dir).unwrap();
    let marker_path = root.path().join("prompt-hook-count");
    let command = format!(
        "cat >/dev/null; printf '{{}}'; printf x >> '{}'",
        marker_path.display()
    );
    let config = serde_json::json!({
        "hooks": {
            "UserPromptSubmit": [{
                "hooks": [{"type": "command", "command": command}]
            }]
        }
    });
    fs::write(
        user_data_dir.join("hooks.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let adapter = Arc::new(PromptCaptureProvider {
        requests: requests.clone(),
    });
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let command_id = CommandId::new();
    let message_id = MessageId::new();
    let first =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter.clone()).await;
    create_project_and_task(&first, project, seat, task).await;
    first
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Continue this run",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&marker_path).unwrap(), "x");
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(first);

    let reopened =
        test_runtime_with_hooks(root.path(), &project_root, &user_data_dir, adapter).await;
    reopened
        .submit(generate_command(
            command_id,
            run,
            attempt,
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            message_id,
            "Continue this run",
            Some(32),
        ))
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(&marker_path).unwrap(),
        "x",
        "replaying the same durable run after Runtime restart must not invoke UserPromptSubmit twice"
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    reopened.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn stop_exit_two_runs_one_continuation_with_the_authored_reason() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let hooks_config = serde_json::json!({
        "hooks": {
            "Stop": [{
                "hooks": [{
                    "type": "command",
                    "command": "cat >> stop-inputs.jsonl; printf '\\n' >> stop-inputs.jsonl; printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"Stop\",\"decision\":\"continue\",\"reason\":\"Finish the acceptance test.\"}}'; exit 2"
                }]
            }]
        }
    });
    std::fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&hooks_config).unwrap(),
    )
    .unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_reason = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_hooks(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(StopContinuationProvider {
            calls: provider_calls.clone(),
            saw_reason: saw_reason.clone(),
        }),
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Run the requested check",
            Some(64),
        ))
        .await
        .unwrap();

    let transcript_text = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap()
        .iter()
        .filter_map(|record| {
            let path = root
                .path()
                .join("artifacts")
                .join(record.artifact.path.as_str());
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Message>(&bytes).ok())
        })
        .flat_map(|message| message.content().to_vec())
        .map(|block| format!("{block:?}"))
        .collect::<Vec<_>>();
    assert_eq!(
        provider_calls.load(Ordering::SeqCst),
        2,
        "transcript: {transcript_text:?}"
    );
    assert!(
        saw_reason.load(Ordering::SeqCst),
        "transcript: {transcript_text:?}"
    );
    let hook_inputs = std::fs::read_to_string(project_root.join("stop-inputs.jsonl")).unwrap();
    let inputs = hook_inputs
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0]["stop_hook_active"], false);
    assert_eq!(inputs[1]["stop_hook_active"], true);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime journey proves PostToolUse sees and follows a persisted real tool result."
)]
async fn post_tool_use_feedback_reaches_provider_after_result_is_recorded() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    let user_data_dir = root.path().join("user-data");
    std::fs::create_dir_all(&project_root).unwrap();
    std::fs::create_dir_all(&user_data_dir).unwrap();
    let hooks_config = serde_json::json!({
        "hooks": {
            "PostToolUse": [{
                "matcher": "echo",
                "hooks": [{
                    "type": "command",
                    "command": "printf '%s' '{\"hookSpecificOutput\":{\"hookEventName\":\"PostToolUse\",\"additionalContext\":\"POST_TOOL_FEEDBACK\"}}'"
                }]
            }]
        }
    });
    std::fs::write(
        project_root.join("hooks.json"),
        serde_json::to_vec(&hooks_config).unwrap(),
    )
    .unwrap();
    let schema_value = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let tool = ToolRegistration::new(Arc::new(EchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema_value).unwrap()),
            schema: schema_value,
        },
        calls: tool_calls.clone(),
    }));
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let saw_feedback = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with_hooks_and_tools(
        root.path(),
        &project_root,
        &user_data_dir,
        Arc::new(PostToolFeedbackProvider {
            calls: provider_calls.clone(),
            saw_feedback: saw_feedback.clone(),
        }),
        vec![tool],
    )
    .await;
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    create_project_and_task(&runtime, project, seat, task).await;

    runtime
        .submit(generate_command(
            CommandId::new(),
            run,
            AttemptId::new(),
            task,
            Scope::new(project, None, None).unwrap(),
            seat,
            MessageId::new(),
            "Call echo",
            Some(64),
        ))
        .await
        .unwrap();

    assert_eq!(provider_calls.load(Ordering::SeqCst), 2);
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    let records = runtime
        .inner
        .store
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .transcripts_for_run(run)
        .unwrap();
    let messages = records
        .iter()
        .map(|record| {
            let bytes = std::fs::read(
                root.path()
                    .join("artifacts")
                    .join(record.artifact.path.as_str()),
            )
            .unwrap();
            serde_json::from_slice::<Message>(&bytes).unwrap()
        })
        .collect::<Vec<_>>();
    assert!(
        messages.iter().any(|message| {
            message.content().iter().any(|block| {
            matches!(block, ContentBlock::ToolCall(call) if call.name() == "hull_hook.PostToolUse")
        })
        }),
        "PostToolUse handler invocation was not recorded"
    );
    assert!(
        saw_feedback.load(Ordering::SeqCst),
        "provider did not receive feedback; transcript: {messages:#?}"
    );
    let result_index = messages
        .iter()
        .position(|message| {
            message
                .content()
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolResult(_)))
        })
        .unwrap();
    let feedback_index = messages
        .iter()
        .position(|message| {
            message.content().iter().any(|block| {
            matches!(block, ContentBlock::Text { text } if text.contains("POST_TOOL_FEEDBACK"))
        })
        })
        .unwrap();
    assert!(result_index < feedback_index);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}
