use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::input::InputContent;
use gpui_kit::TestSupportExt as _;
use hull_core::RunId;

use crate::components::{ActionSize, ActionVariant, action_button};
use crate::runtime_data::{QueuedSeatMessage, StartedRun, TakenBackMessage};
use crate::theme::{self, ActiveHullTheme as _};
use crate::toast_stack::ToastWindowExt as _;

use super::{PendingSentDraft, SeatView};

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
        result: Result<StartedRun, String>,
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
            Ok(started) => {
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

    pub(super) fn take_back_message(&mut self, run: RunId, cx: &mut Context<Self>) {
        if !self.taking_back.insert(run) {
            return;
        }
        let (data, target, window_handle) = (self.data.clone(), self.target, self.window_handle);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let taken_back = data.take_back_seat_message(run).await;
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.target == target {
                            this.finish_take_back(run, taken_back, window, cx);
                        }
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
                self.restore_message(taken.text, taken.attachments, window, cx);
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
        let content = if newer.trim().is_empty() {
            InputContent::new(text)
        } else if text.trim().is_empty() {
            InputContent::new(newer)
        } else {
            InputContent::new(format!("{text}\n\n{newer}"))
        };
        self.editor
            .update(cx, |editor, cx| editor.set_value(content, window, cx));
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

    /// The user's waiting messages, in the order they will be read, under the transcript.
    pub(super) fn render_queued_messages(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queued_messages.is_empty() {
            return None;
        }
        let theme = cx.hull_theme();
        let rows = self
            .queued_messages
            .iter()
            .enumerate()
            .map(|(index, queued)| {
                let run = queued.run;
                let id = format!("seat-chat.take-back-{index}");
                let label = |text: &'static str, color| {
                    div()
                        .text_size(px(theme::LABEL_SIZE))
                        .line_height(px(theme::LABEL_LINE_HEIGHT))
                        .text_color(color)
                        .child(text)
                };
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
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(theme::spacing::XS))
                                    .child(
                                        label("You", theme.transcript_user)
                                            .font_weight(gpui::FontWeight::SEMIBOLD),
                                    )
                                    .child(label("Queued", theme.text_muted)),
                            )
                            .child(
                                action_button(id.clone(), ActionVariant::Quiet, ActionSize::Small)
                                    .debug_selector(move || id.clone())
                                    .label("Take back")
                                    .accessibility_label("Take back this queued message")
                                    .disabled(self.taking_back.contains(&run))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.take_back_message(run, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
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
