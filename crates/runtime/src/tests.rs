use super::*;
use crate::commands::{CommandError, CommandKind, CommandScope};
use futures_util::stream;
use hull_core::{
    ContentHash, EffectId, HeldDeliveryId, MessageId, ProjectRelativePath, ProviderCallId,
    QueueItemCloseReason, QuiescenceState, Role, ToolCallId, ToolResult, ToolSchema,
};
use hull_providers::{
    CapabilityAvailability, CredentialRef, ProviderFuture, ProviderId, ProviderRateLimitWindow,
    RateLimitWindowKind, RouteCapabilities, RouteId,
};
use rusqlite::{Connection, params};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize},
    },
    time::Duration,
};
use tokio::sync::Notify;

fn write_hook_config(directory: &std::path::Path, config: &serde_json::Value) {
    std::fs::write(
        directory.join("hooks.json"),
        serde_json::to_vec(config).unwrap(),
    )
    .unwrap();
}

fn expire_owner_lease_for_test(database_path: &std::path::Path, seat: &SeatId) {
    let database = Connection::open(database_path).expect("test Store database opens");
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    let updated = database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            params![expired_at, seat.to_string()],
        )
        .expect("test owner lease expires");
    assert_eq!(updated, 1, "the original owner lease must be expired");
}

#[path = "tests/away_returned_interval.rs"]
mod away_returned_interval;
#[path = "tests/cli_task_input.rs"]
mod cli_task_input;
#[path = "tests/context_compaction_runtime.rs"]
mod context_compaction_runtime;
#[path = "tests/contextual_handoff.rs"]
mod contextual_handoff;
#[path = "tests/control_replay.rs"]
mod control_replay;
#[path = "tests/generation_routes.rs"]
mod generation_routes;
#[path = "tests/hooks.rs"]
mod hooks;
#[path = "tests/lifecycle.rs"]
mod lifecycle;
#[path = "tests/loop_stop_retry.rs"]
mod loop_stop_retry;
#[path = "tests/portable_instruction_retry.rs"]
mod portable_instruction_retry;
#[path = "tests/portable_instruction_update.rs"]
mod portable_instruction_update;
#[path = "tests/process_execution.rs"]
mod process_execution;
#[path = "tests/process_policy.rs"]
mod process_policy;
#[path = "tests/project_file_tools.rs"]
mod project_file_tools;
#[path = "tests/project_write_invalid_root.rs"]
mod project_write_invalid_root;
#[path = "tests/prompt_context.rs"]
mod prompt_context;
#[path = "tests/repeated_tool_failure.rs"]
mod repeated_tool_failure;
#[path = "tests/route_access.rs"]
mod route_access;
#[path = "tests/routine_cancellation.rs"]
mod routine_cancellation;
#[path = "tests/scheduler_clock.rs"]
mod scheduler_clock;
#[path = "tests/seat_credentials.rs"]
mod seat_credentials;
#[path = "tests/seat_model.rs"]
mod seat_model;
#[path = "tests/skill_tool_fallback_root.rs"]
mod skill_tool_fallback_root;
#[path = "tests/startup_replacement_generation.rs"]
mod startup_replacement_generation;
#[path = "tests/team_composition.rs"]
mod team_composition;
#[path = "tests/tool_effects.rs"]
mod tool_effects;
#[path = "tests/usage.rs"]
mod usage;
#[path = "tests/wake_scheduling.rs"]
mod wake_scheduling;
#[path = "tests/work_outcome.rs"]
mod work_outcome;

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

#[derive(Debug, Eq, PartialEq)]
struct WakeSettingsObservation {
    route_id: String,
    max_output_tokens: Option<u32>,
    effort: Option<hull_providers::ProviderEffort>,
}

struct WakeSettingsCaptureProvider {
    observed: Arc<Mutex<Vec<WakeSettingsObservation>>>,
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
    final_call_proposes_tool: bool,
}

