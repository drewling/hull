use super::*;
use crate::components::{empty_state, error_state, loading_state};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{
    CHAT_COLUMN_MAX_WIDTH, CONTROL_HEIGHT, ICON_SIZE, ICON_SIZE_SM, INBOX_REVIEW_LINK_KIND_WIDTH,
    STATUS_DOT_SIZE, SURFACE_RADIUS, spacing,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, kbd::Kbd};

mod list;
mod review_links;

impl DecisionsView {
    pub(super) fn render_inline_answer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut content = div()
            .id("inline-question-content")
            .debug_selector({
                let decision = self.state.selected;
                move || format!("inline-question-{decision:?}")
            })
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM));
        if let Some(message) = &self.state.answer_confirmation {
            content = content.child(presentation::render_answer_confirmation(message, cx));
        }
        if let Some(snapshot) = self.state.selected().cloned() {
            content = self.render_selected_detail(content, &snapshot, window, cx);
            if !self.state.can_answer() && self.state.pending_answer.is_none() {
                let state = snapshot.request.state;
                content = content.child(
                    div()
                        .debug_selector(move || format!("inline-question-state-{state:?}"))
                        .text_color(cx.hull_theme().text_muted)
                        .child(match state {
                            hull_core::DecisionState::Open => "Waiting elsewhere",
                            hull_core::DecisionState::Answered => "Answered",
                            hull_core::DecisionState::Cancelled => "Question cancelled",
                        }),
                );
            }
        } else if self.direct_decision_loading.is_some() {
            content = content.child(loading_state("Loading question…", cx));
        }
        content = self.render_detail_status(content, cx);
        div()
            .w_full()
            .key_context("Inbox")
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(|this, event, window, cx| {
                if this.handle_inbox_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, event, _, cx| {
                if this
                    .dictation
                    .update(cx, |dictation, cx| dictation.key_up(event, cx))
                {
                    cx.stop_propagation();
                }
            }))
            .child(content)
            .when(self.state.can_answer(), |view| {
                view.child(self.render_answer_footer(window, cx))
            })
    }

    pub(super) fn render_detail(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let has_visible_rows = self.state.visible_rows().next().is_some();
        let no_decision_selected = self.state.selected().is_none() && self.state.selected.is_none();
        let detail_hint = if no_decision_selected
            && self.state.status == InboxStatus::Ready
            && has_visible_rows
        {
            Some("Select a question to see its details.")
        } else if no_decision_selected
            && self.state.status == InboxStatus::Ready
            && !has_visible_rows
        {
            Some("When a question needs your attention, its details will appear here.")
        } else {
            None
        };
        let mut content = div()
            .id("inbox-detail-content")
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .px(px(spacing::LG))
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .when_some(detail_hint, |content, message| {
                content.flex_1().min_h_0().justify_center().child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .text_center()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(message),
                )
            });
        if let Some(snapshot) = self.state.selected().cloned() {
            content = self.render_selected_detail(content, &snapshot, window, cx);
        } else if self.state.selected.is_some()
            && self.state.direct_detail_id() == self.state.selected
            && self.direct_decision_loading == self.state.selected
        {
            content = content.child(
                div()
                    .id("inbox-direct-detail-loading")
                    .child(loading_state("Loading decision…", cx)),
            );
        }
        content = self.render_detail_status(content, cx);
        content = content.child(self.render_loop_stop_retry(cx));
        let body = div()
            .id("decision-detail-scroll")
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .py(px(spacing::LG))
            .pb(px(spacing::LG))
            .flex()
            .flex_col()
            .items_center()
            .child(content)
            .when(!self.state.can_answer(), gpui::Styled::flex_1);
        let detail = div()
            .id("decision-detail")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(body);
        if self.state.can_answer() {
            detail.child(self.render_answer_footer(window, cx))
        } else {
            detail
        }
    }

    fn render_selected_detail(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let request = &snapshot.request;
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let project = self
            .state
            .project_names
            .get(&request.scope.project())
            .map_or("Unknown project", String::as_str);
        let blocking = if request.blocked.items.is_empty() {
            "Doesn't block other work".to_owned()
        } else {
            format!("Blocks {} tasks", request.blocked.items.len())
        };
        content = content
            .child(
                div()
                    .w_full()
                    .text_size(px(TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(request.question.clone()),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!("{requester} · {project} · {blocking}")),
            );
        if !request.blocked.summary.trim().is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(BODY_SIZE))
                    .child(request.blocked.summary.clone()),
            );
        }
        for item in &request.blocked.items {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .child(item.summary.clone()),
            );
        }
        for evidence in &request.evidence {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Evidence: {}",
                        Self::review_file_name(evidence.path.as_str())
                    )),
            );
        }
        if !request.review_links.is_empty() {
            content = content.child(self.render_review_links(
                &request.review_links,
                request.scope.project(),
                request.id,
                cx,
            ));
        }
        if let Some(banner) = self.notices.banner() {
            content = content.child(
                div()
                    .w_full()
                    .text_color(theme.status_waiting)
                    .child(banner),
            );
        }
        let dictation = self.dictation.read(cx);
        let status = self.state.answer_status.clone().or_else(|| {
            dictation
                .message()
                .or_else(|| dictation.notice())
                .map(str::to_owned)
        });
        if let Some(status) = &status {
            content = content.child(self.render_answer_status(status, cx));
        }
        self.render_answers(content, snapshot, window, cx)
    }
}

