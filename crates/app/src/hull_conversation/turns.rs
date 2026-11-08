#[allow(clippy::wildcard_imports)]
use super::*;

impl HullConversationView {
    pub(super) fn start_stream(
        &mut self,
        command: CommandId,
        mut events: tokio::sync::broadcast::Receiver<HostConversationStreamEvent>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let controller = self.controller.clone();
        let weak = cx.entity().downgrade();
        let _ = self.stream_task.replace(cx.spawn(async move |this, cx| {
            let mut backoff = Duration::from_secs(1);
            let mut receiver_closed = false;
            loop {
                if !stream_is_relevant(&weak, cx, command, generation) {
                    break;
                }
                let backoff_timer = cx.background_executor().timer(backoff);
                let disposition = tokio::select! {
                    event = events.recv(), if !receiver_closed => match event {
                        Ok(event) if event.command_id == command => {
                            this
                                .update(cx, |this, cx| {
                                    this.apply_stream_event(command, generation, event, cx)
                                })
                                .unwrap_or(StreamDisposition::Continue)
                        }
                        Ok(_) => StreamDisposition::Continue,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamDisposition::Reconcile
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            receiver_closed = true;
                            mark_stream_reconciling(&weak, cx, command, generation);
                            StreamDisposition::Reconcile
                        }
                    },
                    () = backoff_timer => {
                        if stream_needs_reconciliation(&weak, cx, command, generation) {
                            StreamDisposition::Reconcile
                        } else {
                            StreamDisposition::Timer
                        }
                    }
                };
                match disposition {
                    StreamDisposition::Settled => break,
                    StreamDisposition::Continue => {}
                    StreamDisposition::Timer => backoff = Duration::from_secs(1),
                    StreamDisposition::Reconcile => {
                        match reconcile_stream(&weak, &controller, command, generation, cx).await {
                            ReconcileResult::Settled => break,
                            ReconcileResult::Pending | ReconcileResult::Unavailable => {
                                backoff = (backoff * 2).min(Duration::from_secs(8));
                            }
                        }
                    }
                }
            }
        }));
    }

    pub(super) fn apply_stream_event(
        &mut self,
        command: CommandId,
        generation: u64,
        event: HostConversationStreamEvent,
        cx: &mut Context<Self>,
    ) -> StreamDisposition {
        if self.streaming_command != Some(command) || self.stream_generation != generation {
            return StreamDisposition::Continue;
        }

        let sequence = event.sequence;
        match event.update {
            HostConversationStreamUpdate::TurnSettled(turn) if turn.command_id == command => {
                self.stream_sequence = self.stream_sequence.max(sequence);
                self.accept_settled_turn(command, turn, cx);
                cx.notify();
                StreamDisposition::Settled
            }
            HostConversationStreamUpdate::TurnSettled(_) => StreamDisposition::Continue,
            HostConversationStreamUpdate::ReconcileRequired => {
                self.stream_reconciling = Some(command);
                self.streaming_text.clear();
                self.refresh_turn_row(command);
                cx.notify();
                StreamDisposition::Reconcile
            }
            HostConversationStreamUpdate::TextDelta(_)
                if self.stream_reconciling == Some(command) || sequence <= self.stream_sequence =>
            {
                StreamDisposition::Continue
            }
            HostConversationStreamUpdate::TextDelta(_)
                if sequence != self.stream_sequence.saturating_add(1) =>
            {
                self.stream_reconciling = Some(command);
                self.streaming_text.clear();
                self.refresh_turn_row(command);
                cx.notify();
                StreamDisposition::Reconcile
            }
            HostConversationStreamUpdate::TextDelta(text) => {
                self.stream_sequence = sequence;
                self.streaming_text.push_str(&text);
                self.refresh_turn_row(command);
                cx.notify();
                StreamDisposition::Continue
            }
        }
    }

    pub(super) fn accept_settled_turn(
        &mut self,
        command: CommandId,
        turn: HostConversationTurn,
        cx: &mut Context<Self>,
    ) {
        if turn.command_id != command {
            return;
        }
        let completed = turn.state == HostConversationTurnState::Completed;
        if completed {
            self.apply_completed_turn_effects(command);
            self.submitted_draft = None;
            self.local_errors.remove(&command);
        }
        self.send_completed_for = None;
        if self.stream_reconciling == Some(command) {
            self.stream_reconciling = None;
        }
        self.stream_unavailable.remove(&command);
        if completed {
            self.partial_text.remove(&command);
        } else if !self.streaming_text.is_empty() {
            self.partial_text
                .insert(command, std::mem::take(&mut self.streaming_text));
        }
        self.replace_turn(turn);
        if self.streaming_command == Some(command) {
            if let Some(state) = cx.try_global::<crate::quit_warning::QuitWarningState>() {
                state.set_response_active(false);
            }
            self.streaming_command = None;
            self.stream_sequence = 0;
            self.stop_requested_for = None;
            self.stop_failure_for = None;
        }
    }

    pub(super) fn apply_completed_turn_effects(&mut self, command: CommandId) {
        if self.completion_effects_for == Some(command) {
            return;
        }
        self.completion_effects_for = Some(command);
        if !self.active {
            self.unread = true;
        }
    }

    pub(super) fn apply_history_action(
        &mut self,
        command: CommandId,
        generation: u64,
        action: HistoryAction,
        cx: &mut Context<Self>,
    ) -> ReconcileResult {
        match action {
            HistoryAction::Poll(turn) => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.stream_unavailable.remove(&command);
                    self.replace_turn(turn);
                    cx.notify();
                }
                ReconcileResult::Pending
            }
            HistoryAction::Replace(turn) => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.accept_settled_turn(command, turn, cx);
                    cx.notify();
                }
                ReconcileResult::Settled
            }
            HistoryAction::Missing => {
                if self.streaming_command != Some(command) || self.stream_generation != generation {
                    return ReconcileResult::Settled;
                }
                self.stream_unavailable.insert(command);
                self.refresh_turn_row(command);
                cx.notify();
                ReconcileResult::Unavailable
            }
            HistoryAction::ShowUnavailable => {
                if self.streaming_command == Some(command) && self.stream_generation == generation {
                    self.stream_unavailable.insert(command);
                    self.refresh_turn_row(command);
                    cx.notify();
                }
                ReconcileResult::Unavailable
            }
        }
    }

    pub(super) fn unadmitted_recovery_text(
        &self,
        command: CommandId,
        generation: u64,
    ) -> Option<String> {
        if self.streaming_command != Some(command)
            || self.stream_generation != generation
            || self.send_completed_for != Some(command)
            || !self.local_errors.contains_key(&command)
            || self.partial_text.contains_key(&command)
            || !self.streaming_text.is_empty()
        {
            return None;
        }

        self.submitted_draft.clone()
    }

    pub(super) fn apply_unadmitted_recovery(
        &mut self,
        command: CommandId,
        generation: u64,
        outcome: HostConversationTurnRecovery,
        submitted_draft: &str,
        cx: &mut Context<Self>,
    ) -> ReconcileResult {
        let Some(expected_text) = self.unadmitted_recovery_text(command, generation) else {
            return ReconcileResult::Settled;
        };
        if expected_text != submitted_draft {
            return self.apply_history_action(
                command,
                generation,
                HistoryAction::ShowUnavailable,
                cx,
            );
        }

        match outcome {
            HostConversationTurnRecovery::InsertedFailed(turn) => {
                if turn.command_id != command
                    || turn.state != HostConversationTurnState::Failed
                    || turn.failure.as_deref() != Some(UNADMITTED_TURN_FAILURE)
                {
                    return self.apply_history_action(
                        command,
                        generation,
                        HistoryAction::ShowUnavailable,
                        cx,
                    );
                }
                // The composer was cleared on send. An empty composer gets the message
                // back so the text is never lost. A newer draft is left alone.
                let editor_text = self.editor.read(cx).value().to_string();
                let draft_unchanged = editor_text == submitted_draft || editor_text.is_empty();
                if editor_text.is_empty() {
                    self.restore_composer_text(submitted_draft, cx);
                }
                self.submission_notice = Some(
                    if draft_unchanged {
                        UNADMITTED_SEND_NOTICE
                    } else {
                        CHANGED_DRAFT_NOTICE
                    }
                    .to_owned(),
                );
                self.apply_history_action(command, generation, HistoryAction::Replace(turn), cx)
            }
            HostConversationTurnRecovery::Existing(turn) => {
                let action = if turn.state == HostConversationTurnState::Pending {
                    HistoryAction::Poll(turn)
                } else {
                    HistoryAction::Replace(turn)
                };
                self.apply_history_action(command, generation, action, cx)
            }
        }
    }

    pub(super) fn restore_composer_text(&self, text: &str, cx: &mut Context<Self>) {
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let text = text.to_owned();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                editor.update(cx, |editor, editor_cx| {
                    if editor.value().is_empty() {
                        editor.set_value(text, window, editor_cx);
                    }
                });
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Hull chat window was unavailable while restoring a draft");
            }
        });
    }

    pub(super) fn clear_submitted_draft(
        &self,
        submitted_draft: &str,
        edit_generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self.composer_edit_generation != edit_generation
            || self.editor.read(cx).value().as_str() != submitted_draft
        {
            return;
        }

        let entity = cx.entity();
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let submitted_draft = submitted_draft.to_owned();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                let generation_matches =
                    entity.update(cx, |view, _| view.composer_edit_generation == edit_generation);
                if generation_matches {
                    editor.update(cx, |editor, editor_cx| {
                        let marked_text = gpui::EntityInputHandler::marked_text_range(
                            editor,
                            window,
                            editor_cx,
                        );
                        if marked_text.is_none() && editor.value().as_str() == submitted_draft {
                            editor.set_value(String::new(), window, editor_cx);
                        }
                    });
                }
            });
            match result {
                Ok(()) => {}
                Err(error) => {
                    tracing::warn!(%error, "Hull chat window was unavailable after reply completion");
                }
            }
        });
    }

    pub(super) fn replace_turn(&mut self, turn: HostConversationTurn) {
        let command = turn.command_id;
        let index = self
            .turns
            .iter()
            .position(|existing| existing.command_id == command);
        if let Some(index) = index {
            self.turns[index] = turn;
            self.list.splice(index..index + 1, 1);
        } else {
            self.turns.push(turn);
            self.list
                .splice(self.turns.len() - 1..self.turns.len() - 1, 1);
        }
    }

    pub(super) fn refresh_turn_row(&mut self, command: CommandId) {
        if let Some(index) = self
            .turns
            .iter()
            .position(|turn| turn.command_id == command)
        {
            self.list.splice(index..index + 1, 1);
        }
    }

    pub(super) fn apply_submission(
        &mut self,
        result: Result<HostConversationSubmission, hull_runtime::RuntimeError>,
        command: CommandId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if generation != self.stream_generation {
            return;
        }
        let stop_requested = self.stop_requested_for == Some(command);
        self.send_completed_for = Some(command);
        self.sending = false;
        match result {
            Ok(submission) => {
                let turn = submission.turn;
                self.local_errors.remove(&command);
                if turn.state == HostConversationTurnState::Pending {
                    self.replace_turn(turn);
                } else {
                    self.cancellation = None;
                    self.stop_requested_for = None;
                    self.stop_failure_for = None;
                    self.accept_settled_turn(command, turn, cx);
                }
            }
            Err(error) => {
                self.cancellation = None;
                self.stop_requested_for = None;
                self.stop_failure_for = None;
                let durable_turn = self.turns.iter().find(|turn| turn.command_id == command);
                let completed = durable_turn
                    .is_some_and(|turn| turn.state == HostConversationTurnState::Completed);
                if self.streaming_command != Some(command)
                    || durable_turn
                        .is_some_and(|turn| turn.state != HostConversationTurnState::Pending)
                {
                    // A stream/history terminal is durable authority, even if the send future
                    // reports an error after that terminal has already reached the view. Stale
                    // command results are ignored for the same reason.
                    if completed {
                        self.apply_completed_turn_effects(command);
                    }
                    cx.notify();
                    return;
                }
                if stop_requested {
                    self.stop_failure_for = Some(command);
                }
                if !self.streaming_text.is_empty() {
                    self.partial_text
                        .insert(command, std::mem::take(&mut self.streaming_text));
                }
                self.local_errors.insert(command, error.to_string());
                self.stream_reconciling = Some(command);
                self.refresh_turn_row(command);
            }
        }
        cx.notify();
    }
}
