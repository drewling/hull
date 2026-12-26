use super::{NativeSearchContext, Runtime, RuntimeError, ToolOutcome, ToolResult};
use crate::{Provider, Route};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, Role, RunContext, ToolCall, ToolCallId,
};
use std::collections::HashSet;
use tokio_util::sync::CancellationToken;

pub(super) struct ToolTurnInput<'a> {
    pub(super) text: String,
    pub(super) reasoning: String,
    pub(super) tool_calls: Vec<ToolCall>,
    pub(super) unrequested_tool_calls: Vec<ToolCallId>,
    pub(super) tool_round: u64,
    pub(super) attempt: AttemptId,
    pub(super) context: &'a RunContext,
    pub(super) provider_adapter: &'a std::sync::Arc<dyn Provider>,
    pub(super) route: &'a Route,
    pub(super) request_tools: &'a [hull_core::ToolSchema],
    pub(super) available_tool_names: &'a [String],
    pub(super) cancellation: &'a CancellationToken,
    /// The message this turn was started for, while nothing else has joined it.
    pub(super) sole_request: Option<MessageId>,
}

pub(super) struct ToolTurnState<'a> {
    pub(super) compaction_history: &'a mut Vec<Message>,
    pub(super) current_transcript_ids: &'a mut HashSet<MessageId>,
    pub(super) last_anchor: &'a mut Option<MessageId>,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) awaiting_user_answer: &'a mut bool,
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) yielding_for_reply: &'a mut bool,
    /// Set when an Away triage turn has settled its question, which is all it is for.
    pub(super) triaged: &'a mut bool,
    pub(super) protected_context: &'a mut Vec<Message>,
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
        text,
        reasoning,
        tool_calls,
        unrequested_tool_calls,
        tool_round,
        attempt,
        context,
        provider_adapter,
        route,
        request_tools,
        available_tool_names,
        cancellation,
        sole_request,
    } = input;
    let ToolTurnState {
        compaction_history,
        current_transcript_ids,
        last_anchor,
        provider_error,
        awaiting_user_answer,
        final_text,
        final_reasoning,
        yielding_for_reply,
        protected_context,
        triaged,
    } = state;

    let run = context.run;
    let mut wait_for_reply = false;
    let mut assistant_content = Vec::with_capacity(tool_calls.len() + 1);
    if !text.is_empty() {
        assistant_content.push(ContentBlock::Text { text });
    }
    assistant_content.extend(tool_calls.iter().cloned().map(ContentBlock::ToolCall));
    let assistant_message = Message::new(MessageId::new(), Role::Assistant, assistant_content)
        .with_reasoning_summary(&reasoning);
    let assistant_message_id = assistant_message.id();
    runtime
        .persist_transcript(run, attempt, assistant_message.clone())
        .await?;
    *last_anchor = Some(assistant_message.id());
    current_transcript_ids.insert(assistant_message.id());
    compaction_history.push(assistant_message);
    for call in tool_calls {
        let call_id = call.id();
        let effect = std::sync::Arc::<std::sync::OnceLock<crate::tools::TurnEffect>>::default();
        let (code_mode, mut feedback_receiver) = if call.name() == "code_mode" {
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            (
                Some(std::sync::Arc::new(
                    crate::tools::code_mode::CodeModeContext {
                        available_tools: available_tool_names.to_vec(),
                        feedback: sender,
                    },
                )),
                Some(receiver),
            )
        } else {
            (None, None)
        };
        let (effective_call, tool_result) = if *awaiting_user_answer || *triaged {
            let (code, message) = if *triaged {
                (
                    "turn_ended",
                    "Not run: this turn was only for the Inbox question, which is now answered.",
                )
            } else {
                (
                    ToolOutcome::AWAITING_USER,
                    "Not run: this turn is already waiting for the user's answer. Make this call again after the answer if it is still needed.",
                )
            };
            (
                call,
                ToolResult::new(
                    call_id,
                    ToolOutcome::Error {
                        code: code.to_owned(),
                        message: message.to_owned(),
                    },
                ),
            )
        } else if unrequested_tool_calls.contains(&call_id) {
            let message = if request_tools.is_empty() {
                "This tool name is unavailable for the current request. No tools were available."
                    .to_owned()
            } else {
                format!(
                    "This tool name is unavailable for the current request. Available tools: {}.",
                    request_tools
                        .iter()
                        .map(|tool| tool.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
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
                        effect: effect.clone(),
                        code_mode,
                        code_mode_scope: None,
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
        runtime
            .persist_transcript(run, attempt, result_message.clone())
            .await?;
        *last_anchor = Some(result_message.id());
        compaction_history.push(result_message.clone());
        current_transcript_ids.insert(result_message.id());
        while let Some(Ok(feedback)) = feedback_receiver
            .as_mut()
            .map(|receiver| receiver.try_recv())
        {
            match feedback {
                Ok(feedback) => {
                    if let Some(message) = feedback.last() {
                        *last_anchor = Some(message.id());
                    }
                    protected_context.extend(feedback.iter().cloned());
                }
                Err(error) => *provider_error = Some(error),
            }
        }
        if provider_error.is_some() {
            break;
        }
        if invalid_project_root {
            continue;
        }
        if cancelled {
            *provider_error = Some(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
            break;
        }
        // Hooks borrow the outcome from the shared message instead of copying a large result.
        let [ContentBlock::ToolResult(result)] = result_message.content() else {
            return Err(RuntimeError::HookFailed(
                "tool result message invariant violated".into(),
            ));
        };
        // As in Claude Code, `PostToolUse` follows a call that worked.
        let (feedback, post_hooks_succeeded) = if succeeded {
            runtime
                .run_post_tool_use_hooks(
                    context,
                    attempt,
                    &effective_call,
                    result.outcome(),
                    cancellation.clone(),
                )
                .await?
        } else {
            (Vec::new(), true)
        };
        if let Some(message) = feedback.last() {
            *last_anchor = Some(message.id());
        }
        protected_context.extend(feedback.iter().cloned());
        if cancellation.is_cancelled() {
            *provider_error = Some(RuntimeError::Provider(
                hull_providers::ProviderError::Cancelled,
            ));
            break;
        }
        if succeeded && let Some(effect) = effect.get() {
            match effect {
                crate::tools::TurnEffect::Triaged(message) => {
                    if sole_request == Some(*message) {
                        *triaged = true;
                        // Text from an abandoned attempt is not this turn's reply.
                        final_text.clear();
                        final_reasoning.clear();
                    }
                }
                crate::tools::TurnEffect::Assigned { wait } => {
                    wait_for_reply |= *wait && post_hooks_succeeded;
                }
                crate::tools::TurnEffect::Asked(decision) => {
                    if post_hooks_succeeded {
                        let source = hull_core::DecisionSource::ToolCall {
                            run,
                            attempt,
                            assistant_message: assistant_message_id,
                            call: effective_call.id(),
                        };
                        crate::ask_user::route_away_question(
                            runtime,
                            context.project(),
                            source,
                            *decision,
                        )
                        .await;
                    }
                    *awaiting_user_answer = true;
                    final_text.clear();
                    final_reasoning.clear();
                    final_text.push_str("Waiting for your answer before continuing this work.");
                }
            }
        }
    }
    let should_stop_generation =
        provider_error.is_some() || *awaiting_user_answer || wait_for_reply || *triaged;
    *yielding_for_reply = wait_for_reply;
    Ok(should_stop_generation)
}
