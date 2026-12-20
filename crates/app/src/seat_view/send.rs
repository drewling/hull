use std::sync::Arc;

use crate::toast_stack::ToastWindowExt as _;
use gpui::{Context, Window, div, prelude::*};
use gpui_kit::TestSupportExt as _;
use hull_core::{RunId, TaskId};

use crate::runtime_data::PendingAttachment;

use super::{MAX_FAILED_DRAFTS, PendingSentDraft, SeatView, SeatViewTarget};

pub(super) enum SendBlocker<'a> {
    ComposerError(&'static str),
    Silent(&'a str),
}

/// A delivered result from Project Home that the next message follows up on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResultFollowUp {
    pub(crate) task: TaskId,
    pub(crate) title: String,
    pub(crate) preview: String,
}

impl ResultFollowUp {
    /// What the seat reads before the user's words, so it answers about this result.
    pub(crate) fn instruction(&self) -> String {
        format!(
            "The user is following up on the result you delivered for task {} (\"{}\"). \
             The start of that result:\n\n{}\n\nAnswer their message in that context.",
            self.task, self.title, self.preview
        )
    }
}

impl SeatView {
    /// Keeps `follow_up` as context for the next message and readies the composer. The draft
    /// stays as it is.
    pub(crate) fn follow_up_on(
        &mut self,
        follow_up: ResultFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.follow_up = Some(follow_up);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn send_blocker<'a>(&'a self, cx: &Context<Self>) -> Option<SendBlocker<'a>> {
        if self.effort_task.is_some() {
            return Some(SendBlocker::Silent(
                "Wait for reasoning effort to finish saving",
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
                .or_else(|| {
                    picker
                        .signed_out_model_with_alternative()
                        .map(|_| "Choose another configured model.")
                })
        }) {
            return Some(SendBlocker::ComposerError(reason));
        }
        self.provider_recovery
            .as_ref()
            .filter(|_| self.provider_recovery_blocks_send_now(cx))
            .map(|recovery| SendBlocker::Silent(recovery.message.as_str()))
    }

    pub(super) fn send_message(&mut self, cx: &mut Context<Self>) {
        self.send_message_with_busy_delivery(false, cx);
    }

    /// Command-Return flips the persisted busy-seat delivery preference for this send only.
    pub(super) fn send_message_with_busy_delivery_override(&mut self, cx: &mut Context<Self>) {
        self.send_message_with_busy_delivery(true, cx);
    }

