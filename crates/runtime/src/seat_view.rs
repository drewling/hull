use hull_core::{
    Actor, CommandId, ContentBlock, ContentHash, ControlHolderId, DeliveryGuardState,
    DeliveryPolicy, EventCursor, ExecutionState, Message, ProjectId, QuiescenceState, Role, RunId,
    SeatControlOutcome, SeatId, SeatViewSnapshot, TaskId, Timestamp, TranscriptCursor,
    TranscriptPage, ViewAvailability,
};
use hull_store::{
    AcquireSeatControlInput, EnsureNativeSeatInput as StoreEnsureNativeSeatInput,
    EnsureNativeSeatReceipt, ReleaseSeatControlInput, RequestSeatControlInput, SeatControlStatus,
};
use std::collections::HashSet;

use crate::{Runtime, RuntimeError};
use serde::{Deserialize, Serialize};

// Allows a maximum shell result plus transcript JSON framing to fit in one page.
const FINAL_ASSISTANT_TRANSCRIPT_PAGE_BYTES: usize = 1_048_576;

mod message;
pub use message::{DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution};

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

/// One durable transcript message in a bounded page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptMessageBlock {
    pub sequence: u64,
    pub message: Message,
    #[serde(default)]
    pub committed_at: Option<Timestamp>,
}

/// Filter repeated hook-configuration warnings from a transcript projection without mutating
/// stored messages or hiding non-configuration hook failures.
pub fn transcript_blocks_without_repeated_hook_configuration_diagnostics<'a>(
    existing_messages: impl IntoIterator<Item = &'a Message>,
    blocks: Vec<TranscriptMessageBlock>,
) -> Vec<TranscriptMessageBlock> {
    let mut seen = existing_messages
        .into_iter()
        .filter_map(hook_configuration_diagnostic_key)
        .collect::<HashSet<_>>();

    blocks
        .into_iter()
        .filter(|block| {
            hook_configuration_diagnostic_key(&block.message)
                .is_none_or(|diagnostic| seen.insert(diagnostic))
        })
        .collect()
}

fn hook_configuration_diagnostic_key(message: &Message) -> Option<String> {
    if message.role() != Role::System {
        return None;
    }
    let text = message.content().iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    })?;
    let diagnostic =
        if let Some(diagnostic) = text.strip_prefix("Hook configuration diagnostic from ") {
            diagnostic
        } else {
            let diagnostic = text.strip_prefix("Hook diagnostic from ")?;
            let (_, detail) = diagnostic.split_once(": ")?;
            // UserPromptSubmit currently formats this config warning with the generic hook prefix.
            // Match only this stable config-specific detail so real hook failures stay visible.
            (detail == "hook configuration is not valid JSON").then_some(diagnostic)?
        };
    Some(diagnostic.to_owned())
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

