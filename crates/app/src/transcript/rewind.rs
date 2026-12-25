//! Rewind to here: pick a message, see where the conversation will end, then confirm.

use gpui::{Context, Task, Window, div, prelude::*, px};
use gpui_component::Disableable as _;
use gpui_kit::TestSupportExt as _;
use hull_core::MessageId;

use super::{TranscriptEvent, TranscriptView, chat_column};
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::theme::{ActiveHullTheme as _, spacing};

/// The message a rewind would end the conversation at, while its confirmation is open.
pub(super) struct PendingRewind {
    pub(super) message: MessageId,
    /// A user message goes back to the composer and the conversation ends before it; an agent
    /// reply stays and the conversation ends after it.
    pub(super) is_user: bool,
    error: Option<String>,
    task: Option<Task<()>>,
}

impl TranscriptView {
    pub(super) fn ask_rewind(
        &mut self,
        message: MessageId,
        is_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rewind = Some(PendingRewind {
            message,
            is_user,
            error: None,
            task: None,
        });
        window.focus(&self.rewind_focus, cx);
        cx.notify();
    }

    /// Closes the confirmation; false when none was open.
    pub(crate) fn cancel_rewind(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.rewind.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    fn confirm_rewind(&mut self, cx: &mut Context<Self>) {
        let (data, target) = (self.data.clone(), self.target);
        let Some(pending) = self
            .rewind
            .as_mut()
            .filter(|pending| pending.task.is_none())
        else {
            return;
        };
        let message = pending.message;
        pending.error = None;
        pending.task = Some(cx.spawn(async move |this, cx| {
            let result = data.rewind_chat(target, message).await;
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                match result {
                    // The rewind is done even when the view has moved to another chat, so the
                    // message goes back to the chat it came from.
                    Ok(restored) if this.target != target => {
                        cx.emit(TranscriptEvent::Rewound { target, restored });
                    }
                    Ok(restored) => {
                        this.rewind = None;
                        this.clear_history(cx);
                        cx.emit(TranscriptEvent::Rewound { target, restored });
                    }
                    Err(_) if this.target != target => {}
                    Err(error) => {
                        if let Some(pending) = this.rewind.as_mut() {
                            pending.task = None;
                            pending.error = Some(error);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// The row the faded, no-longer-active part of the conversation starts at.
    pub(super) fn rewind_boundary(&self) -> Option<usize> {
        let pending = self.rewind.as_ref()?;
        let row = self.rows.iter().position(|row| {
            row.message()
                .is_some_and(|message| message.id() == pending.message)
        })?;
        Some(if pending.is_user { row } else { row + 1 })
    }

    pub(super) fn render_rewind_confirmation(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let pending = self.rewind.as_ref()?;
        let theme = cx.hull_theme();
        let (title, detail) = if pending.is_user {
            (
                "Rewind to before this message?",
                "Your message goes back to the composer to edit. Later messages leave the \
                 conversation. File edits and other actions already taken stay in effect.",
            )
        } else {
            (
                "Rewind to this reply?",
                "This reply stays and your composer is untouched. Later messages leave the \
                 conversation. File edits and other actions already taken stay in effect.",
            )
        };
        let busy = pending.task.is_some();
        let text = |size, color| div().text_size(px(size)).text_color(color);
        Some(
            div()
                .id("transcript-rewind-confirmation")
                .debug_selector(|| "transcript-rewind-confirmation".to_owned())
                .role(gpui::Role::Group)
                .aria_label(title)
                .w_full()
                .flex_none()
                .flex()
                .justify_center()
                .pb(px(spacing::XS))
                .child(
                    chat_column().child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(spacing::MD))
                            .p(px(spacing::SM))
                            .bg(theme.surface)
                            .border_1()
                            .border_color(theme.border)
                            .rounded(px(crate::theme::COMPOSER_RADIUS))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(spacing::XXXS))
                                    .child(
                                        text(crate::theme::BODY_SIZE, theme.text)
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .child(
                                        text(crate::theme::META_SIZE, theme.text_muted)
                                            .child(detail),
                                    )
                                    .children(pending.error.clone().map(|error| {
                                        text(crate::theme::META_SIZE, theme.status_error)
                                            .id("transcript-rewind-error")
                                            .role(gpui::Role::Alert)
                                            .child(error)
                                    })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(spacing::XS))
                                    .child(
                                        action_button(
                                            "transcript-rewind-cancel",
                                            ActionVariant::Default,
                                            ActionSize::Small,
                                        )
                                        .debug_selector(|| "transcript-rewind-cancel".to_owned())
                                        .label("Cancel")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.cancel_rewind(cx);
                                            }),
                                        ),
                                    )
                                    .child(
                                        action_button(
                                            "transcript-rewind-confirm",
                                            ActionVariant::Primary,
                                            ActionSize::Small,
                                        )
                                        .debug_selector(|| "transcript-rewind-confirm".to_owned())
                                        .track_focus(&self.rewind_focus)
                                        .label("Rewind")
                                        .disabled(busy)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.confirm_rewind(cx);
                                            }),
                                        ),
                                    ),
                            ),
                    ),
                )
                .test_support(),
        )
    }
}