struct ConfigurableToolProvider {
    calls: Arc<AtomicUsize>,
    saw_tool_result: Arc<AtomicBool>,
    tool_name: &'static str,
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
                        matches!(block, ContentBlock::Text { text } if text.contains("review-diff") && text.contains("HOME is not set") && !text.contains("PRIVATE_SKILL_BODY"))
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
            let Some(name) = request
                .tools()
                .iter()
                .find(|tool| tool.name == self.tool_name)
                .map(|tool| tool.name.clone())
            else {
                return Err(ProviderError::Transient);
            };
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
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 5,
                    output: 2,
                    cache_read: Some(0),
                    cache_write: Some(0),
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
                        cache_read: Some(0),
                        cache_write: Some(0),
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
        if self.final_call_proposes_tool {
            let provider_call_id = ProviderCallId::new("turn-limit-landing-call")
                .expect("test provider call id is valid");
            let name = "echo".to_owned();
            let arguments = serde_json::json!({"text": "must not run"});
            return Box::pin(async move {
                Ok(Box::pin(stream::iter(vec![
                    Ok(ProviderEvent::TextDelta("wrap up".into())),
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

struct HeldEchoTool {
    schema: ToolSchema,
    started: Arc<Notify>,
    release: Arc<Notify>,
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

impl RuntimeTool for HeldEchoTool {
    fn schema(&self) -> &ToolSchema {
        &self.schema
    }

    fn invoke(
        &self,
        _context: ToolExecutionContext,
        _call: ToolCall,
        _cancellation: CancellationToken,
    ) -> ToolFuture<'_> {
        let started = self.started.clone();
        let release = self.release.clone();
        Box::pin(async move {
            started.notify_one();
            release.notified().await;
            Ok(ToolOutcome::Success {
                content: vec![ContentBlock::Text {
                    text: "completed".into(),
                }],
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
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
                Ok(ProviderEvent::Completed),
            ])) as ProviderStream)
        })
    }
}

impl Provider for WakeSettingsCaptureProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        request: hull_providers::ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<hull_providers::ProviderStream, ProviderError>> {
        let observed = self.observed.clone();
        Box::pin(async move {
            observed.lock().unwrap().push(WakeSettingsObservation {
                route_id: request.route().id.as_str().to_owned(),
                max_output_tokens: request.max_output_tokens(),
                effort: request.effort(),
            });
            let events = stream::iter(vec![
                Ok(ProviderEvent::TextDelta("settings captured".to_owned())),
                Ok(ProviderEvent::Completed),
            ]);
            Ok(Box::pin(events) as hull_providers::ProviderStream)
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

struct StopObservedProvider {
    started: Arc<Notify>,
    stream_dropped: Arc<AtomicBool>,
}

impl Provider for StopObservedProvider {
    fn capabilities(&self, _route: &Route) -> CapabilityAvailability {
        [Capability::Streaming].into_iter().collect()
    }

    fn stream(
        &self,
        _request: ProviderRequest,
        _cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<ProviderStream, ProviderError>> {
        let started = self.started.clone();
        let stream_dropped = self.stream_dropped.clone();
        Box::pin(async move {
            started.notify_one();
            Ok(Box::pin(StopObservedStream(stream_dropped)) as ProviderStream)
        })
    }
}

struct StopObservedStream(Arc<AtomicBool>);

impl futures_util::Stream for StopObservedStream {
    type Item = Result<ProviderEvent, ProviderError>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::task::Poll::Pending
    }
}

impl Drop for StopObservedStream {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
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
                    cache_read: Some(0),
                    cache_write: Some(0),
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
    let (route, provider) = test_route_and_provider(adapter, false);
    Runtime::new(store, root.join("artifacts"), vec![route], vec![provider]).unwrap()
}

fn test_runtime_with_tools(
    root: &Path,
    adapter: Arc<dyn Provider>,
    tools: Vec<ToolRegistration>,
) -> Runtime {
    let store = Store::open(root.join("store.sqlite")).unwrap();
    let (route, provider) = test_route_and_provider(adapter, true);
    Runtime::new_with_tools(
        store,
        root.join("artifacts"),
        vec![route],
        vec![provider],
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
    let (route, provider) = test_route_and_provider(adapter, !tools.is_empty());
    Runtime::new_with_mcp_servers_and_hooks(
        store,
        root.join("artifacts"),
        vec![route],
        vec![provider],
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

fn test_route_and_provider(
    adapter: Arc<dyn Provider>,
    tool_calls_available: bool,
) -> (Route, ProviderRegistration) {
    let provider_id = ProviderId::from("scripted");
    let available = if tool_calls_available {
        BTreeSet::from([Capability::Streaming, Capability::ToolCalls])
    } else {
        BTreeSet::from([Capability::Streaming])
    };
    let route = Route::new(
        RouteId::from("scripted-route"),
        provider_id.clone(),
        "https://example.invalid",
        "test-model",
        None,
        RouteCapabilities {
            required: BTreeSet::from([Capability::Streaming]).into(),
            available: available.into(),
        },
    );
    let provider = ProviderRegistration {
        id: provider_id,
        name: "scripted".to_owned(),
        adapter,
    };
    (route, provider)
}

async fn create_test_seat(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    runtime
        .submit(RuntimeCommand::CreateSeat {
            command_id: CommandId::new(),
            project,
            seat,
            name: "fixture seat".into(),
            role: "worker".into(),
        })
        .await
        .unwrap();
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
    create_test_seat(runtime, project, seat).await;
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

fn seed_completed_recovery_history(
    database: &Path,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    owner: OwnerFence,
    count: usize,
) {
    let scope = Scope::new(project, None, None).unwrap();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"recovery history fixture"),
    );
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: source_revision.clone(),
        credential_ref: None,
    };
    // These immutable completed runs and attempts only cross the recovery scan limit. Seed them
    // after closing Store so the test avoids tens of thousands of unrelated writer transactions.
    let mut connection = Connection::open(database).unwrap();
    let transaction = connection.transaction().unwrap();
    {
        let mut runs = transaction
            .prepare(
                "INSERT INTO runs(id,project_id,task_id,context_json,state,owner_seat,owner_generation)
                 VALUES(?1,?2,?3,?4,'completed',?5,?6)",
            )
            .unwrap();
        let mut attempts = transaction
            .prepare(
                "INSERT INTO attempts(run_id,attempt_id,state,route_json,owner_seat,owner_generation)
                 VALUES(?1,?2,'completed',?3,?4,?5)",
            )
            .unwrap();
        for _ in 0..count {
            let run = RunId::new();
            let attempt = AttemptId::new();
            let context = RunContext::new(run, task, scope, owner, vec![source_revision.clone()]);
            runs.execute(params![
                run.to_string(),
                project.to_string(),
                task.to_string(),
                serde_json::to_string(&context).unwrap(),
                seat.to_string(),
                i64::try_from(owner.generation.get()).unwrap(),
            ])
            .unwrap();
            attempts
                .execute(params![
                    run.to_string(),
                    attempt.to_string(),
                    serde_json::to_string(&route).unwrap(),
                    seat.to_string(),
                    i64::try_from(owner.generation.get()).unwrap(),
                ])
                .unwrap();
        }
    }
    transaction.commit().unwrap();
}

#[path = "tests/hooks_acceptance.rs"]
mod hooks_acceptance;
#[path = "tests/stop_human_takeover.rs"]
mod stop_human_takeover;

#[tokio::test]
async fn two_runtimes_concurrent_startup_checks_preserve_live_project_admission() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let store = Store::open(root.path().join("store.sqlite")).unwrap();
    store
        .create_project(CommandId::new(), project, "Concurrent recovery check")
        .unwrap();
    let first_operation = store.begin_project_operation(project).unwrap();
    let first = Runtime::new(
        store.clone(),
        root.path().join("first-artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let second = Runtime::new(
        store.clone(),
        root.path().join("second-artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();

    let (first_recovery, second_recovery) = tokio::join!(
        first.reconcile_startup(project, 32),
        second.reconcile_startup(project, 32),
    );
    first_recovery.unwrap();
    second_recovery.unwrap();
    let concurrent_operation = store
        .begin_project_operation(project)
        .expect("startup checks must not close healthy live admissions");

    drop(concurrent_operation);
    drop(first_operation);
    first.shutdown(ShutdownMode::Drain).await.unwrap();
    second.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn runtime_startup_waits_for_shared_recovery_and_is_cancellable() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let unrelated_project = ProjectId::new();
    let store_path = root.path().join("store.sqlite");
    let initial_store = Store::open(&store_path).unwrap();
    initial_store
        .create_project(CommandId::new(), project, "Concurrent recovery")
        .unwrap();
    initial_store
        .create_project(CommandId::new(), unrelated_project, "Independent recovery")
        .unwrap();
    drop(initial_store);

    let store = Store::open(&store_path).unwrap();
    let recovery = match store.begin_project_recovery(project).unwrap() {
        hull_store::RecoveryStart::Lease(recovery) => recovery,
        hull_store::RecoveryStart::AlreadyReady => {
            panic!("a reopened project must acquire its first recovery lease")
        }
    };
    let first_runtime = Runtime::new(
        store.clone(),
        root.path().join("first-artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();
    let second_runtime = Runtime::new(
        store.clone(),
        root.path().join("second-artifacts"),
        Vec::new(),
        Vec::new(),
    )
    .unwrap();

    let first_reconciliation_runtime = first_runtime.clone();
    let mut first_reconciliation = tokio::spawn(async move {
        first_reconciliation_runtime
            .reconcile_startup(project, 32)
            .await
    });
    // The explicit lease keeps the condition under test true throughout this short observation.
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut first_reconciliation)
            .await
            .is_err(),
        "a competing Runtime should wait instead of surfacing a transient recovery error"
    );

    tokio::time::timeout(
        Duration::from_secs(1),
        first_runtime.reconcile_startup(unrelated_project, 32),
    )
    .await
    .expect("recovery contention for one project must not block another project")
    .unwrap();

    assert!(matches!(
        first_runtime
            .begin_project_recovery_with_wait_limit(ProjectId::new(), Duration::from_millis(50))
            .await,
        Err(RuntimeError::Store(hull_store::StoreError::ProjectNotFound))
    ));
    assert!(matches!(
        second_runtime
            .begin_project_recovery_with_wait_limit(project, Duration::from_millis(50))
            .await,
        Err(RuntimeError::Store(
            hull_store::StoreError::RecoveryInProgress
        ))
    ));

    first_reconciliation.abort();
    assert!(first_reconciliation.await.unwrap_err().is_cancelled());

    let second_reconciliation_runtime = second_runtime.clone();
    let mut second_reconciliation = tokio::spawn(async move {
        second_reconciliation_runtime
            .reconcile_startup(project, 32)
            .await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(25), &mut second_reconciliation)
            .await
            .is_err(),
        "a second Runtime should also wait while the recovery lease is held"
    );

    recovery.finish(&store).unwrap();
    second_reconciliation.await.unwrap().unwrap();
    first_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    second_runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn startup_recovery_scans_large_history_and_interrupts_stale_attempt() {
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
    create_test_seat(&runtime, project, seat).await;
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
            project,
            seat,
            holder,
            Timestamp::from_utc(now.as_utc() + chrono::Duration::days(1)),
        )
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    seed_completed_recovery_history(
        &root.path().join("store.sqlite"),
        project,
        seat,
        task,
        lease.fence,
        10_001,
    );
    let runtime = test_runtime(root.path());
    runtime.reconcile_startup(project, 100).await.unwrap();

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
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &operation_ref,
            )?;
            Ok(())
        })
        .await
        .unwrap();

    drop(operation);
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    drop(runtime);
    // The test seeds a stale attempt, so expire its fixture owner before restart recovery.
    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);
    let runtime = test_runtime(root.path());
    runtime.reconcile_startup(project, 100).await.unwrap();
    let snapshot = runtime
        .store_call(move |store| store.recovery_snapshot(project))
        .await
        .unwrap();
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
    runtime
        .acquire_owner(
            project,
            seat,
            "after-large-history-recovery".into(),
            Timestamp::from_utc(
                chrono::Utc::now() + chrono::Duration::seconds(OWNER_LEASE_SECONDS),
            ),
        )
        .await
        .unwrap();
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
    create_test_seat(&runtime, project, seat).await;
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
            project,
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
        seed_completed_run(&runtime, project, task, scope, lease.fence, run).await;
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

async fn seed_completed_run(
    runtime: &Runtime,
    project: ProjectId,
    task: TaskId,
    scope: Scope,
    fence: OwnerFence,
    run: RunId,
) {
    let attempt = AttemptId::new();
    let source_revision = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"latest run fixture"),
    );
    let context = RunContext::new(run, task, scope, fence, vec![source_revision.clone()]);
    let operation = runtime.begin_project_operation(project).await.unwrap();
    let operation_ref = operation.reference();
    runtime
        .store_call(move |store| {
            store.begin_run(CommandId::new(), context, &operation_ref)?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptRouteSnapshot {
                    provider: "fixture".into(),
                    route: "fixture-route".into(),
                    model: "test-model".into(),
                    source_revision,
                    credential_ref: None,
                },
                fence,
                &operation_ref,
            )?;
            store.transition_attempt(
                CommandId::new(),
                run,
                attempt,
                AttemptState::Completed,
                fence,
                &operation_ref,
            )?;
            store.transition_run(
                CommandId::new(),
                run,
                RunState::Completed,
                fence,
                &operation_ref,
            )
        })
        .await
        .unwrap();
    operation.bind_generation(run, attempt).unwrap();
    operation.complete_generation(runtime).await.unwrap();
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
async fn orphan_pending_mutation_snapshot_stops_startup_after_owner_expiry() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    fs::write(project_root.join("pending.txt"), b"before image").unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "pending-patch-recovery".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "pending patch recovery".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::hours(1));
    let lease = runtime
        .acquire_owner(project, seat, format!("hull-runtime:{run}"), expires_at)
        .await
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![source.clone()],
    );
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: source,
        credential_ref: None,
    };
    let pending_path = ProjectRelativePath::new("pending.txt").unwrap();
    runtime
        .store_call(move |store| {
            let operation = store.begin_project_operation(project)?;
            store.begin_run(CommandId::new(), context, &operation.as_ref())?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route,
                lease.fence,
                &operation.as_ref(),
            )?;
            store.capture_project_mutation_before(
                &project_root,
                project,
                run,
                seat,
                1,
                &pending_path,
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();

    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);
    assert!(matches!(
        runtime.reconcile_startup(project, 32).await,
        Err(RuntimeError::StartupReconciliationRequired)
    ));
    let snapshot = runtime
        .store_call(move |store| store.recovery_snapshot(project))
        .await
        .unwrap();
    assert_pending_patch_snapshot_keeps_run_active(&snapshot, run, attempt);
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "The persisted run and pending patch journal are clearest in one owner-fence regression."
)]
async fn runtime_startup_blocks_patch_recovery_while_owner_lease_is_live() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let target = project_root.join("pending.txt");
    fs::write(&target, b"before image").unwrap();
    let project = ProjectId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        vec![ToolRegistration::project_file_write(project, &project_root)],
    );
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();

    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "persisted-patch-recovery".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Recover an interrupted patch".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let expires_at = Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(2));
    let lease = runtime
        .acquire_owner(project, seat, format!("hull-runtime:{run}"), expires_at)
        .await
        .unwrap();
    let source = SourceRevision::new(
        ProjectRelativePath::new("route.toml").unwrap(),
        ContentHash::sha256(b"fixture route"),
    );
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![source.clone()],
    );
    let route = AttemptRouteSnapshot {
        provider: "fixture".into(),
        route: "fixture-route".into(),
        model: "test-model".into(),
        source_revision: source,
        credential_ref: None,
    };
    let batch = CommandId::new();
    let write = PatchRecoveryWrite {
        command_id: CommandId::new(),
        path: ProjectRelativePath::new("pending.txt").unwrap(),
        before_hash: Some(ContentHash::sha256(b"before image")),
        after_hash: Some(ContentHash::sha256(b"after image")),
    };
    let journal_root = project_root.clone();
    let capture_root = project_root.clone();
    let pending_path = write.path.clone();
    runtime
        .store_call(move |store| {
            let operation = store.begin_project_operation(project)?;
            store.begin_run(CommandId::new(), context, &operation.as_ref())?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route,
                lease.fence,
                &operation.as_ref(),
            )?;
            store.prepare_project_patch_batch(
                batch,
                journal_root,
                project,
                run,
                1,
                &[write],
                lease.fence,
                &operation.as_ref(),
            )?;
            store.capture_project_mutation_before(
                capture_root,
                project,
                run,
                seat,
                1,
                &pending_path,
                lease.fence,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    fs::write(&target, b"after image").unwrap();
    assert!(matches!(
        runtime.reconcile_startup(project, 32).await,
        Err(RuntimeError::StartupReconciliationRequired)
    ));
    assert_eq!(fs::read(&target).unwrap(), b"after image");
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);
    let recovered_runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        vec![ToolRegistration::project_file_write(project, &project_root)],
    );
    recovered_runtime
        .reconcile_startup(project, 32)
        .await
        .unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"before image");
    let snapshot = recovered_runtime
        .store_call(move |store| store.startup_recovery_snapshot(project, 32, 32))
        .await
        .unwrap();
    assert!(!snapshot.pending_patch_batches);
    assert!(!snapshot.pending_project_mutation_snapshots);
    let recovered_run = recovered_runtime
        .run_record(project, run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(recovered_run.state, RunState::Interrupted);
    recovered_runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This Runtime and SQLite crash-window regression verifies owner-only startup recovery end to end."
)]
async fn runtime_startup_reclaims_preparing_patch_backup_without_pending_journal() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("project");
    fs::create_dir_all(&project_root).unwrap();
    let target = project_root.join("pending.txt");
    fs::write(&target, b"before image").unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        vec![ToolRegistration::project_file_write(project, &project_root)],
    );
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "orphaned-patch-backup".into(),
            root: Some(project_root.clone()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Reclaim an orphaned patch backup".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();
    let lease = runtime
        .acquire_owner(
            project,
            seat,
            format!("hull-runtime:{run}"),
            Timestamp::from_utc(chrono::Utc::now() + chrono::Duration::seconds(2)),
        )
        .await
        .unwrap();
    let context = RunContext::new(
        run,
        task,
        Scope::new(project, None, None).unwrap(),
        lease.fence,
        vec![SourceRevision::new(
            ProjectRelativePath::new("instructions.md").unwrap(),
            ContentHash::sha256(b"fixture instructions"),
        )],
    );
    runtime
        .store_call(move |store| {
            let operation = store.begin_project_operation(project)?;
            store.begin_run(CommandId::new(), context, &operation.as_ref())?;
            Ok(())
        })
        .await
        .unwrap();
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();

    let ownership_command = CommandId::new();
    let backup_id = CommandId::new();
    let batch_id = CommandId::new();
    let expected_hash = ContentHash::sha256(b"before image");
    let staging = project_root.join(".hull/staging");
    fs::create_dir_all(&staging).unwrap();
    let backup = staging.join(format!("{backup_id}.backup"));
    fs::write(&backup, b"before image").unwrap();
    let database = Connection::open(root.path().join("store.sqlite")).unwrap();
    database
        .execute(
            "INSERT INTO patch_batch_backup_ownership
             (command_id,backup_id,project_id,root_identity,run_id,batch_id,path,
              expected_hash,batch_size,state)
             VALUES(?1,?2,?3,?4,?5,?6,'pending.txt',?7,1,'preparing')",
            params![
                ownership_command.to_string(),
                backup_id.to_string(),
                project.to_string(),
                fs::canonicalize(&project_root)
                    .unwrap()
                    .to_string_lossy()
                    .as_ref(),
                run.to_string(),
                batch_id.to_string(),
                expected_hash.as_str(),
            ],
        )
        .unwrap();
    drop(database);
    expire_owner_lease_for_test(&root.path().join("store.sqlite"), &seat);

    let recovered_runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ScriptedProvider { calls: None }),
        vec![ToolRegistration::project_file_write(project, &project_root)],
    );
    let before = recovered_runtime
        .store_call(move |store| store.startup_recovery_snapshot(project, 32, 32))
        .await
        .unwrap();
    assert!(!before.pending_patch_batches);
    assert!(before.pending_patch_backup_ownership);
    recovered_runtime
        .reconcile_startup(project, 32)
        .await
        .unwrap();
    let after = recovered_runtime
        .store_call(move |store| store.startup_recovery_snapshot(project, 32, 32))
        .await
        .unwrap();
    assert!(!after.pending_patch_backup_ownership);
    assert!(!backup.exists());
    assert_eq!(fs::read(&target).unwrap(), b"before image");
    recovered_runtime
        .shutdown(ShutdownMode::Drain)
        .await
        .unwrap();
}

