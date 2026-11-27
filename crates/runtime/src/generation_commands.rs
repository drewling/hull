use super::{Runtime, RuntimeError};
use crate::{ProvisionalOutput, RunAdmitted, generation_payload};
use hull_core::{Message, ProjectId, RunId, Scope, SeatId, TaskId};
use hull_providers::ProviderEffort;
use tokio::sync::{mpsc, oneshot};

struct FinalizationNotification {
    sender: tokio::sync::broadcast::Sender<crate::RuntimeChange>,
    change: crate::RunChange,
    finalized: bool,
}

impl Drop for FinalizationNotification {
    fn drop(&mut self) {
        if !self.finalized {
            self.change.state = None;
        }
        // A dropped or panicking caller still invalidates observers without claiming a barrier.
        drop(self.sender.send(crate::RuntimeChange::Run(self.change)));
    }
}

pub(super) struct SeatMessageGenerationReceipts {
    pub admission: Option<tokio::sync::oneshot::Sender<crate::RunAdmitted>>,
    pub submission: Option<tokio::sync::oneshot::Sender<Result<(), RuntimeError>>>,
    pub provisional_events: mpsc::Sender<crate::ProvisionalOutput>,
}

/// Runtime-owned admission, completion, and provisional output for a prepared work run.
pub struct PreparedWorkDelivery {
    /// Sent after durable admission; closure before this receipt is not an admission signal.
    pub admitted: oneshot::Receiver<RunAdmitted>,
    /// Authoritative run completion. Closing the provisional stream does not complete the run.
    pub completion: oneshot::Receiver<Result<(), RuntimeError>>,
    /// Bounded provisional output for this run only.
    pub handle: mpsc::Receiver<ProvisionalOutput>,
}

/// Why a run could not be confirmed as admitted.
pub enum RunAdmissionFailure {
    Rejected(RuntimeError),
    Unconfirmed,
    WorkerStopped,
}

/// Waits for durable admission, consuming completion only if no admission arrives.
///
/// # Errors
/// Returns the reason the run could not be confirmed as admitted.
pub async fn confirm_run_admission(
    admitted: oneshot::Receiver<RunAdmitted>,
    completion: &mut oneshot::Receiver<Result<(), RuntimeError>>,
) -> Result<RunAdmitted, RunAdmissionFailure> {
    match admitted.await {
        Ok(admitted) => Ok(admitted),
        Err(_) => Err(match completion.await {
            Ok(Err(error)) => RunAdmissionFailure::Rejected(error),
            Ok(Ok(())) => RunAdmissionFailure::Unconfirmed,
            Err(_) => RunAdmissionFailure::WorkerStopped,
        }),
    }
}

