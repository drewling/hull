use gpui::Context;
use hull_core::{RunId, ViewAvailability};

use super::{
    ControlPresentation, PendingSentDraft, SeatView, SeatViewTarget, unknown_run_blocks_send,
};

impl SeatView {
    pub(super) fn send_message(&mut self, cx: &mut Context<Self>) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let message = submitted_draft.trim().to_owned();
        if message.is_empty() || self.composer_sending || self.voice.state.is_active() {
            return;
        }
        if unknown_run_blocks_send(&self.seat.current_run) {
            cx.notify();
            return;
        }
        let model_picker = self.model_picker.read(cx);
        let model_blocker = model_picker
            .submission_blocker()
            .or_else(|| model_picker.first_load_blocker());
        if let Some(reason) = model_blocker {
            self.composer_error = Some(reason.to_owned());
            cx.notify();
            return;
        }
        if matches!(self.seat.current_task, ViewAvailability::Available(Some(_)))
            && self.control != ControlPresentation::YouHaveControl
        {
            return;
        }
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft);
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let seat = self.seat.clone();
        let target = self.target;
        let submitted_run = run;
        let window_handle = self.window_handle;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let result = data.send_seat_message(seat, message, submitted_run).await;
            let _ = window_handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.target != target {
                        return;
                    }
                    this.apply_send_result(result, submitted_run, cx);
                });
            });
        }));
        cx.notify();
    }

    pub(super) fn record_pending_sent_draft(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        text: String,
    ) {
        self.composer_send_generation = self.composer_send_generation.wrapping_add(1);
        self.pending_sent_draft = Some(PendingSentDraft {
            target,
            run,
            text,
            voice_revision: self.voice_revision,
            send_generation: self.composer_send_generation,
        });
    }

    pub(super) fn apply_send_result(
        &mut self,
        result: Result<crate::shell::runtime_data::SeatMessageResult, String>,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.composer_sending = false;
        match result {
            Ok(crate::shell::runtime_data::SeatMessageResult::Started(started)) => {
                if let Some(pending) = self
                    .pending_sent_draft
                    .as_mut()
                    .filter(|pending| pending.run == run)
                {
                    pending.run = started.run;
                }
                self.attach_started_run(started, None, cx);
            }
            Ok(crate::shell::runtime_data::SeatMessageResult::Compacted) => {
                self.discard_pending_sent_draft(run);
                self.composer_notice = Some(
                    "Context compacted. Future responses will use the saved summary.".to_owned(),
                );
            }
            Ok(crate::shell::runtime_data::SeatMessageResult::Held) => {
                self.discard_pending_sent_draft(run);
                self.composer_error =
                    Some("Message saved and waiting for delivery to resume.".to_owned());
            }
            Err(error) => {
                self.discard_pending_sent_draft(run);
                self.composer_error = Some(error);
            }
        }
        cx.notify();
    }

    fn discard_pending_sent_draft(&mut self, run: RunId) {
        if self
            .pending_sent_draft
            .as_ref()
            .is_some_and(|pending| pending.run == run)
        {
            self.pending_sent_draft = None;
        }
    }

    pub(super) fn clear_submitted_draft(&self, pending: &PendingSentDraft, cx: &mut Context<Self>) {
        if self.target != pending.target
            || self.composer_send_generation != pending.send_generation
            || self.voice_revision != pending.voice_revision
            || self.voice.state.is_active()
            || self.editor.read(cx).value().as_str() != pending.text
        {
            return;
        }

        let entity = cx.entity();
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let pending = pending.clone();
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                let text_matches = editor.update(cx, |editor, editor_cx| {
                    gpui::EntityInputHandler::marked_text_range(editor, window, editor_cx).is_none()
                        && editor.value().as_str() == pending.text
                });
                if !text_matches {
                    return;
                }

                let can_clear = entity.update(cx, |view, _| {
                    view.target == pending.target
                        && view.composer_send_generation == pending.send_generation
                        && view.voice_revision == pending.voice_revision
                        && !view.voice.state.is_active()
                });
                if can_clear {
                    entity.update(cx, |view, _| view.clear_voice_draft_after_completion());
                    editor.update(cx, |editor, editor_cx| {
                        editor.set_value(String::new(), window, editor_cx);
                    });
                }
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Seat composer window was unavailable after run completion");
            }
        });
    }

    fn clear_voice_draft_after_completion(&mut self) {
        self.voice.state = crate::voice_capture::VoiceState::Idle;
        self.voice.context = None;
        self.voice.reset_draft();
    }
}
