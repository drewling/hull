use super::*;
use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::components::{empty_state, loading_state};
use crate::theme::ActiveHullTheme as _;
use crate::theme::{
    CONTROL_HEIGHT, CONTROL_HEIGHT_SM, CONTROL_RADIUS, ICON_SIZE, LABEL_SIZE, SURFACE_RADIUS,
    spacing,
};
use gpui::{InteractiveElement, StatefulInteractiveElement};
use gpui_component::{ElementExt as _, IconName};

const INBOX_QUESTION_SIZE: f32 = 19.0;
const INBOX_QUESTION_LINE_HEIGHT: f32 = 24.0;

const INBOX_DETAIL_WIDTH: f32 = 647.0;
const INBOX_DETAIL_RADIUS: f32 = 10.0;
const INBOX_CHOICE_HEIGHT: f32 = 48.0;
/// FigCraft Inbox answer error action width; height and radius use the shared control tokens.
const INBOX_RETRY_BUTTON_WIDTH: f32 = 100.0;
const INBOX_PENDING_CHOICE_OPACITY: f32 = 0.65;

fn continuation_stop_message(
    stop: hull_core::WakeStopReason,
    failure: Option<hull_core::WakeFailure>,
) -> &'static str {
    use hull_core::{WakeFailure, WakeStopReason};
    match stop {
        WakeStopReason::SourceInterrupted => {
            "This question’s earlier run was interrupted, so it can’t resume. Send a message to continue."
        }
        WakeStopReason::Cancelled => "This question’s continuation was cancelled.",
        WakeStopReason::AttemptsExhausted => match failure {
            Some(WakeFailure::TargetUnavailable) => {
                "This question’s continuation could not reach its seat after every retry."
            }
            Some(WakeFailure::StaleOwner) => {
                "This question’s continuation no longer has its original owner."
            }
            Some(WakeFailure::Transient | WakeFailure::Cancelled) | None => {
                "This question’s continuation failed after every retry."
            }
        },
    }
}

mod list;
mod review_links;

fn requester_icon(
    project: Option<ProjectId>,
    seat: SeatId,
    seats: &HashMap<(ProjectId, SeatId), (String, Option<String>)>,
    cx: &gpui::App,
) -> impl IntoElement {
    let icon = project
        .and_then(|project| seats.get(&(project, seat)))
        .and_then(|(_, icon)| icon.as_deref());
    crate::seat_symbol::seat_glyph(seat, icon, &cx.hull_theme())
}

impl DecisionsView {
    pub(super) fn render_inline_answer(
        &self,
        window: &mut Window,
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
            .on_action(|_: &FocusNextInboxControl, window, cx| {
                window.focus_next(cx);
                window.prevent_default();
            })
            .on_action(|_: &FocusPreviousInboxControl, window, cx| {
                window.focus_prev(cx);
                window.prevent_default();
            })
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
            .children(self.render_triage_retry(window, cx))
    }

