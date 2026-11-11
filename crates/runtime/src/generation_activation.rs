use crate::{
    ActiveRun, ActiveRunGuard, DEFAULT_SEAT_SYSTEM_PROMPT, ProviderRegistration, Route,
    RunAdmitted, RunReservation, Runtime, RuntimeError, ToolDispatchMode,
    UserModelRewriteDispatchPin, generation_admission::PreparedGenerationAdmission,
    generation_payload::GenerateInnerInput, generation_setup::PreparedGenerationRoutes,
};
use hull_core::{
    AttemptId, ContentBlock, Message, MessageId, ProjectId, Role, RunContext, RunId, Scope, SeatId,
};
use hull_providers::ProviderEffort;
use hull_store::{CommitReceipt, GenerateAdmission};
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

pub(super) struct GenerationActivation {
    pub(super) _tool_activity: crate::tool_activity::ToolActivityRunGuard,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: Option<Scope>,
    pub(super) owner: SeatId,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) has_tools: bool,
    pub(super) candidate_routes: Vec<(Route, ProviderRegistration)>,
    pub(super) admission_receipt: CommitReceipt,
    pub(super) context: RunContext,
    pub(super) transcript_history: Vec<Message>,
    pub(super) prior_chat_history: Vec<Message>,
    pub(super) prior_transcript_sequence: u64,
    pub(super) default_system_message: Message,
    pub(super) default_system_is_persisted: bool,
    pub(super) cancellation: CancellationToken,
    pub(super) finalization: Arc<AsyncMutex<()>>,
    pub(super) active_run: ActiveRun,
    pub(super) _active_guard: ActiveRunGuard,
}

#[allow(clippy::too_many_lines)] // Keep durable admission, event publication, and active-run handoff ordered.
pub(super) async fn activate_prepared(
    runtime: &Runtime,
    prepared: PreparedGenerationAdmission,
) -> Result<Box<GenerationActivation>, RuntimeError> {
    let PreparedGenerationAdmission {
        input,
        routes: prepared_routes,
        admission,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
    } = prepared;
    let GenerateInnerInput {
        run,
        work,
        owner,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        decision_retry,
        tool_dispatch,
        rewrite_pin,
        ..
    } = input;
    let scope = work.map(|(scope, _)| scope);
    let task = work.map(|(_, task)| task);
    let PreparedGenerationRoutes {
        route,
        has_tools,
        candidate_routes,
        ..
    } = prepared_routes;
    let GenerateAdmission {
        receipt: admission_receipt,
        context,
    } = admission;

    let (default_system_message, default_system_is_persisted) = default_system_message(
        &transcript_history,
        if scope.is_some() {
            DEFAULT_SEAT_SYSTEM_PROMPT
        } else {
            crate::tools::host::HULL_LEAD_PROMPT
        },
    );
    let reservation = reserve_run(runtime, run)?;
    let attempt = if retry_interrupted {
        let (route_id, model) = (route.id.as_str().to_owned(), route.model.clone());
        match runtime
            .store_call(move |store| {
                store.next_attempt(run, &route_id, &model, decision_retry.as_ref())
            })
            .await
        {
            Ok(attempt) => attempt,
            Err(error) => {
                if let Some(scope) = scope {
                    if runtime
                        .cleanup_failed_attempt_admission(scope.project(), run, owner)
                        .await
                        .is_err()
                    {
                        tracing::warn!(%run, "could not clean up failed attempt admission");
                    }
                }
                return Err(error);
            }
        }
    } else {
        AttemptId::FIRST
    };
    runtime.inner.tool_activity.set_attempt(run, attempt);
    let tool_activity = runtime.inner.tool_activity.finish_guard(run);
    // Admission observers are optional and may have disconnected.
    drop(runtime.inner.admitted.send(RunAdmitted {
        project: scope.as_ref().map(Scope::project),
        task,
        run,
        attempt,
        owner,
    }));

    let active = register_active_run(
        runtime,
        run,
        owner,
        reservation,
        scope.as_ref().map(Scope::project),
    )?;

    Ok(Box::new(GenerationActivation {
        _tool_activity: tool_activity,
        run,
        attempt,
        scope,
        owner,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        tool_dispatch,
        rewrite_pin,
        has_tools,
        candidate_routes,
        admission_receipt,
        context,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        default_system_message,
        default_system_is_persisted,
        cancellation: active.cancellation,
        finalization: active.finalization,
        active_run: active.active_run,
        _active_guard: active.active_guard,
    }))
}