fn assert_pending_patch_snapshot_keeps_run_active(
    snapshot: &hull_store::RecoverySnapshot,
    run: RunId,
    attempt: AttemptId,
) {
    assert_eq!(
        snapshot
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap()
            .state,
        RunState::Running
    );
    assert_eq!(
        snapshot
            .attempts
            .iter()
            .find(|record| record.run == run && record.attempt == attempt)
            .unwrap()
            .state,
        AttemptState::Running
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This public Runtime and real SQLite crash-window test verifies staged-file reconciliation and the no-redispatch gate together."
)]
async fn startup_reconciles_staged_file_before_blocking_paged_unresolved_effect_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let queue_item = QueueItemId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    let effect_count = 101;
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
    create_test_seat(&runtime, project, seat).await;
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
            project,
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
            let operation = store.begin_project_operation(project)?;
            store.begin_run(CommandId::new(), context, &operation.as_ref())?;
            store.start_attempt(
                CommandId::new(),
                run,
                attempt,
                route_snapshot,
                lease.fence,
                &operation.as_ref(),
            )?;
            for _ in 0..effect_count {
                let effect = EffectId::new();
                store.record_effect_intent(
                    CommandId::new(),
                    run,
                    attempt,
                    effect,
                    ToolCallId::new(),
                    "project.write_file",
                    ContentHash::sha256(b"write arguments"),
                    lease.fence,
                    &operation.as_ref(),
                )?;
                store.mark_effect_dispatched(
                    CommandId::new(),
                    effect,
                    lease.fence,
                    &operation.as_ref(),
                )?;
            }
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
                &operation.as_ref(),
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let database = Connection::open(root.path().join("store.sqlite")).unwrap();
    let expired_at = Timestamp::from_utc(chrono::Utc::now() - chrono::Duration::seconds(1))
        .as_utc()
        .to_rfc3339();
    database
        .execute(
            "UPDATE owner_leases SET expires_at=?1 WHERE seat_id=?2",
            params![expired_at, seat.to_string()],
        )
        .unwrap();
    assert_eq!(database.changes(), 1);
    drop(database);

    let reconciliation = runtime.reconcile_startup(project, 17).await;
    assert!(matches!(
        reconciliation,
        Err(RuntimeError::StartupReconciliationRequired)
    ));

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
    let recovery = runtime
        .store_call(move |store| store.recovery_snapshot(project))
        .await
        .unwrap();
    assert_eq!(recovery.effects.len(), effect_count);
    assert!(
        recovery
            .effects
            .iter()
            .all(|effect| effect.state == hull_store::EffectState::Unknown)
    );
    assert_eq!(
        recovery
            .runs
            .iter()
            .find(|record| record.context.run == run)
            .unwrap()
            .state,
        RunState::Running
    );
    assert_eq!(
        recovery
            .attempts
            .iter()
            .find(|record| record.run == run && record.attempt == attempt)
            .unwrap()
            .state,
        AttemptState::Running
    );
    assert_eq!(
        fs::read(project_root.join("recovered.txt")).unwrap(),
        b"recovered durable write"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
            scope,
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
            scope,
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

async fn next_tool_activity_event(
    activity: &mut ToolActivitySubscription,
) -> ToolCallActivityEvent {
    tokio::time::timeout(Duration::from_secs(2), activity.call_events_mut().recv())
        .await
        .expect("tool activity event arrives")
        .expect("activity feed remains open")
}

async fn wait_for_tool_activity_phase(
    activity: &mut ToolActivitySubscription,
    phase: ToolActivityPhase,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while activity.snapshot().phase != phase {
            activity
                .receiver_mut()
                .changed()
                .await
                .expect("activity producer remains live");
        }
    })
    .await
    .expect("requested activity phase is published");
}

