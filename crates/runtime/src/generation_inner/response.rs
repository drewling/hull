use super::{ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, hooks};
use crate::provider_stream::ProviderTurn;
use hull_core::{AttemptId, RunContext};
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderResponseInput<'a> {
    pub(super) turn: ProviderTurn,
    pub(super) final_landing_turn: bool,
    pub(super) attempt: AttemptId,
    /// The last message the model saw, which stop-hook feedback follows.
    pub(super) last_anchor: Option<MessageId>,
    pub(super) context: &'a RunContext,
    pub(super) cancellation: &'a CancellationToken,
}

pub(super) struct ProviderResponseState<'a> {
    pub(super) final_text: &'a mut String,
    pub(super) final_reasoning: &'a mut String,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) stop_continuation: &'a mut Option<(MessageId, Vec<Message>)>,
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
        final_landing_turn,
        attempt,
        last_anchor,
        context,
        cancellation,
    } = input;
    let ProviderResponseState {
        final_text,
        final_reasoning,
        provider_error,
        stop_continuation,
    } = state;

    let run = context.run;
    if final_landing_turn {
        if !turn.tool_calls.is_empty() {
            let notice = format!(
                "Tools were unavailable in this final text-only turn. The response proposed {} tool call(s) and none were dispatched. Start a new turn if more work is needed.",
                turn.tool_calls.len()
            );
            let note = Message::from_text(Role::System, notice);
            runtime.persist_transcript(run, attempt, note).await?;
        }
        *final_text = turn.text;
        *final_reasoning = turn.reasoning;
        if !turn.tool_calls.is_empty() {
            *provider_error = Some(RuntimeError::TextOnlyToolCall);
        }
        return Ok(ProviderResponseAction::Stop);
    }

    *final_text = turn.text;
    *final_reasoning = turn.reasoning;
    if let Some(paths) = runtime.hook_paths_for_run(context.project())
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
        if stop_continuation.is_none() && !cancellation.is_cancelled() {
            // The model must still see the rejected draft the feedback refers to.
            let draft = (!final_text.trim().is_empty())
                .then(|| Message::from_text(Role::Assistant, std::mem::take(final_text)));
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
            runtime.persist_transcript(run, attempt, note).await?;
            // Providers lift system messages above the conversation. Keep this feedback after the draft.
            let revision =
                Message::new(id, Role::User, vec![ContentBlock::Text { text: feedback }]);
            let anchor = last_anchor.ok_or(RuntimeError::InvalidSeatMessage)?;
            *stop_continuation = Some((anchor, draft.into_iter().chain([revision]).collect()));
            return Ok(ProviderResponseAction::Continue);
        }
        let mut diagnostics = Vec::new();
        runtime
            .persist_hook_text(
                context,
                attempt,
                "Hook diagnostic from Stop hook: only one continuation is permitted".into(),
                &mut diagnostics,
            )
            .await?;
    }
    Ok(ProviderResponseAction::Stop)
}
