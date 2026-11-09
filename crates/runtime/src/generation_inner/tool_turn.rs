use super::{
    NativeSearchContext, Runtime, RuntimeError, ToolCallActivityStage, ToolDispatchMode,
    ToolOutcome, ToolResult,
};
use crate::provider_stream::ProviderTurn;
use crate::{Provider, Route, ToolCallActivityOutcome, turn_loop};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunContext, RunId, SeatId,
};
use tokio_util::sync::CancellationToken;

pub(super) struct ToolTurnInput<'a> {
    pub(super) turn: ProviderTurn,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) project: ProjectId,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) context: &'a RunContext,
    pub(super) owner: SeatId,
    pub(super) provider_adapter: &'a std::sync::Arc<dyn Provider>,
    pub(super) route: &'a Route,
    pub(super) request_tool_names: &'a [String],
    pub(super) cancellation: &'a CancellationToken,
}

pub(super) struct ToolTurnState<'a> {
    pub(super) transcript_sequence: &'a mut u64,
    pub(super) committed_turn: &'a mut bool,
    pub(super) compaction_history: &'a mut Vec<Message>,
    pub(super) conversation: &'a mut Vec<Message>,
    pub(super) completed_work_landing: &'a mut Option<u64>,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) awaiting_user_answer: &'a mut bool,
    pub(super) final_text: &'a mut String,
    pub(super) protected_context: &'a mut Vec<Message>,
    pub(super) turn_loop: &'a mut turn_loop::TurnLoop,
    pub(super) pre_tool_use_retries: &'a mut super::hook_runtime::PreToolUseRetryState,
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep tool-turn persistence and dispatch ordering intact during this pure extraction."
)]
pub(super) async fn run(
    runtime: &Runtime,
    input: ToolTurnInput<'_>,
    state: ToolTurnState<'_>,
) -> Result<bool, RuntimeError> {
    let ToolTurnInput {
        turn,
        tool_dispatch,
        project,
        run,
        attempt,
        context,
        owner,
        provider_adapter,
        route,
        request_tool_names,
        cancellation,
    } = input;
    let ToolTurnState {
        transcript_sequence,
        committed_turn,
        compaction_history,
        conversation,
        completed_work_landing,
        provider_error,
        awaiting_user_answer,
        final_text,
        protected_context,
        turn_loop,
        pre_tool_use_retries,
    } = state;

    if tool_dispatch == ToolDispatchMode::Disabled {
        *final_text = turn.text;
        *provider_error = Some(RuntimeError::TextOnlyToolCall);
        return Ok(true);
    }
    let mut assistant_content = Vec::with_capacity(turn.tool_calls.len() + 1);
    if !turn.text.is_empty() {
        assistant_content.push(ContentBlock::Text { text: turn.text });
    }
    assistant_content.extend(turn.tool_calls.iter().cloned().map(ContentBlock::ToolCall));
    let assistant_message = Message::new(MessageId::new(), Role::Assistant, assistant_content);
    *transcript_sequence = transcript_sequence.saturating_add(1);
    runtime
        .persist_transcript(run, attempt, assistant_message.clone())
        .await?;
    for call in &turn.tool_calls {
        runtime.inner.tool_activity.publish_call_event(
            run,
            attempt,
            call.id(),
            None,
            ToolCallActivityStage::Proposed,
        );
    }
    *committed_turn = true;
    compaction_history.push(assistant_message.clone());
    conversation.push(assistant_message);
    let unrequested_tool_calls = turn.unrequested_tool_calls;
    let tool_round = turn_loop.current_tool_round();
    for call in turn.tool_calls {
        let completion_landing_already_pending = completed_work_landing.is_some();
        let (effective_call, tool_result) = if let Some(outcome_revision) = *completed_work_landing
        {
            runtime
                .record_completed_work_tool_call_not_dispatched(
                    context,
                    attempt,
                    &call,
                    outcome_revision,
                )
                .await?;
            (
                call.clone(),
                ToolResult::new(
                    call.id(),
                    None,
                    ToolOutcome::Error {
                        code: "run_completed".to_owned(),
                        message: "This tool call was not dispatched because the work was already completed in this provider turn.".to_owned(),
                    },
                ),
            )
        } else if *awaiting_user_answer {
            runtime
                .record_tool_call_not_dispatched(
                    context,
                    attempt,
                    &call,
                    hull_core::ToolCallNoDispatchOutcome::NotDispatched,
                )
                .await?;
            (
                call.clone(),
                ToolResult::new(
                    call.id(),
                    None,
                    ToolOutcome::Error {
                        code: "awaiting_user".to_owned(),
                        message: "This tool call was not dispatched because the run is waiting for the user's answer."
                            .to_owned(),
                    },
                ),
            )
        } else if unrequested_tool_calls.contains(&call.id()) {
            runtime
                .record_tool_call_not_dispatched(
                    context,
                    attempt,
                    &call,
                    hull_core::ToolCallNoDispatchOutcome::Error,
                )
                .await?;
            let message = if request_tool_names.is_empty() {
                "This tool name is unavailable for the current request. No tools were available."
                    .to_owned()
            } else {
                format!(
                    "This tool name is unavailable for the current request. Available tools: {}.",
                    request_tool_names.join(", ")
                )
            };
            (
                call.clone(),
                ToolResult::new(
                    call.id(),
                    None,
                    ToolOutcome::Error {
                        code: "tool_unavailable".to_owned(),
                        message,
                    },
                ),
            )
        } else {
            let native_search = if call.name() == "web_search" {
                NativeSearchContext::new(provider_adapter.clone(), route.clone())
            } else {
                None
            };
            match runtime
                .dispatch_tool(
                    context,
                    attempt,
                    call.clone(),
                    tool_round,
                    cancellation.clone(),
                    native_search,
                    pre_tool_use_retries,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => {
                    runtime
                        .inner
                        .tool_activity
                        .publish_reconcile_required(run, attempt, call.id());
                    *provider_error = Some(error);
                    break;
                }
            }
        };
        let outcome = tool_result.outcome().clone();
        let completed_work_tool_succeeded = effective_call.name() == "project.complete_work"
            && matches!(&outcome, ToolOutcome::Success { .. });
        let uncertain = matches!(
            tool_result.outcome(),
            ToolOutcome::Unknown { .. } | ToolOutcome::Cancelled
        );
        let result_message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(tool_result)],
        );
        *transcript_sequence = transcript_sequence.saturating_add(1);
        if let Err(error) = runtime
            .persist_transcript(run, attempt, result_message.clone())
            .await
        {
            runtime
                .inner
                .tool_activity
                .publish_reconcile_required(run, attempt, call.id());
            return Err(error);
        }
        let result = result_message
            .content()
            .iter()
            .find_map(|block| match block {
                ContentBlock::ToolResult(result) => Some(result),
                _ => None,
            });
        if let Some(result) = result {
            runtime.inner.tool_activity.publish_call_event(
                run,
                attempt,
                result.call_id(),
                result.effect_id(),
                ToolCallActivityStage::Settled(match result.outcome() {
                    ToolOutcome::Success { .. } => ToolCallActivityOutcome::Success,
                    ToolOutcome::Error { .. } => ToolCallActivityOutcome::Error,
                    ToolOutcome::Denied { .. } => ToolCallActivityOutcome::Denied,
                    ToolOutcome::Unknown { .. } => ToolCallActivityOutcome::Unknown,
                    ToolOutcome::Cancelled => ToolCallActivityOutcome::Cancelled,
                }),
            );
        }
        *committed_turn = true;
        compaction_history.push(result_message.clone());
        conversation.push(result_message);
        if completion_landing_already_pending {
            continue;
        }
        if uncertain {
            *provider_error = Some(RuntimeError::EffectOutcomeUncertain);
            break;
        }
        if completed_work_tool_succeeded {
            let task = context.task;
            let Some(outcome_revision) = crate::provider_dispatch::completed_work_outcome_revision(
                runtime, project, task, owner,
            )
            .await?
            else {
                *provider_error = Some(RuntimeError::Store(hull_store::StoreError::WrongOwner));
                break;
            };
            *completed_work_landing = Some(outcome_revision);
        }
        let feedback = runtime
            .run_post_tool_use_hooks(
                context,
                attempt,
                &effective_call,
                &outcome,
                cancellation.clone(),
            )
            .await?;
        protected_context.extend(feedback.iter().cloned());
        conversation.extend(feedback);
        if effective_call.name() == "project.ask_user"
            && matches!(outcome, ToolOutcome::Success { .. })
        {
            *awaiting_user_answer = true;
            final_text.clear();
            final_text.push_str("Waiting for your answer before continuing this work.");
        }
    }
    let should_stop_generation = provider_error.is_some() || *awaiting_user_answer;
    if !should_stop_generation {
        turn_loop.record_tool_round();
    }
    Ok(should_stop_generation)
}
