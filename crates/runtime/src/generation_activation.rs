use crate::{
    ActiveRun, ActiveRunGuard, DEFAULT_SEAT_SYSTEM_PROMPT, GenerateOutcome,
    LEGACY_SEAT_SYSTEM_PROMPT, LeaseHeartbeat, ProviderRegistration, Route, RunAdmitted,
    RunReservation, Runtime, RuntimeError, ToolDispatchMode, UserModelRewriteDispatchPin,
    generation_admission::{self, AdmissionResult, PreparedGenerationAdmission},
    generation_payload::GenerateInnerInput,
    generation_setup::PreparedGenerationRoutes,
};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentBlock, Message, MessageId, OwnerFence, Role,
    RunContext, RunId, Scope, SeatId, SourceRevision, Timestamp,
};
use hull_providers::ProviderEffort;
use hull_store::{CommitReceipt, GenerateAdmission, GeneratePayloadHashV1, OwnerLease};
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

pub(super) enum ActivationResult {
    Handled(GenerateOutcome),
    Started(Box<GenerationActivation>),
}

pub(super) struct GenerationActivation {
    pub(super) _tool_activity: crate::tool_activity::ToolActivityRunGuard,
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: Scope,
    pub(super) owner: SeatId,
    pub(super) route_source: SourceRevision,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) seat_message: Option<hull_store::SeatMessageAdmissionInput>,
    pub(super) has_tools: bool,
    pub(super) candidate_routes: Vec<(AttemptId, Route, ProviderRegistration)>,
    pub(super) admission_receipt: CommitReceipt,
    pub(super) context: RunContext,
    pub(super) lease: OwnerLease,
    pub(super) transcript_history: Vec<Message>,
    pub(super) prior_chat_history: Vec<Message>,
    pub(super) prior_transcript_sequence: u64,
    pub(super) default_system_message: Message,
    pub(super) default_system_is_persisted: bool,
    pub(super) holder_for_lease: String,
    pub(super) start_receipt: CommitReceipt,
    pub(super) cancellation: CancellationToken,
    pub(super) finalization: Arc<AsyncMutex<()>>,
    pub(super) active_run: ActiveRun,
    pub(super) _active_guard: ActiveRunGuard,
    pub(super) heartbeat: LeaseHeartbeat,
    pub(super) operation: crate::project_operation::ProjectOperationOwner,
}

pub(super) async fn activate(
    runtime: &Runtime,
    input: GenerateInnerInput,
) -> Result<ActivationResult, RuntimeError> {
    let prepared = match generation_admission::prepare(runtime, input).await? {
        AdmissionResult::Replayed(outcome) => return Ok(ActivationResult::Handled(outcome)),
        AdmissionResult::Prepared(prepared) => *prepared,
    };
    activate_prepared(runtime, prepared).await
}

