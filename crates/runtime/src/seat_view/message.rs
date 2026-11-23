use crate::{ProvisionalOutput, RunAdmitted, Runtime, RuntimeError};
use hull_core::{CommandId, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::{CancellationToken, DropGuard};

/// Execution settings used by a user-initiated seat message.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatMessageExecution {
    pub run: RunId,
    /// None for the Hull lead, which runs with no project and no task.
    pub work: Option<(Scope, TaskId)>,
    pub route: RouteId,
    pub max_output_tokens: Option<u32>,
}

/// User request to submit a message to a seat. Actor and source command are assigned by Runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliverSeatMessageInput {
    pub command_id: CommandId,
    pub seat: SeatId,
    pub message: Message,
    pub execution: SeatMessageExecution,
}

impl DeliverSeatMessageInput {
    pub(crate) fn project(&self) -> Option<ProjectId> {
        self.execution.work.map(|(scope, _)| scope.project())
    }
}

struct SeatMessageRun {
    input: DeliverSeatMessageInput,
    use_seat_model_selection: bool,
    pending_message: Option<hull_store::PendingMessage>,
    started: oneshot::Sender<Result<RunAdmitted, RuntimeError>>,
    completion: oneshot::Sender<Result<(), RuntimeError>>,
    submission: Option<oneshot::Sender<Result<(), RuntimeError>>>,
    cancellation_finished: Option<DropGuard>,
    provisional_events: mpsc::Sender<ProvisionalOutput>,
}

struct SeatMessageCancellation {
    cancellation: CancellationToken,
    admitted: broadcast::Receiver<RunAdmitted>,
    finished: CancellationToken,
}

/// Provisional deltas for one prepared work run.
pub struct RunDeltas {
    /// Bounded provisional output for this run only.
    pub deltas: mpsc::Receiver<ProvisionalOutput>,
}

/// Admission, completion, and provisional deltas for one user-initiated seat message.
pub struct RunHandle {
    /// Authoritative receipt sent after durable admission.
    pub admitted: oneshot::Receiver<Result<RunAdmitted, RuntimeError>>,
    /// Authoritative run completion. Closing the provisional stream does not complete the run.
    pub completion: oneshot::Receiver<Result<(), RuntimeError>>,
    /// Bounded provisional output for this run only.
    pub deltas: mpsc::Receiver<ProvisionalOutput>,
}

impl RunHandle {
    /// Waits until this request is admitted and its run finishes.
    ///
    /// # Errors
    /// Returns an error if admission, generation, or completion observation fails.
    pub async fn wait_for_completion(self) -> Result<(), RuntimeError> {
        self.admitted
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        self.completion
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Submitted {
        run: RunId,
        handle: RunHandle,
    },
    Queued {
        run: RunId,
        task: Option<TaskId>,
        handle: RunHandle,
    },
}

impl SeatMessageDelivery {
    /// Waits until this request is admitted and its run finishes.
    ///
    /// # Errors
    /// Returns an error if admission, generation, or completion observation fails.
    pub async fn wait_for_completion(self) -> Result<(), RuntimeError> {
        let handle = match self {
            Self::Submitted { handle, .. } | Self::Queued { handle, .. } => handle,
        };
        handle.wait_for_completion().await
    }
}

impl Runtime {
    /// Sends a seat message whose cancellation is owned by the Runtime after registration.
    ///
    /// The handle's admission and completion receipts remain authoritative; cancellation never
    /// replays the request. The caller token only requests cancellation of this run.
    ///
    /// # Errors
    /// Returns an error if input is invalid, Runtime is shutting down, or cancellation happens
    /// before the request is registered.
    pub async fn send_to_seat_with_cancellation(
        &self,
        input: DeliverSeatMessageInput,
        cancellation: CancellationToken,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        if cancellation.is_cancelled() {
            return Err(hull_providers::ProviderError::Cancelled.into());
        }
        let watch = SeatMessageCancellation {
            cancellation,
            admitted: self.subscribe_run_admitted(),
            finished: CancellationToken::new(),
        };
        self.send_to_seat_with_pending_and_cancellation(input, None, Some(watch))
            .await
    }

    pub(crate) async fn send_to_seat_with_pending(
        &self,
        input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.send_to_seat_with_pending_and_cancellation(input, pending_message, None)
            .await
    }

