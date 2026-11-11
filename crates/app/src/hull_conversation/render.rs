use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui_component::Sizable;

impl HullConversationView {
    fn render_find_navigation(
        matches: &[find::ChatFindMatch],
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let navigation_color = if matches.is_empty() {
            theme.disabled_text
        } else {
            theme.text
        };
        div()
            .flex()
            .gap(px(spacing::XS))
            .child(
                Button::new("hull-find-previous")
                    .accessibility_label("Previous match")
                    .icon(IconName::ChevronUp)
                    .small()
                    .ghost()
                    .tooltip("Previous match")
                    .disabled(matches.is_empty())
                    .text_color(navigation_color)
                    .on_click(cx.listener(|this, _, _, cx| this.move_find_match(false, cx))),
            )
            .child(
                Button::new("hull-find-next")
                    .accessibility_label("Next match")
                    .icon(IconName::ChevronDown)
                    .small()
                    .ghost()
                    .tooltip("Next match")
                    .disabled(matches.is_empty())
                    .text_color(navigation_color)
                    .on_click(cx.listener(|this, _, _, cx| this.move_find_match(true, cx))),
            )
            .child(
                Button::new("hull-find-close")
                    .accessibility_label("Close find")
                    .icon(IconName::Close)
                    .small()
                    .ghost()
                    .tooltip("Close find")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            )
    }

    fn render_find_toolbar(
        &self,
        matches: &[find::ChatFindMatch],
        active_index: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let query_is_empty = self.find_input.read(cx).value().trim().is_empty();
        let (count, history_status) = find_toolbar_feedback(
            self.history_load,
            query_is_empty,
            matches.len(),
            active_index,
        );
        let count_has_matches = !matches.is_empty();

        let toolbar = div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .bg(theme.bg)
            .px(px(spacing::LG))
            .pt(px(spacing::SM))
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.find_input).w_full()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(META_SIZE))
                            .text_left()
                            .text_color(if count_has_matches {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .font_weight(if count_has_matches {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::MEDIUM
                            })
                            .child(count),
                    )
                    .child(Self::render_find_navigation(matches, cx)),
            );

        if let Some(history_status) = history_status {
            toolbar.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(history_status),
            )
        } else {
            toolbar
        }
    }

    fn render_messages(
        &self,
        find_matches: &[find::ChatFindMatch],
        active_find_match: Option<usize>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.hull_theme();
        let turns = self.turns.clone();
        let weak = cx.entity().downgrade();
        let find_matches = find_matches.to_vec();
        let copied_command = self.copied_command;
        let sending = self.sending;
        let composer_has_draft = !self.editor.read(cx).value().is_empty();
        let partial_text = self.partial_text.clone();
        let local_errors = self.local_errors.clone();
        let stream_unavailable = self.stream_unavailable.clone();
        let stream_reconciling = self.stream_reconciling;
        let streaming_command = self.streaming_command;
        let streaming_text = self.streaming_text.clone();
        let mut messages = div().w_full().flex_1().min_h_0().flex().flex_col().child(
            list(self.list.clone(), move |index, _, cx| {
                turns.get(index).map_or_else(
                    || div().into_any(),
                    |turn| {
                        let presentation = TurnPresentation {
                            copied_command,
                            local_errors: &local_errors,
                            stream_unavailable: &stream_unavailable,
                            sending,
                            composer_has_draft,
                            response_text: (turn.state == HostConversationTurnState::Pending
                                && streaming_command == Some(turn.command_id)
                                && stream_reconciling != Some(turn.command_id)
                                && !streaming_text.is_empty())
                            .then(|| (streaming_text.clone(), false))
                            .or_else(|| {
                                partial_text
                                    .get(&turn.command_id)
                                    .cloned()
                                    .map(|text| (text, true))
                            })
                            .or_else(|| {
                                (turn.state == HostConversationTurnState::Completed)
                                    .then(|| turn.assistant_text.clone())
                                    .flatten()
                                    .map(|text| (text, false))
                            }),
                        };
                        render_turn(
                            turn,
                            &weak,
                            presentation,
                            FindPresentation {
                                matches: &find_matches,
                                active_match: active_find_match,
                                turn_index: index,
                            },
                            cx,
                        )
                        .into_any()
                    },
                )
            })
            .w_full()
            .flex_1()
            .min_h_0(),
        );
        if self.history_load == HistoryLoad::Loading {
            messages = messages.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Loading conversation…"),
            );
        }
        if !self.list.is_following_tail() && !self.turns.is_empty() {
            messages = messages.child(
                Button::new("hull-follow-latest")
                    .label("Follow latest")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, _, cx| this.follow_latest(cx))),
            );
        }
        messages
    }

    fn render_empty_state(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let prompts = [
            ("hull-example-capabilities", "What can you help me with?"),
            ("hull-example-general", "Help me think through an idea."),
            ("hull-example-explain", "Explain a topic I am learning."),
        ];
        let chips = prompts.into_iter().fold(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .justify_start()
                .gap(px(spacing::SM)),
            |row, (id, prompt)| {
                let value = prompt.to_owned();
                row.child(
                    Button::new(id)
                        .accessibility_label(prompt)
                        .outline()
                        .small()
                        .h(px(CONTROL_HEIGHT))
                        .flex_shrink_0()
                        .child(prompt)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.editor.update(cx, |editor, editor_cx| {
                                editor.set_value(value.clone(), window, editor_cx);
                            });
                            this.focus_composer(window, cx);
                        })),
                )
            },
        );

        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(px(TITLE_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Start a conversation with Hull."),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CHAT_COLUMN_MAX_WIDTH * 0.7))
                            .text_center()
                            .text_size(px(BODY_SIZE))
                            .text_color(theme.text_muted)
                            .child("Ask Hull to coordinate work across your projects."),
                    ),
            )
            .child(
                self.render_composer(cx)
                    .pl(px(spacing::NONE))
                    .pr(px(spacing::NONE))
                    .pb(px(spacing::NONE)),
            )
            .child(chips)
    }

    fn render_message_region(
        &self,
        empty_ready: bool,
        messages: gpui::Div,
        find_toolbar: Option<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let has_find_toolbar = find_toolbar.is_some();
        let region = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .when(empty_ready, |view| {
                view.flex().justify_center().items_start().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .pt(px(if has_find_toolbar {
                            spacing::XXXL
                        } else {
                            spacing::XL
                        }))
                        .child(self.render_empty_state(cx)),
                )
            })
            .when(!empty_ready, |view| {
                view.flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .py(px(spacing::XL))
                        .when(has_find_toolbar, |content| content.pt(px(spacing::XXXL)))
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::LG))
                        .items_start()
                        .child(messages),
                )
            });
        if let Some(toolbar) = find_toolbar {
            region.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(toolbar),
            )
        } else {
            region
        }
    }
}

