use crate::{Runtime, RuntimeError};
use hull_core::{CommandId, Message, ProjectId, RunId, Scope, SeatId, TaskId};
use hull_providers::RouteId;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{broadcast, oneshot};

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

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Submitted {
        run: RunId,
    },
    Queued {
        run: RunId,
        task: Option<TaskId>,
        started: tokio::sync::oneshot::Receiver<Result<crate::RunAdmitted, RuntimeError>>,
        completion: tokio::sync::oneshot::Receiver<Result<(), RuntimeError>>,
    },
}

impl Runtime {
    /// Submits a user message through the ordinary Generate admission path.
    ///
    /// Runtime owns the sender identity. Callers cannot submit a seat/system actor label through
    /// this host API. Messages sent during an active run wait in process memory and are admitted
    /// through Generate after that run completes.
    ///
    /// # Errors
    /// Returns an error for invalid message content, an unavailable execution route, or a
    /// Store/Generate admission failure.
    pub async fn deliver_seat_message(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, false).await
    }

    /// Submits a user message using the seat's saved model selection.
    ///
    /// Unlike [`Runtime::deliver_seat_message`], the route supplied in `execution` is replaced
    /// by the current or pending seat selection during Runtime admission.
    ///
    /// # Errors
    /// Returns the same errors as [`Runtime::deliver_seat_message`], including when the selected
    /// seat route is unavailable.
    pub async fn deliver_seat_message_with_seat_model_selection(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, true).await
    }

    pub(super) async fn deliver_seat_message_inner(
        &self,
        mut input: DeliverSeatMessageInput,
        use_seat_model_selection: bool,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        if use_seat_model_selection {
            input.execution.max_output_tokens = None;
        }
        if input.message.role() != hull_core::Role::User
            || input.message.content().is_empty()
            || input.message.content().iter().any(|block| {
                !matches!(block, hull_core::ContentBlock::Text { text } if !text.trim().is_empty())
            })
        {
            return Err(RuntimeError::InvalidSeatMessage);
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
            if self
                .inner
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Err(crate::RuntimeError::ShuttingDown);
            }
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
                    started,
                    completion,
                });
                let start_worker = !queue.worker_running;
                queue.worker_running = true;
                drop(queues);
                if start_worker {
                    let runtime = self.clone();
                    self.inner.tasks.spawn(async move {
                        runtime.drain_queued_seat_messages(key).await;
                    });
                }
                drop(active);
                return Ok(SeatMessageDelivery::Queued {
                    run,
                    task,
                    started: started_receiver,
                    completion: receiver,
                });
            }
        }
        self.generate_for_seat_message(input, use_seat_model_selection)
            .await?;
        Ok(SeatMessageDelivery::Submitted { run })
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
            started: started_sender,
            completion,
        } = queued;
        let run = input.execution.run;
        let mut started = Some(started_sender);
        let mut admitted = self.subscribe_run_admitted();
        let generation = self.generate_for_seat_message(input, use_seat_model_selection);
        tokio::pin!(generation);
        let mut generation_result = None;
        let mut start_notified = false;
        loop {
            tokio::select! {
                result = &mut generation => {
                    generation_result = Some(result);
                    break;
                }
                event = admitted.recv() => match event {
                    Ok(event) if event.run == run => {
                        if let Some(started) = started.take() {
                            // The caller may have stopped waiting for admission.
                            drop(started.send(Ok(event)));
                        }
                        start_notified = true;
                        break;
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
        let result = match generation_result {
            Some(result) => result,
            None => generation.await,
        };
        if !start_notified {
            loop {
                match admitted.try_recv() {
                    Ok(event) if event.run == run => {
                        if let Some(started) = started.take() {
                            // The caller may have stopped waiting for admission.
                            drop(started.send(Ok(event)));
                        }
                        start_notified = true;
                        break;
                    }
                    Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                    Err(
                        broadcast::error::TryRecvError::Empty
                        | broadcast::error::TryRecvError::Closed,
                    ) => break,
                }
            }
        }
        // Dropped receipt receivers do not cancel generation or its cleanup.
        match result {
            Ok(()) => {
                if !start_notified && let Some(started) = started.take() {
                    drop(started.send(Err(RuntimeError::RunNotActive)));
                }
                drop(completion.send(Ok(())));
            }
            Err(error) => {
                if start_notified {
                    drop(completion.send(Err(error)));
                } else if let Some(started) = started.take() {
                    drop(started.send(Err(error)));
                }
            }
        }
    }
}
