use super::{NativeSearchContext, Runtime, RuntimeError, ToolOutcome, ToolResult};
use crate::provider_stream::ProviderTurn;
use crate::{Provider, Route, turn_loop};
use hull_core::{AttemptId, ContentBlock, Message, MessageId, Role, RunContext};
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;

pub(super) struct ToolTurnInput<'a> {
    pub(super) turn: ProviderTurn,
    pub(super) attempt: AttemptId,
    pub(super) context: &'a RunContext,
    pub(super) provider_adapter: &'a std::sync::Arc<dyn Provider>,
    pub(super) route: &'a Route,
    pub(super) request_tool_names: &'a [String],
    pub(super) code_tools: &'a [String],
    pub(super) cancellation: &'a CancellationToken,
}

pub(super) struct ToolTurnState<'a> {
    pub(super) transcript_sequence: &'a mut u64,
    pub(super) compaction_history: &'a mut Vec<Message>,
    pub(super) current_transcript_ids: &'a mut HashSet<MessageId>,
    pub(super) conversation: &'a mut Vec<Message>,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) awaiting_user_answer: &'a mut bool,
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) reported_task_result: &'a mut Option<(hull_core::TaskId, hull_core::RunId, String)>,
    pub(super) yielding_for_reply: &'a mut bool,
    pub(super) protected_context: &'a mut Vec<Message>,
    pub(super) turn_loop: &'a mut turn_loop::TurnLoop,
}