fn find_toolbar_feedback(
    history_load: HistoryLoad,
    query_is_empty: bool,
    match_count: usize,
    active_index: Option<usize>,
) -> (String, Option<&'static str>) {
    let count = if query_is_empty {
        "Type to search".to_owned()
    } else if let Some(active_index) = active_index {
        format!("{} of {}", active_index + 1, match_count)
    } else {
        format!("0 of {match_count}")
    };
    let status = match (history_load, query_is_empty, active_index.is_none()) {
        (HistoryLoad::Loading, false, true) => {
            Some("No matches yet. History is still loading, so results may be incomplete.")
        }
        (HistoryLoad::Loading, _, _) => {
            Some("History is still loading. Results may be incomplete.")
        }
        (HistoryLoad::Ready, _, _) => None,
        (HistoryLoad::Failed, _, _) => {
            Some("History could not be loaded. Results may be incomplete.")
        }
    };
    (count, status)
}

#[cfg(test)]
mod find_toolbar_feedback_tests {
    use super::{HistoryLoad, find_toolbar_feedback};

    #[test]
    fn ready_no_match_feedback_uses_the_count_without_repeating_it() {
        let (count, status) = find_toolbar_feedback(HistoryLoad::Ready, false, 0, None);

        assert_eq!(count, "0 of 0");
        assert_eq!(status, None);
    }

    #[test]
    fn loading_no_match_feedback_keeps_the_incomplete_history_warning() {
        let (count, status) = find_toolbar_feedback(HistoryLoad::Loading, false, 0, None);

        assert_eq!(count, "0 of 0");
        assert_eq!(
            status,
            Some("No matches yet. History is still loading, so results may be incomplete.")
        );
    }
}

