use hull_core::{
    Actor, ArtifactRef, AttemptId, CommandId, ContentHash, ControlHolderId, DeliveryGuardState,
    DeliveryPolicy, EventCursor, ExecutionState, Generation, Message, ProjectId, QuiescenceState,
    Role, RunId, Scope, SeatControlOutcome, SeatId, SeatViewSnapshot, SourceRevision, TaskId,
    Timestamp, TranscriptCursor, TranscriptPage, ViewAvailability,
};
use hull_providers::RouteId;
use hull_store::{
    AcquireSeatControlInput, EnsureNativeSeatInput as StoreEnsureNativeSeatInput,
    EnsureNativeSeatReceipt, ReleaseSeatControlInput, RequestSeatControlInput, SeatControlStatus,
};

use crate::{CommandReceipt, Runtime, RuntimeError};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fs::File, io::Read, sync::Arc};
use tokio::sync::{broadcast, oneshot};

/// Request to reuse or provision the seat for one Start request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatForStart {
    /// Stable across retries of the same Start request.
    pub request_id: CommandId,
    pub project: ProjectId,
    /// Frozen fallback seat ID used only when a native seat must be created.
    pub candidate_seat: SeatId,
    /// Present only for a user-explicit seat selection. Auto mode must pass `None`.
    pub explicitly_selected_seat: Option<SeatId>,
}

/// One verified transcript artifact decoded into its immutable message value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptMessageBlock {
    pub sequence: u64,
    pub artifact: ArtifactRef,
    pub message: Message,
    #[serde(default)]
    pub committed_at: Option<Timestamp>,
}

/// A bounded page of verified transcript content, retaining the Store snapshot boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptContentPage {
    pub project: ProjectId,
    pub run: RunId,
    pub snapshot_cursor: EventCursor,
    pub high_water_sequence: Option<u64>,
    pub blocks: Vec<TranscriptMessageBlock>,
    pub next_cursor: Option<TranscriptCursor>,
}

/// One seat run and its original user prompt, when the task has a pinned input artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeatTranscriptRun {
    pub run: RunId,
    pub task: TaskId,
    pub user_messages: Vec<Message>,
}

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
    pub project: ProjectId,
    pub seat: SeatId,
    pub message: Message,
    pub execution: SeatMessageExecution,
}