impl DecisionsView {
    fn render_answer_status(&self, status: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let row = div().w_full().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(status.to_owned()),
        );
        if self.state.can_retry_answer() || self.state.answer_retry_in_flight {
            let retry_label = if self.state.answer_retry_in_flight {
                "Retrying…".to_owned()
            } else {
                cx.try_global::<crate::keymap::KeymapState>()
                    .and_then(|keymap| {
                        crate::keymap::display_state_chord(
                            crate::keymap::ActionId::RetryInbox,
                            keymap,
                        )
                    })
                    .map_or_else(
                        || "Retry".to_owned(),
                        |shortcut| format!("Retry ({shortcut})"),
                    )
            };
            row.child(
                Button::new("retry-inbox-inline")
                    .label(retry_label)
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            )
        } else {
            row
        }
    }

    fn render_answers(
        &self,
        content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut content = content;
        if self.state.can_answer() {
            content = self.render_answer_entry(content, snapshot, window, cx);
        }
        if let Some(input) = self.confirmation.clone() {
            content = self.render_confirmation(content, input, window, cx);
        }
        content
    }

    fn render_answer_entry(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let request = &snapshot.request;
        content = self.render_answer_choices(content, request, window, cx);
        if !answer_choices(request, &self.state.draft).is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .mt(px(spacing::LG))
                    .mb(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("Or answer yourself"),
            );
        }
        content = content.child(
            div()
                .id("inbox-answer-editor-events")
                .debug_selector(|| "inbox-answer-editor".to_owned())
                .w_full()
                .capture_key_down(cx.listener(|this, event, window, cx| {
                    if this.handle_inbox_editor_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Textarea::new(&self.editor)
                        .w_full()
                        .aria_label("Your answer")
                        .h(px(INBOX_ANSWER_INPUT_HEIGHT)),
                ),
        );
        content
    }

    fn render_answer_choices(
        &self,
        content: gpui::Stateful<gpui::Div>,
        request: &hull_core::DecisionRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let choices = answer_choices(request, "");
        if choices.is_empty() {
            return content;
        }
        let decision_id = request.id;
        let active = self.choice_focus_handle.is_focused(window);
        let focus_index = self
            .choice_focus
            .filter(|(id, _)| *id == decision_id)
            .map_or(0, |(_, index)| index.min(choices.len() - 1));
        let choice_count = choices.len();
        let rows = choices
            .into_iter()
            .enumerate()
            .map(|(index, (_, _, label))| {
                let checked = self.choice_selection == Some((decision_id, index));
                let keyboard_focused = active && focus_index == index;
                let mut row = HullRow::new(("answer-choice", index))
                    .selected(checked)
                    .radio(checked)
                    .keyboard_focused(keyboard_focused)
                    .accessibility_label(label.clone())
                    .min_h(px(CONTROL_HEIGHT))
                    .px_3()
                    .py(px(spacing::XS))
                    .flex()
                    .items_start()
                    .gap(px(spacing::SM))
                    .when(index + 1 < choice_count, |row| {
                        row.border_b_1().border_color(theme.border)
                    })
                    .child(
                        div()
                            .size(px(ICON_SIZE))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(if checked { theme.accent } else { theme.border })
                            .when(checked, |ring| {
                                ring.child(
                                    div()
                                        .size(px(STATUS_DOT_SIZE))
                                        .rounded_full()
                                        .bg(theme.accent),
                                )
                            }),
                    )
                    .child(div().flex_1().min_w_0().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_answer_choice(decision_id, index, window, cx);
                    }));
                if index < 2 {
                    let key = (index + 1).to_string();
                    let hint = gpui::Keystroke::parse(&key).map_or_else(
                        |_| div().child(key.clone()).into_any_element(),
                        |stroke| Kbd::new(stroke).into_any_element(),
                    );
                    row = row.child(hint);
                }
                row.into_any_element()
            })
            .collect::<Vec<_>>();
        content
            .child(
                div()
                    .w_full()
                    .mt(px(spacing::LG))
                    .mb(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("Choose an answer"),
            )
            .child(
                div()
                    .id("inbox-answer-choices")
                    .w_full()
                    .role(gpui::Role::RadioGroup)
                    .aria_label("Choose an answer")
                    .track_focus(&self.choice_focus_handle)
                    .focusable()
                    .tab_stop(true)
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(px(SURFACE_RADIUS))
                    .bg(theme.raised)
                    .overflow_hidden()
                    .children(rows),
            )
    }

    pub(super) fn select_answer_choice(
        &mut self,
        decision: DecisionId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self
            .state
            .selected()
            .filter(|row| row.request.id == decision)
        else {
            return;
        };
        if !self.state.can_answer() || index >= answer_choices(&snapshot.request, "").len() {
            return;
        }
        if self.state.answer_status.as_deref() == Some(super::answer::CHOOSE_ANSWER_HINT) {
            self.state.answer_status = None;
        }
        self.choice_selection = Some((decision, index));
        self.choice_focus = Some((decision, index));
        self.choice_focus_handle.focus(window, cx);
        cx.notify();
    }

    fn render_answer_footer(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let choice_selected = self.selected_answer_choice().is_some();
        let can_answer = self.state.selected().is_some_and(|snapshot| {
            super::footer_can_answer(&snapshot.request, &self.state.draft, choice_selected)
        });
        let answer_action_tooltip = inbox_shortcut_label(
            cx.try_global::<crate::keymap::KeymapState>(),
            crate::keymap::ActionId::AnswerInbox,
            "⌘↵",
            "Answer",
        );
        let answer_tooltip = if can_answer {
            answer_action_tooltip
        } else {
            format!("{answer_action_tooltip}\nChoose an answer first")
        };
        let answer_disabled = !can_answer || self.state.answer_in_flight;
        let footer_content = div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .mx_auto()
            .px(px(spacing::LG))
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .when(!self.inline, |footer| {
                footer.child(
                    div()
                        .id("inbox-keyboard-hint")
                        .flex_1()
                        .min_w_0()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .truncate()
                        .child(inbox_keyboard_hint_for(
                            cx.try_global::<crate::keymap::KeymapState>(),
                            self.can_retry_selected(),
                        )),
                )
            })
            .when(!self.inline, |footer| {
                footer.child(
                    Button::new("snooze-decision-footer")
                        .label(inbox_action_label(
                            crate::keymap::ActionId::SnoozeInbox,
                            "H",
                            "Snooze",
                            cx,
                        ))
                        .small()
                        .disabled(self.state.answer_in_flight)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.snooze_selected(window, cx)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(self.state.can_answer(), |actions| {
                        actions.child(self.render_answer_voice_controls(window, cx))
                    })
                    .child(
                        div()
                            .id("answer-decision-tooltip")
                            .tooltip(move |window, cx| {
                                Tooltip::new(answer_tooltip.clone()).build(window, cx)
                            })
                            .child(
                                Button::new("answer-decision-footer")
                                    .debug_selector(|| "answer-decision-footer".to_owned())
                                    .label(if can_answer {
                                        inbox_action_label(
                                            crate::keymap::ActionId::AnswerInbox,
                                            "⌘↵",
                                            "Answer",
                                            cx,
                                        )
                                    } else {
                                        "Answer".to_owned()
                                    })
                                    .small()
                                    .primary()
                                    .disabled(answer_disabled)
                                    .on_click(cx.listener(|this, _, _, cx| this.answer_footer(cx))),
                            ),
                    ),
            );
        div()
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .child(footer_content)
    }

    fn render_confirmation(
        &self,
        content: gpui::Stateful<gpui::Div>,
        input: AnswerDecisionInput,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        content.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .child("Approve this exact action? This permits the action shown above.")
                .child(
                    div()
                        .id("approval-confirmation-controls")
                        .flex()
                        .gap_2()
                        .track_focus(&self.confirmation_group_focus)
                        .tab_group()
                        .tab_stop(false)
                        .child(crate::theme::focus_ring(
                            Button::new("cancel-approval")
                                .label("Cancel")
                                .small()
                                .tab_stop(false)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_confirmation(window, cx);
                                })),
                            &self.confirmation_cancel_focus,
                            window,
                            cx,
                        ))
                        .child(crate::theme::focus_ring(
                            Button::new("confirm-approval")
                                .label("Approve exact action")
                                .small()
                                .tab_stop(false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.begin_submission(input.clone(), cx);
                                })),
                            &self.confirmation_confirm_focus,
                            window,
                            cx,
                        )),
                ),
        )
    }

    fn render_detail_status(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        for event in &self.history {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(event.clone()),
            );
        }
        if let Some(error) = self.notices.error.as_ref() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
        }
        if self.state.error.is_some()
            || self.notices.error.is_some()
            || (self.can_retry_selected() && !self.state.can_retry_answer())
        {
            content = content.child(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            );
        }
        content
    }
}

