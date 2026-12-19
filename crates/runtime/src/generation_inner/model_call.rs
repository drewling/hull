use crate::provider_usage::ResponseSource;
use crate::{AttemptId, Provider, Route, Runtime, RuntimeError};
use hull_core::{Message, RunContext, ToolSchema};
use hull_providers::ProviderEffort;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderCallInput<'a> {
    pub(super) context: &'a RunContext,
    pub(super) attempt: AttemptId,
    pub(super) route: &'a Route,
    pub(super) adapter: &'a Arc<dyn Provider>,
    pub(super) conversation: &'a [Message],
    pub(super) tools: &'a Arc<[ToolSchema]>,
    pub(super) images: &'a [(hull_core::ArtifactRef, Arc<[u8]>)],
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) cancellation: &'a CancellationToken,
    pub(super) call_kind: super::turn_loop::CallKind,
    pub(super) usage_source: ResponseSource<'a>,
}

pub(super) struct ProviderCallState<'a> {
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) context_recovery: &'a mut Option<ContextRecovery>,
}

pub(super) struct ContextRecovery {
    pub(super) error: RuntimeError,
    pub(super) call_kind: super::turn_loop::CallKind,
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
    let turn = runtime
        .run_provider(
            input.context.run,
            input.attempt,
            input.route.clone(),
            input.adapter.clone(),
            input.conversation.to_vec(),
            input.tools.clone(),
            input.max_output_tokens,
            input.effort,
            input.cancellation.clone(),
            true,
            (input.context.project(), input.context.owner),
            input.call_kind != super::turn_loop::CallKind::Landing,
            input.images,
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
                    .record_response_usage(input.usage_source, partial.tokens)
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
                    call_kind: input.call_kind,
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
