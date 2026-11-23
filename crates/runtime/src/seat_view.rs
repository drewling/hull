use hull_core::{
    CommandId, Message, ProjectId, Role, RunId, RunState, SeatId, SeatTurnLimit, SeatViewSnapshot,
    TaskId, Timestamp, TranscriptCursor, TranscriptJsonFragment, TranscriptPage,
};
use hull_store::EnsureNativeSeatInput as StoreEnsureNativeSeatInput;

use crate::{Runtime, RuntimeError};
use serde::{Deserialize, Serialize};

mod message;
mod run_handle;
pub use message::{DeliverSeatMessageInput, SeatMessageDelivery, SeatMessageExecution};
pub use run_handle::{RunDeltas, RunHandle};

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
    pub committed_at: Option<Timestamp>,
}

/// A bounded page of complete messages or an explicitly unverified JSON fragment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscriptContentPage {
    /// None for the project-free Hull lead.
    pub project: Option<ProjectId>,
    pub run: RunId,
    pub high_water_sequence: Option<u64>,
    pub blocks: Vec<TranscriptMessageBlock>,
    /// Unverified serialized JSON. Assemble and validate all fragments before displaying a message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fragment: Option<TranscriptJsonFragment>,
    pub next_cursor: Option<TranscriptCursor>,
}

/// One seat run and its original user prompt, when the task has a pinned input artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeatTranscriptRun {
    pub run: RunId,
    pub state: Option<RunState>,
    /// Host runs have no task; their user input is already in the transcript.
    pub task: Option<TaskId>,
    pub user_messages: Vec<Message>,
}

impl Runtime {
    /// Sets the tool-round limit used for unattended work dispatched to this seat.
    ///
    /// A missing configuration leaves unattended work unlimited. Interactive user-to-seat messages
    /// remain unlimited regardless of this setting. `SeatTurnLimit::Limited` opts this seat into a
    /// tool-round cap, while `SeatTurnLimit::Unlimited` explicitly clears that cap.
    ///
    /// # Errors
    /// Returns [`RuntimeError::InvalidSeatTurnLimit`] for a zero-round limit, or
    /// [`RuntimeError::StoreWorkerFailed`] if Runtime configuration is poisoned.
    pub async fn set_seat_turn_limit(
        &self,
        seat: SeatId,
        limit: SeatTurnLimit,
    ) -> Result<(), RuntimeError> {
        if matches!(limit, SeatTurnLimit::Limited(0)) {
            return Err(RuntimeError::InvalidSeatTurnLimit);
        }
        self.store_change(None, None, move |store| {
            store.set_seat_turn_limit(seat, limit)
        })
        .await
    }

    /// Clears a seat's explicit unattended turn limit so unattended work is unlimited again.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] if the seat is missing or persistence fails.
    pub async fn clear_seat_turn_limit(&self, seat: SeatId) -> Result<(), RuntimeError> {
        self.store_change(None, None, move |store| store.clear_seat_turn_limit(seat))
            .await
    }

    /// Reads a seat's explicit unattended turn limit. `None` means unattended work is unlimited.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] if reading the setting fails.
    pub async fn seat_turn_limit(
        &self,
        seat: SeatId,
    ) -> Result<Option<SeatTurnLimit>, RuntimeError> {
        self.store_call(move |store| store.seat_turn_limit(seat))
            .await
    }

    /// Persists a seat's current transcript position as the beginning of fresh provider context.
    ///
    /// # Errors
    /// Returns an error when the seat cannot accept user operations or persisted state is invalid.
    pub async fn clear_transcript_context(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(Some(project), None, move |store| {
            store.clear_transcript_context(project, seat)
        })
        .await
        .map_err(|error| match error {
            RuntimeError::Store(hull_store::StoreError::InvalidTransition) => {
                RuntimeError::ContextClearWhileRunActive
            }
            error => error,
        })
    }

    /// Lists a seat's runs newest first. `None` selects the project-free Hull lead.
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
        project: Option<ProjectId>,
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
                let user_messages = if source.task.is_some_and(|task| seen_tasks.insert(task)) {
                    source
                        .input
                        .map(|input| {
                            crate::workflows::read_work_execution_input(
                                &artifact_root,
                                project.ok_or(RuntimeError::InvalidWorkExecutionInput)?,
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
                    state: Some(source.state),
                    task: source.task,
                    user_messages,
                });
            }
            runs.reverse();
            Ok(runs)
        })
        .await
    }
}

impl Runtime {
    /// Reuses an eligible seat or ensures one native assistant for a Start request.
    ///
    /// Callers must preflight the configured route and sign-in state before invoking this method.
    /// Seat eligibility and project state are read atomically in the same transaction that selects
    /// or provisions the seat.
    ///
    /// # Errors
    /// Returns an error when the authoritative roster is unavailable, no seat is safely eligible,
    /// admission is fenced, or persistence fails.
    pub async fn ensure_native_seat_for_start(
        &self,
        input: EnsureNativeSeatForStart,
    ) -> Result<SeatId, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let store_input = StoreEnsureNativeSeatInput {
            project: input.project,
            candidate: input.candidate_seat,
            explicitly_selected: input.explicitly_selected_seat,
            initial_model: self.initial_seat_model()?,
        };
        self.store_change(Some(input.project), None, move |store| {
            store.ensure_native_seat_for_start(store_input)
        })
        .await
    }

    /// Reads a bounded page of committed transcript messages without waking the run.
    ///
    /// The first page captures a fixed high-water sequence. Later pages keep that boundary even
    /// if the run commits more records. `max_bytes` bounds the serialized page; oversized messages
    /// use explicitly unverified JSON fragments, whose final assembly uses O(message size) memory.
    /// Fragment pages require at least 1048 bytes of budget.
    ///
    /// # Errors
    /// Returns a Store error for invalid membership/cursor, sequence gaps, or bounds violations.
    pub async fn transcript_page(
        &self,
        project: Option<ProjectId>,
        run: RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_call(move |store| store.transcript_page(project, run, after, limit, max_bytes))
            .await
    }

    /// Loads a bounded transcript page without waking the run. An oversized message is returned
    /// as unverified JSON fragments, not a partial message; callers must assemble and validate it.
    ///
    /// # Errors
    /// Returns an error if Store rejects the page, the operation is cancelled, or the page exceeds
    /// the byte budget.
    pub async fn transcript_content_page(
        &self,
        project: Option<ProjectId>,
        run: RunId,
        after: Option<TranscriptCursor>,
        limit: usize,
        max_bytes: usize,
    ) -> Result<TranscriptContentPage, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let page = self
            .store_call(move |store| store.transcript_page(project, run, after, limit, max_bytes))
            .await?;
        let blocks = page
            .records
            .into_iter()
            .map(|record| TranscriptMessageBlock {
                sequence: record.sequence,
                message: record.message,
                committed_at: record.committed_at,
            })
            .collect();
        Ok(TranscriptContentPage {
            project: page.project,
            run: page.run,
            high_water_sequence: page.high_water_sequence,
            blocks,
            fragment: page.fragment,
            next_cursor: page.next_cursor,
        })
    }

    /// Reads the last non-empty assistant text from a run using bounded transcript pages.
    ///
    /// # Errors
    /// Returns a Runtime or Store error if any transcript page cannot be loaded.
    /// Reads the complete durable project seat view without waking seats.
    ///
    /// The snapshot and its event cursor come from the same `SQLite` read transaction.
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
        self.store_call(move |store| store.seat_view_snapshot(project, limit))
            .await
    }
}