    fn render_inline_answer_content(
        &self,
        window: &mut Window,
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
            if !self.answer_entry_visible() {
                content = content.child(div().text_color(cx.hull_theme().text_muted).child(
                    match snapshot.request.state {
                        hull_core::DecisionState::Open => "Waiting elsewhere",
                        hull_core::DecisionState::Answered => "Answered",
                        hull_core::DecisionState::Cancelled => "Question cancelled",
                    },
                ));
            }
        } else if self.direct_decision_loading.is_some() {
            content = content.child(crate::components::loading_status(
                "inline-question-loading",
                "Loading question…",
                cx,
            ));
        }
        if self.answer_entry_visible() {
            content = content.child(self.render_answer_footer(cx));
        }
        self.render_detail_status(content, window, cx)
    }

    pub(super) fn render_detail(
        &self,
        narrow: bool,
        window: &mut Window,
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
            && self.state.filter == super::InboxTab::NeedsYou
        {
            Some("When a question needs your attention, its details will appear here.")
        } else {
            None
        };
        let mut content = div()
            .id("inbox-detail-content")
            .w_full()
            .max_w(px(INBOX_DETAIL_WIDTH))
            .p(px(spacing::MD))
            .when(self.state.selected().is_some(), |content| {
                crate::components::outlined_surface(content, theme)
                    .bg(theme.raised)
                    .rounded(px(INBOX_DETAIL_RADIUS))
            })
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
            let label = "Loading decision…";
            content = content.child(
                div()
                    .id("inbox-direct-detail-loading")
                    .role(gpui::Role::Status)
                    .aria_label(label)
                    .child(loading_state(label, cx)),
            );
        }
        content = self.render_detail_status(content, window, cx);
        if self.answer_entry_visible() {
            content = content.child(self.render_answer_footer(cx));
        }
        let show_triage = self.answer_entry_visible() && self.state.can_answer();
        let body = div()
            .id("decision-detail-scroll")
            .track_scroll(&self.detail_scroll)
            .min_h_0()
            .min_w_0()
            .flex_1()
            .overflow_y_scroll()
            .px(px(spacing::MD))
            .pt(px(spacing::SM))
            .pb(px(spacing::SM))
            .flex()
            .flex_col()
            .items_center()
            .child(content)
            .when(narrow && show_triage, |body| {
                body.children(self.render_triage_retry(window, cx))
            });
        div()
            .id("decision-detail")
            .track_focus(&self.detail_focus_handle)
            .tab_stop(false)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(body)
            .when(!narrow && show_triage, |detail| {
                detail.children(self.render_triage_retry(window, cx))
            })
    }

    fn answer_entry_visible(&self) -> bool {
        self.state.can_answer()
            || (self.retained_load_failure().is_some() && self.state.answerable_selected())
            || (self.state.selected_has_pending_answer()
                && self.state.selected().is_some_and(|snapshot| {
                    snapshot.request.state == hull_core::DecisionState::Open
                }))
    }

    fn render_selected_detail(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let request = &snapshot.request;
        if let Some(&(stop, failure)) = self.continuation_stops.get(&request.id) {
            let selector = if stop == hull_core::WakeStopReason::SourceInterrupted {
                "question-source-interrupted"
            } else {
                "question-continuation-failed"
            };
            content = content.child(
                div()
                    .id(selector)
                    .debug_selector(|| selector.to_owned())
                    .text_color(theme.text_muted)
                    .child(continuation_stop_message(stop, failure)),
            );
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
        let project_id = request.scope.project();
        let requester_id = request.origin.requester;
        let answered = request.state == hull_core::DecisionState::Answered;
        let requester_available = project_id.map_or_else(
            || requester_id == self.data.hull_seat_id(),
            |project| self.state.seat_names.contains_key(&(project, requester_id)),
        );
        if !self.inline {
            let source = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(LABEL_SIZE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(requester_icon(
                    project_id,
                    requester_id,
                    &self.state.seat_names,
                    cx,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(source_label(requester, project)),
                );
            content = if requester_available && !answered {
                content.child(
                    crate::components::focus_reveal_region(
                        self.detail_scroll.clone(),
                        &self.requester_focus,
                        &self.requester_was_focused,
                    )
                    .flex()
                    .child(
                        action_button(
                            "open-requesting-seat",
                            ActionVariant::Quiet,
                            ActionSize::Small,
                        )
                        .accessibility_label(format!("Open {requester}"))
                        .tooltip(format!("Open {requester}"))
                        .h(px(ICON_SIZE))
                        .px_0()
                        .min_w_0()
                        .child(source)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OpenRequestingSeat {
                                project: project_id,
                                seat: requester_id,
                            });
                        })),
                    ),
                )
            } else {
                content.child(source)
            };
        }
        content = content
            .child(
                div()
                    .id("inbox-detail-question")
                    .debug_selector(|| "inbox-detail-question".to_owned())
                    .role(gpui::Role::Label)
                    .aria_label(request.question.clone())
                    .w_full()
                    .map(|question| {
                        if request.question.contains('\n')
                            || request.question.chars().nth(120).is_some()
                        {
                            question
                                .text_size(px(crate::theme::BODY_SIZE))
                                .line_height(px(21.))
                        } else {
                            question
                                .text_size(px(if self.inline {
                                    TITLE_SIZE
                                } else {
                                    INBOX_QUESTION_SIZE
                                }))
                                .when(!self.inline, |q| {
                                    q.line_height(px(INBOX_QUESTION_LINE_HEIGHT))
                                })
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                        }
                    })
                    .child(join_question_punctuation(crate::components::plain_text(
                        &request.question,
                    ))),
            )
            .when(
                self.inline || (!answered && !request.blocked.items.is_empty()),
                |content| {
                    let mut parts = Vec::new();
                    if self.inline {
                        parts.push(source_label(requester, project));
                    }
                    if !request.blocked.items.is_empty() {
                        parts.push(format!("Blocks {} tasks", request.blocked.items.len()));
                    }
                    content.child(
                        div()
                            .text_size(px(LABEL_SIZE))
                            .text_color(theme.text_muted)
                            .child(parts.join(" · ")),
                    )
                },
            );
        if self.retained_load_failure().is_some() && self.state.answerable_selected() {
            content = content.child(
                div()
                    .id("inbox-refresh-to-answer")
                    .role(gpui::Role::Status)
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Refresh to answer."),
            );
        }
        // Once answered, only the answer and its links still matter.
        let settled = !self.inline && answered;
        if settled {
            content = content.children(self.render_given_answer(snapshot, cx));
        }
        if !settled && !request.blocked.summary.trim().is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(BODY_SIZE))
                    .child(request.blocked.summary.clone()),
            );
        }
        for item in request.blocked.items.iter().filter(|_| !settled) {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .child(item.summary.clone()),
            );
        }
        for evidence in request.evidence.iter().filter(|_| !settled) {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(format!(
                        "Evidence: {}",
                        review_file_name(evidence.path.as_str())
                    )),
            );
        }
        if !self.state.can_retry_answer()
            && let Some(banner) = self.notices.banner()
        {
            content = content.child(
                div()
                    .w_full()
                    .text_color(theme.status_waiting)
                    .child(banner),
            );
        }
        let mut content = self.render_answers(content, snapshot, window, cx);
        if !request.review_links.is_empty() {
            content = content.child(review_links::render(
                request.id,
                request
                    .scope
                    .project()
                    .map(|project| (project, request.origin.requester)),
                &request.review_links,
                window,
                cx,
            ));
        }
        if !self.inline && answered && requester_available {
            content = content.child(
                crate::components::focus_reveal_region(
                    self.detail_scroll.clone(),
                    &self.requester_focus,
                    &self.requester_was_focused,
                )
                .mt(px(spacing::MD))
                .flex()
                .child(
                    action_button(
                        "open-requesting-seat",
                        ActionVariant::Quiet,
                        ActionSize::Small,
                    )
                    .label(format!("Open {requester}’s chat"))
                    .ml(px(-spacing::SM))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenRequestingSeat {
                            project: project_id,
                            seat: requester_id,
                        })
                    })),
                ),
            );
        }
        let dictation = self.dictation.read(cx);
        let status = self
            .state
            .answer_status
            .clone()
            .or_else(|| dictation.message().map(str::to_owned));
        if let Some(status) = status.filter(|_| !self.state.can_retry_answer()) {
            content = content.child(self.render_answer_status(&status, cx));
        }
        content.children(self.render_correction(cx))
    }
}

