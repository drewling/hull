use super::*;

impl HullConversationView {
    pub(super) fn render_composer(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let editor_text = self.editor.read(cx).value();
        let action_disabled = if self.sending {
            self.stop_requested_for.is_some()
        } else {
            self.streaming_command.is_some()
                || self.history_load != HistoryLoad::Ready
                || editor_text.trim().is_empty()
        };
        let estimated_lines = editor_text
            .lines()
            .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
            .sum::<usize>()
            .clamp(MIN_COMPOSER_LINES, MAX_COMPOSER_LINES);
        let editor_height = f32::from(u16::try_from(estimated_lines).unwrap_or(10))
            * HULL_CHAT_COMPOSER_LINE_HEIGHT;
        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .pb(px(spacing::XL))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when_some(self.render_composer_status(theme, cx), |content, status| {
                content.child(status)
            })
            .child(
                div()
                    .w_full()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.raised)
                    .p(px(spacing::SM))
                    .child(
                        Textarea::new(&self.editor)
                            .w_full()
                            .disabled(self.history_load != HistoryLoad::Ready)
                            .h(px(editor_height))
                            .text_size(px(COMPOSER_INPUT_SIZE))
                            .appearance(false)
                            .bordered(false),
                    ),
            )
            .child(self.render_composer_actions(theme, action_disabled, cx))
    }

    fn render_composer_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let has_load_retry = self.history_load == HistoryLoad::Failed;
        let stop_pending = self.sending && self.stop_requested_for.is_some();
        if self.draft_save_error.is_none()
            && self.submission_notice.is_none()
            && !has_load_retry
            && !stop_pending
            && self.stop_failure_for.is_none()
        {
            return None;
        }

        let weak = cx.entity().downgrade();
        Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .when(stop_pending, |content| {
                    content.child(
                        div()
                            .id("hull-chat-stopping")
                            .debug_selector(|| "hull-chat-stopping".to_owned())
                            .flex()
                            .items_center()
                            .gap(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_waiting)
                            .child(Spinner::new().small().color(theme.status_waiting.into()))
                            .child("Stopping response…"),
                    )
                })
                .when(self.stop_failure_for.is_some(), |content| {
                    content.child(
                        div()
                            .id("hull-chat-stop-failure")
                            .debug_selector(|| "hull-chat-stop-failure".to_owned())
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(
                                "Stop could not be confirmed. Check the turn status below before sending again.",
                            ),
                    )
                })
                .when_some(self.draft_save_error.clone(), |this, text| {
                    this.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(text),
                    )
                })
                .when_some(self.submission_notice.clone(), |this, text| {
                    this.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(text),
                    )
                })
                .when(self.history_load == HistoryLoad::Failed, |content| {
                    let weak = weak.clone();
                    content.child(error_state(
                        "hull-chat-retry-load",
                        "Could not load Hull chat.",
                        false,
                        move |_, _, app| {
                            let _ = weak.update(app, |this, cx| {
                                this.history_load = HistoryLoad::Loading;
                                this.load_task = Some(this.startup_load(cx));
                                cx.notify();
                            });
                        },
                        theme,
                    ))
                }),
        )
    }

    fn render_composer_actions(
        &self,
        theme: &Theme,
        action_disabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Enter to send · Shift+Enter for a new line"),
            )
            .child(
                Button::new("hull-chat-send")
                    .icon(if self.sending {
                        IconName::Square
                    } else {
                        IconName::ArrowUp
                    })
                    .accessibility_label(if self.sending {
                        "Stop response"
                    } else {
                        "Send message to Hull"
                    })
                    .tooltip(if self.sending {
                        "Stop (Esc)"
                    } else {
                        "Send message to Hull"
                    })
                    .size(px(COMPOSER_ACTION_SIZE))
                    .rounded_full()
                    .bg(if action_disabled {
                        theme.selected
                    } else {
                        theme.accent
                    })
                    .text_color(if action_disabled {
                        theme.text_muted
                    } else {
                        theme.on_accent
                    })
                    .disabled(action_disabled)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.sending {
                            this.stop(cx);
                        } else {
                            this.submit(cx);
                        }
                    })),
            )
    }
}