#[expect(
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
        attempt,
        context,
        provider_adapter,
        route,
        request_tool_names,
        code_tools,
        cancellation,
    } = input;
    let ToolTurnState {
        transcript_sequence,
        compaction_history,
        current_transcript_ids,
        conversation,
        provider_error,
        awaiting_user_answer,
        final_text,
        final_reasoning,
        reported_task_result,
        yielding_for_reply,
        protected_context,
        turn_loop,
    } = state;

    let run = context.run;
    let narration = turn.text.clone();
    // The answer a successful `project.complete_work` leaves as the run's final reply.
    let mut completed_answer: Option<String> = None;
    let mut wait_for_reply = false;
    let mut assignments = Vec::new();
    let mut all_tools_succeeded = true;
    let mut assistant_content = Vec::with_capacity(turn.tool_calls.len() + 1);
    if !turn.text.is_empty() {
        assistant_content.push(ContentBlock::Text { text: turn.text });
    }
    assistant_content.extend(turn.tool_calls.iter().cloned().map(ContentBlock::ToolCall));
    let assistant_message = Message::new(MessageId::new(), Role::Assistant, assistant_content)
        .with_reasoning_summary(&turn.reasoning);
    let assistant_message_id = assistant_message.id();
    *transcript_sequence = transcript_sequence.saturating_add(1);
    runtime
        .persist_transcript(run, attempt, assistant_message.clone())
        .await?;
    compaction_history.push(assistant_message.clone());
    current_transcript_ids.insert(assistant_message.id());
    conversation.push(assistant_message);
    let unrequested_tool_calls = turn.unrequested_tool_calls;
    let tool_round = turn_loop.current_tool_round();
    for call in turn.tool_calls {
        let call_id = call.id();
        let (code_mode, mut feedback_receiver) = if call.name() == "code_mode" {
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            (
                Some(std::sync::Arc::new(
                    crate::tools::code_mode::CodeModeContext {
                        available_tools: [request_tool_names, code_tools].concat(),
                        feedback: sender,
                    },
                )),
                Some(receiver),
            )
        } else {
            (None, None)
        };
        let completion_landing_already_pending = completed_answer.is_some();
        let (effective_call, tool_result) = if completion_landing_already_pending {
            (
                call,
                ToolResult::new(call_id,
                    ToolOutcome::Error {
                        code: "run_completed".to_owned(),
                        message: "This tool call was not dispatched because the work was already completed in this provider turn.".to_owned(),
                    },
                ),
            )
        } else if *awaiting_user_answer {
            (
                call,
                ToolResult::new(call_id,
                    ToolOutcome::Error {
                        code: "awaiting_user".to_owned(),
                        message: "This tool call was not dispatched because the run is waiting for the user's answer."
                            .to_owned(),
                    },
                ),
            )
        } else if unrequested_tool_calls.contains(&call_id) {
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
                call,
                ToolResult::new(
                    call_id,
                    ToolOutcome::Error {
                        code: "tool_unavailable".to_owned(),
                        message,
                    },
                ),
            )
        } else {
            let native_search = if matches!(call.name(), "web_search" | "code_mode") {
                NativeSearchContext::new(provider_adapter.clone(), route.clone())
            } else {
                None
            };
            match runtime
                .dispatch_tool(
                    crate::ToolExecutionContext {
                        runtime: runtime.clone(),
                        project_root: None,
                        tool_round,
                        code_mode,
                        run: context.clone(),
                        attempt,
                        assistant_message: assistant_message_id,
                    },
                    call,
                    cancellation.clone(),
                    native_search,
                )
                .await
            {
                Ok(result) => result,
                Err(error) => {
                    *provider_error = Some(error);
                    break;
                }
            }
        };
        let succeeded = matches!(tool_result.outcome(), ToolOutcome::Success { .. });
        all_tools_succeeded &= succeeded;
        let completed_work_tool_succeeded =
            effective_call.name() == "project.complete_work" && succeeded;
        if context.owner == hull_core::SeatId::HULL_LEAD
            && effective_call.name() == "project.read_task_result"
            && let Some(result) = crate::team_composition::completed_task_result(
                &effective_call,
                tool_result.outcome(),
            )
        {
            *reported_task_result = Some(result);
        }
        let cancelled = matches!(tool_result.outcome(), ToolOutcome::Cancelled);
        let invalid_project_root = matches!(
            tool_result.outcome(),
            ToolOutcome::Error { code, .. } if code == "invalid_project_root"
        );
        let result_message = Message::new(
            MessageId::new(),
            Role::Tool,
            vec![ContentBlock::ToolResult(tool_result)],
        );
        *transcript_sequence = transcript_sequence.saturating_add(1);
        runtime
            .persist_transcript(run, attempt, result_message.clone())
            .await?;
        compaction_history.push(result_message.clone());
        current_transcript_ids.insert(result_message.id());
        conversation.push(result_message.clone());
        while let Some(Ok(feedback)) = feedback_receiver
            .as_mut()
            .map(|receiver| receiver.try_recv())
        {
            match feedback {
                Ok(feedback) => {
                    protected_context.extend(feedback.iter().cloned());
                    conversation.extend(feedback);
                }
                Err(error) => *provider_error = Some(error),
            }
        }
        if provider_error.is_some() {
            break;
        }
        if completion_landing_already_pending || invalid_project_root {
            continue;
        }
        if cancelled {
            *provider_error = Some(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
            break;
        }
        if completed_work_tool_succeeded {
            // The delivered result is the final reply; no further generation restates it.
            let result = effective_call.arguments()["result"]
                .as_str()
                .unwrap_or_default();
            completed_answer = Some(if result.trim().is_empty() {
                narration.clone()
            } else {
                result.to_owned()
            });
        }
        // Hooks borrow the outcome from the shared message instead of copying a large result.
        let [ContentBlock::ToolResult(result)] = result_message.content() else {
            return Err(RuntimeError::HookFailed(
                "tool result message invariant violated".into(),
            ));
        };
        let (feedback, post_hooks_succeeded) = runtime
            .run_post_tool_use_hooks(
                context,
                attempt,
                &effective_call,
                result.outcome(),
                cancellation.clone(),
            )
            .await?;
        protected_context.extend(feedback.iter().cloned());
        conversation.extend(feedback);
        all_tools_succeeded &= post_hooks_succeeded;
        if effective_call.name() == "send_message"
            && succeeded
            && post_hooks_succeeded
            && let Some((task, wait)) = accepted_assignment(result.outcome())
        {
            assignments.push(task);
            wait_for_reply |= wait;
        }
        if cancellation.is_cancelled() {
            *provider_error = Some(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
            break;
        }
        if effective_call.name() == "project.ask_user" && succeeded {
            let decision = hull_core::DecisionId::from_uuid(effective_call.id().as_uuid());
            let source = hull_core::DecisionSource::ToolCall {
                run,
                attempt,
                assistant_message: assistant_message_id,
                call: effective_call.id(),
            };
            if post_hooks_succeeded {
                crate::ask_user::route_away_question(runtime, context.project(), source, decision)
                    .await;
            }
            *awaiting_user_answer = true;
            final_text.clear();
            final_reasoning.clear();
            final_text.push_str("Waiting for your answer before continuing this work.");
        }
    }
    if let (Some(answer), None) = (completed_answer.as_ref(), provider_error.as_ref()) {
        *final_text = answer.clone();
    }
    let should_stop_generation = provider_error.is_some()
        || *awaiting_user_answer
        || completed_answer.is_some()
        || (wait_for_reply && all_tools_succeeded);
    *yielding_for_reply = wait_for_reply && all_tools_succeeded && completed_answer.is_none();
    if *yielding_for_reply
        && context.project().is_none()
        && assignments.len() > 1
        && !*awaiting_user_answer
        && provider_error.is_none()
    {
        runtime
            .store_call(move |store| store.group_hull_assignments(run, &assignments))
            .await?;
    }
    if !should_stop_generation {
        turn_loop.record_tool_round();
    }
    Ok(should_stop_generation)
}

fn accepted_assignment(outcome: &ToolOutcome) -> Option<(hull_core::TaskId, bool)> {
    let ToolOutcome::Success { content } = outcome else {
        return None;
    };
    let [ContentBlock::Text { text }] = content.as_slice() else {
        return None;
    };
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    Some((
        serde_json::from_value(value.get("task")?.clone()).ok()?,
        value.get("wait_for_reply")?.as_bool()?,
    ))
}