async fn assert_activity_replay_is_silent(
    runtime: &Runtime,
    activity: &mut ToolActivitySubscription,
    replay: RuntimeCommand,
) {
    runtime
        .submit(replay)
        .await
        .expect("concurrent exact replay returns the admitted receipt");
    assert_eq!(activity.snapshot().phase, ToolActivityPhase::Active);
    assert_eq!(activity.snapshot().active_call_count, 1);
    assert!(matches!(
        activity.call_events_mut().try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

async fn assert_tool_activity_settled(
    activity: &mut ToolActivitySubscription,
    call: ToolCallId,
    effect: Option<EffectId>,
    after_sequence: u64,
) {
    let settled = next_tool_activity_event(activity).await;
    assert_eq!(
        settled.stage,
        ToolCallActivityStage::Settled(ToolCallActivityOutcome::Success)
    );
    assert_eq!(settled.call, call);
    assert_eq!(settled.effect, effect);
    assert!(settled.sequence > after_sequence);
}

fn held_echo_tool(started: Arc<Notify>, release: Arc<Notify>) -> ToolRegistration {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "additionalProperties": false
    });
    ToolRegistration::new(Arc::new(HeldEchoTool {
        schema: ToolSchema {
            name: "echo".into(),
            version: 1,
            schema_hash: ContentHash::sha256(&serde_json::to_vec(&schema).unwrap()),
            schema,
        },
        started,
        release,
    }))
}

#[tokio::test]
async fn tool_activity_is_pending_until_authorized_dispatch_and_finishes_with_run() {
    let root = tempfile::tempdir().unwrap();
    let provider_calls = Arc::new(AtomicUsize::new(0));
    let tool_started = Arc::new(Notify::new());
    let release_tool = Arc::new(Notify::new());
    let saw_tool_result = Arc::new(AtomicBool::new(false));
    let tool = held_echo_tool(tool_started.clone(), release_tool.clone());
    let runtime = test_runtime_with_tools(
        root.path(),
        Arc::new(ToolLoopProvider {
            calls: provider_calls,
            saw_tool_result,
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
    let mut activity = runtime
        .prepare_tool_activity(run, attempt)
        .expect("prepare activity watch before generation");
    assert_eq!(activity.snapshot().phase, ToolActivityPhase::Pending);

    let generation = {
        let runtime = runtime.clone();
        tokio::spawn(async move {
            runtime
                .submit(generate_command(
                    command_id,
                    run,
                    attempt,
                    task,
                    scope,
                    seat,
                    message_id,
                    "run the tool",
                    Some(64),
                ))
                .await
        })
    };
    let proposed = next_tool_activity_event(&mut activity).await;
    assert_eq!(proposed.stage, ToolCallActivityStage::Proposed);
    assert_eq!(proposed.run, run);
    assert_eq!(proposed.attempt, attempt);
    assert_eq!(proposed.effect, None);

    tokio::time::timeout(std::time::Duration::from_secs(2), tool_started.notified())
        .await
        .expect("authorized tool invocation started");
    let admitted = next_tool_activity_event(&mut activity).await;
    assert_eq!(admitted.stage, ToolCallActivityStage::DispatchAdmitted);
    assert_eq!(admitted.call, proposed.call);
    assert!(admitted.effect.is_some());
    assert!(admitted.sequence > proposed.sequence);
    wait_for_tool_activity_phase(&mut activity, ToolActivityPhase::Active).await;
    assert_eq!(activity.snapshot().active_call_count, 1);

    assert_activity_replay_is_silent(
        &runtime,
        &mut activity,
        generate_command(
            command_id,
            run,
            attempt,
            task,
            scope,
            seat,
            message_id,
            "run the tool",
            Some(64),
        ),
    )
    .await;

    release_tool.notify_one();
    generation
        .await
        .expect("generation task completes")
        .expect("generation succeeds");
    assert_eq!(activity.snapshot().phase, ToolActivityPhase::Finished);
    assert_eq!(activity.snapshot().active_call_count, 0);
    assert_tool_activity_settled(
        &mut activity,
        proposed.call,
        admitted.effect,
        admitted.sequence,
    )
    .await;
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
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
            final_call_proposes_tool: true,
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    runtime
        .set_seat_turn_limit(seat, SeatTurnLimit::Limited(1))
        .await
        .unwrap();
    assert_eq!(
        runtime.seat_turn_limit(seat).await.unwrap(),
        Some(SeatTurnLimit::Limited(1))
    );

    let run = RunId::new();
    let result = runtime
        .submit(generate_command(
            CommandId::new(),
            run,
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

    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap()
        .events;
    let transcript_paths = events
        .into_iter()
        .filter_map(|event| match event.event {
            hull_core::DomainEvent::TranscriptCommitted {
                run: committed_run,
                artifact,
                ..
            } if committed_run == run => Some(artifact.path),
            _ => None,
        })
        .collect::<Vec<_>>();
    let transcript_messages = transcript_paths
        .into_iter()
        .map(|path| {
            let bytes = fs::read(root.path().join("artifacts").join(path.as_str())).unwrap();
            serde_json::from_slice::<Message>(&bytes).unwrap()
        })
        .collect::<Vec<_>>();
    assert!(transcript_messages.iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Text { text }
                        if text.contains("turn limit reached")
                            && text.contains("1 tool call")
                            && text.contains("none were dispatched")
                )
            })
    }));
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
            final_call_proposes_tool: false,
        }),
        vec![tool],
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    create_project_and_task(&runtime, project, seat, task).await;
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
    create_test_seat(&runtime, project, seat).await;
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn imported_seat_instructions_reach_generation_with_pinned_source() {
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join("portable-project");
    std::fs::create_dir_all(project_root.join(".hull")).unwrap();
    std::fs::create_dir_all(project_root.join("roles")).unwrap();
    let project = ProjectId::new();
    let seat = SeatId::new();
    let instruction_path = ProjectRelativePath::new("roles/builder.md").unwrap();
    let instruction_text = "PORTABLE_BUILDER_INSTRUCTION_MARKER";
    std::fs::write(
        project_root.join(instruction_path.as_str()),
        instruction_text,
    )
    .unwrap();
    std::fs::write(
        project_root.join(".hull/project.json"),
        format!(
            r#"{{"version":1,"project":{{"id":"{project}","name":"Portable"}},"project_lead_seat_id":"{seat}","seats":[{{"id":"{seat}","name":"Builder","role":"builder","instructions":"roles/builder.md"}}]}}"#
        ),
    )
    .unwrap();

    let requests = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(PromptCaptureProvider {
            requests: requests.clone(),
        }),
    );
    let imported = runtime
        .import_project_folder(project_root)
        .await
        .unwrap()
        .unwrap();
    assert!(imported.created);
    assert_eq!(imported.project, project);
    let repeated_import = runtime
        .import_project_folder(root.path().join("portable-project"))
        .await
        .unwrap()
        .unwrap();
    assert!(!repeated_import.created);
    let task = TaskId::new();
    runtime
        .submit(RuntimeCommand::CreateTask {
            command_id: CommandId::new(),
            project,
            task,
            title: "Use portable role instructions".into(),
            queue_item: QueueItemId::new(),
            owner: seat,
        })
        .await
        .unwrap();

    let run_id = RunId::new();
    let command_id = CommandId::new();
    let attempt = AttemptId::new();
    let scope = Scope::new(project, None, None).unwrap();
    let messages = vec![Message::new(
        MessageId::new(),
        Role::User,
        vec![ContentBlock::Text {
            text: "Start the task".into(),
        }],
    )];
    let make_generate = |command_id, run, attempt| RuntimeCommand::Generate {
        command_id,
        run,
        attempt,
        task,
        scope,
        owner: seat,
        route: RouteId::from("scripted-route"),
        route_source: SourceRevision::new(
            ProjectRelativePath::new("route.toml").unwrap(),
            ContentHash::sha256(b"route"),
        ),
        messages: messages.clone(),
        max_output_tokens: Some(64),
        effort: None,
    };
    let first_receipt = runtime
        .submit(make_generate(command_id, run_id, attempt))
        .await
        .unwrap();
    assert_eq!(requests.lock().unwrap().len(), 1);

    assert!(requests.lock().unwrap()[0].iter().any(|message| {
        message.role() == Role::System
            && message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains(instruction_text))
            })
    }));
    let snapshot = runtime.startup_snapshot(project, 100).await.unwrap();
    let run_record = snapshot
        .runs
        .iter()
        .find(|record| record.context.run == run_id)
        .unwrap();
    assert!(run_record.context.sources.iter().any(|source| {
        source.path == instruction_path
            && source.content_hash == ContentHash::sha256(instruction_text.as_bytes())
    }));

    std::fs::write(
        root.path()
            .join("portable-project")
            .join(instruction_path.as_str()),
        "CHANGED_PORTABLE_BUILDER_INSTRUCTION",
    )
    .unwrap();
    let replayed_receipt = runtime
        .submit(make_generate(command_id, run_id, attempt))
        .await
        .unwrap();
    assert_eq!(replayed_receipt, first_receipt);

    assert!(matches!(
        runtime
            .submit(make_generate(
                CommandId::new(),
                RunId::new(),
                AttemptId::new(),
            ))
            .await,
        Err(RuntimeError::ContextSourceUnavailable)
    ));
    assert_eq!(requests.lock().unwrap().len(), 1);

    assert!(matches!(
        runtime
            .import_project_folder(root.path().join("portable-project"))
            .await,
        Err(ProjectFolderImportError::Runtime(RuntimeError::Store(
            StoreError::ProjectDefinitionConflict
        )))
    ));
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
            scope,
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
            scope,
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
            scope,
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
            scope,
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