impl Render for HullConversationView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let empty_ready = self.turns.is_empty() && self.history_load == HistoryLoad::Ready;
        let find_matches = if self.find_state.is_open() {
            self.search_matches(cx)
        } else {
            Vec::new()
        };
        let active_find_match = self
            .find_state
            .active_match()
            .filter(|_| !find_matches.is_empty())
            .map(|index| index % find_matches.len());
        let messages = self.render_messages(&find_matches, active_find_match, cx);
        let find_toolbar = self
            .find_state
            .is_open()
            .then(|| self.render_find_toolbar(&find_matches, active_find_match, cx));
        let header = div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .pt(px(spacing::XL))
            .flex()
            .items_center()
            .gap(px(spacing::SM))
            .child(
                div()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Hull"),
            )
            .when(self.away, |header| {
                header.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(cx.hull_theme().accent)
                        .child("Away is on"),
                )
            });
        div()
            .id("hull-conversation")
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if !event.is_held
                    && cx
                        .try_global::<crate::keymap::KeymapState>()
                        .is_some_and(|keymap| {
                            crate::keymap::matches_state(
                                event,
                                crate::keymap::ActionId::FindInChat,
                                keymap,
                            )
                        })
                {
                    this.open_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key.eq_ignore_ascii_case("escape") && !event.is_held {
                    if this.find_state.is_open() {
                        this.close_find(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    } else if this.dismiss_command_suggestions(window, cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(theme.bg)
            .child(header)
            .child(self.render_message_region(empty_ready, messages, find_toolbar, cx))
            .when(!empty_ready, |view| {
                view.child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape"
                                && (this.sending || this.streaming_command.is_some())
                            {
                                this.stop(cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(self.render_composer(cx)),
                )
            })
    }
}

impl Focusable for HullConversationView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

#[derive(Clone, Copy)]
struct FindPresentation<'a> {
    matches: &'a [find::ChatFindMatch],
    active_match: Option<usize>,
    turn_index: usize,
}

struct TurnPresentation<'a> {
    copied_command: Option<CommandId>,
    local_errors: &'a HashMap<CommandId, String>,
    stream_unavailable: &'a HashSet<CommandId>,
    sending: bool,
    composer_has_draft: bool,
    response_text: Option<(String, bool)>,
}

fn render_turn(
    turn: &HostConversationTurn,
    weak: &gpui::WeakEntity<HullConversationView>,
    presentation: TurnPresentation<'_>,
    find_presentation: FindPresentation<'_>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let command = turn.command_id;
    let copied = presentation.copied_command == Some(command);
    let local_error_message = presentation.local_errors.get(&command).map(String::as_str);
    let local_error = local_error_message.is_some();
    let retry_status = local_error || presentation.stream_unavailable.contains(&command);
    let sending = presentation.sending;
    let composer_has_draft = presentation.composer_has_draft;
    let user_highlights = find::highlight_styles(
        find_presentation.matches,
        find_presentation.active_match,
        find_presentation.turn_index,
        find::ChatFindTarget::User,
        cx,
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            div().w_full().flex().justify_end().child(
                div()
                    .max_w(px(520.))
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.surface)
                    .px(px(spacing::MD))
                    .py(px(spacing::SM))
                    .text_size(px(BODY_SIZE))
                    .text_color(theme.text)
                    .child(find::render_text(turn.user_text.clone(), user_highlights)),
            ),
        )
        .when_some(presentation.response_text, |this, response| {
            this.child(render_response(
                turn,
                weak,
                copied,
                response,
                find_presentation,
                cx,
            ))
        })
        .when_some(
            render_turn_status(
                turn,
                weak,
                local_error_message,
                retry_status,
                sending,
                composer_has_draft,
                cx,
            ),
            gpui::ParentElement::child,
        )
}

fn render_response(
    turn: &HostConversationTurn,
    weak: &gpui::WeakEntity<HullConversationView>,
    copied: bool,
    (text, unconfirmed): (String, bool),
    find_presentation: FindPresentation<'_>,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let command = turn.command_id;
    let assistant_highlights = find::highlight_styles(
        find_presentation.matches,
        find_presentation.active_match,
        find_presentation.turn_index,
        find::ChatFindTarget::Assistant,
        cx,
    );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .when(unconfirmed, |this| {
            this.child(
                div()
                    .id(format!("hull-unconfirmed-partial-{command}"))
                    .debug_selector(|| format!("hull-unconfirmed-partial-{command}"))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Unconfirmed partial reply"),
            )
        })
        .child(
            div()
                .w_full()
                .text_size(px(BODY_SIZE))
                .text_color(if unconfirmed {
                    theme.text_muted
                } else {
                    theme.text
                })
                .child(if assistant_highlights.is_empty() {
                    crate::components::markdown_text(
                        format!("hull-reply-{command}"),
                        text.clone(),
                        unconfirmed,
                        cx,
                    )
                    .into_any_element()
                } else {
                    find::render_text(text.clone(), assistant_highlights)
                }),
        )
        .when(
            !unconfirmed && turn.state == HostConversationTurnState::Completed,
            |this| {
                this.child(div().w_full().flex().justify_end().child(
                    crate::components::copy_button(
                        format!("hull-copy-{command}"),
                        "Copy reply".to_owned(),
                        text.clone(),
                        copied,
                        {
                            let weak = weak.clone();
                            move |_, cx| {
                                // The view or window may already be closed.
                                weak.update(cx, |this, cx| {
                                    this.show_copied(command, cx);
                                })
                                .ok();
                            }
                        },
                        cx,
                    ),
                ))
            },
        )
}

