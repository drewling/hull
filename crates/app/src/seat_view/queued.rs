use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::input::InputContent;
use gpui_kit::TestSupportExt as _;
use hull_core::RunId;

use crate::components::{ActionSize, ActionVariant, action_button};
use crate::runtime_data::{QueuedSeatMessage, StartedRun};
use crate::theme::{self, ActiveHullTheme as _};
use crate::toast_stack::ToastWindowExt as _;

use super::{PendingSentDraft, SeatView};

/// A message the user sent while its seat was busy. It waits for the seat's current turn and can
/// be taken back until the seat reads it.
pub(super) struct QueuedSend {
    pub(super) pending: PendingSentDraft,
    /// Set while Runtime decides whether the seat has already read the message.
    taking_back: bool,
    _task: Task<()>,
}

impl SeatView {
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
        let (target, window_handle) = (self.target, self.window_handle);
        let task = cx.spawn(async move |this, cx| {
            let result = queued.admission.await;
            // The view or window may already be closed.
            window_handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        if this.target == target {
                            this.queued_message_settled(run, result, window, cx);
                        }
                    })
                    .ok();
                })
                .ok();
        });
        self.queued_sends.push(QueuedSend {
            pending,
            taking_back: false,
            _task: task,
        });
        cx.notify();
    }

    fn queued_message_settled(
        &mut self,
        run: RunId,
        result: Result<StartedRun, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.queued_send_index(run) else {
            return;
        };
        match result {
            Ok(started) => {
                self.queued_sends.remove(index);
                self.attach_started_run(started, cx);
            }
            // A take back in progress puts the message back itself.
            Err(_) if self.queued_sends[index].taking_back => {}
            Err(error) => {
                let queued = self.queued_sends.remove(index);
                self.restore_queued_message(queued, window, cx);
                self.composer_error = Some(error.into());
            }
        }
        cx.notify();
    }

    fn queued_send_index(&self, run: RunId) -> Option<usize> {
        self.queued_sends
            .iter()
            .position(|queued| queued.pending.run == run)
    }

    pub(super) fn take_back_message(&mut self, run: RunId, cx: &mut Context<Self>) {
        let Some(index) = self.queued_send_index(run) else {
            return;
        };
        if std::mem::replace(&mut self.queued_sends[index].taking_back, true) {
            return;
        }
        let (data, target, window_handle) = (self.data.clone(), self.target, self.window_handle);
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
        taken_back: Result<bool, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.queued_send_index(run);
        if let Some(index) = index {
            self.queued_sends[index].taking_back = false;
        }
        match (taken_back, index) {
            (Ok(true), Some(index)) => {
                let queued = self.queued_sends.remove(index);
                self.restore_queued_message(queued, window, cx);
            }
            (Err(error), _) => self.composer_error = Some(error.into()),
            // The seat read it first; the message stays in its transcript.
            _ => self.push_queue_notice(
                format!("{} already picked this up.", self.seat_name()),
                window,
                cx,
            ),
        }
        cx.notify();
    }

    /// Returns the text and files to the composer: alone when it is empty, otherwise ahead of what
    /// was typed since, a blank line apart.
    fn restore_queued_message(
        &mut self,
        queued: QueuedSend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending = queued.pending;
        self.pending_sent_drafts
            .retain(|other| other.run != pending.run);
        let newer = self.editor.read(cx).value().to_string();
        let content = if newer.trim().is_empty() {
            pending.content
        } else if pending.content.text().trim().is_empty() {
            InputContent::new(newer)
        } else {
            InputContent::new(format!("{}\n\n{newer}", pending.content.text()))
        };
        self.editor
            .update(cx, |editor, cx| editor.set_value(content, window, cx));
        self.data.composer_attachments().add(
            self.target.project,
            self.target.seat,
            pending.attachments,
            self.schedule_selected,
        );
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
        if self.queued_sends.is_empty() {
            return None;
        }
        let theme = cx.hull_theme();
        let rows = self.queued_sends.iter().enumerate().map(|(index, queued)| {
            let run = queued.pending.run;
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
                                .disabled(queued.taking_back)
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
                        .child(queued.pending.content.text().to_string()),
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
