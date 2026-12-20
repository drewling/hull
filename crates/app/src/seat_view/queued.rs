use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::Disableable as _;
use gpui_kit::TestSupportExt as _;
use hull_core::RunId;

use crate::runtime_data::{QueuedMessage, QueuedSeatMessage, StartedRun, TakenBackMessage};
use crate::theme::{self, ActiveHullTheme as _};
use crate::toast_stack::ToastWindowExt as _;

use super::{PendingSentDraft, SeatView, SeatViewTarget};

/// Waits for the seat to read a message this view sent while it was busy. Runtime owns the queue
/// itself; this holds only the receipt that starts the run in this view, and the draft to give
/// back if the message never reaches the seat. A view built after a switch has none of these and
/// attaches to the run when it starts.
pub(super) struct QueuedSend {
    pending: PendingSentDraft,
    _task: Task<()>,
}

impl SeatView {
    /// Shows what Runtime is holding for this chat's seat.
    pub(super) fn refresh_queued_messages(&mut self, cx: &mut Context<Self>) {
        match self.data.queued_seat_messages(self.target) {
            Ok(queued) => self.queued_messages = queued,
            Err(error) => self.composer_error = Some(error.into()),
        }
        cx.notify();
    }

    /// The seat is busy, so the sent message waits its turn and the composer is free again.
    pub(super) fn queue_sent_message(&mut self, queued: QueuedSeatMessage, cx: &mut Context<Self>) {
        let run = queued.run;
        let Some(pending) = self
            .pending_sent_drafts
            .iter()
            .find(|pending| pending.run == run)
            .cloned()
        else {
            return;
        };
        self.clear_submitted_draft(&pending, cx);
        self.clear_submitted_attachment(&pending);
        let window_handle = self.window_handle;
        let task = cx.spawn(async move |this, cx| {
            let result = queued.admission.await;
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.queued_message_settled(run, result, window, cx);
                    })
                    .ok();
                })
                .ok();
        });
        self.queued_sends.push(QueuedSend {
            pending,
            _task: task,
        });
        self.refresh_queued_messages(cx);
    }

    fn queued_message_settled(
        &mut self,
        run: RunId,
        result: Result<Option<StartedRun>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .queued_sends
            .iter()
            .position(|queued| queued.pending.run == run)
        else {
            return;
        };
        match result {
            Ok(None) => {
                self.queued_sends.remove(index);
                self.pending_sent_drafts
                    .retain(|pending| pending.run != run);
            }
            Ok(Some(started)) => {
                self.queued_sends.remove(index);
                self.attach_started_run(started, cx);
            }
            // A take back in progress puts the message back itself.
            Err(_) if self.taking_back.contains(&run) => {}
            Err(error) => {
                let queued = self.queued_sends.remove(index);
                self.pending_sent_drafts
                    .retain(|pending| pending.run != run);
                self.restore_message(
                    queued.pending.content.text().to_string(),
                    queued.pending.attachments,
                    window,
                    cx,
                );
                self.composer_error = Some(error.into());
            }
        }
        self.refresh_queued_messages(cx);
    }

    fn steer_message(&mut self, run: RunId, cx: &mut Context<Self>) {
        if let Err(error) = self.data.steer_queued_seat_message(run) {
            self.composer_error = Some(error.into());
        }
        self.refresh_queued_messages(cx);
    }

    pub(super) fn take_back_message(&mut self, run: RunId, cx: &mut Context<Self>) {
        if !self.taking_back.insert(run) {
            return;
        }
        let (data, target, window_handle) = (self.data.clone(), self.target, self.window_handle);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let _write = super::draft_write_lock().lock().await;
            let taken_back = data.take_back_seat_message(run).await;
            if let Ok(Some(taken)) = &taken_back
                && let Some(data_dir) = data.data_dir().map(std::path::Path::to_path_buf)
                && let Some(draft) = super::pending_drafts()
                    .as_ref()
                    .and_then(|pending| pending.get(&(data_dir.clone(), target.seat)).cloned())
            {
                let merged = merged_draft(&draft.text, taken.text.clone());
                let shifted = merged.len() - draft.text.len();
                super::pending_drafts()
                    .as_mut()
                    .expect("pending draft was checked above")
                    .insert(
                        (data_dir, target.seat),
                        crate::voice_preferences::SeatComposerDraft {
                            text: merged,
                            schedule: draft.schedule,
                            token: draft
                                .token
                                .map(|(start, end)| (start + shifted, end + shifted)),
                        },
                    );
            }
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.target == target {
                            // A load started while this take-back was in flight may have read
                            // the old Store draft. It must not put that older value back after
                            // Runtime has atomically restored the returned message.
                            if matches!(&taken_back, Ok(Some(_))) {
                                this.draft_edit_generation =
                                    this.draft_edit_generation.wrapping_add(1);
                            }
                            this.finish_take_back(run, taken_back, window, cx);
                        } else {
                            // The receipt belongs to the origin view even when it is no longer
                            // mounted. Clear its local receipt state before reporting the
                            // outcome for the already-durable cross-seat restoration.
                            this.taking_back.remove(&run);
                            this.queued_sends.retain(|queued| queued.pending.run != run);
                            this.pending_sent_drafts
                                .retain(|pending| pending.run != run);
                            match taken_back {
                                Ok(Some(taken)) => {
                                    this.restore_to_saved_draft(target, taken, window, cx);
                                }
                                Ok(None) => this.push_queue_notice(
                                    format!("{} already picked this up.", this.seat_name()),
                                    window,
                                    cx,
                                ),
                                Err(error) => this.composer_error = Some(error.into()),
                            }
                            this.refresh_queued_messages(cx);
                        }
                        // A failed background draft write leaves its newest value in the shared
                        // queue. The Runtime transaction may succeed after that failure, so make
                        // the merged value eligible for a single normal retry now.
                        this.write_queued_drafts(cx);
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }

    pub(super) fn finish_take_back(
        &mut self,
        run: RunId,
        taken_back: Result<Option<TakenBackMessage>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.taking_back.remove(&run);
        match taken_back {
            Ok(Some(taken)) => {
                self.queued_sends.retain(|queued| queued.pending.run != run);
                self.pending_sent_drafts
                    .retain(|pending| pending.run != run);
                self.restore_taken_back(taken, window, cx);
            }
            Ok(None) => self.push_queue_notice(
                format!("{} already picked this up.", self.seat_name()),
                window,
                cx,
            ),
            Err(error) => self.composer_error = Some(error.into()),
        }
        self.refresh_queued_messages(cx);
    }

    /// Returns a message the user got back to the composer, and names any file that could not come
    /// back so the user can attach it again.
    pub(super) fn restore_taken_back(
        &mut self,
        taken: TakenBackMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let missing = missing_files_error(&taken.missing_files);
        self.data.composer_attachments().add(
            self.target.project,
            self.target.seat,
            taken.attachments,
            self.schedule_selected,
        );
        // Runtime already merged this text into the Store transaction that removed the queued
        // message. Reflect it locally without queueing a second merge over the durable draft.
        let merged = merged_draft(&self.editor.read(cx).value(), taken.text);
        self.editor
            .update(cx, |editor, cx| editor.set_value(merged, window, cx));
        self.focus_composer(window, cx);
        if let Some(error) = missing {
            self.composer_error = Some(error.into());
        }
    }

    /// Puts a message the user got back into the saved draft of the chat it came from, ahead of
    /// what is saved there, when the view moved to another chat while the message was coming back.
    pub(super) fn restore_to_saved_draft(
        &mut self,
        target: SeatViewTarget,
        taken: TakenBackMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.data
            .composer_attachments()
            .add(target.project, target.seat, taken.attachments, false);
        let mut notice = "Your message went back to the draft of the chat it came from.".to_owned();
        if let Some(error) = missing_files_error(&taken.missing_files) {
            notice = format!("{notice} {error}");
        }
        self.push_queue_notice(notice, window, cx);
    }

    /// Returns the text and files to the composer: alone when it is empty, otherwise ahead of what
    /// was typed since, a blank line apart.
    pub(super) fn restore_message(
        &mut self,
        text: String,
        attachments: Vec<std::sync::Arc<crate::runtime_data::PendingAttachment>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.data.composer_attachments().add(
            self.target.project,
            self.target.seat,
            attachments,
            self.schedule_selected,
        );
        let newer = self.editor.read(cx).value().to_string();
        let merged = merged_draft(&newer, text);
        self.editor
            .update(cx, |editor, cx| editor.set_value(&merged, window, cx));
        // set_value does not emit the Change event that saves typed text.
        self.queue_draft(&merged, cx);
        self.focus_composer(window, cx);
    }

    fn push_queue_notice(&self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let note = crate::toast_stack::Notice::default()
            .id1::<Self>(("queued-message", cx.entity_id()))
            .with_dismiss("queued-message-dismiss")
            .content(move || {
                div()
                    .id("queued-message-notice")
                    .role(gpui::Role::Status)
                    .aria_label(message.clone())
                    .text_size(px(theme::BODY_SIZE))
                    .child(message.clone())
                    .test_support()
                    .into_any_element()
            });
        window.push_toast(note, cx);
    }

    /// The messages waiting for the seat, in the order it will read them, under the transcript.
    pub(super) fn render_queued_messages(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queued_messages.is_empty() {
            return None;
        }
        let theme = cx.hull_theme();
        let interrupt_chord = cx
            .try_global::<crate::keymap::KeymapState>()
            .and_then(|state| {
                crate::keymap::display_state_chord(crate::keymap::ActionId::InterruptQueue, state)
            });
        let rows =
            self.queued_messages
                .iter()
                .enumerate()
                .map(|(index, queued)| {
                    let run = queued.run;
                    let expanded = self.expanded_queue_message == Some(run);
                    let long = crate::components::needs_message_preview(&queued.text);
                    let id = format!("seat-chat.take-back-{index}");
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(theme::spacing::XS))
                        .px(px(theme::spacing::MD))
                        .py(px(theme::spacing::SM))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_wrap()
                                .child(queued_heading(queued, cx))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(theme::spacing::XS))
                                        .flex_wrap()
                                        .children(long.then(|| {
                                            crate::components::message_disclosure(
                                                format!("seat-chat.queue-toggle-{index}"),
                                                expanded,
                                                "in queue",
                                                cx,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.expanded_queue_message =
                                                        (!expanded).then_some(run);
                                                    cx.notify();
                                                }),
                                            )
                                        }))
                                        .children(
                                            (queued.sender.is_none() && !queued.steering).then(
                                                || {
                                                    crate::components::quiet_icon_action(
                                                        format!("seat-chat.steer-{run}"),
                                                        gpui_kit::assets::IconName::CornerUpRight,
                                                        (
                                                            "Steer into the current turn",
                                                            "Send to the current turn",
                                                        ),
                                                        cx,
                                                    )
                                                    .debug_selector(move || {
                                                        format!("seat-chat.steer-{index}")
                                                    })
                                                    .disabled(self.taking_back.contains(&run))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.steer_message(run, cx)
                                                    }))
                                                },
                                            ),
                                        )
                                        .children((index == 0 && self.active_run().is_some()).then(
                                            || {
                                                let label = "Interrupt and run next";
                                                let tooltip = interrupt_chord
                                                    .as_ref()
                                                    .map(|chord| format!("{label} ({chord})"));
                                                crate::components::quiet_icon_action(
                                                    format!("seat-chat.interrupt-{run}"),
                                                    gpui_kit::assets::IconName::SkipForward,
                                                    (tooltip.as_deref().unwrap_or(label), label),
                                                    cx,
                                                )
                                                .disabled(self.stop_requested_for.is_some())
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.interrupt_for_queue(cx);
                                                }))
                                            },
                                        ))
                                        // Only the user's own message can be taken back.
                                        .children(queued.sender.is_none().then(|| {
                                            crate::components::quiet_icon_action(
                                                id.clone(),
                                                gpui_component::IconName::Undo2,
                                                ("Take back", "Take back this queued message"),
                                                cx,
                                            )
                                            .debug_selector(move || id.clone())
                                            .disabled(self.taking_back.contains(&run))
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.take_back_message(run, cx);
                                                }),
                                            )
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id(format!("seat-chat.queue-body-{run}"))
                                .debug_selector(move || format!("seat-chat.queue-body-{index}"))
                                .w_full()
                                .when(long && !expanded, |body| {
                                    body.max_h(px(theme::BODY_LINE_HEIGHT * 3.))
                                        .overflow_hidden()
                                        .line_clamp(3)
                                        .text_ellipsis()
                                })
                                .when(expanded, |body| {
                                    body.max_h(px(theme::BODY_LINE_HEIGHT * 9.))
                                        .overflow_y_scroll()
                                })
                                .text_size(px(theme::BODY_SIZE))
                                .line_height(px(theme::BODY_LINE_HEIGHT))
                                .text_color(theme.text_muted)
                                .child(queued.text.clone()),
                        )
                });
        Some(
            div()
                .w_full()
                .flex_none()
                .flex()
                .justify_center()
                .child(
                    crate::transcript::chat_column()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

/// Who sent a waiting message, and that it is still waiting.
fn queued_heading(queued: &QueuedMessage, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    let label = |text: String, color| {
        div()
            .text_size(px(theme::LABEL_SIZE))
            .line_height(px(theme::LABEL_LINE_HEIGHT))
            .text_color(color)
            .child(text)
    };
    let status = if queued.steering {
        "Next model call"
    } else {
        "Queued"
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(theme::spacing::XS))
        .child(
            label(
                queued.sender.clone().unwrap_or_else(|| "You".into()),
                theme.transcript_user,
            )
            .font_weight(gpui::FontWeight::SEMIBOLD),
        )
        .child(label(status.into(), theme.text_muted))
}

/// What waits for a tiled seat, at the end of its transcript in the order it will be read. Each
/// entry leaves as the message joins the transcript above it. The composer holds the actions.
pub(super) fn tile_queue(
    seat: hull_core::SeatId,
    queued: &[QueuedMessage],
    cx: &gpui::App,
) -> Option<AnyElement> {
    let theme = cx.hull_theme();
    (!queued.is_empty()).then(|| {
        div()
            .id(format!("team-tile-queue-{seat}"))
            .debug_selector(move || format!("team-tile-queue-{seat}"))
            .role(gpui::Role::List)
            .aria_label("Queued messages")
            .flex_none()
            .max_h(px(theme::BODY_LINE_HEIGHT * 9.))
            .overflow_y_scroll()
            .children(queued.iter().enumerate().map(|(index, queued)| {
                div()
                    .id(index)
                    .role(gpui::Role::ListItem)
                    .flex()
                    .flex_col()
                    .gap(px(theme::spacing::XS))
                    .px(px(theme::spacing::MD))
                    .py(px(theme::spacing::SM))
                    .child(queued_heading(queued, cx))
                    .child(
                        div()
                            .line_clamp(3)
                            .text_ellipsis()
                            .text_size(px(theme::BODY_SIZE))
                            .line_height(px(theme::BODY_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(queued.text.clone()),
                    )
            }))
            .into_any_element()
    })
}

/// What the user typed since goes after the restored message, a blank line apart.
fn merged_draft(newer: &str, text: String) -> String {
    if newer.trim().is_empty() {
        text
    } else if text.trim().is_empty() {
        newer.to_owned()
    } else {
        format!("{text}\n\n{newer}")
    }
}

fn missing_files_error(missing: &[String]) -> Option<String> {
    (!missing.is_empty())
        .then(|| format!("Could not restore {}. Attach again.", missing.join(", ")))
}