#[expect(
    clippy::too_many_lines,
    clippy::fn_params_excessive_bools,
    reason = "The turn-status renderer keeps its related visual states and boolean state inputs together."
)]
fn render_turn_status(
    turn: &HostConversationTurn,
    weak: &gpui::WeakEntity<HullConversationView>,
    local_error_message: Option<&str>,
    retry_status: bool,
    sending: bool,
    composer_has_draft: bool,
    cx: &gpui::App,
) -> Option<gpui::Div> {
    let theme = cx.hull_theme();
    let command = turn.command_id;
    let local_error = local_error_message.is_some();
    let retry_selector = format!("hull-refresh-status-{command}");
    let has_status = turn.state == HostConversationTurnState::Pending
        || retry_status
        || turn.state == HostConversationTurnState::Uncertain
        || turn.state == HostConversationTurnState::Failed;
    if !has_status {
        return None;
    }

    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when(
                turn.state == HostConversationTurnState::Pending && !local_error,
                |this| {
                    this.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::XS))
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child(crate::hull_spinner::hull_spinner(
                                crate::theme::HULL_SPINNER_INLINE_SIZE,
                                true,
                                cx,
                            ))
                            .child("Waiting for a reply…"),
                    )
                },
            )
            .when(retry_status, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XS))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .debug_selector(|| "hull-runtime-error".to_owned())
                                .text_color(if local_error_message.is_some() {
                                    theme.status_error
                                } else {
                                    theme.status_waiting
                                })
                                .child(
                                    local_error_message
                                        .unwrap_or("Could not confirm the reply. This message was not resent.")
                                        .to_owned(),
                                ),
                        )
                        .child(
                            Button::new(retry_selector.clone())
                                .debug_selector({
                                    let retry_selector = retry_selector.clone();
                                    move || retry_selector.clone()
                                })
                                .label("Check again")
                                .small()
                                .ghost()
                                .on_click({
                                    let weak = weak.clone();
                                    move |_, _, cx| {
                                        // The view or window may already be closed.
                                        weak.update(cx, |view, cx| {
                                            view.retry_stream_status(cx);
                                        }).ok();
                                    }
                                }),
                        ),
                )
            })
            .when(
                turn.state == HostConversationTurnState::Uncertain && !local_error,
                |this| {
                    this.child(
                        div()
                            .text_size(px(META_SIZE))
                            .debug_selector(|| "hull-unconfirmed-status".to_owned())
                            .text_color(theme.status_waiting)
                            .child("Could not confirm the reply. This message was not resent."),
                    )
                },
            )
            .when(turn.state == HostConversationTurnState::Failed, |this| {
                this.child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.status_error)
                        .child(
                            turn.failure
                                .clone()
                                .unwrap_or_else(|| "Could not complete the reply.".to_owned()),
                        ),
                )
                .when(
                    turn.failure
                        .as_deref()
                        .is_some_and(|failure| failure.contains("Connect a provider in Settings")),
                    |this| {
                        this.child(
                            div().flex().child(
                                Button::new("hull-chat-open-settings")
                                    .label("Open Settings")
                                    .small()
                                    .outline()
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(
                                            Box::new(crate::keymap::OpenSettings),
                                            cx,
                                        );
                                    }),
                            ),
                        )
                    },
                )
                .when(is_editable_unadmitted_turn(turn), |this| {
                    let command = turn.command_id;
                    let edit_selector = format!("hull-edit-retry-{command}");
                    let message_preview = turn.user_text.chars().take(40).collect::<String>();
                    let disabled_reason = if sending {
                        Some("Wait for the current message to finish sending.")
                    } else if composer_has_draft {
                        Some("Finish or clear your draft first.")
                    } else {
                        None
                    };
                    this.child(
                        Button::new(edit_selector.clone())
                            .debug_selector({
                                let edit_selector = edit_selector.clone();
                                move || edit_selector.clone()
                            })
                            .label("Edit and retry")
                            .accessibility_label(format!("Edit and retry: {message_preview}"))
                            .small()
                            .ghost()
                            .disabled(disabled_reason.is_some())
                            .tooltip(
                                disabled_reason
                                    .unwrap_or("Load into the composer. Choose Send when ready."),
                            )
                            .on_click({
                                let weak = weak.clone();
                                move |_, window, cx| {
                                    // The view or window may already be closed.
                                    weak.update(cx, |view, cx| {
                                        view.edit_unadmitted_turn(command, window, cx);
                                    }).ok();
                                }
                            }),
                    )
                })
            }),
    )
}