fn inbox_keyboard_hint_for(
    keymap: Option<&crate::keymap::KeymapState>,
    retry_available: bool,
) -> String {
    use crate::keymap::{ActionId, display_state_chord};

    let chord = |action: ActionId, fallback: &str| match keymap {
        Some(state) => display_state_chord(action, state),
        None => Some(fallback.to_owned()),
    };
    let next = chord(ActionId::NextInbox, "J");
    let previous = chord(ActionId::PreviousInbox, "K");
    let mut hints = Vec::new();
    match (next, previous) {
        (Some(next), Some(previous)) => hints.push(format!("{next}/{previous} move")),
        (Some(chord), None) | (None, Some(chord)) => hints.push(format!("{chord} move")),
        (None, None) => hints.push("Move between questions".to_owned()),
    }
    if let Some(action) = chord(ActionId::SnoozeInbox, "H") {
        hints.push(format!("{action} snooze"));
    }
    if retry_available {
        hints.extend(chord(ActionId::RetryInbox, "R").map(|action| format!("{action} retry")));
    }
    hints.join(" · ")
}

fn inbox_action_label(
    action: crate::keymap::ActionId,
    fallback: &str,
    label: &str,
    cx: &Context<DecisionsView>,
) -> String {
    inbox_shortcut_label(
        cx.try_global::<crate::keymap::KeymapState>(),
        action,
        fallback,
        label,
    )
}

