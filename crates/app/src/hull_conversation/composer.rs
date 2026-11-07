use super::*;
use crate::composer_pill::ComposerPill;

const MAX_COMMAND_SUGGESTION_HEIGHT: f32 = 8.0 * crate::theme::LIST_ROW_HEIGHT;

impl HullConversationView {
    pub(super) fn render_composer(
        &self,
        window: &Window,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let editor_text = self.editor.read(cx).value();
        let response_active = self.sending || self.streaming_command.is_some();
        let action_disabled = if response_active {
            self.stop_requested_for.is_some() || self.cancellation.is_none()
        } else {
            self.streaming_command.is_some()
                || self.history_load != HistoryLoad::Ready
                || self.provider_notice.is_some()
                || editor_text.trim().is_empty()
        };
        let estimated_lines = editor_text
            .lines()
            .map(|line| line.chars().count().max(1).div_ceil(APPROX_CHARS_PER_LINE))
            .sum::<usize>()
            .clamp(MIN_COMPOSER_LINES, MAX_COMPOSER_LINES);
        let editor_height = f32::from(u16::try_from(estimated_lines).unwrap_or(10))
            * HULL_CHAT_COMPOSER_LINE_HEIGHT
            + 12.0;
        let provider_notice = self.provider_notice.clone().map(|notice| {
            ComposerPill::recovery_notice_view(
                notice,
                std::slice::from_ref(&self.provider_notice_action_focus),
                theme,
                window,
                "hull-chat-provider",
            )
            .into_any_element()
        });
        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .pb(px(spacing::XL))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when_some(provider_notice, gpui::ParentElement::child)
            .when_some(self.render_composer_status(theme, cx), |content, status| {
                content.child(status)
            })
            .when_some(
                self.render_command_suggestions(theme, cx),
                gpui::ParentElement::child,
            )
            .child(
                div()
                    .debug_selector(|| "hull-chat-composer".to_owned())
                    .w_full()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.raised)
                    .p(px(spacing::SM))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        Textarea::new(&self.editor)
                            .w_full()
                            .h(px(editor_height))
                            .text_size(px(COMPOSER_INPUT_SIZE))
                            .appearance(false)
                            .bordered(false),
                    )
                    .child(self.render_composer_actions(theme, action_disabled, cx)),
            )
    }

    fn render_command_suggestions(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if !self.command_suggestions_visible(cx) {
            return None;
        }

        let editor_text = self.editor.read(cx).value();
        let query = slash_command_query(editor_text.as_ref())?.to_lowercase();
        let panel = div()
            .w_full()
            .border_1()
            .border_color(theme.border)
            .rounded(px(SURFACE_RADIUS))
            .bg(theme.bg)
            .overflow_hidden();

        let panel = match &self.command_suggestion_state {
            CommandSuggestionState::Idle | CommandSuggestionState::Loading => {
                panel.child(suggestion_message("Loading commands and skills…", theme))
            }
            CommandSuggestionState::Unavailable(message) => {
                panel.child(suggestion_message(message, theme))
            }
            CommandSuggestionState::Failed(message) => {
                render_failed_command_suggestions(panel, message, theme, cx)
            }
            CommandSuggestionState::Ready {
                entries,
                warning,
                diagnostics,
            } => render_ready_command_suggestions(
                panel,
                entries,
                warning.as_deref(),
                diagnostics,
                &query,
                theme,
            ),
        };

        Some(
            panel
                .child(suggestion_footer(theme))
                .debug_selector(|| "hull-command-suggestions".to_owned()),
        )
    }

    fn render_composer_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let has_load_retry = self.history_load == HistoryLoad::Failed;
        let stop_pending = self.streaming_command.is_some() && self.stop_requested_for.is_some();
        let submission_notice = self
            .submission_notice
            .as_deref()
            .filter(|notice| {
                *notice != BLOCKED_SEND_NOTICE || !self.editor.read(cx).value().trim().is_empty()
            })
            .map(str::to_owned);
        if self.draft_save_error.is_none()
            && submission_notice.is_none()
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
                            .child(crate::hull_spinner::hull_spinner(crate::theme::HULL_SPINNER_INLINE_SIZE, theme, false))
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
                .when_some(submission_notice, |this, text| {
                    this.child(
                        div()
                            .id("hull-chat-submission-notice")
                            .debug_selector(|| "hull-chat-submission-notice".to_owned())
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
        let response_active = self.sending || self.streaming_command.is_some();
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .when(!response_active, |actions| {
                actions.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Enter to send · Shift+Enter for a new line"),
                )
            })
            .child(
                div()
                    .debug_selector(|| "hull-chat-send".to_owned())
                    .flex_shrink_0()
                    .child(
                        Button::new("hull-chat-send")
                            .icon(if response_active {
                                IconName::Square
                            } else {
                                IconName::ArrowUp
                            })
                            .accessibility_label(if response_active {
                                "Stop response"
                            } else {
                                "Send message to Hull"
                            })
                            .tooltip(if response_active {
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
                                if this.sending || this.streaming_command.is_some() {
                                    this.stop(cx);
                                } else {
                                    this.submit(cx);
                                }
                            })),
                    ),
            )
    }
}

