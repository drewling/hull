use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui_component::Sizable;
const MAX_COMMAND_SUGGESTION_HEIGHT: f32 = 8.0 * crate::theme::LIST_ROW_HEIGHT;

impl HullConversationView {
    pub(super) fn render_composer(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let response_active = self.sending || self.streaming_command.is_some();
        let send_disabled_reason = if response_active {
            None
        } else if self.history_load != HistoryLoad::Ready {
            Some("Conversation is still loading".to_owned())
        } else if self.provider_notice.is_some() {
            Some("Connect a provider before sending".to_owned())
        } else {
            None
        };
        let provider_notice = self.provider_notice.clone().map(|notice| {
            ComposerPill::recovery_notice_view(
                notice,
                std::slice::from_ref(&self.provider_notice_action_focus),
                window,
                "hull-chat-provider",
                cx,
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
            .when_some(self.render_composer_status(cx), |content, status| {
                content.child(status)
            })
            .when_some(
                self.render_command_suggestions(cx),
                gpui::ParentElement::child,
            )
            .child(
                ComposerPill::new(ComposerPillProps {
                    id_prefix: "hull-chat".to_owned(),
                    title: None,
                    show_examples: false,
                    editor: self.editor.clone(),
                    input_label: "Message Hull".to_owned(),
                    input_size: crate::theme::COMPOSER_INPUT_SIZE,
                    send_label: "Send message".to_owned(),
                    empty_send_label: "Send message unavailable: Write a message".to_owned(),
                    max_width: CHAT_COLUMN_MAX_WIDTH,
                    show_schedule: false,
                    show_routine: false,
                    routine_selected: false,
                    project: None,
                    seat: None,
                    show_model_chip: false,
                    model: String::new(),
                    model_chip_state: ModelChipState::Quiet,
                    model_status_quiet: true,
                    model_status: None,
                    reserve_model_status_line: false,
                    model_choices: Vec::new(),
                    model_menu_open: false,
                    model_menu: std::rc::Rc::new(std::cell::RefCell::new(None)),
                    model_menu_status: None,
                    recovery_notice: None,
                    error: None,
                    notice: None,
                    send_disabled_reason,
                    stop_active: response_active,
                    stop_disabled: self.stop_requested_for.is_some() || self.cancellation.is_none(),
                    editor_disabled: false,
                    progress: None,
                    sending: self.sending,
                    schedule_focus: self.composer_focus_handles.close.clone(),
                    routine_focus: self.composer_focus_handles.close.clone(),
                    focus_handles: self.composer_focus_handles.clone(),
                    focus_mode: ComposerFocusMode::Inline,
                })
                .handlers(ComposerPillHandlers {
                    send: Some(std::rc::Rc::new(cx.listener(|this, _, _, cx| {
                        if this.sending || this.streaming_command.is_some() {
                            this.stop(cx);
                        } else {
                            this.submit(cx);
                        }
                    }))),
                    ..ComposerPillHandlers::default()
                }),
            )
    }

    fn render_command_suggestions(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let theme = cx.hull_theme();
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
                panel.child(suggestion_message("Loading commands and skills…", cx))
            }
            CommandSuggestionState::Unavailable(message) => {
                panel.child(suggestion_message(message, cx))
            }
            CommandSuggestionState::Failed(message) => {
                render_failed_command_suggestions(panel, message, cx)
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
                cx,
            ),
        };

        Some(
            panel
                .child(suggestion_footer(cx))
                .debug_selector(|| "hull-command-suggestions".to_owned()),
        )
    }

    fn render_composer_status(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let theme = cx.hull_theme();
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
                            .child(crate::hull_spinner::hull_spinner(
                                crate::theme::HULL_SPINNER_INLINE_SIZE,
                                false,
                                cx,
                            ))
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
                        cx,
                    ))
                }),
        )
    }
}

fn render_failed_command_suggestions(
    panel: gpui::Div,
    message: &str,
    cx: &mut Context<HullConversationView>,
) -> gpui::Div {
    let theme = cx.hull_theme();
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
    cx: &gpui::App,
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
            cx,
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
            |rows, entry| rows.child(command_suggestion_row(entry, cx)),
        );
        panel = panel.child(rows);
    }

    if let Some(warning) = warning {
        panel = panel.child(suggestion_notice(warning.to_owned(), cx));
    }
    if !diagnostics.is_empty() {
        panel = panel.child(suggestion_diagnostics_notice(diagnostics, cx));
    }
    panel
}

fn suggestion_diagnostics_notice(
    diagnostics: &[CommandDiagnostic],
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let details = diagnostics
        .iter()
        .map(|diagnostic| format!("{}: {}", diagnostic.source.display(), diagnostic.message))
        .collect::<Vec<_>>()
        .join("\n");
    suggestion_notice(
        "Some command definitions were skipped or shadowed.".to_owned(),
        cx,
    )
    .id("hull-command-diagnostics")
    .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx))
}

fn suggestion_footer(cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .border_t_1()
        .border_color(theme.border)
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child("Suggestions are informational only. Keep typing your message as usual.")
}

fn suggestion_message(message: &str, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .px(px(spacing::SM))
        .py(px(spacing::SM))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(message.to_owned())
}

fn suggestion_notice(message: String, cx: &gpui::App) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .w_full()
        .px(px(spacing::SM))
        .py(px(spacing::XS))
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(message)
}

fn command_suggestion_row(entry: &CommandEntry, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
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