fn inbox_shortcut_label(
    keymap: Option<&crate::keymap::KeymapState>,
    action: crate::keymap::ActionId,
    fallback: &str,
    label: &str,
) -> String {
    let chord = match keymap {
        Some(state) => crate::keymap::display_state_chord(action, state),
        None => Some(fallback.to_owned()),
    };
    chord.map_or_else(|| label.to_owned(), |chord| format!("{label} · {chord}"))
}

pub(super) fn handle_choice_key(
    this: &mut DecisionsView,
    event: &gpui::KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<DecisionsView>,
) -> bool {
    if event.is_held
        || event.keystroke.modifiers.platform
        || event.keystroke.modifiers.control
        || event.keystroke.modifiers.alt
        || event.keystroke.modifiers.shift
        || this.editor.read(cx).focus_handle(cx).is_focused(window)
    {
        return false;
    }
    let Some(snapshot) = this.state.selected() else {
        return false;
    };
    let decision_id = snapshot.request.id;
    let choices = answer_choices(&snapshot.request, "");
    if choices.is_empty() {
        return false;
    }
    let current = this
        .choice_focus
        .filter(|(id, _)| *id == decision_id)
        .map_or(0, |(_, index)| index.min(choices.len() - 1));
    match event.keystroke.key.to_ascii_lowercase().as_str() {
        "1" | "2" => {
            let index = event
                .keystroke
                .key
                .parse::<usize>()
                .unwrap_or(0)
                .saturating_sub(1);
            if index < choices.len() {
                this.select_answer_choice(decision_id, index, window, cx);
                window.prevent_default();
                true
            } else {
                false
            }
        }
        "j" | "down" => {
            this.choice_focus = Some((decision_id, (current + 1) % choices.len()));
            this.choice_focus_handle.focus(window, cx);
            cx.notify();
            window.prevent_default();
            true
        }
        "k" | "up" => {
            this.choice_focus = Some((
                decision_id,
                if current == 0 {
                    choices.len() - 1
                } else {
                    current - 1
                },
            ));
            this.choice_focus_handle.focus(window, cx);
            cx.notify();
            window.prevent_default();
            true
        }
        "enter" | "space" => {
            this.select_answer_choice(decision_id, current, window, cx);
            window.prevent_default();
            true
        }
        _ => false,
    }
}