/// An unforgeable, process-local capability for a single acquired seat-control session.
///
/// The token is neither serializable nor exposed by accessors. Runtime persists only its digest;
/// a new Runtime epoch cannot use a lease issued by a previous process.
#[derive(Clone)]
pub struct ControlLease {
    project: ProjectId,
    seat: SeatId,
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
    /// Persists a seat's current transcript position as the beginning of fresh provider context.
    ///
    /// # Errors
    /// Returns an error when the seat cannot accept user operations or persisted state is invalid.
    pub async fn clear_transcript_context(
        &self,
        project: ProjectId,
        seat: SeatId,
        command_id: CommandId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.clear_transcript_context(project, seat, command_id))
            .await
            .map_err(|error| match error {
                RuntimeError::Store(hull_store::StoreError::InvalidTransition) => {
                    RuntimeError::ContextClearWhileRunActive
                }
                error => error,
            })
    }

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

    /// Commits the durable paused guard and a pending takeover request. This does not acquire
    /// human control; callers must explicitly call `acquire_seat_control` after drain.
    ///
    /// # Errors
    /// Returns an error if the operation cannot start or Store rejects the seat or control
    /// revision.
    #[allow(clippy::too_many_arguments)]
    pub async fn request_seat_control(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_control_revision: u64,
        actor: Actor,
        holder: ControlHolderId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let input = RequestSeatControlInput {
            project,
            seat,
            expected_control_revision,
            actor,
            holder,
            runtime_epoch: self.inner.runtime_epoch,
        };
        self.store_call(move |store| store.request_seat_control(command_id, input))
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
        Ok(())
    }

    /// Performs the explicit takeover acknowledgement. Store rechecks durable quiescence in the
    /// same immediate transaction that records Acquired and the lease digest.
    ///
    /// # Errors
    /// Returns an error if the operation cannot start, the local runtime has not drained, or Store
    /// rejects the request, control revision, or durable quiescence.
    #[allow(clippy::too_many_arguments)]
    pub async fn acquire_seat_control(
        &self,
        command_id: CommandId,
        request: CommandId,
        project: ProjectId,
        seat: SeatId,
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
                control_revision: status.control_revision,
                holder,
                request,
                runtime_epoch: self.inner.runtime_epoch,
                token,
            });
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
            expected_control_revision: lease.control_revision,
            actor,
            holder: lease.holder,
            runtime_epoch: lease.runtime_epoch,
            lease_hash: ContentHash::sha256(lease.token.to_string().as_bytes()),
        };
        let status = self
            .store_call(move |store| store.release_seat_control(command_id, input))
            .await?;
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
    /// Store returns the chosen seat and whether it was created. Seat eligibility and project
    /// state are read atomically in the same transaction that selects or provisions the seat.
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

    /// Reads a bounded page of committed transcript messages without waking the run.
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

    /// Loads a bounded transcript message page without waking the run. Store applies `max_bytes`
    /// before returning the page, so callers never receive a partial result.
    ///
    /// # Errors
    /// Returns an error if Store rejects the page, the operation is cancelled, or the page exceeds
    /// the byte budget.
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
        Ok(transcript_content_page_from_store(page))
    }

    /// Reads the last non-empty assistant text from a run using bounded transcript pages.
    ///
    /// # Errors
    /// Returns a Runtime or Store error if any transcript page cannot be loaded.
    pub(crate) async fn final_assistant_text(
        &self,
        project: ProjectId,
        run: RunId,
    ) -> Result<Option<String>, RuntimeError> {
        let mut after: Option<TranscriptCursor> = None;
        let mut final_text = None;
        loop {
            let page = self
                .transcript_content_page(
                    project,
                    run,
                    after,
                    100,
                    FINAL_ASSISTANT_TRANSCRIPT_PAGE_BYTES,
                )
                .await?;
            for block in page.blocks {
                if block.message.role() != Role::Assistant {
                    continue;
                }
                let text = block
                    .message
                    .content()
                    .iter()
                    .filter_map(|content| match content {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("");
                if !text.trim().is_empty() {
                    final_text = Some(text);
                }
            }
            match page.next_cursor {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        Ok(final_text.filter(|text: &String| !text.trim().is_empty()))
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
                .any(|run| run.project == project && run.owner == seat.seat);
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

    /// Changes the desired delivery policy using the caller's control revision. This is a durable
    /// preference, not proof that the effective runtime guard changed.
    ///
    /// # Errors
    /// Returns a Store error if membership, revision, or command validation fails.
    pub async fn set_seat_delivery_policy(
        &self,
        command_id: CommandId,
        project: ProjectId,
        seat: SeatId,
        expected_control_revision: u64,
        policy: DeliveryPolicy,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| {
            store.set_seat_delivery_policy(
                command_id,
                project,
                seat,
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
        Ok(())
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

fn transcript_content_page_from_store(page: TranscriptPage) -> TranscriptContentPage {
    let blocks = page
        .records
        .into_iter()
        .map(|record| TranscriptMessageBlock {
            sequence: record.sequence,
            message: record.message,
            committed_at: record.committed_at,
        })
        .collect();
    TranscriptContentPage {
        project: page.project,
        run: page.run,
        snapshot_cursor: page.snapshot_cursor,
        high_water_sequence: page.high_water_sequence,
        blocks,
        next_cursor: page.next_cursor,
    }
}

#[cfg(test)]
mod transcript_diagnostic_tests {
    use super::*;
    use hull_core::MessageId;

    fn diagnostic_block(sequence: u64, role: Role, text: &str) -> TranscriptMessageBlock {
        TranscriptMessageBlock {
            sequence,
            message: Message::new(
                MessageId::new(),
                role,
                vec![ContentBlock::Text {
                    text: text.to_owned(),
                }],
            ),
            committed_at: None,
        }
    }

    #[test]
    fn transcript_projection_collapses_malformed_config_warning_without_hiding_hook_failures() {
        let warning = "Hook configuration diagnostic from project hooks.json: hook configuration is not valid JSON";
        let repeated_warning =
            "Hook diagnostic from project hooks.json: hook configuration is not valid JSON";
        let hook_failure = "Hook diagnostic from project hooks.json: command failed";
        let blocks = vec![
            diagnostic_block(0, Role::System, warning),
            diagnostic_block(2, Role::System, repeated_warning),
            diagnostic_block(7, Role::System, repeated_warning),
            diagnostic_block(8, Role::System, hook_failure),
            diagnostic_block(9, Role::Assistant, warning),
        ];

        let visible = transcript_blocks_without_repeated_hook_configuration_diagnostics(
            std::iter::empty::<&Message>(),
            blocks,
        );

        assert_eq!(
            visible
                .iter()
                .map(|block| block.sequence)
                .collect::<Vec<_>>(),
            vec![0, 8, 9]
        );
    }

    #[test]
    fn transcript_projection_suppresses_warning_repeated_on_a_later_page() {
        let existing = diagnostic_block(
            0,
            Role::System,
            "Hook configuration diagnostic from project hooks.json: hook configuration is not valid JSON",
        );
        let later = diagnostic_block(
            7,
            Role::System,
            "Hook diagnostic from project hooks.json: hook configuration is not valid JSON",
        );

        let visible = transcript_blocks_without_repeated_hook_configuration_diagnostics(
            [&existing.message],
            vec![later],
        );

        assert_eq!(visible, Vec::new());
    }
}
