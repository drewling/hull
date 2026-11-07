use crate::{AttemptId, CommandId, Provider, Route, RunId, Runtime, RuntimeError};
use hull_core::{Message, OwnerFence, ProjectId, SeatId, TokenUsage, ToolSchema};
use hull_providers::ProviderEffort;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderCallInput<'a> {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) route: &'a Route,
    pub(super) adapter: &'a Arc<dyn Provider>,
    pub(super) conversation: &'a [Message],
    pub(super) tools: &'a [ToolSchema],
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) cancellation: &'a CancellationToken,
    pub(super) project: ProjectId,
    pub(super) owner: SeatId,
    pub(super) fence: OwnerFence,
    pub(super) call_kind: super::turn_loop::CallKind,
    pub(super) completed_landing: Option<(CommandId, u64)>,
}

pub(super) struct ProviderCallState<'a> {
    pub(super) final_text: &'a mut String,
    pub(super) tokens: &'a mut Option<TokenUsage>,
    pub(super) usage_aggregation_overflowed: &'a mut bool,
    pub(super) every_provider_turn_reported_usage: &'a mut bool,
    pub(super) generation_activity_started: &'a mut bool,
    pub(super) generation_tool_activity_started: &'a mut bool,
    pub(super) context_window_retry_used: &'a mut bool,
    pub(super) context_window_retry_pending: &'a mut bool,
    pub(super) context_window_retry_original: &'a mut Option<RuntimeError>,
    pub(super) retry_call_kind: &'a mut Option<super::turn_loop::CallKind>,
}

pub(super) enum ProviderCallOutcome {
    Turn(crate::provider_stream::ProviderTurn),
    Retry,
    Failed(RuntimeError),
}

pub(super) async fn run(
    runtime: &Runtime,
    input: ProviderCallInput<'_>,
    state: ProviderCallState<'_>,
) -> ProviderCallOutcome {
    let dispatch_certainty = input.completed_landing.map_or(
        crate::dispatch_certainty::DispatchCertainty::Track,
        |(completion_command_id, outcome_revision)| {
            crate::dispatch_certainty::DispatchCertainty::CompletedWorkLanding {
                completion_command_id,
                outcome_revision,
            }
        },
    );
    let turn = runtime
        .run_provider(
            input.run,
            input.attempt,
            input.route.clone(),
            input.adapter.clone(),
            input.conversation.to_vec(),
            input.tools.to_vec(),
            input.max_output_tokens,
            input.effort,
            input.cancellation.clone(),
            true,
            crate::dispatch_certainty::ProviderDispatchContext::Store {
                project: input.project,
                seat: input.owner,
                fence: input.fence,
                certainty: dispatch_certainty,
            },
            input.call_kind != super::turn_loop::CallKind::Landing,
        )
        .await;
    let turn = match turn {
        Ok(turn) => turn,
        Err((error, partial)) => {
            let partial = *partial;
            *state.generation_activity_started |= partial.activity_started;
            *state.generation_tool_activity_started |= partial.tool_activity_started;
            let retryable_context_error = matches!(
                &error,
                RuntimeError::Provider(provider_error)
                    if provider_error.failure_kind()
                        == hull_providers::FailureKind::ContextWindowExceeded
            );
            *state.final_text = partial.text;
            *state.every_provider_turn_reported_usage &= partial.tokens.is_some();
            *state.usage_aggregation_overflowed |=
                crate::usage_counts_overflow(state.tokens.as_ref(), partial.tokens.as_ref());
            *state.tokens = crate::merge_usage(std::mem::take(state.tokens), partial.tokens);
            if retryable_context_error
                && input.completed_landing.is_none()
                && !*state.context_window_retry_used
                && !*state.generation_activity_started
            {
                *state.context_window_retry_used = true;
                *state.context_window_retry_pending = true;
                *state.context_window_retry_original = Some(error);
                *state.retry_call_kind = Some(input.call_kind);
                return ProviderCallOutcome::Retry;
            }
            return ProviderCallOutcome::Failed(error);
        }
    };
    *state.generation_activity_started |= turn.activity_started;
    *state.generation_tool_activity_started |= turn.tool_activity_started;
    *state.every_provider_turn_reported_usage &= turn.tokens.is_some();
    *state.usage_aggregation_overflowed |=
        crate::usage_counts_overflow(state.tokens.as_ref(), turn.tokens.as_ref());
    *state.tokens = crate::merge_usage(std::mem::take(state.tokens), turn.tokens);
    ProviderCallOutcome::Turn(turn)
}