pub(super) fn answer_choices(
    request: &hull_core::DecisionRequest,
    draft: &str,
) -> Vec<(DecisionOptionId, DecisionResponsePayload, String)> {
    request
        .response_options
        .iter()
        .flat_map(|option| {
            option_payloads(option, draft)
                .into_iter()
                .map(|payload| {
                    (
                        option.id,
                        payload.clone(),
                        super::presentation::option_button_label(&option.label, &payload),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod inbox_shortcut_hint_tests {
    use super::{inbox_keyboard_hint_for, inbox_shortcut_label};
    use crate::keymap::{ActionId, KeymapState};

    #[test]
    fn inbox_hints_follow_custom_bindings_and_omit_unbound_actions() {
        let directory = tempfile::tempdir().expect("temporary keymap directory");
        let mut keymap = KeymapState::with_path(directory.path().join("keymap.json"));
        keymap
            .set(ActionId::NextInbox, Some("n".to_owned()))
            .expect("customize Next");
        keymap
            .set(ActionId::PreviousInbox, None)
            .expect("unbind Previous");
        keymap
            .set(ActionId::SnoozeInbox, None)
            .expect("unbind Snooze");
        keymap
            .set(ActionId::AcceptInbox, Some("a".to_owned()))
            .expect("customize Accept");
        keymap
            .set(ActionId::RetryInbox, None)
            .expect("unbind Retry");

        let hint = inbox_keyboard_hint_for(Some(&keymap), true);
        assert_eq!(hint, "N move");
        assert_eq!(inbox_keyboard_hint_for(None, false), "J/K move · H snooze");
        keymap
            .set(ActionId::AnswerInbox, Some("secondary-shift-a".to_owned()))
            .expect("customize Answer");
        let answer_chord = crate::keymap::display_state_chord(ActionId::AnswerInbox, &keymap)
            .expect("custom Answer binding is displayed");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            format!("Answer · {answer_chord}")
        );
        assert_eq!(
            inbox_shortcut_label(None, ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer · ⌘↵"
        );
        keymap
            .set(ActionId::AnswerInbox, None)
            .expect("unbind Answer");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer"
        );
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::SnoozeInbox, "H", "Snooze"),
            "Snooze"
        );
    }
}
