use crate::{Runtime, RuntimeError, write_artifact};
use hull_core::{
    Actor, ArtifactRef, AttemptId, CommandId, ContentHash, Generation, HeldDeliveryId,
    HeldDeliveryRecord, HeldDeliverySource, Message, ProjectId, RunId, Scope, SeatId,
    SourceRevision, TaskId,
};
use hull_providers::RouteId;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::{broadcast, oneshot};

/// Frozen Generate pins used by a user-initiated seat message.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatMessageExecution {
    pub run: RunId,
    pub attempt: AttemptId,
    pub task: TaskId,
    pub scope: Scope,
    pub route: RouteId,
    pub route_source: SourceRevision,
    pub max_output_tokens: Option<u32>,
}

/// User request to submit a message to a seat. Actor and source command are assigned by Runtime.
#[derive(Clone, Debug, PartialEq)]
pub struct DeliverSeatMessageInput {
    pub command_id: CommandId,
    pub delivery: HeldDeliveryId,
    pub project: ProjectId,
    pub seat: SeatId,
    pub expected_generation: Option<Generation>,
    pub expected_control_revision: u64,
    pub message: Message,
    pub execution: SeatMessageExecution,
}

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Held {
        record: Box<HeldDeliveryRecord>,
        receipt: crate::CommandReceipt,
    },
    Submitted {
        delivery: HeldDeliveryId,
        run: RunId,
        receipt: crate::CommandReceipt,
    },
    Queued {
        run: RunId,
        attempt: AttemptId,
        task: TaskId,
        started:
            tokio::sync::oneshot::Receiver<Result<crate::QueuedSeatMessageStart, RuntimeError>>,
        completion: tokio::sync::oneshot::Receiver<Result<crate::CommandReceipt, RuntimeError>>,
    },
}

impl Runtime {
    /// Atomically retains a user message or admits its Generate command.
    ///
    /// Runtime owns the sender identity. Callers cannot submit a seat/system actor label through
    /// this host API. The message artifact is immutable and written before the Store transaction;
    /// Store admission remains the authoritative hold-or-run decision.
    ///
    /// # Errors
    /// Returns an error for invalid user message content, stale seat/control pins, an unavailable
    /// execution route, or a Store/Generate admission failure.
    pub async fn deliver_seat_message(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, false).await
    }

    /// Atomically records a user message and admits it using the seat's saved model selection.
    ///
    /// Unlike [`Runtime::deliver_seat_message`], the route pins supplied in `execution` are
    /// replaced by the current or pending seat selection during Runtime admission. This keeps
    /// the selected route and message delivery in the same Store transaction.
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
        let _operation = self.begin_public_operation()?;
        if use_seat_model_selection {
            input.execution.max_output_tokens = None;
        }
        if input.execution.scope.project() != input.project
            || input.message.role() != hull_core::Role::User
            || input.message.content().is_empty()
            || input.message.content().iter().any(|block| {
                !matches!(block, hull_core::ContentBlock::Text { text } if !text.trim().is_empty())
            })
        {
            return Err(RuntimeError::InvalidSeatMessage);
        }

        let admission = self.prepare_seat_message_admission(&input).await?;
        let delivery = input.delivery;
        let run = input.execution.run;
        let attempt = input.execution.attempt;
        let task = input.execution.task;
        let key = (input.project, input.seat);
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
                .any(|active| active.project == key.0 && active.fence.seat == key.1);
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
                    admission,
                    use_seat_model_selection,
                    started,
                    completion,
                });
                let start_worker = !queue.worker_running;
                queue.worker_running = true;
                drop(queues);
                drop(active);
                if start_worker {
                    let runtime = self.clone();
                    tokio::spawn(async move {
                        runtime.drain_queued_seat_messages(key).await;
                    });
                }
                return Ok(SeatMessageDelivery::Queued {
                    run,
                    attempt,
                    task,
                    started: started_receiver,
                    completion: receiver,
                });
            }
        }
        match self
            .generate_for_seat_message(input, admission, use_seat_model_selection)
            .await?
        {
            crate::GenerateOutcome::Held { record, receipt } => {
                Ok(SeatMessageDelivery::Held { record, receipt })
            }
            crate::GenerateOutcome::Submitted(receipt) => Ok(SeatMessageDelivery::Submitted {
                delivery,
                run,
                receipt,
            }),
        }
    }

    pub(super) async fn prepare_seat_message_admission(
        &self,
        input: &DeliverSeatMessageInput,
    ) -> Result<hull_store::SeatMessageAdmissionInput, RuntimeError> {
        let relative =
            hull_core::ProjectRelativePath::new(format!("seat-messages/{}.json", input.delivery))
                .map_err(|_| RuntimeError::InvalidSeatMessage)?;
        let bytes =
            serde_json::to_vec(&input.message).map_err(|_| RuntimeError::CommandPayloadEncoding)?;
        let payload = ArtifactRef {
            path: relative,
            content_hash: ContentHash::sha256(&bytes),
            media_type: Some("application/json".to_owned()),
        };
        let artifact_path = self.inner.artifact_root.join(payload.path.as_str());
        self.blocking_call(move || write_artifact(&artifact_path, &bytes))
            .await?;
        Ok(hull_store::SeatMessageAdmissionInput {
            delivery: input.delivery,
            expected_generation: input.expected_generation,
            expected_control_revision: input.expected_control_revision,
            source: HeldDeliverySource {
                actor: Actor::User,
                command: input.command_id,
            },
            payload,
        })
    }

    pub(super) async fn drain_queued_seat_messages(&self, key: crate::SeatControlKey) {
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
                    .any(|active| active.project == key.0 && active.fence.seat == key.1),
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
            admission,
            use_seat_model_selection,
            started: started_sender,
            completion,
        } = queued;
        let run = input.execution.run;
        let mut started = Some(started_sender);
        let mut admitted = self.subscribe_run_admitted();
        let generation = self.generate_for_seat_message(input, admission, use_seat_model_selection);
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
                            let _ = started.send(Ok(crate::QueuedSeatMessageStart::Started(event)));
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
                            let _ = started.send(Ok(crate::QueuedSeatMessageStart::Started(event)));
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
        match result {
            Ok(crate::GenerateOutcome::Submitted(receipt)) => {
                if !start_notified && let Some(started) = started.take() {
                    let _ = started.send(Err(RuntimeError::RunNotActive));
                }
                let _ = completion.send(Ok(receipt));
            }
            Ok(crate::GenerateOutcome::Held { record, receipt }) => {
                if let Some(started) = started.take() {
                    let _ =
                        started.send(Ok(crate::QueuedSeatMessageStart::Held { record, receipt }));
                }
            }
            Err(error) => {
                if start_notified {
                    let _ = completion.send(Err(error));
                } else if let Some(started) = started.take() {
                    let _ = started.send(Err(error));
                }
            }
        }
    }
}
