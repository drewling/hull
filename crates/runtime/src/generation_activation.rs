use crate::{
    ActiveRun, ActiveRunGuard, DEFAULT_SEAT_SYSTEM_PROMPT, GenerateOutcome, LeaseHeartbeat,
    ProviderRegistration, Route, RunAdmitted, RunReservation, Runtime, RuntimeError,
    ToolDispatchMode, UserModelRewriteDispatchPin,
    generation_admission::{self, AdmissionResult, PreparedGenerationAdmission},
    generation_payload::GenerateInnerInput,
    generation_setup::PreparedGenerationRoutes,
};
use hull_core::{
    AttemptId, AttemptRouteSnapshot, CommandId, ContentBlock, Message, MessageId, Role, RunContext,
    RunId, Scope, SeatId, SourceRevision, Timestamp,
};
use hull_providers::{ProviderEffort, RouteId};
use hull_store::{CommitReceipt, GenerateAdmission, OwnerLease};
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

pub(super) enum ActivationResult {
    Handled(GenerateOutcome),
    Started(GenerationActivation),
}

pub(super) struct GenerationActivation {
    pub(super) run: RunId,
    pub(super) attempt: AttemptId,
    pub(super) scope: Scope,
    pub(super) owner: SeatId,
    pub(super) route_source: SourceRevision,
    pub(super) messages: Vec<Message>,
    pub(super) max_output_tokens: Option<u32>,
    pub(super) effort: Option<ProviderEffort>,
    pub(super) retry_interrupted: bool,
    pub(super) route_plan: Option<Vec<(AttemptId, RouteId)>>,
    pub(super) tool_dispatch: ToolDispatchMode,
    pub(super) rewrite_pin: Option<UserModelRewriteDispatchPin>,
    pub(super) seat_message: Option<hull_store::SeatMessageAdmissionInput>,
    pub(super) route: Route,
    pub(super) provider: ProviderRegistration,
    pub(super) has_tools: bool,
    pub(super) candidate_routes: Vec<(AttemptId, Route, ProviderRegistration)>,
    pub(super) admission_receipt: CommitReceipt,
    pub(super) context: RunContext,
    pub(super) lease: OwnerLease,
    pub(super) transcript_history: Vec<Message>,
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
}

pub(super) async fn activate(
    runtime: &Runtime,
    input: GenerateInnerInput,
) -> Result<ActivationResult, RuntimeError> {
    let prepared = match generation_admission::prepare(runtime, input).await? {
        AdmissionResult::Replayed(outcome) => return Ok(ActivationResult::Handled(outcome)),
        AdmissionResult::Prepared(prepared) => *prepared,
    };
    let PreparedGenerationAdmission {
        input,
        payload_hash: external_payload_hash,
        routes: prepared_routes,
        route_plan,
        admission,
        lease,
        transcript_history,
        prior_transcript_sequence: mut prior_transcript_sequence,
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
        context,
        attempt: _,
        newly_admitted,
    } = admission;
    if !newly_admitted {
        return Ok(ActivationResult::Handled(GenerateOutcome::Submitted(
            admission_receipt,
        )));
    }

    let default_system_message = transcript_history
        .iter()
        .find(|message| {
            message.role() == Role::System
                && message.content().iter().any(|block| {
                    matches!(block, ContentBlock::Text { text } if text == DEFAULT_SEAT_SYSTEM_PROMPT)
                })
        })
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
    let default_system_is_persisted = transcript_history
        .iter()
        .any(|message| message.id() == default_system_message.id());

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
    let reservation = RunReservation {
        inner: runtime.inner.clone(),
        run,
    };
    let holder_for_lease = admission_holder;
    let provider_name = provider.name.clone();
    let route_snapshot = AttemptRouteSnapshot {
        provider: provider_name,
        route: route.id.as_str().to_owned(),
        model: route.model.clone(),
        source_revision: route_source.clone(),
        credential_ref: None,
    };
    let external_payload_hash_for_retry = external_payload_hash;
    let start_attempt = runtime
        .store_call(move |store| {
            store.validate_owner(lease.fence, Timestamp::from_utc(chrono::Utc::now()))?;
            if retry_interrupted {
                store.admit_interrupted_generate(
                    command_id,
                    &external_payload_hash_for_retry,
                    run,
                    attempt,
                    &route_snapshot,
                    lease.fence,
                )
            } else {
                store.start_attempt(CommandId::new(), run, attempt, route_snapshot, lease.fence)
            }
        })
        .await;
    let start_receipt = match start_attempt {
        Ok(receipt) => receipt,
        Err(error) => {
            let _ = runtime
                .cleanup_failed_attempt_admission(
                    scope.project(),
                    run,
                    attempt,
                    lease.fence,
                    holder_for_lease.clone(),
                )
                .await;
            return Err(error);
        }
    };
    let _ = runtime.inner.admitted.send(RunAdmitted {
        project: scope.project(),
        task,
        run,
        attempt,
        owner,
    });

    let cancellation = CancellationToken::new();
    let finalization = Arc::new(AsyncMutex::new(()));
    let active_run = ActiveRun {
        cancellation: cancellation.clone(),
        fence: lease.fence,
        attempt: Some(attempt),
        cancellation_committed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        terminal_persisted: Arc::new(std::sync::atomic::AtomicBool::new(false)),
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
    let _active_guard = ActiveRunGuard {
        inner: runtime.inner.clone(),
        run,
    };
    let heartbeat =
        runtime.start_lease_heartbeat(lease.fence, holder_for_lease.clone(), cancellation.clone());

    Ok(ActivationResult::Started(GenerationActivation {
        run,
        attempt,
        scope,
        owner,
        route_source,
        messages,
        max_output_tokens,
        effort,
        retry_interrupted,
        route_plan,
        tool_dispatch,
        rewrite_pin,
        seat_message,
        route,
        provider,
        has_tools,
        candidate_routes,
        admission_receipt,
        context,
        lease,
        transcript_history,
        prior_transcript_sequence,
        default_system_message,
        default_system_is_persisted,
        holder_for_lease,
        start_receipt,
        cancellation,
        finalization,
        active_run,
        _active_guard,
        heartbeat,
    }))
}
