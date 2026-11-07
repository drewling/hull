use super::*;
use crate::commands::{CommandError, CommandKind, CommandScope};
use futures_util::stream;
use hull_core::{
    ContentHash, HeldDeliveryId, MessageId, ProjectRelativePath, ProviderCallId,
    QueueItemCloseReason, Role, ToolCallId, ToolOutcome, ToolSchema,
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
#[path = "tests/second_send_role_order.rs"]
mod second_send_role_order;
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

#[path = "tests/generation.rs"]
mod generation;
#[path = "tests/message_delivery.rs"]
mod message_delivery;

struct ScriptedProvider {
    calls: Option<Arc<AtomicUsize>>,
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
    fail_after_tool: bool,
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
        if self.fail_after_tool {
            return Box::pin(async {
                Err(ProviderError::MaxTokens {
                    max_output_tokens: 64,
                })
            });
        }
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
                    cache_read: Some(0),
                    cache_write: Some(0),
                    cache_write_details: None,
                })),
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

pub(crate) fn test_runtime(root: &Path) -> Runtime {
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

#[path = "tests/hooks_acceptance.rs"]
mod hooks_acceptance;
#[path = "tests/startup_recovery.rs"]
mod startup_recovery;
#[path = "tests/stop_human_takeover.rs"]
mod stop_human_takeover;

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
                    ..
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

#[cfg(unix)]
mod shell_background;

#[path = "tests/cancel.rs"]
mod cancel;
#[path = "tests/tool_flows.rs"]
mod tool_flows;
#[path = "tests/work_and_routines.rs"]
mod work_and_routines;