#[allow(clippy::too_many_lines)] // Keep durable admission, event publication, and active-run handoff ordered.
async fn activate_prepared(
    runtime: &Runtime,
    prepared: PreparedGenerationAdmission,
) -> Result<ActivationResult, RuntimeError> {
    let PreparedGenerationAdmission {
        input,
        payload_hash: external_payload_hash,
        routes: prepared_routes,
        admission,
        lease,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        operation,
    } = prepared;
    let GenerateInnerInput {
        command_id,
        run,
        attempt,
        task,
        scope,
        owner,
        route_source,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        safe_blocked_resume,
        decision_retry,
        tool_dispatch,
        rewrite_pin,
        seat_message,
        ..
    } = input;
    let PreparedGenerationRoutes {
        route,
        provider,
        has_tools,
        candidate_routes,
        admission_holder,
        ..
    } = prepared_routes;
    let GenerateAdmission {
        receipt: admission_receipt,
        mut context,
        attempt: _,
        newly_admitted,
    } = admission;
    if !newly_admitted {
        operation.complete_without_generation(runtime).await?;
        return Ok(ActivationResult::Handled(GenerateOutcome::Submitted(
            admission_receipt,
        )));
    }

    // An interrupted retry may acquire a newer owner generation than the one persisted in the
    // original RunContext. Use the admitted lease fence for all live effect and transcript writes.
    context.owner = lease.fence;

    let (default_system_message, default_system_is_persisted) =
        default_system_message(&transcript_history);
    let reservation = reserve_run(runtime, run)?;
    let holder_for_lease = admission_holder;
    let provider_name = provider.name.clone();
    let route_snapshot = AttemptRouteSnapshot {
        provider: provider_name,
        route: route.id.as_str().to_owned(),
        model: route.model.clone(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let start_receipt = start_attempt(
        runtime,
        AttemptStartInput {
            command_id,
            external_payload_hash,
            run,
            attempt,
            route_snapshot,
            retry_interrupted,
            pre_admitted_receipt: safe_blocked_resume.then(|| admission_receipt.clone()),
            decision_retry,
            fence: lease.fence,
            project: scope.project(),
            holder_for_lease: holder_for_lease.clone(),
            operation: operation.clone(),
        },
    )
    .await?;
    runtime.inner.tool_activity.set_attempt(run, attempt);
    let tool_activity = runtime.inner.tool_activity.finish_guard(run);
    let _ = runtime.inner.admitted.send(RunAdmitted {
        project: scope.project(),
        task,
        run,
        attempt,
        owner,
    });

    let active = register_active_run(
        runtime,
        run,
        attempt,
        &lease,
        &holder_for_lease,
        reservation,
        &operation,
    )?;

    Ok(ActivationResult::Started(Box::new(GenerationActivation {
        _tool_activity: tool_activity,
        run,
        attempt,
        scope,
        owner,
        route_source,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        tool_dispatch,
        rewrite_pin,
        seat_message,
        has_tools,
        candidate_routes,
        admission_receipt,
        context,
        lease,
        transcript_history,
        prior_chat_history,
        prior_transcript_sequence,
        default_system_message,
        default_system_is_persisted,
        holder_for_lease,
        start_receipt,
        cancellation: active.cancellation,
        finalization: active.finalization,
        active_run: active.active_run,
        _active_guard: active.active_guard,
        heartbeat: active.heartbeat,
        operation,
    })))
}

fn default_system_message(transcript_history: &[Message]) -> (Message, bool) {
    let message = transcript_history
        .iter()
        .find(|message| is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT))
        .cloned()
        .unwrap_or_else(|| {
            Message::new(
                MessageId::new(),
                Role::System,
                vec![ContentBlock::Text {
                    text: DEFAULT_SEAT_SYSTEM_PROMPT.to_owned(),
                }],
            )
        });
    let persisted = transcript_history
        .iter()
        .any(|candidate| candidate.id() == message.id());
    (message, persisted)
}

pub(super) fn is_default_seat_system_message(message: &Message) -> bool {
    is_single_text_system_message(message, DEFAULT_SEAT_SYSTEM_PROMPT)
        || is_single_text_system_message(message, LEGACY_SEAT_SYSTEM_PROMPT)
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

struct AttemptStartInput {
    command_id: CommandId,
    external_payload_hash: GeneratePayloadHashV1,
    run: RunId,
    attempt: AttemptId,
    route_snapshot: AttemptRouteSnapshot,
    retry_interrupted: bool,
    pre_admitted_receipt: Option<CommitReceipt>,
    decision_retry: Option<hull_store::InterruptedRunDecisionLink>,
    fence: OwnerFence,
    project: hull_core::ProjectId,
    holder_for_lease: String,
    operation: crate::project_operation::ProjectOperationOwner,
}

async fn start_attempt(
    runtime: &Runtime,
    input: AttemptStartInput,
) -> Result<CommitReceipt, RuntimeError> {
    let AttemptStartInput {
        command_id,
        external_payload_hash,
        run,
        attempt,
        route_snapshot,
        retry_interrupted,
        pre_admitted_receipt,
        decision_retry,
        fence,
        project,
        holder_for_lease,
        operation,
    } = input;
    let cleanup_operation = operation.clone();
    let operation_ref = operation.reference();
    let start_attempt = runtime
        .store_call(move |store| {
            store.validate_owner(fence, Timestamp::from_utc(chrono::Utc::now()))?;
            if let Some(receipt) = pre_admitted_receipt {
                Ok(receipt)
            } else if let Some(pin) = decision_retry.as_ref() {
                store.admit_interrupted_generate_for_decision_with_dispatch_tracking(
                    command_id,
                    &external_payload_hash,
                    pin,
                    attempt,
                    &route_snapshot,
                    fence,
                    &operation_ref,
                )
            } else if retry_interrupted {
                store.admit_interrupted_generate_with_dispatch_tracking(
                    command_id,
                    &external_payload_hash,
                    run,
                    attempt,
                    &route_snapshot,
                    fence,
                    &operation_ref,
                )
            } else {
                store.start_attempt_with_dispatch_tracking(
                    CommandId::new(),
                    run,
                    attempt,
                    route_snapshot,
                    fence,
                    &operation_ref,
                )
            }
        })
        .await;
    match start_attempt {
        Ok(receipt) => match operation.bind_generation(run, attempt) {
            Ok(()) => Ok(receipt),
            Err(error) => {
                let _ = runtime
                    .cleanup_failed_attempt_admission(
                        project,
                        run,
                        attempt,
                        fence,
                        holder_for_lease,
                        cleanup_operation,
                    )
                    .await;
                Err(error)
            }
        },
        Err(error) => {
            let _ = runtime
                .cleanup_failed_attempt_admission(
                    project,
                    run,
                    attempt,
                    fence,
                    holder_for_lease,
                    cleanup_operation,
                )
                .await;
            Err(error)
        }
    }
}

struct ActiveRunRegistration {
    cancellation: CancellationToken,
    finalization: Arc<AsyncMutex<()>>,
    active_run: ActiveRun,
    active_guard: ActiveRunGuard,
    heartbeat: LeaseHeartbeat,
}

fn register_active_run(
    runtime: &Runtime,
    run: RunId,
    attempt: AttemptId,
    lease: &OwnerLease,
    holder_for_lease: &str,
    reservation: RunReservation,
    operation: &crate::project_operation::ProjectOperationOwner,
) -> Result<ActiveRunRegistration, RuntimeError> {
    let cancellation = CancellationToken::new();
    let finalization = Arc::new(AsyncMutex::new(()));
    let provider_stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let provider_stopped_notify = Arc::new(tokio::sync::Notify::new());
    let generation_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let active_run = ActiveRun {
        cancellation: cancellation.clone(),
        fence: lease.fence,
        attempt: Some(attempt),
        cancellation_committed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        cancellation_receipt: Arc::new(std::sync::Mutex::new(None)),
        terminal_persisted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        provider_stopped: provider_stopped.clone(),
        provider_stopped_notify: provider_stopped_notify.clone(),
        generation_finished: generation_finished.clone(),
        cancel_waiters: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        finalization: finalization.clone(),
        operation: operation.clone(),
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
    let heartbeat = runtime.start_lease_heartbeat(
        lease.fence,
        holder_for_lease.to_owned(),
        cancellation.clone(),
        operation.reference(),
    );
    Ok(ActiveRunRegistration {
        cancellation,
        finalization,
        active_run,
        active_guard,
        heartbeat,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        default_system_message, is_default_seat_system_message, transcript_without_builtin_prompt,
    };
    use crate::{DEFAULT_SEAT_SYSTEM_PROMPT, LEGACY_SEAT_SYSTEM_PROMPT};
    use hull_core::{ContentBlock, Message, MessageId, Role};

    #[test]
    fn legacy_ask_first_prompt_is_replaced() {
        let legacy = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: LEGACY_SEAT_SYSTEM_PROMPT.to_owned(),
            }],
        );

        let (current, persisted) = default_system_message(std::slice::from_ref(&legacy));

        assert!(!persisted);
        assert!(is_default_seat_system_message(&legacy));
        assert!(is_default_seat_system_message(&current));
        assert!(current.content().iter().any(|block| matches!(
            block,
            ContentBlock::Text { text } if text == DEFAULT_SEAT_SYSTEM_PROMPT
        )));
    }

    #[test]
    fn builtin_prompt_filter_preserves_mixed_system_and_user_messages() {
        let legacy = Message::new(
            MessageId::new(),
            Role::System,
            vec![ContentBlock::Text {
                text: LEGACY_SEAT_SYSTEM_PROMPT.to_owned(),
            }],
        );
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
                text: LEGACY_SEAT_SYSTEM_PROMPT.to_owned(),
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
        let history = [
            legacy.clone(),
            mixed_system.clone(),
            mixed_user.clone(),
            warning,
        ];
        let (current, persisted) = default_system_message(&history);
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
