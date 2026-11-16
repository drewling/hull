use crate::{RunAdmitted, Runtime, RuntimeError};
use hull_core::{CommandId, Message, ProjectId, Role, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::oneshot;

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
}

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Submitted {
        run: RunId,
        started: oneshot::Receiver<Result<RunAdmitted, RuntimeError>>,
        completion: oneshot::Receiver<Result<(), RuntimeError>>,
    },
    Queued {
        run: RunId,
        task: Option<TaskId>,
        started: oneshot::Receiver<Result<RunAdmitted, RuntimeError>>,
        completion: oneshot::Receiver<Result<(), RuntimeError>>,
    },
}

impl SeatMessageDelivery {
    /// Waits until this request is admitted as a run.
    ///
    /// # Errors
    /// Returns an error if the request fails before admission or its receipt is lost.
    pub async fn wait_for_start(self) -> Result<RunAdmitted, RuntimeError> {
        let started = match self {
            Self::Submitted { started, .. } | Self::Queued { started, .. } => started,
        };
        started.await.map_err(|_| RuntimeError::StoreWorkerFailed)?
    }

    /// Waits until this request is admitted and its run finishes.
    ///
    /// # Errors
    /// Returns an error if admission, generation, or completion observation fails.
    pub async fn wait_for_completion(self) -> Result<(), RuntimeError> {
        let (started, completion) = match self {
            Self::Submitted {
                started,
                completion,
                ..
            }
            | Self::Queued {
                started,
                completion,
                ..
            } => (started, completion),
        };
        started
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)??;
        completion
            .await
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
    }
}

impl Runtime {
    /// Sends a user message through the shared seat loop using the seat's saved model.
    ///
    /// The returned receipt identifies this request's admission and completion. Subscribe to
    /// provisional output before calling when the first delta must be observed.
    ///
    /// # Errors
    /// Returns an error if the request is invalid, shutdown rejects it, or registration fails.
    /// After registration, use `wait_for_start` to observe Store admission errors.
    pub async fn send_to_seat(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.send_to_seat_with_pending(input, None).await
    }

    pub(crate) async fn send_to_seat_with_pending(
        &self,
        mut input: DeliverSeatMessageInput,
        pending_message: Option<hull_store::PendingMessage>,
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
        self.deliver_seat_message_inner(input, true, pending_message)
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
        let instruction = tokio::task::spawn_blocking(move || {
            let invocation = match registry.parse(&original) {
                Ok(Some(invocation)) => invocation,
                Ok(None) | Err(crate::commands::CommandError::NotFound) => return Ok(None),
                Err(error) => {
                    if registry
                        .matching_entry(&original)
                        .is_some_and(|entry| entry.kind == crate::commands::CommandKind::BuiltIn)
                    {
                        return Ok(None);
                    }
                    return Err(error);
                }
            };
            if invocation.entry.kind == crate::commands::CommandKind::BuiltIn {
                return Ok(None);
            }
            registry
                .expand(&invocation, None)
                .map(|expanded| Some(expanded.instruction_layer))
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

    pub(super) async fn deliver_seat_message_inner(
        &self,
        mut input: DeliverSeatMessageInput,
        use_seat_model_selection: bool,
        pending_message: Option<hull_store::PendingMessage>,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if use_seat_model_selection {
            input.execution.max_output_tokens = None;
        }
        let run = input.execution.run;
        let task = input.execution.work.map(|(_, task)| task);
        let key = (input.project(), input.seat);
        {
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
            if seat_is_active || queues.contains_key(&key) {
                let (started, started_receiver) = oneshot::channel();
                let (completion, receiver) = oneshot::channel();
                let queue = queues
                    .entry(key)
                    .or_insert_with(|| crate::QueuedSeatMessages {
                        messages: VecDeque::new(),
                        worker_running: false,
                        changed: Arc::new(tokio::sync::Notify::new()),
                    });
                queue.messages.push_back(crate::QueuedSeatMessage {
                    input,
                    use_seat_model_selection,
                    pending_message,
                    started,
                    completion,
                });
                let start_worker = !std::mem::replace(&mut queue.worker_running, true);
                drop(queues);
                drop(active);
                if start_worker {
                    let runtime = self.clone();
                    tokio::spawn(async move {
                        // Keep shutdown from closing Store between queued turns, including
                        // the gap before a queued generation installs its reservation.
                        let _operation = _operation;
                        runtime.drain_queued_seat_messages(key).await;
                    });
                }
                return Ok(SeatMessageDelivery::Queued {
                    run,
                    task,
                    started: started_receiver,
                    completion: receiver,
                });
            }
        }
        self.submit_seat_message(input, use_seat_model_selection, pending_message, _operation)
            .await
    }

    async fn submit_seat_message(
        &self,
        input: DeliverSeatMessageInput,
        use_seat_model_selection: bool,
        pending_message: Option<hull_store::PendingMessage>,
        operation: crate::runtime_lifecycle::RuntimeOperationGuard,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        let run = input.execution.run;
        let (started, started_receiver) = oneshot::channel();
        let (completion, completion_receiver) = oneshot::channel();
        let (submission, mut submission_receiver) = oneshot::channel();
        let runtime = self.clone();
        let mut generation = Box::pin(async move {
            let _operation = operation;
            runtime
                .run_seat_message(SeatMessageRun {
                    input,
                    use_seat_model_selection,
                    pending_message,
                    started,
                    completion,
                    submission: Some(submission),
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
            started: started_receiver,
            completion: completion_receiver,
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
        } = queued;
        self.run_seat_message(SeatMessageRun {
            input,
            use_seat_model_selection,
            pending_message,
            started,
            completion,
            submission: None,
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
        } = request;
        let (admission_sender, mut admission) = oneshot::channel();
        let generation = self.generate_for_seat_message(
            input,
            use_seat_model_selection,
            pending_message,
            crate::generation_commands::SeatMessageGenerationReceipts {
                admission: Some(admission_sender),
                submission,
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
}