/// The seat and project a question came from, once when they are the same.
fn source_label(requester: &str, project: &str) -> String {
    if requester == project {
        requester.to_owned()
    } else {
        format!("{requester} · {project}")
    }
}

fn review_file_name(path: &str) -> &str {
    path.rsplit('/')
        .find(|component| !component.is_empty())
        .unwrap_or(path)
}

impl DecisionsView {
    fn render_answer_status(&self, status: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let working = self.state.selected_has_pending_answer() && self.state.answer_in_flight;
        let mut row = div().w_full().flex().items_center().gap_2();
        if working {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::ICON_GAP))
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(crate::hull_spinner::hull_spinner(
                        crate::hull_spinner::HULL_SPINNER_INLINE_SIZE,
                        true,
                        cx,
                    ))
                    .child("Sending…"),
            );
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(LABEL_SIZE))
                    .text_color(theme.text_muted)
                    .child(status.to_owned()),
            );
        }
        row
    }

    /// The answer as given, under its question.
    fn render_given_answer(
        &self,
        snapshot: &hull_core::DecisionSnapshot,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let id = snapshot.request.id;
        let (_, answer) = self
            .recorded_answer
            .as_ref()
            .filter(|(decision, _)| *decision == id)?;
        let text = super::correction::answer_text(&snapshot.request, answer)?;
        let who = if matches!(answer.origin, hull_core::AnswerOrigin::Automatic { .. }) {
            "Answered for you while you were away"
        } else {
            "You answered"
        };
        let when = self
            .answered_at
            .filter(|(decision, _)| *decision == id)
            .map(|(_, at)| match crate::format::age_label(at).as_str() {
                age @ ("Just now" | "Yesterday") => age.to_lowercase(),
                age => age.to_owned(),
            });
        let heading = match when {
            Some(when) => format!("{who} {when}"),
            None => who.to_owned(),
        };
        let theme = cx.hull_theme();
        Some(
            div()
                .id("inbox-given-answer")
                .debug_selector(|| "inbox-given-answer".to_owned())
                .role(gpui::Role::Label)
                .aria_label(format!("{heading}: {text}"))
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .p(px(spacing::SM))
                .rounded(px(CONTROL_RADIUS))
                .bg(theme.surface)
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(theme.text_muted)
                        .child(heading),
                )
                .child(div().text_size(px(BODY_SIZE)).child(text))
                .into_any_element(),
        )
    }

    fn render_answers(
        &self,
        content: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let mut content = content;
        if self.answer_entry_visible() {
            content = self.render_answer_entry(content, snapshot, window, cx);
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
        let note = self.selected_answer_choice().and_then(|(option, payload)| {
            if self.state.draft.trim().is_empty() || self.state.answer_in_flight {
                return None;
            }
            match &self.state.pending_answer {
                Some(pending)
                    if self.state.can_retry_answer()
                        && pending.answer.selected_option == option
                        && pending.answer.payload == payload =>
                {
                    Some("Your note is kept. Retry resends the same choice without it.")
                }
                None if self.state.can_answer() => {
                    Some("Your note is kept. Answer sends the selected choice.")
                }
                _ => None,
            }
        });
        content
            .child(self.render_custom_answer_field(window, cx))
            .children(note.map(|note| {
                div()
                    .debug_selector(move || note.to_owned())
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(note)
            }))
    }

    fn render_custom_answer_field(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        crate::components::outlined_surface(div(), theme)
            .w_full()
            .on_prepaint(crate::components::reveal_focused(
                self.detail_scroll.clone(),
                self.editor.read(cx).focus_handle(cx),
                self.answer_was_focused.clone(),
            ))
            .bg(
                if self.state.selected_has_pending_answer() && self.state.answer_in_flight {
                    theme.surface
                } else {
                    theme.bg
                },
            )
            .debug_selector(|| "inbox-answer-field".to_owned())
            .p(px(spacing::XS))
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
                            .text_size(px(crate::theme::META_SIZE))
                            .aria_label("Your answer")
                            .readonly(!self.state.can_answer())
                            .h(px(INBOX_ANSWER_INPUT_HEIGHT)),
                    ),
            )
            .children(self.dictation.read(cx).draft_words(cx).map(|words| {
                crate::voice_controls::draft_words(words, cx)
                    .px(px(spacing::XS))
                    .text_size(px(META_SIZE))
            }))
            .child(
                div()
                    .w_full()
                    .mt(px(spacing::XXS))
                    .h(px(CONTROL_HEIGHT))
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
        let pending = self.state.selected_has_pending_answer();
        let rows = self.render_answer_choice_rows(choices, request.id, window, cx);
        content.child(
            div()
                .id("inbox-answer-choices")
                .w_full()
                .role(gpui::Role::RadioGroup)
                .aria_label("Choose an answer")
                .track_focus(&self.choice_focus_handle)
                .when(!pending && self.state.can_answer(), |group| {
                    group.focusable().tab_stop(true)
                })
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
        let can_answer = self.state.can_answer();
        let accessibility_label = if pending {
            format!("{label}, unavailable while the answer is pending")
        } else {
            label.clone()
        };
        let mut row = HullRow::new(("answer-choice", index))
            .selected(checked)
            .interaction_feedback(can_answer)
            .rounded(px(SURFACE_RADIUS))
            .radio(checked)
            .keyboard_focused(keyboard_focused)
            .accessibility_label(accessibility_label)
            .min_h(px(INBOX_CHOICE_HEIGHT))
            .px(px(spacing::MD))
            .py(px(spacing::MD))
            .bg(if checked {
                cx.hull_theme().selected
            } else {
                cx.hull_theme().surface
            })
            .flex()
            .items_center()
            .gap(px(spacing::SM))
            .child(answer_choice_indicator(checked, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(META_SIZE))
                    .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                    .child(label),
            );
        if can_answer {
            row = row.on_click(cx.listener(move |this, _, window, cx| {
                this.select_answer_choice(decision_id, index, window, cx);
            }));
        }
        if busy || (self.retained_load_failure().is_some() && !can_answer) {
            row = row.opacity(INBOX_PENDING_CHOICE_OPACITY);
        }
        if can_answer && index < 2 {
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

    fn render_set_aside(&self, cx: &mut Context<Self>) -> Option<gpui_component::button::Button> {
        let request = &self.state.selected()?.request;
        let id = request.id;
        let aside = self.state.set_aside.contains(&id);
        (crate::decisions::InboxState::can_set_aside(request) && !self.inline).then(|| {
            action_button("set-aside", ActionVariant::Quiet, ActionSize::Small)
                .label(if aside { "Restore" } else { "Set aside" })
                .disabled(self.state.answer_in_flight || self.state.selected_has_pending_answer())
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !view.state.selected().is_some_and(|row| {
                        row.request.id == id
                            && crate::decisions::InboxState::can_set_aside(&row.request)
                    }) {
                        return;
                    }
                    let Some(request) = view
                        .state
                        .selected()
                        .filter(|row| row.request.id == id)
                        .map(|row| row.request.clone())
                    else {
                        return;
                    };
                    let data = view.data.clone();
                    cx.spawn(async move |this, cx| {
                        let result = data.set_inbox_dismissal(request, !aside).await;
                        // The view may be gone; nothing is left to show.
                        this.update(cx, |view, cx| match result {
                            Ok(()) => view.reload(false, cx),
                            Err(error) => {
                                view.state.answer_status = Some(error.to_string());
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                }))
        })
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
            .when(self.inline, |footer| footer.px(px(spacing::LG)).py_2())
            .when(!self.inline, |footer| footer.pt(px(spacing::XS)))
            .flex()
            .items_center()
            .justify_end()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(self.render_set_aside(cx))
                    .child(
                        action_button(
                            "answer-decision-footer",
                            ActionVariant::Primary,
                            ActionSize::Small,
                        )
                        .debug_selector(|| "answer-decision-footer".to_owned())
                        .label("Answer")
                        .w(px(INBOX_RETRY_BUTTON_WIDTH))
                        .h(px(CONTROL_HEIGHT_SM))
                        .rounded(px(CONTROL_RADIUS))
                        .disabled(answer_disabled)
                        .on_click(cx.listener(|this, _, _, cx| this.answer_footer(cx))),
                    ),
            );
        div()
            .w_full()
            .flex_shrink_0()
            .when(self.inline, |footer| {
                footer
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.raised)
            })
            .child(footer_content)
    }

    fn render_detail_status(
        &self,
        mut content: gpui::Stateful<gpui::Div>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.hull_theme();
        let settled = !self.inline
            && self.state.selected().is_some_and(|snapshot| {
                snapshot.request.state == hull_core::DecisionState::Answered
            });
        if !settled && !self.history.is_empty() {
            content = content.child(
                div()
                    .w_full()
                    .mt(px(spacing::XS))
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS - spacing::XXXS))
                    .children(self.history.iter().map(|event| {
                        div()
                            .w_full()
                            .text_size(px(META_SIZE))
                            .line_height(px(crate::theme::META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(event.clone())
                    })),
            );
        }
        if let Some(error) = self.notices.error.as_ref() {
            content = content.child(
                div()
                    .id("inbox-detail-error")
                    .role(gpui::Role::Status)
                    .w_full()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(error.clone()),
            );
        }
        use crate::toast_stack::ToastWindowExt as _;
        if window.bounds().size.width < px(super::INBOX_DETAIL_BREAKPOINT)
            && self.detail_open
            && let Some(request) = self.retained_load_failure()
            && !window.has_toast1::<DecisionsView>("Couldn’t refresh the Inbox.", cx)
        {
            content = content.child(crate::components::error_state(
                "retry-inbox-refresh",
                "Couldn’t refresh the Inbox.",
                false,
                cx.listener(move |this, _, _, cx| this.retry_list_load(request, cx)),
                cx,
            ));
        }
        if self.state.can_retry_answer()
            && !window.has_toast1::<DecisionsView>(super::answer::ANSWER_FAILURE_STATUS, cx)
        {
            content = content.child(crate::components::error_state(
                "retry-answer",
                super::answer::ANSWER_FAILURE_STATUS,
                self.state.answer_in_flight,
                cx.listener(|this, _, _, cx| this.retry(cx)),
                cx,
            ));
        }
        if let Some(error) = self
            .detail_read_error
            .clone()
            .filter(|_| self.detail_read_dismissed)
        {
            let target = (
                self.project_scope,
                self.state.selected,
                self.direct_decision_target,
            );
            content = content.child(
                action_button(
                    "retry-detail-read",
                    ActionVariant::Default,
                    ActionSize::Small,
                )
                .label("Retry loading")
                .disabled(self.state.answer_in_flight || self.state.can_retry_answer())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.retry_detail_read(target, &error, true, cx);
                })),
            );
        }
        if !self.state.can_retry_answer() && self.has_detail_read_failure() {
            let scope = self.project_scope;
            let selected = self.state.selected;
            let direct_target = self.direct_decision_target;
            let tooltip = inbox_shortcut_label(
                cx.try_global::<crate::keymap::KeymapState>(),
                crate::keymap::ActionId::RetryInbox,
                "R",
                "Retry",
            );
            content = content.child(
                action_button("retry-inbox", ActionVariant::Default, ActionSize::Small)
                    .label("Retry")
                    .tooltip(tooltip)
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.project_scope == scope
                            && this.state.selected == selected
                            && this.direct_decision_target == direct_target
                            && this.has_detail_read_failure()
                        {
                            this.retry_read(cx);
                        }
                    })),
            );
        }
        content
    }

    fn has_detail_read_failure(&self) -> bool {
        (self.state.error.is_some()
            && (self.inline
                || !matches!(
                    self.state.status,
                    InboxStatus::Failed | InboxStatus::Disconnected
                )))
            || self.notices.error.is_some()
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
        .border_color(if checked {
            theme.accent
        } else {
            theme.border_strong
        })
        .when(checked, |ring| {
            ring.child(div().size(px(spacing::XS)).rounded_full().bg(theme.accent))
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
                .map(move |payload| {
                    let label = super::presentation::option_button_label(&option.label, &payload);
                    (option.id, payload, label)
                })
        })
        .collect()
}
