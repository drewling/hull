use super::{
    ContentBlock, Message, MessageId, Role, Runtime, RuntimeError, StoreError, Timestamp,
    ToolDispatchMode, hooks,
};
use crate::provider_stream::ProviderTurn;
use crate::turn_loop;
use hull_core::{AttemptId, OwnerFence, ProjectId, RunContext, RunId, SeatId};
use tokio_util::sync::CancellationToken;

pub(super) struct ProviderResponseInput<'a> {
    pub(super) turn: ProviderTurn,
    pub(super) call_kind: turn_loop::CallKind,
    pub(super) completed_work_landing_turn: bool,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) project: ProjectId,
    pub(super) scope_project: ProjectId,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) context: &'a RunContext,
    pub(super) owner: SeatId,
    pub(super) fence: OwnerFence,
    pub(super) operation_ref: ProjectId,
    pub(super) cancellation: &'a CancellationToken,
}

pub(super) struct ProviderResponseState<'a> {
    pub(super) transcript_sequence: &'a mut u64,
    pub(super) conversation: &'a mut Vec<Message>,
    pub(super) final_text: &'a mut String,
    pub(super) max_turns_stop_requested: &'a mut bool,
    pub(super) provider_error: &'a mut Option<RuntimeError>,
    pub(super) protected_context: &'a mut Vec<Message>,
    pub(super) stop_continuation_used: &'a mut bool,
    pub(super) stopped_for_takeover: &'a mut bool,
    pub(super) turn_loop: &'a mut turn_loop::TurnLoop,
}

pub(super) enum ProviderResponseAction {
    Continue,
    Stop,
}

#[allow(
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
        completed_work_landing_turn,
        tool_dispatch,
        project,
        scope_project,
        run,
        attempt,
        context,
        owner,
        fence,
        operation_ref,
        cancellation,
    } = input;
    let ProviderResponseState {
        transcript_sequence,
        conversation,
        final_text,
        max_turns_stop_requested,
        provider_error,
        protected_context,
        stop_continuation_used,
        stopped_for_takeover,
        turn_loop,
    } = state;

    if call_kind == turn_loop::CallKind::Landing {
        if !turn.tool_calls.is_empty() {
            let notice = if completed_work_landing_turn {
                format!(
                    "Work was completed before this final landing turn. The response proposed {} tool call(s), but tools were unavailable and none were dispatched. Start a new turn if more work is needed.",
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
            runtime
                .persist_transcript(
                    project,
                    run,
                    attempt,
                    *transcript_sequence,
                    note,
                    fence,
                    operation_ref,
                )
                .await?;
        }
        *final_text = turn.text;
        if !completed_work_landing_turn {
            *max_turns_stop_requested = true;
        }
        if !turn.tool_calls.is_empty() {
            *provider_error = Some(if completed_work_landing_turn {
                RuntimeError::TextOnlyToolCall
            } else {
                RuntimeError::ToolRoundLimit
            });
        } else if !completed_work_landing_turn {
            *provider_error = Some(RuntimeError::ToolRoundLimit);
        }
        return Ok(ProviderResponseAction::Stop);
    }

    *final_text = turn.text;
    if call_kind == turn_loop::CallKind::ToolEnabled
        && tool_dispatch != ToolDispatchMode::Disabled
        && let Some(paths) = runtime.hook_paths_for_project(scope_project)
        && let Some(reason) = runtime
            .run_stop_hooks(
                &paths,
                context,
                attempt,
                serde_json::json!({
                    "last_assistant_message": &*final_text,
                    "stop_hook_active": *stop_continuation_used,
                }),
                transcript_sequence,
                cancellation.clone(),
                operation_ref,
            )
            .await?
    {
        let control_project = project;
        let control_seat = owner;
        let generation = fence.generation;
        let now = Timestamp::from_utc(chrono::Utc::now());
        let human_has_control = runtime
            .store_call(move |store| {
                store
                    .human_control_lease(control_project, control_seat, now)
                    .map(|lease| lease.is_some_and(|lease| lease.generation == generation))
            })
            .await?;
        if human_has_control {
            *stopped_for_takeover = true;
            return Ok(ProviderResponseAction::Stop);
        }
        if !*stop_continuation_used
            && turn_loop.can_reserve_continuation_round()
            && !cancellation.is_cancelled()
        {
            let continuation = Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: format!(
                        "Stop hook requested one bounded continuation. Reason: {}",
                        hooks::redact_sensitive_text(&reason)
                    ),
                }],
            );
            *transcript_sequence = transcript_sequence.saturating_add(1);
            match runtime
                .persist_transcript(
                    project,
                    run,
                    attempt,
                    *transcript_sequence,
                    continuation.clone(),
                    fence,
                    operation_ref,
                )
                .await
            {
                Ok(_) => {}
                Err(RuntimeError::Store(StoreError::HumanControlActive)) => {
                    *stopped_for_takeover = true;
                    return Ok(ProviderResponseAction::Stop);
                }
                Err(error) => return Err(error),
            }
            conversation.push(continuation.clone());
            protected_context.push(continuation);
            turn_loop.record_tool_round();
            *stop_continuation_used = true;
            return Ok(ProviderResponseAction::Continue);
        }
        let mut diagnostics = Vec::new();
        runtime
            .persist_hook_diagnostic(
                context,
                attempt,
                transcript_sequence,
                "Stop hook",
                "continuation was not admitted because the remaining turn budget is exhausted",
                &mut diagnostics,
                operation_ref,
            )
            .await?;
    }
    Ok(ProviderResponseAction::Stop)
}