fn render_failed_command_suggestions(
    panel: gpui::Div,
    message: &str,
    theme: &Theme,
    cx: &mut Context<HullConversationView>,
) -> gpui::Div {
    panel.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(spacing::SM))
            .px(px(spacing::SM))
            .py(px(spacing::XS))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(message.to_owned()),
            )
            .child(
                Button::new("hull-command-suggestions-retry")
                    .small()
                    .child("Retry")
                    .on_click(cx.listener(|this, _, _, cx| this.retry_command_suggestions(cx)))
                    .tooltip("Retry command and skill discovery"),
            ),
    )
}

fn render_ready_command_suggestions(
    mut panel: gpui::Div,
    entries: &[CommandEntry],
    warning: Option<&str>,
    diagnostics: &[CommandDiagnostic],
    query: &str,
    theme: &Theme,
) -> gpui::Div {
    let matches = entries
        .iter()
        .filter(|entry| entry.name.to_lowercase().starts_with(query))
        .collect::<Vec<_>>();
    if matches.is_empty() {
        panel = panel.child(suggestion_message(
            if entries.is_empty() {
                "No commands or skills are available for this project."
            } else {
                "No commands or skills match this prefix."
            },
            theme,
        ));
    } else {
        let rows = matches.into_iter().fold(
            div()
                .id("hull-command-suggestions-list")
                .w_full()
                .max_h(px(MAX_COMMAND_SUGGESTION_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col(),
            |rows, entry| rows.child(command_suggestion_row(entry, theme)),
        );
        panel = panel.child(rows);
    }

    if let Some(warning) = warning {
        panel = panel.child(suggestion_notice(warning.to_owned(), theme));
    }
    if !diagnostics.is_empty() {
        panel = panel.child(suggestion_diagnostics_notice(diagnostics, theme));
    }
    panel
}

fn suggestion_diagnostics_notice(
    diagnostics: &[CommandDiagnostic],
    theme: &Theme,
) -> impl IntoElement {
    let details = diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.source.display(), diagnostic.message))
        .collect::<Vec<_>>()
        .join("\n");
    suggestion_notice(
        "Some command definitions were skipped or shadowed.".to_owned(),
        theme,
    )
    .id("hull-command-diagnostics")
    .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx))
}

fn suggestion_footer(theme: &Theme) -> gpui::Div {
    div()
        .border_t_1()
        .border_color(theme.border)
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child("Suggestions are informational only. Keep typing your message as usual.")
}

fn suggestion_message(message: &str, theme: &Theme) -> gpui::Div {
    div()
        .w_full()
        .px(px(spacing::SM))
        .py(px(spacing::SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(message.to_owned())
}

fn suggestion_notice(message: String, theme: &Theme) -> gpui::Div {
    div()
        .w_full()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(message)
}

fn command_suggestion_row(entry: &CommandEntry, theme: &Theme) -> impl IntoElement {
    let kind = if entry.kind == CommandKind::Skill {
        "Skill"
    } else {
        "Command"
    };
    let mut source_details = entry.source.as_ref().map_or_else(
        || "Source: Hull built-in operation".to_owned(),
        |path| format!("Source: {}", path.display()),
    );
    for source in &entry.shadowed_sources {
        let _ = std::fmt::Write::write_fmt(
            &mut source_details,
            format_args!("\nShadowed source: {}", source.display()),
        );
    }
    div()
        .id(format!("hull-command-suggestion-{}", entry.name))
        .w_full()
        .h(px(crate::theme::LIST_ROW_HEIGHT))
        .flex()
        .items_center()
        .gap(px(spacing::SM))
        .px(px(spacing::SM))
        .tooltip(move |window, cx| Tooltip::new(source_details.clone()).build(window, cx))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text)
                .child(format!("/{}", entry.name)),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(entry.description.clone()),
        )
        .child(
            div()
                .flex_shrink_0()
                .px(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(kind),
        )
}
