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
                system_bytes = sizes.system,
                history_bytes = sizes.history,
                tool_bytes = sizes.tool_results,
                skill_bytes = sizes.skills,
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

/// Serialized content bytes by kind: diagnostic sizes, not provider token counts.
#[derive(Default)]
struct ContentSizes {
    system: usize,
    history: usize,
    tool_results: usize,
    skills: usize,
}

fn context_sizes(messages: &[hull_core::Message]) -> Result<ContentSizes, serde_json::Error> {
    use hull_core::{ContentBlock, Role};
    let skill_calls: std::collections::HashSet<_> = messages
        .iter()
        .flat_map(|m| m.content())
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) if call.name() == "skill" => Some(call.id()),
            _ => None,
        })
        .collect();
    let mut sizes = ContentSizes::default();
    for message in messages {
        for block in message.content() {
            let size = match block {
                ContentBlock::ToolResult(result) if skill_calls.contains(&result.call_id()) => {
                    &mut sizes.skills
                }
                ContentBlock::ToolResult(_) => &mut sizes.tool_results,
                _ if message.role() == Role::System => &mut sizes.system,
                _ => &mut sizes.history,
            };
            *size += serialized_size(block)?;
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
