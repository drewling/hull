use crate::runtime_error::RuntimeStoreFailure;
use hull_core::{
    ComposerDraft, Message, ProjectId, Role, RunId, RunState, SeatId, SeatViewSnapshot, TaskId,
    TranscriptCursor, TranscriptPage,
};
use hull_store::EnsureNativeSeatInput as StoreEnsureNativeSeatInput;

use crate::{Runtime, RuntimeError};
use serde::{Deserialize, Serialize};

mod message;
mod run_handle;
pub use message::{DeliverSeatMessageInput, QueuedSeatMessageInfo, SeatMessageExecution};
pub use run_handle::RunHandle;

/// Request to reuse or provision the seat for one Start request.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EnsureNativeSeatForStart {
    pub project: ProjectId,
    /// Frozen fallback seat ID used only when a native seat must be created.
    pub candidate_seat: SeatId,
    /// Present only for a user-explicit seat selection. Auto mode must pass `None`.
    pub explicitly_selected_seat: Option<SeatId>,
}

/// One seat run and its original user prompt, when the task has a pinned input artifact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeatTranscriptRun {
    pub run: RunId,
    pub state: Option<RunState>,
    /// Safe terminal error text for a failed run.
    pub error: Option<String>,
    /// Host runs have no task; their user input is already in the transcript.
    pub task: Option<TaskId>,
    pub user_messages: Vec<Message>,
    /// When the run started; the saved time of its task input.
    pub started_at: hull_core::Timestamp,
    /// Who asked for the fresh start this run began with, and why.
    pub fresh_start: Option<String>,
    /// The source run whose shell completion this continuation carries.
    pub shell_completion_source: Option<RunId>,
}

impl Runtime {
    /// Reads one project seat view without paging through its teammates.
    pub async fn seat_view(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<hull_core::SeatView, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let mut seat = self
            .store_call(move |store| {
                let mut seat = store.seat_view(project, seat)?;
                flag_unavailable_models(
                    &store,
                    &registry,
                    project,
                    std::slice::from_mut(&mut seat),
                )?;
                Ok(seat)
            })
            .await?;
        self.fill_background_runs(project, std::slice::from_mut(&mut seat));
        Ok(seat)
    }

    /// Reads the unsent composer state saved for a seat without starting work.
    pub async fn composer_draft(
        &self,
        seat: SeatId,
    ) -> Result<Option<ComposerDraft>, RuntimeError> {
        self.store_call(move |store| store.composer_draft(seat))
            .await
    }

    /// Chats with a reply the user has not seen. A request held only by this process, such as a
    /// running command, keeps its chat from being done.
    ///
    /// # Errors
    /// Returns an error if the read fails.
    pub async fn unread_chats(&self) -> Result<Vec<hull_core::UnreadChat>, RuntimeError> {
        let mut chats = self.store_call(|store| store.unread_chats()).await?;
        for chat in &mut chats {
            chat.done = chat.done
                && !self.seat_is_busy((chat.project, chat.seat))?
                && !self.inner.shell_tasks.seat_waiting(chat.seat);
        }
        Ok(chats)
    }

