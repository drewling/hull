use super::*;
use futures_util::stream;
use hull_core::{ContentBlock, Message, Role, TodoItem, TokenUsage, ToolCall};
use hull_providers::{ProviderError, ProviderFuture, ProviderRequest, ProviderStream};
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

mod background;
mod generation;
mod manual;
mod precompact;
mod projection;
mod retry;

// Bespoke: its token counts and failures depend on the request and shift between calls.
struct CountingCompactionProvider {
    calls: Arc<AtomicUsize>,
    count_mode: Arc<AtomicUsize>,
    observed_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    counted_requests: Arc<Mutex<Vec<Vec<Message>>>>,
    options: CompactionProviderOptions,
}

struct CompactionProviderOptions {
    context_window_calls: Vec<usize>,
    /// The model call that asks for the tool a second time.
    second_tool_call: Option<usize>,
    transient_summary_call: Option<usize>,
    fail_after_summary: bool,
    fixed_input_tokens: Option<u32>,
    saved_plan: Option<Vec<TodoItem>>,
    plan_read_started: Arc<AtomicUsize>,
}

struct LargeOutputTool {
    schema: ToolSchema,
    calls: Arc<AtomicUsize>,
}

// Bespoke: asserts on the summary request's contents and answers by request kind.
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
                wire_name: name.into(),
                arguments,
            }),
            Ok(ProviderEvent::Completed),
        ]))
    }

    fn stream_for_invocation(
        &self,
        messages: &[Message],
        invocation: usize,
    ) -> Result<ProviderStream, ProviderError> {
        if self.count_mode.load(Ordering::SeqCst) == 3 {
            return Ok(Box::pin(stream::iter([
                Ok(ProviderEvent::TextDelta("fresh answer".to_owned())),
                Ok(ProviderEvent::Usage(TokenUsage {
                    input: 100,
                    context_total: Some(205_000),
                    ..Default::default()
                })),
                Ok(ProviderEvent::Completed),
            ])));
        }
        if self.options.fail_after_summary && invocation == 2 {
            return Err(ProviderError::Protocol);
        }
        if self.options.context_window_calls.contains(&invocation) {
            return Err(ProviderError::HttpResponse {
                status: 400,
                message: None,
                source: Box::new(ProviderError::ContextWindowExceeded),
            });
        }
        if self.options.second_tool_call == Some(invocation) {
            return Ok(Self::tool_call_stream(
                "second-tool",
                "echo",
                serde_json::json!({"text":"again"}),
            ));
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
        if is_summary && self.options.transient_summary_call == Some(invocation) {
            return Err(ProviderError::Transient);
        }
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
                context_total: None,
            })),
            Ok(ProviderEvent::Completed),
        ])))
    }
}

impl Provider for ManualSummaryProvider {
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
            if is_summary && calls.load(Ordering::SeqCst) == 0 {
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
                    context_total: None,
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
                    text: format!(
                        "{}the deploy key id is bolt-17 (read from fixture.txt)",
                        "older tool output ".repeat(3_500)
                    ),
                }],
            })
        })
    }
}

impl Provider for CountingCompactionProvider {
    fn count_input_tokens(
        &self,
        request: ProviderRequest,
        cancellation: CancellationToken,
    ) -> ProviderFuture<'_, Result<u32, ProviderError>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            self.counted_requests
                .lock()
                .unwrap()
                .push(request.messages().to_vec());
            match self.count_mode.load(Ordering::SeqCst) {
                1 if self
                    .count_mode
                    .compare_exchange(1, 2, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok() =>
                {
                    return Ok(u32::MAX);
                }
                2 => return Err(ProviderError::UnsupportedCapability),
                3 => return std::future::pending().await,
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
) -> (Runtime, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    compaction_runtime_with_plan(
        root,
        calls,
        observed_requests,
        CompactionProviderOptions {
            context_window_calls: context_window_call.into_iter().collect(),
            second_tool_call: None,
            transient_summary_call: None,
            fail_after_summary: false,
            fixed_input_tokens,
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
            counted_requests: Arc::default(),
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
) -> Result<(), RuntimeError> {
    generate_with_compaction_fixture_for_run(runtime, project, seat, task, RunId::new()).await
}

async fn generate_with_compaction_fixture_for_run(
    runtime: &Runtime,
    project: ProjectId,
    seat: SeatId,
    task: TaskId,
    run: RunId,
) -> Result<(), RuntimeError> {
    runtime
        .generate(
            seat,
            crate::SeatMessageExecution {
                run,
                work: Some((Scope::new(project, None, None).unwrap(), task)),
                route: RouteId::from("scripted-route"),
                max_output_tokens: Some(1024),
            },
            vec![Message::from_text(
                Role::User,
                "inspect the large output and finish",
            )],
            None,
        )
        .await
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
        requests[1].iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text.contains("bolt-17 (read from fixture.txt)"))
            })
        }),
        "the summarizer sees the fact at the end of a long tool result"
    );
    assert!(
        requests[1].iter().any(|message| {
            message.content().iter().any(|block| {
                matches!(block, ContentBlock::Text { text } if text == "Current request:\ninspect the large output and finish")
            })
        }),
        "the summarizer knows what the seat is working on"
    );
    let user_position = requests[2]
        .iter()
        .position(|message| message.id() == source_id)
        .unwrap();
    let summary_position = requests[2]
        .iter()
        .position(|message| message.covered_up_to().is_some())
        .unwrap();
    assert!(
        user_position < summary_position,
        "a summary covering this turn must follow its user message"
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