impl Runtime {
    /// Generates a fresh turn using the seat's saved route selection, applying any pending target
    /// atomically with Store admission.
    ///
    /// # Errors
    /// Returns an error if the selected route cannot be resolved, request preparation fails, or
    /// Store rejects the generation admission.
    #[expect(
        clippy::too_many_arguments,
        reason = "The public generation request carries the seat, messages, model selection, and limits."
    )]
    pub async fn generate_with_seat_model_selection(
        &self,
        run: RunId,
        task: TaskId,
        scope: Scope,
        owner: SeatId,
        messages: Vec<Message>,
        max_output_tokens: Option<u32>,
        effort: Option<ProviderEffort>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.generate_operation(generation_payload::GenerateInnerInput {
            run,
            work: Some((scope, task)),
            owner,
            route_id: None,
            messages,
            max_output_tokens,
            effort,
            wake_admission: None,
            route_registry: None,
            use_seat_model_selection: true,
            seat_model_admission: None,
            persist_user_turn: false,
            pending_message: None,
            host_mcp_project: None,
            admission_receipt: None,
            submission_receipt: None,
            provisional_events: None,
        })
        .await
    }

    /// Generates a persisted work turn with durable admission, completion, and bounded
    /// per-run provisional output. The caller must observe the completion receipt separately.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down before the run is registered.
    pub fn generate_prepared_work_with_stream(
        &self,
        run: RunId,
        work: (Scope, TaskId),
        owner: SeatId,
        messages: Vec<Message>,
    ) -> Result<PreparedWorkDelivery, RuntimeError> {
        let operation = self.begin_public_operation()?;
        let (admission_receipt, admitted) = oneshot::channel();
        let (completion_sender, completion) = oneshot::channel();
        let (provisional_events, provisional_receiver) = mpsc::channel(64);
        let input = generation_payload::GenerateInnerInput {
            run,
            work: Some(work),
            owner,
            route_id: None,
            messages,
            max_output_tokens: None,
            effort: None,
            wake_admission: None,
            route_registry: None,
            use_seat_model_selection: true,
            seat_model_admission: None,
            persist_user_turn: false,
            pending_message: None,
            host_mcp_project: None,
            admission_receipt: Some(admission_receipt),
            submission_receipt: None,
            provisional_events: Some(provisional_events),
        };
        let runtime = self.clone();
        drop(tokio::spawn(async move {
            let _operation = operation;
            let result = runtime.generate_operation(input).await;
            drop(completion_sender.send(result));
        }));
        Ok(PreparedWorkDelivery {
            admitted,
            completion,
            handle: provisional_receiver,
        })
    }

    /// Generates a work turn using an explicitly selected route.
    ///
    /// # Errors
    /// Returns an error if admission, provider execution, or finalization fails.
    pub async fn generate(
        &self,
        owner: SeatId,
        execution: crate::SeatMessageExecution,
        messages: Vec<Message>,
        effort: Option<ProviderEffort>,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let work = execution
            .work
            .ok_or(RuntimeError::InvalidWorkExecutionInput)?;
        self.generate_operation(generation_payload::GenerateInnerInput {
            run: execution.run,
            work: Some(work),
            owner,
            route_id: Some(execution.route),
            messages,
            max_output_tokens: execution.max_output_tokens,
            effort,
            wake_admission: None,
            route_registry: None,
            use_seat_model_selection: false,
            seat_model_admission: None,
            persist_user_turn: false,
            pending_message: None,
            host_mcp_project: None,
            admission_receipt: None,
            submission_receipt: None,
            provisional_events: None,
        })
        .await?;
        self.inner.routine_scheduler_changed.notify_one();
        Ok(())
    }

    pub(super) async fn generate_operation(
        &self,
        input: generation_payload::GenerateInnerInput,
    ) -> Result<(), RuntimeError> {
        // Registration happens before the caller can stop waiting, and the active guard owns the
        // detached turn until finalization. Shutdown observes it after checking public operations.
        let mut input = input;
        let submission_receipt = input.submission_receipt.take();
        let run = input.run;
        let done = tokio_util::sync::CancellationToken::new();
        let active = std::sync::Arc::new(crate::ActiveRun {
            cancellation: tokio_util::sync::CancellationToken::new(),
            owner: input.owner,
            project: input.project(),
            task: input.work.map(|(_, task)| task),
            done: done.clone(),
            hook_diagnostics: std::sync::Mutex::new(Vec::new()),
            provisional_events: input.provisional_events.clone(),
            response_wakeup: std::sync::Mutex::new(None),
            response_committed: std::sync::atomic::AtomicBool::new(false),
            live_response: std::sync::Arc::new(std::sync::Mutex::new(None)),
            output_sequence: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        });
        {
            let mut runs = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            let std::collections::hash_map::Entry::Vacant(slot) = runs.entry(run) else {
                if let Some(receipt) = submission_receipt {
                    drop(receipt.send(Err(RuntimeError::RunNotActive)));
                }
                return Err(RuntimeError::RunNotActive);
            };
            slot.insert(active.clone());
        }
        if let Some(receipt) = submission_receipt {
            drop(receipt.send(Ok(())));
        }
        self.inner.run_registered.notify_waiters();
        // The detached turn keeps shutdown waiting even if its caller stops waiting.
        let turn = self.inner.operations.token();
        let active_guard = crate::ActiveRunGuard {
            inner: self.inner.clone(),
            run,
        };
        let runtime = self.clone();
        tokio::spawn(async move {
            let _turn = turn;
            let _active_guard = active_guard;
            let _done = done.drop_guard();
            let _tool_activity = runtime.inner.tool_activity.finish_guard(run);
            let mut notification = FinalizationNotification {
                sender: runtime.inner.changes.clone(),
                change: crate::RunChange {
                    project: input.project(),
                    owner: input.owner,
                    run,
                    state: None,
                },
                finalized: false,
            };
            let result =
                Box::pin(runtime.generate_inner(input, &mut notification.change.state, &active))
                    .await;
            runtime.inner.shell_tasks.finish_run(run).await;
            notification.finalized = true;
            result
        })
        .await
        .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    pub(super) async fn generate_for_seat_message(
        &self,
        input: crate::DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
        host_mcp_project: Option<ProjectId>,
        receipts: SeatMessageGenerationReceipts,
    ) -> Result<(), RuntimeError> {
        let execution = input.execution;
        // Project pending deliveries are constructed internally without a caller-supplied route.
        // Their execution placeholder must not become a fallback when a real route shares its name.
        let route_id = if pending_message.is_some() && execution.work.is_some() {
            None
        } else {
            Some(execution.route)
        };
        self.generate_operation(generation_payload::GenerateInnerInput {
            run: execution.run,
            work: execution.work,
            owner: input.seat,
            route_id,
            messages: vec![input.message],
            max_output_tokens: execution.max_output_tokens,
            effort: None,
            wake_admission: None,
            route_registry: None,
            use_seat_model_selection: true,
            seat_model_admission: None,
            persist_user_turn: true,
            pending_message,
            host_mcp_project,
            admission_receipt: receipts.admission,
            submission_receipt: receipts.submission,
            provisional_events: Some(receipts.provisional_events),
        })
        .await
    }
}