    fn send_message_with_busy_delivery(
        &mut self,
        alternate_busy_delivery: bool,
        cx: &mut Context<Self>,
    ) {
        let submitted_draft = self.editor.read(cx).value().to_string();
        let attachments = self
            .data
            .composer_attachments()
            .get(self.target.project, self.target.seat);
        let message = submitted_draft.trim().to_owned();
        if (message.is_empty() && attachments.is_empty())
            || self.attachment_task.is_some()
            || self.composer_sending
            || self.dictation_active(cx)
        {
            return;
        }
        if let Some(blocker) = self.send_blocker(cx) {
            if let SendBlocker::ComposerError(reason) = blocker {
                self.composer_error = Some(reason.into());
                cx.notify();
            }
            return;
        }
        // A message is only handed to Runtime once this exact composer state is durable.  The
        // regular background writer may already be working, but this barrier prevents a Store
        // failure from turning an unsaved message into a send that cannot be restored.
        let persisted_draft = self.current_draft(&submitted_draft, cx);
        self.queue_draft(&submitted_draft, cx);
        let run = RunId::new();
        self.record_pending_sent_draft(self.target, run, submitted_draft, attachments.clone(), cx);
        self.composer_sending = true;
        self.composer_error = None;
        self.composer_notice = None;
        let data = self.data.clone();
        let draft_data_dir = data.data_dir().map(std::path::Path::to_path_buf);
        let attachment_drafts = data.composer_attachments().clone();
        let project_seat = self.project_seat.clone();
        let target = self.target;
        let schedule = self.project_lead == Some(true) && self.schedule_selected;
        let steer_busy = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_none_or(|preferences| preferences.steer_busy_messages)
            ^ alternate_busy_delivery;
        // Commands keep their own meaning; the follow-up waits for the next plain message.
        let follow_up = self
            .follow_up
            .clone()
            .filter(|_| !schedule && !message.starts_with('/'));
        let submitted_run = run;
        let window_handle = self.window_handle;
        let receipt_data = data.clone();
        cx.spawn(async move |this, cx| {
            let save_result = {
                let _write = super::draft_write_lock().lock().await;
                data.save_composer_draft(
                    target.seat,
                    hull_store::ComposerDraft {
                        text: persisted_draft.text.clone(),
                        schedule: persisted_draft.schedule,
                        token: persisted_draft.token,
                    },
                )
                .await
            };
            if let Err(error) = save_result {
                this.update(cx, |view, cx| {
                    if view.target == target {
                        view.pending_sent_drafts
                            .retain(|pending| pending.run != submitted_run);
                        view.composer_sending = false;
                        view.draft_save_failed(&error, cx);
                    }
                })
                .ok();
                return;
            }
            if let Some(data_dir) = draft_data_dir
                && super::pending_drafts()
                    .as_ref()
                    .and_then(|pending| pending.get(&(data_dir.clone(), target.seat)))
                    == Some(&persisted_draft)
            {
                super::pending_drafts()
                    .as_mut()
                    .expect("pending drafts was checked above")
                    .remove(&(data_dir, target.seat));
            }
            let blocks = data.attachment_blocks(&attachments).await;
            let sent_follow_up = follow_up.as_ref().map(|follow_up| follow_up.task);
            let result = match (blocks, schedule, project_seat, follow_up) {
                (Err(error), _, _, _) => Err(error),
                (Ok(blocks), false, Some((project, seat)), Some(follow_up))
                    if target.project == Some(project.project()) && seat.seat == target.seat =>
                {
                    project
                        .send_follow_up_with_busy_delivery(
                            seat,
                            message,
                            &follow_up,
                            submitted_run,
                            blocks,
                            steer_busy,
                        )
                        .await
                }
                (Ok(blocks), true, Some((project, _)), _) => project
                    .send_routine_intent_to_lead_with_busy_delivery(
                        message,
                        None,
                        Some(target.seat),
                        submitted_run,
                        blocks,
                        steer_busy,
                    )
                    .await
                    .map(|(_, result)| result),
                (Ok(_), true, None, _) => Err(
                    "The project lead is unavailable. Keep this draft and try again.".to_owned(),
                ),
                (Ok(blocks), false, project_seat, _) => {
                    data.send_seat_message(
                        target,
                        project_seat,
                        message,
                        submitted_run,
                        blocks,
                        steer_busy,
                    )
                    .await
                }
            };
            if result.is_ok() {
                attachment_drafts.remove(target.project, target.seat, &attachments);
            }
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    // The view may have been released before the window.
                    this.update(cx, |this, cx| {
                        if this.target != target {
                            if result.is_ok() {
                                this.clear_admitted_draft_after_switch(
                                    receipt_data.clone(),
                                    target,
                                    persisted_draft.clone(),
                                    cx,
                                );
                            }
                            return;
                        }
                        if result.is_ok()
                            && sent_follow_up.is_some()
                            && this.follow_up.as_ref().map(|follow_up| follow_up.task)
                                == sent_follow_up
                        {
                            this.follow_up = None;
                        }
                        this.apply_send_result(result, submitted_run, window, cx);
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
        cx.notify();
    }

    /// A detached admission receipt can outlive a target switch. Remove only the exact draft it
    /// admitted; any edit queued after the switch remains the newer source of truth.
    pub(super) fn clear_admitted_draft_after_switch(
        &mut self,
        data: crate::runtime_data::RuntimeHostData,
        target: SeatViewTarget,
        submitted: crate::voice_preferences::SeatComposerDraft,
        cx: &mut Context<Self>,
    ) {
        let Some(data_dir) = data.data_dir().map(std::path::Path::to_path_buf) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let _write = super::draft_write_lock().lock().await;
            if super::pending_drafts()
                .as_ref()
                .and_then(|pending| pending.get(&(data_dir, target.seat)))
                .is_some_and(|draft| draft != &submitted)
            {
                return;
            }
            if let Err(error) = data
                .clear_composer_draft_if_matches(
                    target.seat,
                    hull_store::ComposerDraft {
                        text: submitted.text,
                        schedule: submitted.schedule,
                        token: submitted.token,
                    },
                )
                .await
            {
                tracing::warn!(%error, project = ?target.project, seat = %target.seat, "failed to clear admitted composer draft after switching chats");
            }
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    pub(super) fn record_pending_sent_draft(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        text: String,
        attachments: Vec<Arc<PendingAttachment>>,
        cx: &mut Context<Self>,
    ) {
        let editor = self.editor.read(cx);
        let content = if editor.value().as_str() == text {
            editor.content()
        } else {
            gpui_component::input::InputContent::new(text.clone())
        };
        self.latest_submitted_run = Some(run);
        self.pending_sent_drafts.push(PendingSentDraft {
            target,
            run,
            content,
            attachments,
            schedule: self.project_lead == Some(true) && self.schedule_selected,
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

    /// Clears the chat from the seat menu; `/clear` in the composer lands in the same place.
    pub(crate) fn clear_chat(&mut self, cx: &mut Context<Self>) {
        if self.composer_sending {
            return;
        }
        // Holding the composer keeps a new run from starting before the transcript resets.
        self.composer_sending = true;
        cx.notify();
        let data = self.data.clone();
        let target = self.target;
        let window_handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = data.clear_chat(target.project, target.seat).await;
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.target == target {
                            this.apply_clear_result(result, window, cx);
                        }
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }

    fn apply_clear_result(
        &mut self,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_sending = false;
        cx.notify();
        if let Err(error) = result {
            self.composer_error = Some(error.into());
            return;
        }
        self.transcript
            .update(cx, |transcript, cx| transcript.clear_history(cx));
        let message = "Chat cleared. Earlier messages stay searchable.";
        window.push_toast(
            crate::toast_stack::Notice::default()
                .id1::<Self>("context-cleared")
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
                    self.clear_submitted_draft(&pending, cx);
                    self.clear_submitted_attachment(&pending);
                }
                self.attach_started_run(started, cx);
            }
            Ok(crate::runtime_data::SeatMessageResult::Queued(queued)) => {
                self.queue_sent_message(queued, cx);
            }
            Ok(
                crate::runtime_data::SeatMessageResult::Compacted
                | crate::runtime_data::SeatMessageResult::Steered,
            ) => {
                self.complete_pending_sent_draft(run, cx);
                self.composer_notice = None;
            }
            Ok(crate::runtime_data::SeatMessageResult::Cleared) => {
                self.complete_pending_sent_draft(run, cx);
                self.apply_clear_result(Ok(()), window, cx);
            }
            Err(error) => {
                self.pending_sent_drafts
                    .retain(|pending| pending.run != run);
                self.composer_error = Some(error.into());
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

    pub(super) fn clear_submitted_attachment(&self, pending: &PendingSentDraft) {
        self.data.composer_attachments().remove(
            pending.target.project,
            pending.target.seat,
            &pending.attachments,
        );
    }

    // Runtime can already hold the message when switching chats drops the receipt task.
    pub(super) fn save_queued_submission_on_switch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.composer_sending {
            return;
        }
        let Some(pending) = self.pending_sent_drafts.last() else {
            return;
        };
        let queued = match self.data.queued_seat_messages(self.target) {
            Ok(queued) => queued,
            Err(error) => {
                tracing::warn!(%error, "could not check queued send before switching chats");
                return;
            }
        };
        if !queued.iter().any(|message| message.run == pending.run) {
            return;
        }
        self.clear_submitted_attachment(pending);
        if self.matches_submission(pending, cx)
            && self.schedule_selected == pending.schedule
            && self.editor.update(cx, |editor, cx| {
                gpui::EntityInputHandler::marked_text_range(editor, window, cx).is_none()
            })
        {
            self.queue_draft("", cx);
        }
    }

    fn matches_submission(&self, pending: &PendingSentDraft, cx: &Context<Self>) -> bool {
        self.target == pending.target
            && self.latest_submitted_run == Some(pending.run)
            && !self.dictation_active(cx)
            && self.editor.read(cx).content() == pending.content
    }

    pub(super) fn clear_submitted_draft(&self, pending: &PendingSentDraft, cx: &mut Context<Self>) {
        if !self.matches_submission(pending, cx) {
            return;
        }

        let entity = cx.entity();
        let editor = self.editor.clone();
        let window_handle = self.window_handle;
        let pending = pending.clone();
        let draft_edit_generation = self.draft_edit_generation;
        cx.defer(move |cx| {
            let result = window_handle.update(cx, |_, window, cx| {
                let text_matches = editor.update(cx, |editor, editor_cx| {
                    gpui::EntityInputHandler::marked_text_range(editor, window, editor_cx).is_none()
                        && editor.content() == pending.content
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
                    let editor = editor.clone();
                    let pending = pending.clone();
                    entity.update(cx, |view, cx| {
                        // Admission has accepted this exact message. Free the composer now;
                        // waiting for the Store write here lets the next keystrokes append to
                        // the submitted message. The persistence callback below is still
                        // generation-guarded, so later typing wins on disk as well.
                        view.schedule_selected = false;
                        editor.update(cx, |editor, editor_cx| {
                            editor.set_value(String::new(), window, editor_cx);
                        });
                        view.persist_draft("", cx, move |view, cx| {
                            // A write can wait behind another seat. Do not erase text typed
                            // while it waited, even if that text happens to match the old value.
                            if view.target != pending.target
                                || view.latest_submitted_run != Some(pending.run)
                                || view.schedule_selected != pending.schedule
                                || view.draft_edit_generation != draft_edit_generation
                                || view.dictation_active(cx)
                                || editor.read(cx).content() != pending.content
                            {
                                return;
                            }
                            cx.notify();
                        });
                    });
                }
            });
            if let Err(error) = result {
                tracing::warn!(%error, "Seat composer window was unavailable after run completion");
            }
        });
    }
}