    /// The user has seen this seat's chat.
    ///
    /// # Errors
    /// Returns an error if the write fails.
    pub async fn mark_chat_seen(&self, seat: SeatId) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.mark_chat_seen(seat))
            .await
    }

    /// Saves the unsent composer state for a seat without changing its transcript or work.
    pub async fn save_composer_draft(
        &self,
        seat: SeatId,
        draft: ComposerDraft,
    ) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.save_composer_draft(seat, &draft))
            .await
    }

    /// Clears an old submitted draft only when no newer composer state replaced it.
    pub async fn clear_composer_draft_if_matches(
        &self,
        seat: SeatId,
        expected: ComposerDraft,
    ) -> Result<bool, RuntimeError> {
        self.store_call(move |store| store.clear_composer_draft_if_matches(seat, &expected))
            .await
    }

    /// Imports drafts that earlier versions saved in preferences, keeping any newer saved draft.
    pub async fn import_legacy_composer_drafts(
        &self,
        drafts: Vec<(SeatId, ComposerDraft)>,
    ) -> Result<(), RuntimeError> {
        self.store_call(move |store| store.import_legacy_composer_drafts(&drafts))
            .await
    }

    /// Sets a seat's persistent role prompt, or clears it with `None` so the seat inherits only
    /// Hull and project instructions. Takes effect on the seat's next run.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] for a blank or oversized prompt, a missing seat or a
    /// persistence failure.
    pub async fn set_seat_role_prompt(
        &self,
        project: ProjectId,
        seat: SeatId,
        role_prompt: Option<String>,
    ) -> Result<(), RuntimeError> {
        self.store_change_with_team_definition(project, Some(project), None, move |store| {
            store.set_seat_role_prompt(project, seat, role_prompt, None)
        })
        .await
    }

    /// Reads a seat's persistent role prompt. `None` means the seat has none.
    ///
    /// # Errors
    /// Returns [`RuntimeError::Store`] if the seat is missing or the read fails.
    pub async fn seat_role_prompt(
        &self,
        project: ProjectId,
        seat: SeatId,
    ) -> Result<Option<String>, RuntimeError> {
        self.store_call(move |store| store.seat_role_prompt(Some(project), seat))
            .await
    }

    /// Persists a seat's current transcript position as the beginning of fresh provider context.
    /// `None` selects the project-free Hull lead.
    ///
    /// # Errors
    /// Returns an error when the seat cannot accept user operations or persisted state is invalid.
    pub async fn clear_transcript_context(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<(), RuntimeError> {
        let _operation = self.begin_public_operation()?;
        self.store_change(project, None, move |store| {
            store.clear_transcript_context(project, seat)
        })
        .await
        .map_err(|error| match error {
            RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Run(
                hull_store::RunErrorKind::InvalidTransition,
            ))) => RuntimeError::ContextClearWhileRunActive,
            error => error,
        })?;
        self.invalidate_context_usage(seat);
        self.end_hook_session(seat);
        self.discard_side_replies(|key| key == (project, seat));
        Ok(())
    }

    /// Ends a seat's chat at `message`. The next turn reads the chat as it stood there, also
    /// after a restart, and other seats are untouched. A user message is left out of the chat
    /// and returned so the caller can put it back in the composer; an agent reply is kept.
    /// Nothing is sent or run, and files or other actions already taken stay in effect.
    /// `None` selects the project-free Hull lead.
    ///
    /// # Errors
    /// Returns [`RuntimeError::RewindWhileRunActive`] while the seat has an active run, and a
    /// Store error when `message` is not a user message or agent reply in the seat's chat.
    pub async fn rewind_chat(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
        message: hull_core::MessageId,
    ) -> Result<Option<Message>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let rewound = self
            .store_change(project, None, move |store| {
                store.rewind_chat(project, seat, message)
            })
            .await
            .map_err(|error| match error {
                RuntimeError::Store(RuntimeStoreFailure(hull_store::StoreError::Run(
                    hull_store::RunErrorKind::InvalidTransition,
                ))) => RuntimeError::RewindWhileRunActive,
                error => error,
            })?;
        self.invalidate_context_usage(seat);
        self.discard_side_replies(|key| key == (project, seat));
        Ok(rewound)
    }

    /// Lists a seat's runs newest first. `None` selects the project-free Hull lead.
    ///
    /// Each task input is attached only to its oldest run, so retries do not duplicate the prompt
    /// when consumers prepend older runs. The returned run IDs use the existing per-run
    /// [`Runtime::transcript_content_page`] cursor and paging contract.
    ///
    /// # Errors
    /// Returns an error if the project/seat is absent or saved run data is malformed.
    pub async fn seat_transcript_runs(
        &self,
        project: Option<ProjectId>,
        seat: SeatId,
    ) -> Result<Vec<SeatTranscriptRun>, RuntimeError> {
        let sources = self
            .store_call(move |store| store.seat_transcript_run_sources(project, seat))
            .await?;
        let mut seen_tasks = std::collections::HashSet::new();
        let mut runs = Vec::with_capacity(sources.len());
        for source in sources {
            let user_messages = if source.task.is_some_and(|task| seen_tasks.insert(task)) {
                source.input.map_or_default(|input| {
                    input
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
                error: source.error,
                task: source.task,
                user_messages,
                started_at: source.started_at,
                fresh_start: source.fresh_start,
                shell_completion_source: source.shell_completion_source,
            });
        }
        runs.reverse();
        Ok(runs)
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
            initial_model: None,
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
        self.store_call(move |store| {
            let mut page = store.transcript_page(project, run, after, limit, max_bytes)?;
            // A continuation run opens with its answer, at sequence 1.
            if let Some(block) = page.blocks.first_mut()
                && block.sequence == 1
                && let Some(context) = store.answer_context_for_run(run)?
            {
                restore_answer_display(&mut block.message, &context);
            }
            Ok(page)
        })
        .await
    }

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
        let page = self.seat_view_page(project, None, limit).await?;
        if page.next_cursor.is_some() {
            return Err(RuntimeError::from_store(hull_store::StoreError::Read(
                hull_store::ReadErrorKind::LimitExceeded,
            )));
        }
        Ok(page.snapshot)
    }

    pub async fn seat_view_page(
        &self,
        project: ProjectId,
        after: Option<hull_core::ProjectSeatCursor>,
        limit: usize,
    ) -> Result<hull_core::SeatViewPage, RuntimeError> {
        let registry = self.route_registry_snapshot()?;
        let mut page = self
            .store_call(move |store| {
                let mut page = store.seat_view_page(project, after, limit)?;
                flag_unavailable_models(&store, &registry, project, &mut page.snapshot.seats)?;
                Ok(page)
            })
            .await?;
        self.fill_background_runs(project, &mut page.snapshot.seats);
        Ok(page)
    }

    fn fill_background_runs(&self, project: ProjectId, seats: &mut [hull_core::SeatView]) {
        for seat in seats {
            seat.background_run = self.background_run(Some(project), seat.seat);
        }
    }
}