async fn cancel_test_run(runtime: &Runtime, run: RunId) -> CommandReceipt {
    runtime
        .submit(RuntimeCommand::Cancel {
            command_id: CommandId::new(),
            run,
        })
        .await
        .unwrap()
}

async fn assert_seat_quiescence_pending(runtime: &Runtime, project: ProjectId, seat: SeatId) {
    let snapshot = runtime.seat_view_snapshot(project, 10).await.unwrap();
    assert!(snapshot.seats.iter().any(|seat_view| {
        seat_view.seat == seat && seat_view.delivery.quiescence == QuiescenceState::Pending
    }));
}

#[tokio::test]
async fn public_cancel_persists_cancelled_run_and_unknown_usage() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StopObservedProvider {
            started: started.clone(),
            stream_dropped: stream_dropped.clone(),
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
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *runtime
        .inner
        .cancel_after_provider_stop_hook
        .lock()
        .unwrap() = Some((reached_tx, release_rx));
    let first_cancel = {
        let runtime = runtime.clone();
        tokio::spawn(async move { cancel_test_run(&runtime, run).await })
    };
    reached_rx
        .await
        .expect("first Stop should pause after provider teardown");
    let generation_result = generation.await.unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "generation result: {generation_result:?}"
    );
    assert!(
        runtime.inner.active.lock().unwrap().contains_key(&run),
        "the active snapshot must remain available while a Stop caller is still returning"
    );
    let second_receipt = cancel_test_run(&runtime, run).await;
    assert!(
        !first_cancel.is_finished(),
        "the first Stop should still be held at the controlled post-provider gate"
    );
    let events = runtime
        .events_after(project, EventCursor::ZERO)
        .await
        .unwrap();
    assert_cancelled_event_order(&events.events, run, attempt);
    let shutdown_runtime = runtime.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
    while !runtime.inner.shutting_down.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    assert!(
        !shutdown.is_finished(),
        "Drain must wait while the first Stop caller is still returning"
    );
    release_tx
        .send(())
        .expect("first Stop should still own its release gate");
    let first_receipt = first_cancel.await.unwrap();
    assert_eq!(first_receipt, second_receipt);
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert!(
        !runtime.inner.active.lock().unwrap().contains_key(&run),
        "the active snapshot should be removed after the final Stop caller returns"
    );
    assert_eq!(shutdown.await.unwrap().unwrap().still_running, 0);
}

