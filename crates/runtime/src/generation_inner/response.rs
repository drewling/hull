use super::{ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, hooks};
use crate::provider_stream::ProviderTurn;
use crate::turn_loop;
use hull_core::{AttemptId, RunContext};
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderResponseInput<'a> {
    pub(super) turn: ProviderTurn,
    pub(super) call_kind: turn_loop::CallKind,
    pub(super) final_landing_turn: bool,
    pub(super) attempt: AttemptId,
    pub(super) context: &'a RunContext,
    pub(super) cancellation: &'a CancellationToken,
}

pub(super) struct ProviderResponseState<'a> {
    pub(super) transcript_sequence: &'a mut u64,
    pub(super) conversation: &'a [Message],
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) max_turns_stop_requested: &'a mut bool,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) stop_continuation: &'a mut Option<(MessageId, Vec<Message>)>,
    pub(super) turn_loop: &'a mut turn_loop::TurnLoop,
}

pub(super) enum ProviderResponseAction {
    Continue,
    Stop,
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep landing-response persistence and stop-hook ordering intact during this pure extraction."
)]
pub(super) async fn run(
    runtime: &Runtime,
    input: ProviderResponseInput<'_>,
    state: ProviderResponseState<'_>,
) -> Result<ProviderResponseAction, RuntimeError> {
    let ProviderResponseInput {
        turn,
        call_kind,
        final_landing_turn,
        attempt,
        context,
        cancellation,
    } = input;
    let ProviderResponseState {
        transcript_sequence,
        conversation,
        final_text,
        final_reasoning,
        max_turns_stop_requested,
        provider_error,
        stop_continuation,
        turn_loop,
    } = state;

    let run = context.run;
    if call_kind == turn_loop::CallKind::Landing {
        if !turn.tool_calls.is_empty() {
            let notice = if final_landing_turn {
                format!(
                    "Tools were unavailable in this final text-only turn. The response proposed {} tool call(s) and none were dispatched. Start a new turn if more work is needed.",
                    turn.tool_calls.len()
                )
            } else {
                format!(
                    "Unattended turn limit reached. The final response requested {} tool call(s), but none were dispatched. Start a new turn if more work is needed.",
                    turn.tool_calls.len()
                )
            };
            let note = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text { text: notice }],
            );
            *transcript_sequence = transcript_sequence.saturating_add(1);
            runtime.persist_transcript(run, attempt, note).await?;
        }
        *final_text = turn.text;
        *final_reasoning = turn.reasoning;
        if !final_landing_turn {
            *max_turns_stop_requested = true;
            *provider_error = Some(RuntimeError::ToolRoundLimit);
        } else if !turn.tool_calls.is_empty() {
            *provider_error = Some(RuntimeError::TextOnlyToolCall);
        }
        return Ok(ProviderResponseAction::Stop);
    }

    *final_text = turn.text;
    *final_reasoning = turn.reasoning;
    if call_kind == turn_loop::CallKind::ToolEnabled
        && let Some(paths) = runtime.hook_paths_for_run(context.project())
        && let Some(reason) = runtime
            .run_stop_hooks(
                &paths,
                context,
                attempt,
                serde_json::json!({
                    "last_assistant_message": &*final_text,
                    "stop_hook_active": stop_continuation.is_some(),
                }),
                cancellation.clone(),
            )
            .await?
    {
        if stop_continuation.is_none()
            && turn_loop.can_reserve_continuation_round()
            && !cancellation.is_cancelled()
        {
            // The model must still see the rejected draft the feedback refers to.
            let draft = (!final_text.trim().is_empty()).then(|| {
                Message::new(
                    MessageId::new(),
                    Role::Assistant,
                    vec![ContentBlock::Text {
                        text: std::mem::take(final_text),
                    }],
                )
            });
            let feedback = format!(
                "Stop hook requested one bounded continuation. Reason: {}",
                hooks::redact_sensitive_text(&reason)
            );
            let id = MessageId::new();
            let note = Message::new(
                id,
                Role::HookNote,
                vec![ContentBlock::Text {
                    text: feedback.clone(),
                }],
            );
            *transcript_sequence = transcript_sequence.saturating_add(1);
            runtime.persist_transcript(run, attempt, note).await?;
            // Providers lift system messages above the conversation. Keep this feedback after the draft.
            let revision =
                Message::new(id, Role::User, vec![ContentBlock::Text { text: feedback }]);
            let anchor = conversation
                .last()
                .ok_or(RuntimeError::InvalidSeatMessage)?
                .id();
            *stop_continuation = Some((anchor, draft.into_iter().chain([revision]).collect()));
            turn_loop.record_tool_round();
            return Ok(ProviderResponseAction::Continue);
        }
        let mut diagnostics = Vec::new();
        runtime
            .persist_hook_text(
                context,
                attempt,
                "Hook diagnostic from Stop hook: continuation was not admitted because the remaining turn budget is exhausted".into(),
                &mut diagnostics,
            )
            .await?;
    }
    Ok(ProviderResponseAction::Stop)
}
