use std::sync::Arc;

use crate::toast_stack::ToastWindowExt as _;
use gpui::{Context, Window, div, prelude::*};
use gpui_kit::TestSupportExt as _;
use hull_core::RunId;

use crate::runtime_data::{AttachmentContent, PendingAttachment};

use super::{MAX_FAILED_DRAFTS, PendingSentDraft, SeatView, SeatViewTarget};

pub(super) enum SendBlocker<'a> {
    ComposerError(&'static str),
    Silent(&'a str),
}

impl SeatView {
    pub(super) fn send_blocker<'a>(&'a self, cx: &Context<Self>) -> Option<SendBlocker<'a>> {
        if self.effort_task.is_some() {
            return Some(SendBlocker::Silent(
                "Wait for reasoning effort to finish saving",
            ));
        }
        if self.host_mcp_project.is_some_and(|project| {
            !self
                .host_project_choices
                .iter()
                .any(|(id, _)| *id == project)
        }) {
            return Some(SendBlocker::ComposerError(
                "Choose an available project or select No project.",
            ));
        }
        if self.transcript.read(cx).is_hull_history_unresolved() {
            return Some(SendBlocker::Silent("Load Hull chat history before sending"));
        }
        if let Some(reason) = self.schedule_block_reason().or_else(|| {
            let picker = self.model_picker.as_ref()?.read(cx);
            picker
                .submission_blocker()
                .or_else(|| picker.first_load_blocker())
        }) {
            return Some(SendBlocker::ComposerError(reason));
        }
        self.provider_recovery
            .as_ref()
            .filter(|_| self.provider_recovery_blocks_send_now(cx))
            .map(|recovery| SendBlocker::Silent(recovery.message.as_str()))
    }

    pub(super) fn send_message(&mut self, cx: &mut Context<Self>) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let attachment = self
            .data
            .composer_attachments()
            .get(self.target.project, self.target.seat);
        let message = submitted_draft.trim().to_owned();
        if (message.is_empty() && attachment.is_none())
            || self.attachment_task.is_some()
            || self.composer_sending
            || self.dictation_active(cx)
        {
            return;
        }
        if let Some(blocker) = self.send_blocker(cx) {
            if let SendBlocker::ComposerError(reason) = blocker {
                self.composer_error = Some(reason.to_owned());
                cx.notify();
            }
            return;
        }
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft, attachment.clone());
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let attachment_drafts = data.composer_attachments().clone();
        let project_seat = self.project_seat.clone();
        let host_mcp_project = self.host_mcp_project;
        let target = self.target;
        let schedule = self.project_lead == Some(true) && self.schedule_selected;
        let submitted_run = run;
        let window_handle = self.window_handle;
        self.message_task = Some(cx.spawn(async move |this, cx| {
            let block = match attachment.as_deref() {
                Some(PendingAttachment {
                    contents: AttachmentContent::Image { media_type, bytes },
                    ..
                }) => data
                    .write_image_attachment(bytes.clone(), media_type.clone())
                    .await
                    .map(|artifact| Some(hull_core::ContentBlock::Image { artifact })),
                Some(PendingAttachment {
                    display_name,
                    contents: AttachmentContent::File(bytes),
                }) => data
                    .write_file_attachment(bytes.clone())
                    .await
                    .map(|artifact| {
                        Some(hull_core::ContentBlock::File {
                            artifact,
                            name: display_name.clone(),
                        })
                    }),
                None => Ok(None),
            };
            let result = match (block, schedule, project_seat) {
                (Err(error), _, _) => Err(error),
                (Ok(block), true, Some((project, _))) => project
                    .send_routine_intent_to_lead(
                        message,
                        None,
                        Some(target.seat),
                        submitted_run,
                        block,
                    )
                    .await
                    .map(|(_, result)| result),
                (Ok(_), true, None) => Err(
                    "The project lead is unavailable. Keep this draft and try again.".to_owned(),
                ),
                (Ok(block), false, project_seat) => {
                    data.send_seat_message(
                        target,
                        project_seat,
                        message,
                        submitted_run,
                        block,
                        host_mcp_project,
                    )
                    .await
                }
            };
            if result.is_ok()
                && let Some(attachment) = attachment.as_ref()
            {
                attachment_drafts.remove_if_matches(target.project, target.seat, attachment);
            }
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    // The view may have been released before the window.
                    this.update(cx, |this, cx| {
                        if this.target != target {
                            return;
                        }
                        this.apply_send_result(result, submitted_run, window, cx);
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
        self.latest_submitted_run = Some(run);
        self.pending_sent_drafts.push(PendingSentDraft {
            target,
            run,
            text,
            attachment,
            schedule: self.project_lead == Some(true) && self.schedule_selected,
            host_mcp_project: self.host_mcp_project,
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
        // RunId::new uses process-ordered UUIDv7, so failure order follows submission order.
        self.failed_sent_drafts
            .sort_by_key(|(draft, _)| draft.run.as_uuid().as_u128());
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_sending = false;
        match result {
            Ok(crate::runtime_data::SeatMessageResult::Started(started)) => {
                if let Some(pending) = self
                    .pending_sent_drafts
                    .iter()
                    .find(|pending| pending.run == run)
                {
                    let pending = pending.clone();
                    if self.host_mcp_project == pending.host_mcp_project {
                        self.host_mcp_project = None;
                    }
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
                let message = "Context cleared. Transcript history and work are unchanged.";
                window.push_toast(
                    crate::toast_stack::Notice::default()
                        .id1::<Self>("context-cleared")
                        .top()
                        .content(move || {
                            div()
                                .id("context-cleared-message")
                                .role(gpui::Role::Status)
                                .aria_label(message)
                                .child(message)
                                .test_support()
                                .into_any_element()
                        }),
                    cx,
                );
            }
            Err(error) => {
                self.pending_sent_drafts
                    .retain(|pending| pending.run != run);
                self.composer_error = Some(error);
                if self.host_mcp_project.is_some() {
                    self.refresh_host_project_choices(cx);
                }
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
    }

    pub(super) fn clear_submitted_draft(&self, pending: &PendingSentDraft, cx: &mut Context<Self>) {
        if self.target != pending.target
            || self.latest_submitted_run != Some(pending.run)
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
                        && view.latest_submitted_run == Some(pending.run)
                        && view.schedule_selected == pending.schedule
                        && !view.dictation_active(cx)
                });
                if can_clear {
                    let persisted = entity.update(cx, |view, cx| {
                        if !view.persist_draft("", cx) {
                            return false;
                        }
                        view.schedule_selected = false;
                        cx.notify();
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
