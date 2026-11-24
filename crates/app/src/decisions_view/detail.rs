use super::*;
use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::components::{empty_state, error_state, loading_state};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{
    CONTROL_HEIGHT, CONTROL_RADIUS, ICON_SIZE, ICON_SIZE_SM, INBOX_ANSWER_INPUT_SIZE,
    INBOX_LOAD_RETRY_BUTTON_WIDTH, INBOX_REFRESH_RETRY_BUTTON_WIDTH, INBOX_RETRY_BUTTON_WIDTH,
    INBOX_RETRY_STATUS_GAP, LABEL_SIZE, STATUS_DOT_SIZE, SURFACE_RADIUS, spacing,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::{Icon, IconName};
use gpui_kit::TestSupportExt;

mod list;
mod review_links;

impl DecisionsView {
    pub(super) fn render_inline_answer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let content = self.render_inline_answer_content(window, cx);
        div()
            .w_full()
            .key_context("Inbox")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &FocusInboxChoices, window, cx| {
                this.focus_inbox_choices(window, cx);
            }))
            .capture_key_down(cx.listener(|this, event, window, cx| {
                if this.handle_inbox_key(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, _, cx| {
                    this.dictation.update(cx, |dictation, cx| {
                        dictation.modifiers_changed(event.modifiers, cx)
                    });
                },
            ))
            .on_key_up(cx.listener(|this, event, _, cx| {
                if this
                    .dictation
                    .update(cx, |dictation, cx| dictation.key_up(event, cx))
                {
                    cx.stop_propagation();
                }
            }))
            .child(content)
            .children(self.render_triage_retry(cx))
    }

    fn render_inline_answer_content(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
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
            let selected_command_pending = self.state.selected_has_pending_answer()
                && self.state.selected().is_some_and(|snapshot| {
                    snapshot.request.state == hull_core::DecisionState::Open
                });
            if !self.state.can_answer() && !selected_command_pending {
                content = content.child(div().text_color(cx.hull_theme().text_muted).child(
                    match snapshot.request.state {
                        hull_core::DecisionState::Open => "Waiting elsewhere",
                        hull_core::DecisionState::Answered => "Answered",
                        hull_core::DecisionState::Cancelled => "Question cancelled",
                    },
                ));
            }
        } else if self.direct_decision_loading.is_some() {
            content = content.child(loading_state("Loading question…", cx));
        }
        let pending_answer_visible = self.state.selected_has_pending_answer()
            && self
                .state
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == hull_core::DecisionState::Open);
        if self.state.can_answer() || pending_answer_visible {
            content = content.child(self.render_answer_footer(cx));
        }
        self.render_detail_status(content, cx)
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
        let body = div()
            .id("decision-detail-scroll")
            .min_h_0()
            .min_w_0()
            .flex_1()
            .overflow_y_scroll()
            .py(px(spacing::LG))
            .pb(px(spacing::LG))
            .flex()
            .flex_col()
            .items_center()
            .child(content);
        let detail = div()
            .id("decision-detail")
            .track_focus(&self.detail_focus_handle)
            .tab_stop(false)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(body);
        let can_answer = self.state.can_answer();
        let pending_answer_visible = self.state.selected_has_pending_answer()
            && self
                .state
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == hull_core::DecisionState::Open);
        if can_answer || pending_answer_visible {
            let detail = detail.child(self.render_answer_footer(cx));
            if can_answer {
                detail.children(self.render_triage_retry(cx))
            } else {
                detail
            }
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
        if self.interrupted_decisions.contains(&request.id) {
            content = content.child(div().id("question-source-interrupted").debug_selector(|| "question-source-interrupted".to_owned()).text_color(theme.text_muted).child(
                "This question’s earlier run was interrupted, so it can’t resume. Send a message to continue.",
            ));
        }
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let project = request.scope.project().map_or("Hull", |project| {
            self.state
                .project_names
                .get(&project)
                .map_or("Unknown project", String::as_str)
        });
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
        let project_id = request.scope.project();
        let requester_id = request.origin.requester;
        let requester_available = project_id.map_or_else(
            || requester_id == self.data.hull_seat_id(),
            |project| self.state.seat_names.contains_key(&(project, requester_id)),
        );
        if !self.inline && requester_available {
            content = content.child(
                div().flex().items_start().child(
                    inbox_button_tooltip(
                        Button::new("open-requesting-seat")
                            .label("Open seat")
                            .accessibility_label(format!("Open {requester}"))
                            .small()
                            .outline(),
                        format!("Open {requester}"),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenRequestingSeat {
                            project: project_id,
                            seat: requester_id,
                        });
                    })),
                ),
            );
        }
        if self.state.can_answer() {
            let status = match snapshot.away_triage {
                None => "Hull’s review of this question isn’t confirmed.",
                Some(hull_core::AwayTriage::Ready) => {
                    "Ready for Hull to review when Away; delivery can’t be confirmed."
                }
                Some(hull_core::AwayTriage::Claimed { .. }) => {
                    "A request for Hull was recorded; progress can’t be confirmed."
                }
            };
            content = content.child(
                div()
                    .id("triage-status")
                    .debug_selector(|| "triage-status".to_owned())
                    .role(gpui::Role::Status)
                    .aria_label(status)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(status)
                    .test_support(),
            );
            if matches!(
                snapshot.away_triage,
                Some(hull_core::AwayTriage::Claimed { retry: Some(_), .. })
            ) {
                content = content.child(
                    div()
                        .id("triage-earlier-links")
                        .role(gpui::Role::Status)
                        .aria_label("Earlier requests aren’t shown here.")
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child("Earlier requests aren’t shown here.")
                        .test_support(),
                );
            }
        }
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
        let mut content = self.render_answers(content, snapshot, window, cx);
        let dictation = self.dictation.read(cx);
        let status = self.state.answer_status.clone().or_else(|| {
            dictation
                .message()
                .or_else(|| dictation.notice())
                .map(str::to_owned)
        });
        if let Some(status) = status {
            content = content.child(self.render_answer_status(&status, cx));
        }
        content.children(self.render_correction(cx))
    }
}