    async fn send_to_seat_with_pending_and_cancellation(
        &self,
        mut input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
        cancellation: Option<SeatMessageCancellation>,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let project = input.project();
        if project.is_none() != (input.seat == self.hull_seat_id())
            || input.message.role() != Role::User
            || input.message.content().is_empty()
            || input.message.content().iter().any(|block| {
                !matches!(block, hull_core::ContentBlock::Text { text } if !text.trim().is_empty())
            })
        {
            return Err(RuntimeError::InvalidSeatMessage);
        }
        if project.is_none() {
            self.expand_host_command(&mut input).await?;
        }
        if cancellation
            .as_ref()
            .is_some_and(|watch| watch.cancellation.is_cancelled())
        {
            return Err(hull_providers::ProviderError::Cancelled.into());
        }
        self.deliver_seat_message_inner(input, pending_message, cancellation)
            .await
    }

    async fn expand_host_command(
        &self,
        input: &mut DeliverSeatMessageInput,
    ) -> Result<(), RuntimeError> {
        let [hull_core::ContentBlock::Text { text }] = input.message.content() else {
            return Ok(());
        };
        if !text.trim_start().starts_with('/') {
            return Ok(());
        }
        let original = text.clone();
        let user_root = self
            .inner
            .tools
            .get(&(None, "skill".to_owned()))
            .and_then(|tool| match &tool.backend {
                crate::ToolBackend::Skill { user_root, .. } => user_root.clone(),
                _ => None,
            });
        let registry = self.host_command_registry(user_root.as_deref()).await?;
        let instruction =
            tokio::task::spawn_blocking(move || match registry.expand_message(&original) {
                Ok(expanded) => Ok(expanded.map(|command| command.instruction_layer)),
                Err(
                    crate::commands::CommandError::NotFound
                    | crate::commands::CommandError::BuiltIn,
                ) => Ok(None),
                Err(_)
                    if registry.matching_entry(&original).is_some_and(|entry| {
                        entry.kind == crate::commands::CommandKind::BuiltIn
                    }) =>
                {
                    Ok(None)
                }
                Err(error) => Err(error),
            })
            .await
            .map_err(RuntimeError::CommandDiscoveryWorkerFailedCause)?
            .map_err(RuntimeError::CommandExpansion)?;
        if let Some(instruction) = instruction {
            let mut content = vec![hull_core::ContentBlock::Text { text: instruction }];
            content.extend_from_slice(input.message.content());
            input.message = Message::new(input.message.id(), Role::User, content);
        }
        Ok(())
    }

