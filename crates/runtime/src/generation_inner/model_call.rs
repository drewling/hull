use crate::provider_usage::ResponseSource;
use crate::{AttemptId, Provider, Runtime, RuntimeError};
use hull_core::RunContext;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderCallInput<'a> {
    pub(super) context: &'a RunContext,
    pub(super) attempt: AttemptId,
    pub(super) adapter: &'a Arc<dyn Provider>,
    pub(super) request: hull_providers::ProviderRequest,
    pub(super) cancellation: &'a CancellationToken,
    pub(super) usage_source: ResponseSource<'a>,
}

pub(super) struct ProviderCallState<'a> {
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) context_recovery: &'a mut Option<ContextRecovery>,
}

pub(super) struct ContextRecovery {
    pub(super) error: RuntimeError,
    pub(super) compacted: bool,
}

pub(super) enum ProviderCallOutcome {
    Turn(crate::provider_stream::ProviderTurn),
    Retry,
    /// `activity_started` says this request already produced text or tool-call output, so it
    /// cannot be sent again to another route.
    Failed {
        error: RuntimeError,
        activity_started: bool,
    },
}

pub(super) async fn run(
    runtime: &Runtime,
    input: ProviderCallInput<'_>,
    state: ProviderCallState<'_>,
) -> ProviderCallOutcome {
    if tracing::enabled!(tracing::Level::DEBUG) {
        match context_sizes(input.request.messages())
            .and_then(|sizes| Ok((sizes, serialized_size(input.request.tools())?)))
        {
            Ok((sizes, schema_bytes)) => tracing::debug!(
                system_bytes = sizes[0],
                history_bytes = sizes[1],
                tool_bytes = sizes[2],
                skill_bytes = sizes[3],
                schema_bytes,
                "provider request serialized sizes (include artifact metadata, exclude image payloads)"
            ),
            Err(_) => tracing::warn!("could not measure provider request content sizes"),
        }
    }
    let turn = runtime
        .run_provider(
            input.context.run,
            input.attempt,
            input.adapter.clone(),
            input.request,
            input.cancellation.clone(),
            true,
        )
        .await;
    let turn = match turn {
        Ok(turn) => turn,
        Err((error, partial)) => {
            let partial = *partial;
            let retryable_context_error = matches!(
                &error,
                RuntimeError::Provider(provider_error)
                    if provider_error.failure_kind()
                        == hull_providers::FailureKind::ContextWindowExceeded
            );
            *state.final_text = partial.text;
            *state.final_reasoning = partial.reasoning;
            if partial.tokens.is_some() {
                runtime
                    // A failed response's usage is no context reading.
                    .record_response_usage(
                        input.usage_source,
                        partial.tokens.map(|tokens| hull_core::TokenUsage {
                            context_total: None,
                            ..tokens
                        }),
                    )
                    .await;
            }
            if retryable_context_error && !partial.activity_started {
                if let Some(recovery) = state.context_recovery.take() {
                    return ProviderCallOutcome::Failed {
                        error: recovery.error,
                        activity_started: false,
                    };
                }
                *state.context_recovery = Some(ContextRecovery {
                    error,
                    compacted: false,
                });
                return ProviderCallOutcome::Retry;
            }
            return ProviderCallOutcome::Failed {
                error,
                activity_started: partial.activity_started,
            };
        }
    };
    runtime
        .record_response_usage(input.usage_source, turn.tokens)
        .await;
    ProviderCallOutcome::Turn(turn)
}

// Count content only: these are diagnostic byte sizes, not provider token counts.
fn context_sizes(messages: &[hull_core::Message]) -> Result<[usize; 4], serde_json::Error> {
    use hull_core::{ContentBlock, Role};
    let skill_calls: std::collections::HashSet<_> = messages
        .iter()
        .flat_map(|m| m.content())
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "skill" => Some(call.id()),
            _ => None,
        })
        .collect();
    let mut sizes = [0; 4];
    for message in messages {
        for block in message.content() {
            let category = match block {
                ContentBlock::ToolResult(result) if skill_calls.contains(&result.call_id()) => 3,
                ContentBlock::ToolResult(_) => 2,
                _ if message.role() == Role::System => 0,
                _ => 1,
            };
            sizes[category] += serialized_size(block)?;
        }
    }
    Ok(sizes)
}

fn serialized_size(value: &(impl serde::Serialize + ?Sized)) -> Result<usize, serde_json::Error> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0)
}

#[cfg(test)]
mod tests {
    use super::context_sizes;
    use hull_core::{
        ContentBlock, Message, MessageId, Role, ToolCall, ToolCallId, ToolOutcome, ToolResult,
    };

    #[test]
    fn separates_skill_results_from_other_context() {
        let skill = ToolCallId::new();
        let other = ToolCallId::new();
        let messages = vec![
            Message::from_text(Role::System, "instructions"),
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![
                    ContentBlock::ToolCall(
                        ToolCall::new(skill, "skill", serde_json::json!({})).unwrap(),
                    ),
                    ContentBlock::ToolCall(
                        ToolCall::new(other, "shell", serde_json::json!({})).unwrap(),
                    ),
                ],
            ),
            Message::new(
                MessageId::new(),
                Role::Tool,
                vec![
                    ContentBlock::ToolResult(ToolResult::new(
                        skill,
                        ToolOutcome::Success {
                            content: vec![ContentBlock::Text {
                                text: "skill body".into(),
                            }],
                        },
                    )),
                    ContentBlock::ToolResult(ToolResult::new(
                        other,
                        ToolOutcome::Success {
                            content: vec![ContentBlock::Text {
                                text: "other output".into(),
                            }],
                        },
                    )),
                ],
            ),
        ];
        let sizes = context_sizes(&messages).unwrap();
        assert!(sizes.iter().all(|size| *size > 0));
        assert!(sizes[2] > sizes[3]);
        let extra = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(ToolResult::new(
                skill,
                ToolOutcome::Success {
                    content: vec![ContentBlock::Text {
                        text: "extra skill text".into(),
                    }],
                },
            ))],
        );
        let mut extended = messages.clone();
        extended.push(extra.clone());
        let extended_sizes = context_sizes(&extended).unwrap();
        assert_eq!(
            extended_sizes[3] - sizes[3],
            super::serialized_size(&extra.content()[0]).unwrap()
        );
        assert_eq!(&extended_sizes[..3], &sizes[..3]);
    }
}