impl DecisionsView {
    fn render_answer_status(&self, status: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let working = self.state.selected_has_pending_answer() && self.state.answer_in_flight;
        let progress_label = if status == super::answer::ANSWER_CHECKING_STATUS {
            "Checking…"
        } else {
            "Sending…"
        };
        let can_retry = self.state.can_retry_answer();
        let status_color = if can_retry {
            theme.status_error
        } else {
            theme.text_muted
        };
        let mut row = div().w_full().flex().items_center().gap_2();
        if working {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(INBOX_RETRY_STATUS_GAP))
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(crate::hull_spinner::hull_spinner(
                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                        true,
                        cx,
                    ))
                    .child(progress_label),
            );
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(LABEL_SIZE))
                    .text_color(status_color)
                    .child(status.to_owned()),
            );
        }
        if can_retry {
            let tooltip = inbox_shortcut_label(
                cx.try_global::<crate::keymap::KeymapState>(),
                crate::keymap::ActionId::RetryInbox,
                "R",
                "Retry",
            );
            row.child(inbox_button_tooltip(
                Button::new("retry-inbox-inline")
                    .label("Retry")
                    .w(px(INBOX_RETRY_BUTTON_WIDTH))
                    .h(px(CONTROL_HEIGHT))
                    .rounded(px(CONTROL_RADIUS))
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                tooltip,
            ))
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
        let selected_command_pending = self.state.selected_has_pending_answer()
            && self
                .state
                .selected()
                .is_some_and(|snapshot| snapshot.request.state == hull_core::DecisionState::Open);
        if self.state.can_answer() || selected_command_pending {
            content = self.render_answer_entry(content, snapshot, window, cx);
        } else if self
            .state
            .handling_rows
            .iter()
            .any(|row| row.request.id == snapshot.request.id)
        {
            let theme = cx.hull_theme();
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Hull is handling this question"),
            );
            let choices = answer_choices(&snapshot.request, "");
            if !choices.is_empty() {
                content = content.child(
                    div()
                        .mt(px(spacing::SM))
                        .text_size(px(META_SIZE))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("Options"),
                );
                for (_, _, label) in choices {
                    content = content.child(
                        div()
                            .text_color(theme.text_muted)
                            .child(format!("• {label}")),
                    );
                }
            }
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
                    .child("Or add your own"),
            );
        }
        content = content.child(self.render_custom_answer_field(window, cx));
        content
    }

    fn render_custom_answer_field(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        div()
            .w_full()
            .rounded(px(SURFACE_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(
                if self.state.selected_has_pending_answer() && self.state.answer_in_flight {
                    theme.surface
                } else {
                    theme.raised
                },
            )
            .px(px(spacing::SM))
            .pt(px(spacing::XS))
            .pb(px(spacing::XXS))
            .child(
                div()
                    .id("inbox-answer-editor-events")
                    .debug_selector(|| "inbox-answer-editor".to_owned())
                    .w_full()
                    .capture_action(|_: &gpui_component::input::IndentInline, window, cx| {
                        window.focus_next(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .capture_action(|_: &gpui_component::input::OutdentInline, window, cx| {
                        window.focus_prev(cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .capture_key_down(cx.listener(|this, event, window, cx| {
                        if this.handle_inbox_editor_key(event, window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        Textarea::new(&self.editor)
                            .appearance(true)
                            .bordered(true)
                            .bg(gpui::transparent_black())
                            .border_color(gpui::transparent_black())
                            .w_full()
                            .text_size(px(INBOX_ANSWER_INPUT_SIZE))
                            .aria_label("Your answer")
                            .readonly(self.state.selected_has_pending_answer())
                            .h(px(INBOX_ANSWER_INPUT_HEIGHT)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .mt(px(spacing::XXS))
                    .h(px(CONTROL_HEIGHT_SM))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(self.render_answer_voice_controls(window, cx)),
            )
    }

    fn render_answer_choices(
        &self,
        content: gpui::Stateful<gpui::Div>,
        request: &hull_core::DecisionRequest,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let choices = answer_choices(request, "");
        if choices.is_empty() {
            return content;
        }
        let theme = cx.hull_theme();
        let pending = self.state.selected_has_pending_answer();
        let rows = self.render_answer_choice_rows(choices, request.id, window, cx);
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
                    .when(!pending, |group| group.focusable().tab_stop(true))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .children(rows),
            )
    }

    fn render_answer_choice_rows(
        &self,
        choices: Vec<(DecisionOptionId, DecisionResponsePayload, String)>,
        decision_id: DecisionId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let active = self.choice_focus_handle.is_focused(window);
        let focus_index = self
            .choice_focus
            .filter(|(id, _)| *id == decision_id)
            .map_or(0, |(_, index)| index.min(choices.len() - 1));
        choices
            .into_iter()
            .enumerate()
            .map(|(index, (_, _, label))| {
                self.render_answer_choice_row(
                    decision_id,
                    index,
                    label,
                    active && focus_index == index,
                    cx,
                )
            })
            .collect()
    }

    fn render_answer_choice_row(
        &self,
        decision_id: DecisionId,
        index: usize,
        label: String,
        keyboard_focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let pending = self.state.selected_has_pending_answer();
        let busy = pending && self.state.answer_in_flight;
        let checked = self.choice_selection == Some((decision_id, index));
        let accessibility_label = if pending {
            format!("{label}, unavailable while the answer is pending")
        } else {
            label.clone()
        };
        let mut row = HullRow::new(("answer-choice", index))
            .selected(checked)
            .rounded(px(SURFACE_RADIUS))
            .radio(checked)
            .keyboard_focused(keyboard_focused)
            .accessibility_label(accessibility_label)
            .min_h(px(CONTROL_HEIGHT))
            .py(px(spacing::XS))
            .flex()
            .items_start()
            .gap(px(spacing::SM))
            .child(answer_choice_indicator(checked, cx))
            .child(div().flex_1().min_w_0().child(label));
        if self.state.can_answer() {
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                this.select_answer_choice(decision_id, index, window, cx);
            }));
        }
        if busy {
            row = row.opacity(crate::theme::INBOX_PENDING_CHOICE_OPACITY);
        }
        if index < 2 {
            row.tooltip(format!("Choose · {}", index + 1))
                .into_any_element()
        } else {
            row.into_any_element()
        }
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

    fn render_answer_footer(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let choice_selected = self.selected_answer_choice().is_some();
        let can_answer = self.state.can_answer()
            && self.state.selected().is_some_and(|snapshot| {
                super::footer_can_answer(&snapshot.request, &self.state.draft, choice_selected)
            });
        let answer_disabled = !can_answer || self.state.answer_in_flight;
        let footer_content = div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .mx_auto()
            .px(px(spacing::LG))
            .py_2()
            .flex()
            .items_center()
            .justify_end()
            .gap_3()
            .child(
                div().flex().items_center().gap_2().child(
                    Button::new("answer-decision-footer")
                        .debug_selector(|| "answer-decision-footer".to_owned())
                        .label("Answer")
                        .w(px(INBOX_RETRY_BUTTON_WIDTH))
                        .h(px(CONTROL_HEIGHT))
                        .rounded(px(CONTROL_RADIUS))
                        .primary()
                        .disabled(answer_disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.answer_footer(cx))),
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
                    .id("inbox-detail-error")
                    .role(gpui::Role::Status)
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
        }
        if (self.state.error.is_some()
            && (self.inline
                || !matches!(
                    self.state.status,
                    InboxStatus::Failed | InboxStatus::Disconnected
                )))
            || self.notices.error.is_some()
        {
            let tooltip = inbox_shortcut_label(
                cx.try_global::<crate::keymap::KeymapState>(),
                crate::keymap::ActionId::RetryInbox,
                "R",
                "Retry",
            );
            content = content.child(inbox_button_tooltip(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                tooltip,
            ));
        }
        content
    }
}

fn inbox_keyboard_hint_for(keymap: Option<&crate::keymap::KeymapState>) -> String {
    use crate::keymap::{ActionId, display_state_chord};

    let chord = |action: ActionId, fallback: &str| match keymap {
        Some(state) => display_state_chord(action, state),
        None => Some(fallback.to_owned()),
    };
    let next = chord(ActionId::NextInbox, "J");
    let previous = chord(ActionId::PreviousInbox, "K");
    match (next, previous) {
        (Some(next), Some(previous)) => format!("{next}/{previous} move"),
        (Some(chord), None) | (None, Some(chord)) => format!("{chord} move"),
        (None, None) => "Move between questions".to_owned(),
    }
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
    chord.map_or_else(|| label.to_owned(), |chord| format!("{label} ({chord})"))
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

fn answer_choice_indicator(checked: bool, cx: &mut Context<DecisionsView>) -> gpui::Div {
    let theme = cx.hull_theme();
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
        })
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
mod tests;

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
            .set(ActionId::AcceptInbox, Some("a".to_owned()))
            .expect("customize Accept");
        keymap
            .set(ActionId::RetryInbox, None)
            .expect("unbind Retry");

        let hint = inbox_keyboard_hint_for(Some(&keymap));
        assert_eq!(hint, "N move");
        assert_eq!(inbox_keyboard_hint_for(None), "J/K move");
        keymap
            .set(ActionId::AnswerInbox, Some("secondary-shift-a".to_owned()))
            .expect("customize Answer");
        let answer_chord = crate::keymap::display_state_chord(ActionId::AnswerInbox, &keymap)
            .expect("custom Answer binding is displayed");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            format!("Answer ({answer_chord})")
        );
        assert_eq!(
            inbox_shortcut_label(None, ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer (⌘↵)"
        );
        keymap
            .set(ActionId::AnswerInbox, None)
            .expect("unbind Answer");
        assert_eq!(
            inbox_shortcut_label(Some(&keymap), ActionId::AnswerInbox, "⌘↵", "Answer"),
            "Answer"
        );
    }
}