    /// Stops a queued or active seat message. Returns false while admission is still in flight
    /// or the message has already finished. Subscribe to admission before calling to retry the
    /// in-flight case without dropping its generation future.
    ///
    /// # Errors
    /// Returns an error if cancellation cannot be persisted or queue bookkeeping fails.
    pub async fn cancel_seat_message(&self, run: RunId) -> Result<bool, RuntimeError> {
        let queued = {
            let active = self
                .inner
                .active
                .lock()
                .map_err(|_| RuntimeError::StoreWorkerFailed)?;
            if active.contains_key(&run) {
                None
            } else {
                let mut queues = self
                    .inner
                    .queued_seat_messages
                    .lock()
                    .map_err(|_| RuntimeError::StoreWorkerFailed)?;
                let queued = queues.values_mut().find_map(|queue| {
                    let position = queue
                        .messages
                        .iter()
                        .position(|message| message.input.execution.run == run)?;
                    queue.messages.remove(position)
                });
                let Some(queued) = queued else {
                    return Ok(false);
                };
                Some(queued)
            }
        };
        if let Some(queued) = queued {
            drop(queued.started.send(Err(RuntimeError::RunNotActive)));
            drop(queued.completion.send(Err(RuntimeError::RunNotActive)));
            return Ok(true);
        }
        match self.cancel(run).await {
            Ok(_) => Ok(true),
            Err(RuntimeError::RunNotActive) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn deliver_seat_message_inner(
        &self,
        mut input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
        cancellation: Option<SeatMessageCancellation>,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let operation = self.begin_public_operation()?;
        input.execution.max_output_tokens = None;
        let run = input.execution.run;
        let mut input = Some(input);
        let mut pending_message = pending_message;
        let mut cancellation = cancellation;
        if let Some(queued) = self.queue_seat_message_if_busy(
            &mut input,
            &mut pending_message,
            &mut cancellation,
            &operation,
        )? {
            return Ok(queued);
        }
        let cancellation_finished = cancellation
            .as_ref()
            .map(|watch| watch.finished.clone().drop_guard());
        let delivery = self
            .submit_seat_message(
                input.ok_or(RuntimeError::StoreWorkerFailed)?,
                pending_message,
                cancellation_finished,
                operation,
            )
            .await?;
        if let Some(watch) = cancellation {
            self.start_seat_message_cancellation_watch(run, watch);
        }
        Ok(delivery)
    }

    fn queue_seat_message_if_busy(
        &self,
        input: &mut Option<DeliverSeatMessageInput>,
        pending_message: &mut Option<hull_store::PendingMessage>,
        cancellation: &mut Option<SeatMessageCancellation>,
        operation: &tokio_util::task::task_tracker::TaskTrackerToken,
    ) -> Result<Option<SeatMessageDelivery>, RuntimeError> {
        let input_ref = input.as_ref().ok_or(RuntimeError::StoreWorkerFailed)?;
        let run = input_ref.execution.run;
        let task = input_ref.execution.work.map(|(_, task)| task);
        let key = (input_ref.project(), input_ref.seat);
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?;
        let mut queues = self
            .inner
            .queued_seat_messages
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?;
        let seat_is_active = active
            .values()
            .any(|active| active.project == key.0 && active.owner == key.1);
        if !seat_is_active && !queues.contains_key(&key) {
            return Ok(None);
        }
        let (started, started_receiver) = oneshot::channel();
        let (completion, completion_receiver) = oneshot::channel();
        let (provisional_events, provisional_receiver) = mpsc::channel(64);
        let queue = queues
            .entry(key)
            .or_insert_with(|| crate::QueuedSeatMessages {
                messages: VecDeque::new(),
                worker_running: false,
                changed: Arc::new(tokio::sync::Notify::new()),
            });
        let cancellation_finished = cancellation
            .as_ref()
            .map(|watch| watch.finished.clone().drop_guard());
        queue.messages.push_back(crate::QueuedSeatMessage {
            input: input.take().ok_or(RuntimeError::StoreWorkerFailed)?,
            use_seat_model_selection: true,
            pending_message: pending_message.take(),
            started,
            completion,
            cancellation_finished,
            provisional_events,
        });
        let start_worker = !std::mem::replace(&mut queue.worker_running, true);
        drop(queues);
        drop(active);
        if let Some(watch) = cancellation.take() {
            self.start_seat_message_cancellation_watch(run, watch);
        }
        if start_worker {
            let runtime = self.clone();
            let operation = operation.clone();
            tokio::spawn(async move {
                // Keep shutdown from closing Store between queued turns, including
                // the gap before a queued generation installs its reservation.
                let _operation = operation;
                runtime.drain_queued_seat_messages(key).await;
            });
        }
        Ok(Some(SeatMessageDelivery::Queued {
            run,
            task,
            handle: RunHandle {
                admitted: started_receiver,
                completion: completion_receiver,
                deltas: provisional_receiver,
            },
        }))
    }

    async fn submit_seat_message(
        &self,
        input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
        cancellation_finished: Option<DropGuard>,
        operation: tokio_util::task::task_tracker::TaskTrackerToken,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let run = input.execution.run;
        let (started, started_receiver) = oneshot::channel();
        let (completion, completion_receiver) = oneshot::channel();
        let (provisional_events, provisional_receiver) = mpsc::channel(64);
        let (submission, mut submission_receiver) = oneshot::channel();
        let runtime = self.clone();
        let mut generation = Box::pin(async move {
            let _operation = operation;
            runtime
                .run_seat_message(SeatMessageRun {
                    input,
                    use_seat_model_selection: true,
                    pending_message,
                    started,
                    completion,
                    submission: Some(submission),
                    cancellation_finished,
                    provisional_events,
                })
                .await;
        });
        let continue_in_background = tokio::select! {
            result = &mut submission_receiver => {
                result.map_err(|_| RuntimeError::StoreWorkerFailed)??;
                true
            }
            () = &mut generation => {
                submission_receiver
                    .await
                    .map_err(|_| RuntimeError::StoreWorkerFailed)??;
                false
            }
        };
        if continue_in_background {
            tokio::spawn(generation);
        }
        Ok(SeatMessageDelivery::Submitted {
            run,
            handle: RunHandle {
                admitted: started_receiver,
                completion: completion_receiver,
                deltas: provisional_receiver,
            },
        })
    }

    pub(super) async fn drain_queued_seat_messages(&self, key: crate::SeatKey) {
        loop {
            let changed = match self.inner.queued_seat_messages.lock() {
                Ok(queues) => queues.get(&key).map(|queue| queue.changed.clone()),
                Err(_) => return,
            };
            let Some(changed) = changed else {
                return;
            };
            let notified = changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let seat_is_active = match self.inner.active.lock() {
                Ok(active) => active
                    .values()
                    .any(|active| active.project == key.0 && active.owner == key.1),
                Err(_) => return,
            };
            if seat_is_active {
                notified.await;
                continue;
            }

            let queued = match self.inner.queued_seat_messages.lock() {
                Ok(mut queues) => {
                    let Some(queue) = queues.get_mut(&key) else {
                        return;
                    };
                    if let Some(queued) = queue.messages.pop_front() {
                        Some(queued)
                    } else {
                        queues.remove(&key);
                        None
                    }
                }
                Err(_) => return,
            };
            let Some(queued) = queued else {
                return;
            };
            self.run_queued_seat_message(queued).await;
        }
    }

    pub(super) async fn run_queued_seat_message(&self, queued: crate::QueuedSeatMessage) {
        let crate::QueuedSeatMessage {
            input,
            use_seat_model_selection,
            pending_message,
            started,
            completion,
            cancellation_finished,
            provisional_events,
        } = queued;
        self.run_seat_message(SeatMessageRun {
            input,
            use_seat_model_selection,
            pending_message,
            started,
            completion,
            submission: None,
            cancellation_finished,
            provisional_events,
        })
        .await;
    }

    async fn run_seat_message(&self, request: SeatMessageRun) {
        let SeatMessageRun {
            input,
            use_seat_model_selection,
            pending_message,
            started,
            completion,
            submission,
            cancellation_finished,
            provisional_events,
        } = request;
        let _cancellation_finished = cancellation_finished;
        let (admission_sender, mut admission) = oneshot::channel();
        let generation = self.generate_for_seat_message(
            input,
            use_seat_model_selection,
            pending_message,
            crate::generation_commands::SeatMessageGenerationReceipts {
                admission: Some(admission_sender),
                submission,
                provisional_events,
            },
        );
        tokio::pin!(generation);
        let mut started_sender = Some(started);
        let mut start_notified = false;
        let (result, admitted) = tokio::select! {
            result = &mut generation => (result, admission.try_recv().ok()),
            event = &mut admission => {
                if let Ok(event) = event {
                    if let Some(sender) = started_sender.take() {
                        drop(sender.send(Ok(event)));
                    }
                    start_notified = true;
                }
                (generation.await, None)
            }
        };
        if !start_notified
            && let Some(event) = admitted
            && let Some(sender) = started_sender.take()
        {
            drop(sender.send(Ok(event)));
            start_notified = true;
        }
        if !start_notified {
            if let Some(sender) = started_sender.take() {
                match result {
                    Ok(()) => drop(sender.send(Err(RuntimeError::StoreWorkerFailed))),
                    Err(error) => drop(sender.send(Err(error))),
                }
            }
            return;
        }
        // Dropped receipt receivers do not cancel generation or its cleanup.
        drop(completion.send(result));
    }

    fn start_seat_message_cancellation_watch(&self, run: RunId, watch: SeatMessageCancellation) {
        let runtime = self.clone();
        let operation = self.inner.operations.token();
        tokio::spawn(async move {
            let _operation = operation;
            runtime.watch_seat_message_cancellation(run, watch).await;
        });
    }

    async fn watch_seat_message_cancellation(
        &self,
        run: RunId,
        mut watch: SeatMessageCancellation,
    ) {
        tokio::select! {
            () = watch.finished.cancelled() => return,
            () = watch.cancellation.cancelled() => {},
        }
        loop {
            if watch.finished.is_cancelled() {
                return;
            }
            match self.cancel_seat_message(run).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, %run, "Could not cancel seat message during shutdown");
                    return;
                }
            }
            tokio::select! {
                () = watch.finished.cancelled() => return,
                event = watch.admitted.recv() => match event {
                    Ok(event) if event.run == run => {},
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Lagged(_)) => {},
                    Err(broadcast::error::RecvError::Closed) => return,
                }
            }
        }
    }
}
