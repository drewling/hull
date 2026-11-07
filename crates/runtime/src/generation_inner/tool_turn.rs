use super::{
    NativeSearchContext, Runtime, RuntimeError, ToolCallActivityStage, ToolDispatchMode,
    ToolOutcome, ToolResult, tool_call_activity_outcome,
};
use crate::provider_stream::ProviderTurn;
use crate::{Provider, Route, tool_failure_loop, turn_loop};
use hull_core::{
    AttemptId, CommandId, ContentBlock, Message, MessageId, OwnerFence, ProjectId, Role,
    RunContext, RunId, SeatId,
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
    pub(super) fence: OwnerFence,
    pub(super) operation_ref: ProjectId,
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
    pub(super) completed_work_landing: &'a mut Option<(CommandId, u64)>,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) tool_failure_loop: &'a mut tool_failure_loop::ToolFailureLoop,
    pub(super) loop_stop_requested: &'a mut bool,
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
        fence,
        operation_ref,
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
        tool_failure_loop,
        loop_stop_requested,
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
        .persist_transcript(
            project,
            run,
            attempt,
            *transcript_sequence,
            assistant_message.clone(),
            fence,
            operation_ref,
        )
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
        let blocked_before_dispatch = tool_failure_loop.is_blocked(&call);
        let blocked_after_feedback =
            blocked_before_dispatch && tool_failure_loop.was_blocked_after_provider_feedback(&call);
        let mut dispatched = false;
        let (effective_call, tool_result) = if let Some((completion_command_id, outcome_revision)) =
            *completed_work_landing
        {
            runtime
                .record_completed_work_tool_call_not_dispatched(
                    context,
                    attempt,
                    &call,
                    completion_command_id,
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
        } else if blocked_before_dispatch {
            tool_failure_loop.record_blocked_feedback(&call);
            *loop_stop_requested |= blocked_after_feedback;
            runtime
                .record_tool_call_not_dispatched(
                    context,
                    attempt,
                    &call,
                    hull_core::ToolCallNoDispatchOutcome::NotDispatched,
                )
                .await?;
            let message = if blocked_after_feedback {
                "Loop protection stopped this run because the same blocked tool call was requested again after the model received the loop_detected result. No further tool calls in this provider turn were dispatched."
            } else {
                "Loop protection blocked this exact tool call after repeated attempts. Change the arguments or use another approach."
            };
            (
                call.clone(),
                ToolResult::new(
                    call.id(),
                    None,
                    ToolOutcome::Error {
                        code: "loop_detected".to_owned(),
                        message: message.to_owned(),
                    },
                ),
            )
        } else if *loop_stop_requested || *awaiting_user_answer {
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
                        code: if *awaiting_user_answer {
                            "awaiting_user"
                        } else {
                            "run_stopped"
                        }
                        .to_owned(),
                        message: if *awaiting_user_answer {
                            "This tool call was not dispatched because the run is waiting for the user's answer."
                                .to_owned()
                        } else {
                            "This tool call was not dispatched because loop protection stopped the run."
                                .to_owned()
                        },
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
                    transcript_sequence,
                    cancellation.clone(),
                    operation_ref,
                    native_search,
                    pre_tool_use_retries,
                )
                .await
            {
                Ok(result) => {
                    dispatched = true;
                    result
                }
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
            .persist_transcript(
                project,
                run,
                attempt,
                *transcript_sequence,
                result_message.clone(),
                fence,
                operation_ref,
            )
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
                ToolCallActivityStage::Settled(tool_call_activity_outcome(result.outcome())),
            );
        }
        *committed_turn = true;
        compaction_history.push(result_message.clone());
        conversation.push(result_message);
        let repeated_call_blocked =
            dispatched && tool_failure_loop.observe_dispatched_call(&effective_call);
        if blocked_before_dispatch {
            continue;
        }
        if *loop_stop_requested {
            continue;
        }
        if completion_landing_already_pending {
            continue;
        }
        if uncertain {
            *provider_error = Some(RuntimeError::EffectOutcomeUncertain);
            break;
        }
        if completed_work_tool_succeeded {
            let task = context.task;
            let Some(outcome_revision) =
                crate::dispatch_certainty::completed_work_outcome_revision(
                    runtime, project, task, run, attempt, owner,
                )
                .await?
            else {
                *provider_error = Some(RuntimeError::Store(hull_store::StoreError::WrongOwner));
                break;
            };
            *completed_work_landing = Some((
                CommandId::from_uuid(effective_call.id().as_uuid()),
                outcome_revision,
            ));
        }
        let feedback = runtime
            .run_post_tool_use_hooks(
                context,
                attempt,
                &effective_call,
                &outcome,
                transcript_sequence,
                cancellation.clone(),
                operation_ref,
            )
            .await?;
        protected_context.extend(feedback.iter().cloned());
        conversation.extend(feedback);
        let failure_action = tool_failure_loop.observe(&effective_call, &outcome);
        if repeated_call_blocked {
            let notice = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: "LOOP_PROTECTION_BLOCK: this exact tool name and arguments were dispatched twice consecutively and are blocked for the rest of this user request. Use different arguments or another approach.".to_owned(),
                }],
            );
            protected_context.push(notice.clone());
            conversation.push(notice);
        }
        match failure_action {
            tool_failure_loop::FailureAction::None => {}
            tool_failure_loop::FailureAction::Warn => {
                let warning = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: "LOOP_PROTECTION_WARNING: this exact tool call has failed three times with the same error. Diagnose the cause or change the call. Do not retry it unchanged.".to_owned(),
                    }],
                );
                protected_context.push(warning.clone());
                conversation.push(warning);
            }
            tool_failure_loop::FailureAction::Block => {
                let notice = Message::new(
                    MessageId::new(),
                    Role::System,
                    vec![ContentBlock::Text {
                        text: "LOOP_PROTECTION_BLOCK: this exact tool name and arguments are blocked for the rest of this user request. Use different arguments or another approach.".to_owned(),
                    }],
                );
                protected_context.push(notice.clone());
                conversation.push(notice);
            }
        }
        if effective_call.name() == "project.ask_user"
            && matches!(outcome, ToolOutcome::Success { .. })
        {
            *awaiting_user_answer = true;
            final_text.clear();
            final_text.push_str("Waiting for your answer before continuing this work.");
        }
    }
    tool_failure_loop.finish_tool_round();
    let should_stop_generation =
        provider_error.is_some() || *loop_stop_requested || *awaiting_user_answer;
    if !should_stop_generation {
        turn_loop.record_tool_round();
    }
    Ok(should_stop_generation)
}