#[tokio::test]
async fn stop_waiter_does_not_remove_run_before_generation_finishes() {
    let root = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StopObservedProvider {
            started: started.clone(),
            stream_dropped: stream_dropped.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    let task = TaskId::new();
    let run = RunId::new();
    let attempt = AttemptId::new();
    create_project_and_task(&runtime, project, seat, task).await;
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *runtime
        .inner
        .generation_after_provider_stop_hook
        .lock()
        .unwrap() = Some((reached_tx, release_rx));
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
    let cancel = |runtime: Runtime| async move {
        runtime
            .submit(RuntimeCommand::Cancel {
                command_id: CommandId::new(),
                run,
            })
            .await
            .unwrap()
    };

    let first_receipt = cancel(runtime.clone()).await;
    reached_rx
        .await
        .expect("generation should pause after provider teardown");
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert!(
        runtime.inner.active.lock().unwrap().contains_key(&run),
        "the active snapshot must remain registered until generation completion after provider teardown"
    );
    assert_seat_quiescence_pending(&runtime, project, seat).await;

    let second_receipt = cancel(runtime.clone()).await;
    assert_eq!(first_receipt, second_receipt);
    assert!(
        runtime.inner.active.lock().unwrap().contains_key(&run),
        "the last Stop waiter must leave the run registered until generation completion"
    );

    let shutdown_runtime = runtime.clone();
    let shutdown =
        tokio::spawn(async move { shutdown_runtime.shutdown(ShutdownMode::Drain).await });
    while !runtime.inner.shutting_down.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }
    assert!(
        !shutdown.is_finished(),
        "Drain must wait while generation finalization is held"
    );

    release_tx
        .send(())
        .expect("generation should still own its finalization gate");
    let generation_result = generation.await.unwrap();
    assert!(
        matches!(
            generation_result,
            Err(RuntimeError::Provider(ProviderError::Cancelled))
        ),
        "generation result: {generation_result:?}"
    );
    assert!(
        !runtime.inner.active.lock().unwrap().contains_key(&run),
        "generation cleanup should remove the run after finalization"
    );
    shutdown.await.unwrap().unwrap();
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
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(StopObservedProvider {
            started: started.clone(),
            stream_dropped,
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
                scope,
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
            project,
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
            context: hull_core::WorkHandoffContext {
                summary: "Continue the current work.".into(),
                next_action: "Review the existing task and proceed.".into(),
                evidence: Vec::new(),
            },
        })
        .await
        .unwrap();
    runtime
        .release_owner(project, first_owner.fence, first_holder)
        .await
        .unwrap();
    let second_holder = "workflow-second-owner".to_owned();
    let second_owner = runtime
        .acquire_owner(
            project,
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
    let handoff = active.handoff.as_ref().unwrap();
    assert_eq!(handoff.source, first_obligation);
    assert_eq!(handoff.successor, successor);
    assert_eq!(handoff.from_owner, first_seat);
    assert_eq!(handoff.to_owner, second_seat);
    assert_eq!(handoff.context.summary, "Continue the current work.");
    assert_eq!(
        handoff.context.next_action,
        "Review the existing task and proceed."
    );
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
        .release_owner(project, second_owner.fence, second_holder)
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
async fn routine_tool_retry_reuses_the_same_authored_input_artifact() {
    let root = tempfile::tempdir().unwrap();
    let runtime = test_runtime(root.path());
    let project = ProjectId::new();
    let message = hull_core::MessageId::new();

    let first = runtime
        .author_routine_input_for_tool(project, "Review the reports".into(), message)
        .await
        .unwrap();
    let retry = runtime
        .author_routine_input_for_tool(project, "Review the reports".into(), message)
        .await
        .unwrap();

    assert_eq!(first, retry);
    assert!(
        runtime
            .inner
            .artifact_root
            .join(first.payload.path.as_str())
            .is_file()
    );
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "Exercises durable routine wake dispatch and its route-refresh interleaving."
)]
async fn scheduler_wake_keeps_its_preflight_route_snapshot_across_refresh() {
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
    let last_activity = Timestamp::now();
    let idle_evaluation_time =
        Timestamp::from_utc(last_activity.as_utc() + chrono::Duration::minutes(1));
    let holder = "routine-scheduler-test-target".to_owned();
    let owner = runtime
        .acquire_owner(
            project,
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
            idle_evaluation_time,
            Some(last_activity),
            crate::lifecycle::IdlePolicy {
                enabled: true,
                idle_after: chrono::Duration::seconds(10),
            },
            100,
        )
        .await
        .unwrap();
    assert_eq!(dormant, crate::lifecycle::IdleDecision::Dormant);
    runtime
        .release_owner(project, owner.fence, holder)
        .await
        .unwrap();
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
    let route_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"scheduled routine test route"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let refreshed_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"refreshed route settings"),
    );
    let runtime_for_hook = runtime.clone();
    let hook_refresh_source = refreshed_source.clone();
    *runtime.inner.wake_after_claim_hook.lock().unwrap() = Some(Box::new(move |_, _| {
        Box::pin(async move {
            let mut registry = runtime_for_hook.inner.route_registry.write().unwrap();
            registry.host_settings.as_mut().unwrap().route_source = Some(hook_refresh_source);
        })
    }));
    let dispatch = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "routine-scheduler-test".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::minutes(5)),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(route_source),
            effort: None,
            max_output_tokens: Some(16),
        })
        .await
        .unwrap();
    assert!(matches!(dispatch, WakeDispatchOutcome::Dispatched { wake: id, .. } if id == wake.id));
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .and_then(|settings| settings.route_source),
        Some(refreshed_source),
        "the refresh must be visible for future admissions"
    );
    let operation = runtime.begin_project_operation(project).await.unwrap();
    operation
        .complete_without_generation(&runtime)
        .await
        .unwrap();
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

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "This regression races persisted seat selection between wake preflight and transactional admission, then proves safe retry."
)]
async fn scheduler_wake_rejects_selection_changed_after_claim_and_retries() {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision, SeatModelRoute, SeatModelTarget,
    };

    let root = tempfile::tempdir().unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(WakeSettingsCaptureProvider {
            observed: observed.clone(),
        }),
    );
    let route_b_id = RouteId::from("scripted-route-b");
    let mut route_b = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&RouteId::from("scripted-route"))
        .unwrap()
        .clone();
    route_b.id = route_b_id.clone();
    route_b.model = "test-model-b".to_owned();
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(route_b_id.clone(), route_b);
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "selection-race".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;

    let now = Timestamp::now();
    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .unwrap();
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
                recurrence: Recurrence::OneOff {
                    at: Timestamp::from_utc(now.as_utc() - chrono::Duration::seconds(1)),
                },
                enabled: true,
                missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                paused_ranges: Vec::new(),
                next_due: None,
            },
        })
        .await
        .unwrap();
    let frozen = runtime
        .prepare_scheduled_occurrence(project, routine, now)
        .await
        .unwrap()
        .expect("the one-off routine is due");
    let occurrence = runtime
        .admit_scheduled_occurrence(project, frozen)
        .await
        .unwrap()
        .occurrence;
    let wake_id = occurrence.wake.unwrap();
    let wake = runtime
        .pending_wakes_due(project, now, 8)
        .await
        .unwrap()
        .into_iter()
        .find(|wake| wake.id == wake_id)
        .unwrap();
    let original_source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"selection race route v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(original_source.clone()),
            configured_routes: vec![RouteId::from("scripted-route"), route_b_id.clone()],
            request_defaults: vec![
                (
                    RouteId::from("scripted-route"),
                    ProviderRequestDefaults {
                        effort: Some(hull_providers::ProviderEffort::Low),
                        max_output_tokens: Some(111),
                    },
                ),
                (
                    route_b_id.clone(),
                    ProviderRequestDefaults {
                        effort: Some(hull_providers::ProviderEffort::High),
                        max_output_tokens: Some(222),
                    },
                ),
            ],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    let runtime_for_hook = runtime.clone();
    let raced_target = SeatModelTarget::Explicit(
        SeatModelRoute::new(route_b_id.as_str(), original_source.clone()).unwrap(),
    );
    let hook_target = raced_target.clone();
    *runtime.inner.wake_after_claim_hook.lock().unwrap() = Some(Box::new(move |operation, _| {
        Box::pin(async move {
            runtime_for_hook
                .store_call(move |store| {
                    store.request_seat_model_change(
                        CommandId::new(),
                        project,
                        seat,
                        0,
                        hook_target,
                        &operation,
                    )
                })
                .await
                .unwrap();
        })
    }));

    let dispatch = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake: wake.clone(),
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "selection-race-wake".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1)),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(SourceRevision::new(
                ProjectRelativePath::new("routes/test.toml").unwrap(),
                ContentHash::sha256(b"ignored wake route"),
            )),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        dispatch,
        WakeDispatchOutcome::Dispatched { wake: id, .. } if id == wake.id
    ));
    assert_eq!(
        observed.lock().unwrap().as_slice(),
        &[WakeSettingsObservation {
            route_id: route_b_id.as_str().to_owned(),
            max_output_tokens: Some(222),
            effort: Some(hull_providers::ProviderEffort::High),
        }]
    );
    let selected = runtime.seat_model_selection(project, seat).await.unwrap();
    assert_eq!(selected.selection.revision, 1);
    assert_eq!(selected.selection.current, raced_target);
    let completed = runtime.startup_snapshot(project, 100).await.unwrap();
    assert_eq!(completed.runs.len(), 1);
    assert_eq!(completed.runs[0].context.owner.seat, seat);
    assert_eq!(completed.attempts.len(), 1);
    assert_eq!(completed.attempts[0].route.route, route_b_id.as_str());
    assert_eq!(completed.attempts[0].route.source_revision, original_source);
    assert!(
        runtime
            .pending_wakes_due(project, Timestamp::now(), 8)
            .await
            .unwrap()
            .iter()
            .all(|candidate| candidate.id != wake.id)
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

async fn create_due_wake(runtime: &Runtime, project: ProjectId, seat: SeatId) -> hull_core::WakeId {
    create_due_wakes(runtime, project, seat, 1)
        .await
        .into_iter()
        .next()
        .expect("one due wake was requested")
}

async fn create_due_wakes(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    count: usize,
) -> Vec<hull_core::WakeId> {
    use hull_core::{
        MissedRunPolicy, PinnedRoutineWork, Recurrence, RoutineDefinition, RoutineId,
        RoutineRevision,
    };

    let now = Timestamp::now();
    let authored = runtime
        .author_routine_input(project, "Reply with hi.".into())
        .await
        .unwrap();
    let mut wakes = Vec::with_capacity(count);
    for _ in 0..count {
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
                        payload: authored.payload.clone(),
                        source_revision: authored.source_revision.clone(),
                    },
                    recurrence: Recurrence::OneOff {
                        at: Timestamp::from_utc(now.as_utc() - chrono::Duration::seconds(1)),
                    },
                    enabled: true,
                    missed_policy: MissedRunPolicy::CoalesceLatestWithin24Hours,
                    paused_ranges: Vec::new(),
                    next_due: None,
                },
            })
            .await
            .unwrap();
        let frozen = runtime
            .prepare_scheduled_occurrence(project, routine, now)
            .await
            .unwrap()
            .expect("the one-off routine is due");
        let wake = runtime
            .admit_scheduled_occurrence(project, frozen)
            .await
            .unwrap()
            .occurrence
            .wake
            .unwrap();
        wakes.push(wake);
    }
    wakes
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn foreground_tick_pages_past_cooled_due_wakes_and_dispatches_later_page() {
    let root = tempfile::tempdir().unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(WakeSettingsCaptureProvider {
            observed: observed.clone(),
        }),
    );
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "foreground-wake-page-boundary".into(),
            root: Some(root.path().to_path_buf()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"foreground-page-route-v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route")],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();

    create_due_wakes(
        &runtime,
        project,
        seat,
        hull_store::MAX_DUE_WAKE_PAGE_SIZE + 1,
    )
    .await;
    let now = runtime.scheduler_now().unwrap();
    let first = runtime
        .pending_wakes_due_page(project, now, None, hull_store::MAX_DUE_WAKE_PAGE_SIZE)
        .await
        .unwrap();
    assert_eq!(first.wakes.len(), hull_store::MAX_DUE_WAKE_PAGE_SIZE);
    assert!(first.next_cursor.is_some());
    let mut retry_after = first
        .wakes
        .iter()
        .map(|wake| {
            (
                wake.id,
                tokio::time::Instant::now() + Duration::from_secs(60),
            )
        })
        .collect();
    let host_routes = HostProviderRoutes {
        routes: Vec::new(),
        providers: Vec::new(),
        default_route: Some(RouteId::from("scripted-route")),
        route_source: Some(source.clone()),
        request_defaults: Vec::new(),
        route_summaries: Vec::new(),
    };

    crate::cli::process_foreground_tick_for_test(
        &runtime,
        project,
        &host_routes,
        "foreground-page-test",
        &source,
        &mut retry_after,
    )
    .await
    .unwrap();

    assert_eq!(
        observed.lock().unwrap().len(),
        1,
        "the real foreground tick must skip cooled page-one wakes and dispatch page two"
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[tokio::test]
async fn scheduler_wake_uses_selected_route_defaults_without_a_selection_race() {
    use hull_core::SeatModelTarget;

    let root = tempfile::tempdir().unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let runtime = test_runtime_with(
        root.path(),
        Arc::new(WakeSettingsCaptureProvider {
            observed: observed.clone(),
        }),
    );
    let route_b_id = RouteId::from("scripted-route-b");
    let mut route_b = runtime
        .inner
        .route_registry
        .read()
        .unwrap()
        .routes
        .get(&RouteId::from("scripted-route"))
        .unwrap()
        .clone();
    route_b.id = route_b_id.clone();
    runtime
        .inner
        .route_registry
        .write()
        .unwrap()
        .routes
        .insert(route_b_id.clone(), route_b);
    let project = ProjectId::new();
    let seat = SeatId::new();
    runtime
        .submit(RuntimeCommand::CreateProject {
            command_id: CommandId::new(),
            project,
            name: "selected-route-defaults".into(),
            root: Some(std::env::temp_dir()),
        })
        .await
        .unwrap();
    create_test_seat(&runtime, project, seat).await;
    let now = Timestamp::now();
    let wake_id = create_due_wake(&runtime, project, seat).await;
    let source = SourceRevision::new(
        ProjectRelativePath::new("routes/test.toml").unwrap(),
        ContentHash::sha256(b"selected-route-defaults-v1"),
    );
    runtime
        .set_initial_host_provider_route_settings(HostProviderRouteSettings {
            default_route: Some(RouteId::from("scripted-route")),
            route_source: Some(source.clone()),
            configured_routes: vec![RouteId::from("scripted-route"), route_b_id.clone()],
            request_defaults: vec![(
                route_b_id.clone(),
                ProviderRequestDefaults {
                    effort: Some(hull_providers::ProviderEffort::High),
                    max_output_tokens: Some(222),
                },
            )],
            ..HostProviderRouteSettings::default()
        })
        .unwrap();
    let target = SeatModelTarget::Explicit(
        hull_core::SeatModelRoute::new(route_b_id.as_str(), source.clone()).unwrap(),
    );
    runtime
        .request_seat_model_change(CommandId::new(), project, seat, 0, target)
        .await
        .unwrap();
    let wake = runtime
        .pending_wakes_due(project, now, 8)
        .await
        .unwrap()
        .into_iter()
        .find(|wake| wake.id == wake_id)
        .unwrap();
    let result = runtime
        .dispatch_wake(WakeDispatchInput {
            project,
            wake,
            claim_command_id: CommandId::new(),
            generate_command_id: CommandId::new(),
            holder: "selected-route-defaults".into(),
            now,
            expires_at: Timestamp::from_utc(now.as_utc() + chrono::Duration::seconds(1)),
            route: Some(RouteId::from("scripted-route")),
            route_source: Some(source),
            effort: None,
            max_output_tokens: None,
        })
        .await
        .unwrap();
    assert!(matches!(result, WakeDispatchOutcome::Dispatched { .. }));
    assert_eq!(
        observed.lock().unwrap().as_slice(),
        &[WakeSettingsObservation {
            route_id: route_b_id.as_str().to_owned(),
            max_output_tokens: Some(222),
            effort: Some(hull_providers::ProviderEffort::High),
        }]
    );
    runtime.shutdown(ShutdownMode::Drain).await.unwrap();
}

#[cfg(unix)]
mod shell_background;