/// Result of a seat-message send.
pub enum SeatMessageDelivery {
    Submitted {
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

/// An unforgeable, process-local capability for a single acquired seat-control session.
///
/// The token is neither serializable nor exposed by accessors. Runtime persists only its digest;
/// a new Runtime epoch cannot use a lease issued by a previous process.
#[derive(Clone)]
pub struct ControlLease {
    project: ProjectId,
    seat: SeatId,
    generation: Option<Generation>,
    control_revision: u64,
    holder: ControlHolderId,
    request: CommandId,
    runtime_epoch: CommandId,
    token: CommandId,
}

impl ControlLease {
    #[must_use]
    pub const fn project(&self) -> ProjectId {
        self.project
    }
    #[must_use]
    pub const fn seat(&self) -> SeatId {
        self.seat
    }
    #[must_use]
    pub const fn generation(&self) -> Option<Generation> {
        self.generation
    }
    #[must_use]
    pub const fn control_revision(&self) -> u64 {
        self.control_revision
    }
    #[must_use]
    pub const fn holder(&self) -> ControlHolderId {
        self.holder
    }
}

/// Result of the explicit second takeover action. A blocked result has no lease and leaves the
/// durable delivery guard paused.
pub struct SeatControlAcquisition {
    pub status: SeatControlStatus,
    pub lease: Option<ControlLease>,
}

impl Runtime {
    /// Lists a seat's runs newest first with each task's original user input.
    ///
    /// Each task input is attached only to its oldest run, so retries do not duplicate the prompt
    /// when consumers prepend older runs. The returned run IDs use the existing per-run
    /// [`Runtime::transcript_content_page`] cursor and paging contract.
    ///
    /// # Errors
    /// Returns an error if the project/seat is absent or any pinned task-input artifact is missing,
    /// corrupt, malformed, or outside the project's artifact namespace.
    pub async fn seat_transcript_runs(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Vec<SeatTranscriptRun>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let sources = self
            .store_call(move |store| store.seat_transcript_run_sources(project, seat))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || {
            let mut seen_tasks = std::collections::HashSet::new();
            let mut runs = Vec::with_capacity(sources.len());
            for source in sources {
                let user_messages = if seen_tasks.insert(source.task) {
                    source
                        .input
                        .map(|input| {
                            crate::workflows::read_work_execution_input(
                                &artifact_root,
                                project,
                                &input,
                            )
                        })
                        .transpose()?
                        .map_or_else(Vec::new, |input| {
                            input
                                .messages
                                .into_iter()
                                .filter(|message| message.role() == Role::User)
                                .collect()
                        })
                } else {
                    Vec::new()
                };
                runs.push(SeatTranscriptRun {
                    run: source.run,
                    task: source.task,
                    user_messages,
                });
            }
            runs.reverse();
            Ok(runs)
        })
        .await
    }

    /// Submits a user message through the ordinary Generate admission path.
    ///
    /// Runtime owns the sender identity. Callers cannot submit a seat/system actor label through
    /// this host API. A message sent during an active run is queued in process memory and admitted
    /// through Generate after that run completes. Queued messages are not persisted if Hull stops
    /// before admission.
    ///
    /// # Errors
    /// Returns an error for invalid user message content, an unavailable execution route, or a
    /// Store/Generate admission failure.
    pub async fn deliver_seat_message(
        &self,
        input: DeliverSeatMessageInput,
    ) -> Result<SeatMessageDelivery, RuntimeError> {
        self.deliver_seat_message_inner(input, false).await
    }

    /// Submits a user message using the seat's saved model selection.
    ///
    /// Unlike [`Runtime::deliver_seat_message`], the route pins supplied in `execution` are
    /// replaced by the current or pending seat selection during Runtime admission.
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

    async fn deliver_seat_message_inner(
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
                    .or_insert_with(|| super::QueuedSeatMessages {
                        messages: VecDeque::new(),
                        worker_running: false,
                        changed: Arc::new(tokio::sync::Notify::new()),
                    });
                queue.messages.push_back(super::QueuedSeatMessage {
                    input,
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
        let receipt = self
            .generate_for_seat_message(input, use_seat_model_selection)
            .await?;
        Ok(SeatMessageDelivery::Submitted { run, receipt })
    }

    async fn drain_queued_seat_messages(&self, key: super::SeatControlKey) {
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

    async fn run_queued_seat_message(&self, queued: super::QueuedSeatMessage) {
        let super::QueuedSeatMessage {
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
                            let _ = started.send(Ok(super::QueuedSeatMessageStart::Started(event)));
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
                            let _ = started.send(Ok(super::QueuedSeatMessageStart::Started(event)));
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
            Ok(receipt) => {
                if !start_notified && let Some(started) = started.take() {
                    let _ = started.send(Err(RuntimeError::RunNotActive));
                }
                let _ = completion.send(Ok(receipt));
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

    /// Commits the durable paused guard and a pending takeover request. This does not acquire
    /// human control; callers must explicitly call `acquire_seat_control` after drain.
    ///
    /// # Errors
    /// Returns an error if the operation cannot start or Store rejects the seat, generation, or
    /// control revision.
    #[allow(clippy::too_many_arguments)]
    pub async fn request_seat_control(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<Generation>,
        expected_control_revision: u64,
        actor: Actor,
        holder: ControlHolderId,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let input = RequestSeatControlInput {
            project,
            seat,
            expected_generation,
            expected_control_revision,
            actor,
            holder,
            runtime_epoch: self.inner.runtime_epoch,
        };
        let receipt = self
            .store_call(move |store| store.request_seat_control(command_id, input))
            .await?;
        self.observe_control(
            project,
            seat,
            expected_control_revision + 1,
            DeliveryGuardState::Protected,
            ExecutionState::Unknown,
            QuiescenceState::Pending,
            None,
        )?;
        Ok(receipt)
    }

    /// Performs the explicit takeover acknowledgement. Store rechecks durable quiescence in the
    /// same immediate transaction that records Acquired and the lease digest.
    ///
    /// # Errors
    /// Returns an error if the operation cannot start, the local runtime has not drained, or Store
    /// rejects the request, generation, control revision, or durable quiescence.
    #[allow(clippy::too_many_arguments)]
    pub async fn acquire_seat_control(
        &self,
        command_id: CommandId,
        request: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<Generation>,
        expected_control_revision: u64,
        actor: Actor,
        holder: ControlHolderId,
    ) -> Result<SeatControlAcquisition, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let runtime_quiescent = !self
            .inner
            .active
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?
            .values()
            .any(|run| run.project == project);
        if runtime_quiescent {
            self.reconcile_project_startup(project, crate::DEFAULT_STARTUP_RECOVERY_LIMIT)
                .await?;
        }
        // Replaying a successful acquisition in this Runtime process must return the same opaque
        // capability. A new Runtime epoch has no cached token and cannot replay an old lease.
        let cached_lease = self
            .inner
            .issued_control_leases
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?
            .get(&command_id)
            .cloned();
        // Requesting control commits the paused Store guard first, so no new Generate can enter.
        // Keep the lease withheld while any locally admitted generation still owns its finalizer.
        // Store independently checks durable runs, attempts and unsettled effects in the same
        // acquisition transaction.
        let token = cached_lease
            .as_ref()
            .map_or_else(CommandId::new, |lease| lease.token);
        let lease_hash = ContentHash::sha256(token.to_string().as_bytes());
        let input = AcquireSeatControlInput {
            project,
            seat,
            request,
            expected_generation,
            expected_control_revision,
            actor,
            holder,
            runtime_epoch: self.inner.runtime_epoch,
            lease_hash,
            runtime_quiescent,
        };
        let acquired = self
            .acquire_seat_control_in_store(command_id, input)
            .await?;
        let status = acquired.status;
        let lease = if status.outcome == SeatControlOutcome::Acquired && acquired.lease_valid {
            let lease = cached_lease.unwrap_or_else(|| ControlLease {
                project,
                seat,
                generation: expected_generation,
                control_revision: status.control_revision,
                holder,
                request,
                runtime_epoch: self.inner.runtime_epoch,
                token,
            });
            self.inner
                .active_control
                .lock()
                .map_err(|_| hull_store::StoreError::Poisoned)?
                .insert(
                    (project, seat),
                    (expected_generation, status.control_revision),
                );
            self.inner
                .issued_control_leases
                .lock()
                .map_err(|_| hull_store::StoreError::Poisoned)?
                .insert(command_id, lease.clone());
            self.observe_control(
                project,
                seat,
                status.control_revision,
                DeliveryGuardState::Protected,
                ExecutionState::Idle,
                QuiescenceState::Quiescent,
                None,
            )?;
            Some(lease)
        } else if status.outcome == SeatControlOutcome::Acquired {
            None
        } else {
            self.observe_control(
                project,
                seat,
                status.control_revision,
                DeliveryGuardState::Protected,
                ExecutionState::Unknown,
                QuiescenceState::Blocked,
                status.reason,
            )?;
            None
        };
        Ok(SeatControlAcquisition { status, lease })
    }

    async fn acquire_seat_control_in_store(
        &self,
        command_id: CommandId,
        input: AcquireSeatControlInput,
    ) -> Result<hull_store::AcquireSeatControlResult, RuntimeError> {
        self.store_call(move |store| store.acquire_seat_control(command_id, input))
            .await
    }

    /// Explicitly hands control back. The durable guard is released before this returns, so any
    /// later automatic admission is serialized after the acknowledged handback.
    ///
    /// # Errors
    /// Returns an error if the lease belongs to another Runtime epoch or Store rejects the lease
    /// or control revision.
    pub async fn handback_seat_control(
        &self,
        command_id: CommandId,
        lease: &ControlLease,
        actor: Actor,
    ) -> Result<SeatControlStatus, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        if lease.runtime_epoch != self.inner.runtime_epoch {
            return Err(hull_store::StoreError::StaleFence.into());
        }
        let input = ReleaseSeatControlInput {
            project: lease.project,
            seat: lease.seat,
            request: lease.request,
            expected_generation: lease.generation,
            expected_control_revision: lease.control_revision,
            actor,
            holder: lease.holder,
            runtime_epoch: lease.runtime_epoch,
            lease_hash: ContentHash::sha256(lease.token.to_string().as_bytes()),
        };
        let status = self
            .store_call(move |store| store.release_seat_control(command_id, input))
            .await?;
        self.inner
            .active_control
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?
            .remove(&(lease.project, lease.seat));
        self.observe_control(
            lease.project,
            lease.seat,
            status.control_revision,
            DeliveryGuardState::Open,
            ExecutionState::Unknown,
            QuiescenceState::Unknown,
            None,
        )?;
        Ok(status)
    }
}

impl Runtime {
    /// Reuses an eligible seat or ensures one native assistant for a Start request.
    ///
    /// Callers must preflight the configured route and sign-in state before invoking this method.
    /// The Store records the chosen seat in the request receipt, so replay with the same request
    /// ID returns the same seat. Seat eligibility and project state are read atomically by Store
    /// in the same transaction that selects or provisions the seat.
    ///
    /// # Errors
    /// Returns an error when the authoritative roster is unavailable, no seat is safely eligible,
    /// admission is fenced, or persistence fails.
    pub async fn ensure_native_seat_for_start(
        &self,
        input: EnsureNativeSeatForStart,
    ) -> Result<EnsureNativeSeatReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let store_input = StoreEnsureNativeSeatInput {
            command_id: input.request_id,
            project: input.project,
            candidate: input.candidate_seat,
            explicitly_selected: input.explicitly_selected_seat,
        };
        self.store_call(move |store| store.ensure_native_seat_for_start(store_input))
            .await
    }

    /// Reads a bounded page of committed transcript artifact references without waking the run.
    ///
    /// The first page captures a fixed high-water sequence and project event cursor. Later pages
    /// keep that boundary, even if the run commits more transcript records meanwhile. `max_bytes`
    /// bounds serialized reference metadata; transcript content is loaded separately.
    ///
    /// # Errors
    /// Returns a Store error for invalid membership/cursor, sequence gaps, or bounds violations.
    pub async fn transcript_page(
        &self,
        project: ProjectId,
        run: RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.transcript_page(project, run, after, limit, max_bytes))
            .await
    }

    /// Loads and hash-verifies the bounded transcript artifact page without waking the run.
    /// Both reference metadata and decoded artifact bytes fit within `max_bytes`; the method
    /// returns an explicit error rather than a partial page if any artifact is missing, corrupt,
    /// outside the artifact root, or exceeds the remaining byte budget.
    ///
    /// # Errors
    /// Returns an error if Store rejects the page, the operation is cancelled, or an artifact is
    /// missing, corrupt, outside the artifact root, or exceeds the byte budget.
    pub async fn transcript_content_page(
        &self,
        project: ProjectId,
        run: RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptContentPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let page = self
            .store_call(move |store| store.transcript_page(project, run, after, limit, max_bytes))
            .await?;
        let artifact_root = self.inner.artifact_root.clone();
        self.blocking_call(move || decode_transcript_content_page(page, &artifact_root, max_bytes))
            .await
    }

    /// Reads the complete durable project seat view without waking seats.
    ///
    /// Runtime-only control axes remain unknown unless Runtime can observe them directly. The
    /// snapshot and its event cursor come from the same `SQLite` read transaction.
    ///
    /// # Errors
    /// Returns a Store error when the project is unavailable or its complete roster exceeds the
    /// requested bound.
    pub async fn seat_view_snapshot(
        &self,
        project: ProjectId,
        limit: usize,
    ) -> Result<SeatViewSnapshot, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let mut snapshot = self
            .store_call(move |store| store.seat_view_snapshot(project, limit))
            .await?;
        let observations = self
            .inner
            .seat_control_observations
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?;
        let active = self
            .inner
            .active
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?;
        for seat in &mut snapshot.seats {
            let current_revision = match seat.delivery.control_revision {
                ViewAvailability::Available(revision) => Some(revision),
                _ => None,
            };
            let observed = observations
                .get(&(project, seat.seat))
                .filter(|value| Some(value.0) == current_revision);
            seat.delivery.effective_guard =
                observed.map_or(DeliveryGuardState::Unknown, |value| value.1);
            let locally_active = active
                .values()
                .any(|run| run.project == project && run.fence.seat == seat.seat);
            if locally_active {
                seat.delivery.execution = ExecutionState::Active;
                seat.delivery.quiescence = QuiescenceState::Pending;
            } else if matches!(seat.current_run, ViewAvailability::Available(Some(_))) {
                // A durable running row may outlive its worker or belong to another Runtime.
                // Keep its existence in `current_run`, but do not present it as local execution.
                seat.delivery.execution = ExecutionState::Unknown;
                seat.delivery.quiescence =
                    observed.map_or(QuiescenceState::Unknown, |value| value.3);
                seat.delivery.reason = observed.and_then(|value| value.4);
            } else {
                seat.delivery.execution = observed.map_or(ExecutionState::Unknown, |value| {
                    if value.2 == ExecutionState::Active {
                        ExecutionState::Unknown
                    } else {
                        value.2
                    }
                });
                seat.delivery.quiescence =
                    observed.map_or(QuiescenceState::Unknown, |value| value.3);
                seat.delivery.reason = observed.and_then(|value| value.4);
            }
        }
        Ok(snapshot)
    }

    /// Changes the desired delivery policy using the caller's expected generation and control
    /// revision. This is a durable preference, not proof that the effective runtime guard changed.
    ///
    /// # Errors
    /// Returns a Store error if membership, generation, revision, or command replay validation
    /// fails.
    pub async fn set_seat_delivery_policy(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_generation: Option<hull_core::Generation>,
        expected_control_revision: u64,
        policy: DeliveryPolicy,
    ) -> Result<CommandReceipt, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let receipt = self
            .store_call(move |store| {
                store.set_seat_delivery_policy(
                    command_id,
                    project,
                    seat,
                    expected_generation,
                    expected_control_revision,
                    policy,
                )
            })
            .await?;
        self.observe_control(
            project,
            seat,
            expected_control_revision + 1,
            match policy {
                DeliveryPolicy::Paused => DeliveryGuardState::Protected,
                DeliveryPolicy::Automatic => DeliveryGuardState::Open,
            },
            ExecutionState::Unknown,
            QuiescenceState::Unknown,
            None,
        )?;
        Ok(receipt)
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_control(
        &self,
        project: ProjectId,
        seat: SeatId,
        revision: u64,
        guard: DeliveryGuardState,
        execution: ExecutionState,
        quiescence: QuiescenceState,
        reason: Option<hull_core::SeatControlReason>,
    ) -> Result<(), RuntimeError> {
        self.inner
            .seat_control_observations
            .lock()
            .map_err(|_| hull_store::StoreError::Poisoned)?
            .insert(
                (project, seat),
                (revision, guard, execution, quiescence, reason),
            );
        Ok(())
    }
}

fn decode_transcript_content_page(
    page: TranscriptPage,
    artifact_root: &std::path::Path,
    max_bytes: usize,
) -> Result<TranscriptContentPage, RuntimeError> {
    let root = artifact_root
        .canonicalize()
        .map_err(|_| RuntimeError::TranscriptRead)?;
    let metadata_bytes = serde_json::to_vec(&page.records)
        .map_err(|_| RuntimeError::TranscriptRead)?
        .len();
    if metadata_bytes > max_bytes {
        return Err(hull_store::StoreError::LimitExceeded.into());
    }
    let mut used_bytes = metadata_bytes;
    let mut blocks = Vec::with_capacity(page.records.len());
    for record in page.records {
        let candidate = artifact_root.join(record.artifact.path.as_str());
        let resolved = candidate
            .canonicalize()
            .map_err(|_| RuntimeError::TranscriptRead)?;
        if !resolved.starts_with(&root) {
            return Err(RuntimeError::TranscriptRead);
        }
        let remaining = max_bytes.saturating_sub(used_bytes);
        let file = File::open(resolved).map_err(|_| RuntimeError::TranscriptRead)?;
        let mut bytes = Vec::new();
        file.take(u64::try_from(remaining.saturating_add(1)).unwrap_or(u64::MAX))
            .read_to_end(&mut bytes)
            .map_err(|_| RuntimeError::TranscriptRead)?;
        if bytes.len() > remaining || ContentHash::sha256(&bytes) != record.artifact.content_hash {
            return Err(if bytes.len() > remaining {
                hull_store::StoreError::LimitExceeded.into()
            } else {
                RuntimeError::TranscriptRead
            });
        }
        used_bytes = used_bytes
            .checked_add(bytes.len())
            .ok_or(hull_store::StoreError::LimitExceeded)?;
        let message = serde_json::from_slice(&bytes).map_err(|_| RuntimeError::TranscriptRead)?;
        blocks.push(TranscriptMessageBlock {
            sequence: record.sequence,
            artifact: record.artifact,
            message,
            committed_at: record.committed_at,
        });
    }
    Ok(TranscriptContentPage {
        project: page.project,
        run: page.run,
        snapshot_cursor: page.snapshot_cursor,
        high_water_sequence: page.high_water_sequence,
        blocks,
        next_cursor: page.next_cursor,
    })
}
