use std::sync::Arc;

use gpui::Context;
use hull_core::RunId;

use crate::runtime_data::{AttachmentContent, PendingAttachment};

use super::{MAX_FAILED_DRAFTS, PendingSentDraft, SeatView, SeatViewTarget};

impl SeatView {
    pub(super) fn send_message(&mut self, cx: &mut Context<Self>) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let attachment = self
            .data
            .composer_attachments()
            .get(self.target.project, self.target.seat);
        self.attachment = attachment.clone();
        let message =
            super::attachment::message_with_attachment(&submitted_draft, attachment.as_deref());
        let image_attached = attachment.as_ref().is_some_and(|attachment| {
            matches!(&attachment.contents, AttachmentContent::Image { .. })
        });
        if (message.trim().is_empty() && !image_attached)
            || self.attachment_task.is_some()
            || self.composer_sending
            || self.dictation_active(cx)
            || self.transcript.read(cx).is_hull_history_unresolved()
        {
            return;
        }
        if image_attached && self.project_lead == Some(true) && self.schedule_selected {
            self.composer_error = Some("Images cannot be attached to scheduled work.".to_owned());
            cx.notify();
            return;
        }
        if let Some(reason) = self.schedule_block_reason() {
            self.composer_error = Some(reason.to_owned());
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
        if self.provider_recovery_blocks_send_now(cx) {
            return;
        }
        self.attachment_error = None;
        self.attachment_error_retry = false;
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft, attachment.clone());
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let attachment_drafts = data.composer_attachments().clone();
        let project_seat = self.project_seat.clone();
        let target = self.target;
        let schedule = self.project_lead == Some(true) && self.schedule_selected;
        let submitted_run = run;
        let window_handle = self.window_handle;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let result = if schedule {
                match project_seat {
                    Some((project, _)) => project
                        .send_routine_intent_to_lead(
                            message,
                            None,
                            Some(target.seat),
                            submitted_run,
                        )
                        .await
                        .map(|(_, result)| result),
                    None => Err(
                        "The project lead is unavailable. Keep this draft and try again."
                            .to_owned(),
                    ),
                }
            } else {
                let image = match attachment.as_deref().map(|attachment| &attachment.contents) {
                    Some(AttachmentContent::Image { media_type, bytes }) => data
                        .write_image_attachment(bytes.clone(), media_type.clone())
                        .await
                        .map(Some),
                    _ => Ok(None),
                };
                match image {
                    Ok(image) => {
                        data.send_seat_message(target, project_seat, message, submitted_run, image)
                            .await
                    }
                    Err(error) => Err(error),
                }
            };
            if result.is_ok()
                && let Some(attachment) = attachment.as_ref()
            {
                attachment_drafts.remove_if_matches(target.project, target.seat, attachment);
            }
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, _, cx| {
                    // The view may have been released before the window.
                    this.update(cx, |this, cx| {
                        if this.target != target {
                            return;
                        }
                        this.apply_send_result(result, submitted_run, cx);
                    })
                    .ok();
                })
                .ok();
        }));
        cx.notify();
    }

    pub(super) fn record_pending_sent_draft(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        text: String,
        attachment: Option<Arc<PendingAttachment>>,
    ) {
        self.composer_send_generation = self.composer_send_generation.wrapping_add(1);
        self.pending_sent_drafts.push(PendingSentDraft {
            target,
            run,
            text,
            attachment,
            schedule: self.project_lead == Some(true) && self.schedule_selected,
            send_generation: self.composer_send_generation,
            previous_failures: self
                .failed_sent_drafts
                .iter()
                .map(|(draft, _)| draft.run)
                .collect(),
        });
    }

    pub(super) fn record_failed_sent_draft(
        &mut self,
        run: RunId,
        failure: String,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .pending_sent_drafts
            .iter()
            .position(|pending| pending.run == run)
        else {
            return;
        };
        let draft = self.pending_sent_drafts.remove(index);
        self.failed_sent_drafts.push((draft, failure));
        self.failed_sent_drafts
            .sort_by_key(|(draft, _)| draft.send_generation);
        if self.failed_sent_drafts.len() > MAX_FAILED_DRAFTS {
            self.failed_sent_drafts.remove(0);
            self.composer_notice =
                Some("Earlier failed messages remain in the transcript.".to_owned());
        }
        let shown = self.failed_sent_drafts.first().map(|(draft, _)| draft.run);
        self.transcript.update(cx, |transcript, cx| {
            transcript.live_failure = shown;
            cx.notify();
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
                    .pending_sent_drafts
                    .iter_mut()
                    .find(|pending| pending.run == run)
                {
                    pending.run = started.run;
                    let pending = pending.clone();
                    self.clear_submitted_draft(&pending, cx);
                    self.clear_submitted_attachment(&pending);
                }
                self.attach_started_run(started, None, cx);
            }
            Ok(crate::runtime_data::SeatMessageResult::Compacted) => {
                self.complete_pending_sent_draft(run, cx);
                self.composer_notice = None;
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
        if let Some(index) = self
            .pending_sent_drafts
            .iter()
            .position(|pending| pending.run == run)
        {
            let pending = self.pending_sent_drafts.remove(index);
            self.clear_submitted_draft(&pending, cx);
            self.clear_submitted_attachment(&pending);
        }
    }

    fn clear_submitted_attachment(&mut self, pending: &PendingSentDraft) {
        let Some(attachment) = pending.attachment.as_ref() else {
            return;
        };
        self.data.composer_attachments().remove_if_matches(
            pending.target.project,
            pending.target.seat,
            attachment,
        );
        if self.target == pending.target
            && self
                .attachment
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, attachment))
        {
            self.attachment = None;
            self.attachment_error = None;
        }
    }

    fn discard_pending_sent_draft(&mut self, run: RunId) {
        self.pending_sent_drafts
            .retain(|pending| pending.run != run);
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
                        && view.schedule_selected == pending.schedule
                        && !view.dictation_active(cx)
                });
                if can_clear {
                    let persisted = entity.update(cx, |view, cx| {
                        if !view.persist_draft("", cx) {
                            return false;
                        }
                        if view.schedule_selected == pending.schedule {
                            view.schedule_selected = false;
                            cx.notify();
                        }
                        true
                    });
                    if persisted {
                        editor.update(cx, |editor, editor_cx| {
                            editor.set_value(String::new(), window, editor_cx);
                        });
                    }
                }
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Seat composer window was unavailable after run completion");
            }
        });
    }
}