/// Answers saved before beta.74 carry no display text or sender. The context of the wake that
/// started their run says what the person saw; the model input stays as saved.
fn restore_answer_display(message: &mut Message, context: &str) {
    let saved = message.role() == Role::User
        && message.display_text().is_none()
        && message.sender_label().is_none()
        && matches!(message.content(), [hull_core::ContentBlock::Text { text }]
            if text.ends_with(&format!("\n{context}")));
    if !saved {
        return;
    }
    let shown = Message::continuation(message.id(), context);
    let Some(display) = shown.display_text() else {
        return;
    };
    let mut restored = message.clone().with_display_text(display.to_owned());
    if let Some(label) = shown.sender_label() {
        restored = restored.with_sender_label(label.to_owned());
    }
    *message = restored;
}

/// Marks an idle seat with waiting messages whose model cannot be reached.
fn flag_unavailable_models(
    store: &hull_store::Store,
    registry: &crate::RouteRegistry,
    project: ProjectId,
    seats: &mut [hull_core::SeatView],
) -> Result<(), hull_store::StoreError> {
    if registry.host_settings.is_none() {
        return Ok(());
    }
    let waiting: std::collections::HashSet<_> = store
        .pending_messages(Some(project))?
        .iter()
        .map(|message| message.seat)
        .collect();
    for seat in seats {
        if seat.execution == hull_core::ExecutionState::Idle
            && waiting.contains(&seat.seat)
            && crate::seat_model::resolve_target_route(
                registry,
                store
                    .seat_model_selection(Some(project), seat.seat)?
                    .current
                    .as_ref(),
            )
            .is_err()
        {
            seat.attention = hull_core::SeatAttention::NeedsAttention {
                reason: hull_core::AttentionReason::ModelUnavailable,
            };
        }
    }
    Ok(())
}

#[cfg(test)]
mod answer_display_tests {
    use super::*;
    use hull_core::{ContentBlock, DecisionResponsePayload, DecisionValue, MessageId, Role};

    #[test]
    fn inbox_answers_keep_their_source_and_note() {
        for (source, sender) in [
            ("manual", None),
            ("away", Some("Hull, while you were away")),
        ] {
            let context = serde_json::json!({
                "source": source,
                "response": DecisionResponsePayload::Choose {
                    value: DecisionValue::Text("North".into()),
                },
                "note": "Shortest route",
            })
            .to_string();
            let message = Message::continuation(MessageId::new(), &context);
            assert_eq!(message.display_text(), Some("North\n\nShortest route"));
            assert_eq!(message.sender_label(), sender);

            let [ContentBlock::Text { text }] = message.content() else {
                panic!("expected text");
            };
            let mut earlier = Message::from_text(Role::User, text);
            restore_answer_display(&mut earlier, &context);
            assert_eq!(earlier.display_text(), message.display_text());
            assert_eq!(earlier.sender_label(), sender);
            assert_eq!(earlier.content(), message.content());
        }
    }
}
