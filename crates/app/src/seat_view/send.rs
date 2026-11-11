use gpui::Context;
use hull_core::RunId;

use super::{PendingSentDraft, SeatView, SeatViewTarget, unknown_run_blocks_send};

impl SeatView {
    pub(super) fn send_message(&mut self, cx: &mut Context<Self>) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let message = submitted_draft.trim().to_owned();
        if message.is_empty() || self.composer_sending || self.dictation_active(cx) {
            return;
        }
        if unknown_run_blocks_send(&self.current_run) {
            cx.notify();
            return;
        }
        if let Some(picker) = &self.model_picker {
            let picker = picker.read(cx);
            if let Some(reason) = picker
                .submission_blocker()
                .or_else(|| picker.first_load_blocker())
            {
                self.composer_error = Some(reason.to_owned());
                cx.notify();
                return;
            }
        }
        if self
            .provider_recovery
            .as_ref()
            .is_some_and(|recovery| recovery.blocks_send)
        {
            return;
        }
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft);
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let project_seat = self.project_seat.clone();
        let target = self.target;
        let submitted_run = run;
        let window_handle = self.window_handle;
        let retained_view = cx.entity();
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let _retained_view = retained_view;
            let result = data
                .send_seat_message(target, project_seat, message, submitted_run)
                .await;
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
            send_generation: self.composer_send_generation,
        });
    }

    pub(super) fn apply_send_result(
        &mut self,
        result: Result<crate::runtime_data::SeatMessageResult, String>,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.composer_sending = false;
        match result {
            Ok(crate::runtime_data::SeatMessageResult::Started(started)) => {
                if let Some(pending) = self
                    .pending_sent_draft
                    .as_mut()
                    .filter(|pending| pending.run == run)
                {
                    pending.run = started.run;
                }
                self.attach_started_run(started, None, cx);
            }
            Ok(crate::runtime_data::SeatMessageResult::Compacted) => {
                self.complete_pending_sent_draft(run, cx);
                self.composer_notice = Some(
                    "Context compacted. Future responses will use the saved summary.".to_owned(),
                );
            }
            Ok(crate::runtime_data::SeatMessageResult::Cleared) => {
                self.complete_pending_sent_draft(run, cx);
                self.composer_notice =
                    Some("Context cleared. Transcript history and work are unchanged.".to_owned());
            }
            Err(error) => {
                self.discard_pending_sent_draft(run);
                self.composer_error = Some(error);
            }
        }
        cx.notify();
    }

    fn complete_pending_sent_draft(&mut self, run: RunId, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_sent_draft.take() {
            if pending.run == run {
                self.clear_submitted_draft(&pending, cx);
            } else {
                self.pending_sent_draft = Some(pending);
            }
        }
    }

    pub(super) fn discard_pending_sent_draft(&mut self, run: RunId) {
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
            || self.dictation_active(cx)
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

                let can_clear = entity.update(cx, |view, cx| {
                    view.target == pending.target
                        && view.composer_send_generation == pending.send_generation
                        && !view.dictation_active(cx)
                        && (view.data.data_dir().is_none() || match crate::voice_preferences::load_seat_composer_draft(
                            &view.draft_preferences_path,
                            view.data.data_dir(),
                            pending.target.project,
                            pending.target.seat,
                        ) {
                            Ok(saved) => saved.as_deref() == Some(pending.text.as_str()),
                            Err(error) => {
                                tracing::warn!(%error, "Could not check the submitted draft before clearing");
                                false
                            }
                        })
                });
                if can_clear {
                    editor.update(cx, |editor, editor_cx| {
                        editor.set_value(String::new(), window, editor_cx);
                        editor_cx.emit(gpui_component::input::InputEvent::Change);
                    });
                }
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Seat composer window was unavailable after run completion");
            }
        });
    }
}