fn default_system_message(transcript_history: &[Message], prompt: &str) -> (Message, bool) {
    let message = transcript_history
        .iter()
        .find(|message| is_single_text_system_message(message, prompt))
        .cloned()
        .unwrap_or_else(|| {
            Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: prompt.to_owned(),
                }],
            )
        });
    let persisted = transcript_history
        .iter()
        .any(|candidate| candidate.id() == message.id());
    (message, persisted)
}

/// Returns whether a message is Runtime's built-in seat system prompt.
#[must_use]
pub fn is_default_seat_system_message(message: &Message) -> bool {
    is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT)
        || is_single_text_system_message(message, crate::tools::host::HULL_LEAD_PROMPT)
}

fn is_single_text_system_message(message: &Message, expected_text: &str) -> bool {
    message.role() == Role::System
        && matches!(message.content(), [ContentBlock::Text { text }] if text == expected_text)
}

pub(super) fn transcript_without_builtin_prompt(transcript_history: &[Message]) -> Vec<Message> {
    transcript_history
        .iter()
        .filter(|message| !is_default_seat_system_message(message))
        .filter(|message| !crate::prompt_context::is_instruction_warning(message))
        .cloned()
        .collect()
}

fn reserve_run(runtime: &Runtime, run: RunId) -> Result<RunReservation, RuntimeError> {
    {
        let mut reservations = runtime
            .inner
            .reservations
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if !reservations.insert(run) {
            return Err(RuntimeError::RunNotActive);
        }
    }
    runtime.inner.changed.notify_waiters();
    Ok(RunReservation {
        inner: runtime.inner.clone(),
        run,
    })
}

struct ActiveRunRegistration {
    cancellation: CancellationToken,
    finalization: Arc<AsyncMutex<()>>,
    active_run: ActiveRun,
    active_guard: ActiveRunGuard,
}

fn register_active_run(
    runtime: &Runtime,
    run: RunId,
    owner: SeatId,
    reservation: RunReservation,
    project: Option<ProjectId>,
) -> Result<ActiveRunRegistration, RuntimeError> {
    let cancellation = CancellationToken::new();
    let finalization = Arc::new(AsyncMutex::new(()));
    let provider_stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let provider_stopped_notify = Arc::new(tokio::sync::Notify::new());
    let generation_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let active_run = ActiveRun {
        cancellation: cancellation.clone(),
        owner,
        project,
        cancellation_committed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        cancellation_receipt: Arc::new(std::sync::Mutex::new(None)),
        terminal_persisted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        provider_stopped: provider_stopped.clone(),
        provider_stopped_notify: provider_stopped_notify.clone(),
        generation_finished: generation_finished.clone(),
        cancel_waiters: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        finalization: finalization.clone(),
    };
    {
        let mut active = runtime
            .inner
            .active
            .lock()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?;
        if active.insert(run, active_run.clone()).is_some() {
            return Err(RuntimeError::RunNotActive);
        }
    }
    runtime.inner.changed.notify_waiters();
    drop(reservation);
    let active_guard = ActiveRunGuard {
        inner: runtime.inner.clone(),
        run,
        provider_stopped,
        provider_stopped_notify,
        generation_finished,
        cancel_waiters: active_run.cancel_waiters.clone(),
        finalization: finalization.clone(),
    };
    Ok(ActiveRunRegistration {
        cancellation,
        finalization,
        active_run,
        active_guard,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        default_system_message, is_default_seat_system_message, transcript_without_builtin_prompt,
    };
    use crate::DEFAULT_SEAT_SYSTEM_PROMPT;
    use hull_core::{ContentBlock, Message, MessageId, Role};

    #[test]
    fn builtin_prompt_filter_preserves_mixed_system_and_user_messages() {
        let mixed_system = Message::new(
            MessageId::new(),
            Role::System,
            vec![
                ContentBlock::Text {
                    text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
                },
                ContentBlock::Text {
                    text: "Keep this separate system context".to_owned(),
                },
            ],
        );
        let mixed_user = Message::new(
            MessageId::new(),
            Role::User,
            vec![ContentBlock::Text {
                text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
            }],
        );

        let warning = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: "Hull instruction warning: project instructions (AGENTS.md) was truncated."
                    .into(),
            }],
        );
        let history = [mixed_system.clone(), mixed_user.clone(), warning];
        let (current, persisted) = default_system_message(&history, DEFAULT_SEAT_SYSTEM_PROMPT);
        let projected = transcript_without_builtin_prompt(&history);

        assert!(!persisted);
        assert_ne!(current.id(), mixed_system.id());
        assert_eq!(projected.len(), 2);
        assert_eq!(projected[0].id(), mixed_system.id());
        assert_eq!(projected[1].id(), mixed_user.id());
        assert!(!is_default_seat_system_message(&mixed_system));
        assert!(!is_default_seat_system_message(&mixed_user));
    }
}
