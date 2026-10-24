//! Native inbox. Presentation is disposable, every answer goes through Runtime.
use std::time::{Duration, Instant};

use gpui::{
    Context, Entity, Render, Subscription, Task, Window, actions, div, prelude::*, px, uniform_list,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
};
use hull_core::{
    Actor, AnswerOrigin, CommandId, DecisionAnswer, DecisionConstraint, DecisionId,
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue, WakeId,
};
use hull_store::{AnswerDecisionInput, DecisionInboxFilter};

use crate::{
    decisions::{InboxState, InboxStatus},
    notices::Notices,
    shell::runtime_data::{AnswerSubmissionError, ProjectLoadError, RuntimeProjectData},
    theme::Theme,
};

actions!(hull_inbox, [ShowInbox]);

pub(crate) struct DecisionsView {
    state: InboxState,
    data: RuntimeProjectData,
    editor: Entity<TextareaState>,
    editor_decision: Option<DecisionId>,
    history: Vec<String>,
    history_for: Option<DecisionId>,
    history_task: Option<Task<()>>,
    notices: Notices,
    confirmation: Option<AnswerDecisionInput>,
    detail_open: bool,
    _editor_subscription: Subscription,
    load_task: Option<Task<()>>,
    answer_task: Option<Task<()>>,
    _clock: Task<()>,
}

impl DecisionsView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder("Write your answer"));
        let subscription = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.state.draft = editor.read(cx).value().to_string();
                cx.notify();
            }
        });
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let now = Instant::now();
                        if this.notices.toast.is_some() || this.state.status == InboxStatus::Loading
                        {
                            this.notices.tick(now);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            state: InboxState::default(),
            data,
            editor,
            editor_decision: None,
            history: Vec::new(),
            history_for: None,
            history_task: None,
            notices: Notices::default(),
            confirmation: None,
            detail_open: false,
            _editor_subscription: subscription,
            load_task: None,
            answer_task: None,
            _clock: clock,
        };
        view.reload(false, cx);
        view
    }

    fn reload(&mut self, append: bool, cx: &mut Context<Self>) {
        self.confirmation = None;
        let cursor = if append {
            self.state.next.clone()
        } else {
            None
        };
        let request = self.state.begin_load(self.state.filter);
        let filter = self.state.filter;
        let data = self.data.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .load_inbox(request, vec![data.project()], filter, cursor)
                .await;
            let _ = this.update(cx, |this, cx| {
                let disconnected = matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                let accepted = this.state.finish_load(
                    result.request,
                    result.result.map_err(|e| read_error(&e).to_owned()),
                    append,
                );
                if !accepted {
                    return;
                }
                this.notices.disconnected = disconnected;
                if disconnected {
                    this.state.status = InboxStatus::Disconnected;
                }
                this.refresh_history(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn select(&mut self, id: DecisionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.select(Some(id)) {
            self.detail_open = true;
            self.editor_decision = Some(id);
            self.confirmation = None;
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
            self.refresh_history(cx);
            cx.notify();
        }
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        let project = selected.request.scope.project();
        self.history_for = Some(id);
        let data = self.data.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let history = data
                .load_decision_history(vec![data.project()], project, id, None)
                .await;
            let outbox = data
                .load_decision_notifications(vec![data.project()], None)
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.state.selected != Some(id) || this.history_for != Some(id) {
                    return;
                }
                match history {
                    Ok(page) => {
                        this.notices.error = None;
                        this.history = page
                            .events
                            .iter()
                            .filter_map(|event| {
                                let label = match &event.event {
                                    hull_core::DomainEvent::DecisionCreated { .. } => {
                                        "Question opened"
                                    }
                                    hull_core::DomainEvent::DecisionRouteAdvanced { .. } => {
                                        "Question routed"
                                    }
                                    hull_core::DomainEvent::DecisionAnswered { .. } => {
                                        "Answer recorded"
                                    }
                                    hull_core::DomainEvent::DecisionCancelled { .. } => {
                                        "Question cancelled"
                                    }
                                    _ => return None,
                                };
                                Some(format!(
                                    "{label} · {}",
                                    event.occurred_at.as_utc().format("%b %e, %H:%M UTC")
                                ))
                            })
                            .collect();
                    }
                    Err(error) => {
                        this.notices.error =
                            Some(format!("Couldn't load history. {}", read_error(&error)));
                    }
                }
                if let Ok(page) = outbox
                    && page.notifications.iter().any(|notification| {
                        notification.decision == id
                            && notification.eligibility
                                == hull_store::DecisionNotificationEligibility::HeldByHumanControl
                    })
                {
                    this.history
                        .push("Notification held by human control".into());
                }
                cx.notify();
            });
        }));
    }

    fn choose(
        &mut self,
        option: DecisionOptionId,
        payload: DecisionResponsePayload,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(selected) = self.state.selected() else {
            return;
        };
        let continuation_wake = continuation_wake(&payload);
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: selected.request.id,
                expected_revision: selected.request.revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: option,
                payload,
                proposal: None,
                note: None,
            },
            fence: None,
            continuation_wake,
        };
        if matches!(input.answer.payload, DecisionResponsePayload::Approve) && !confirmed {
            self.confirmation = Some(input);
            cx.notify();
            return;
        }
        self.begin_submission(input, cx);
    }

    fn begin_submission(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        if self.state.begin_answer(input.clone()) {
            self.confirmation = None;
            self.submit(input, cx);
        } else {
            self.state.error =
                Some("Check the answer against this question's limits. Your draft is kept.".into());
            cx.notify();
        }
    }

    fn submit(&mut self, input: AnswerDecisionInput, cx: &mut Context<Self>) {
        let command = input.answer.command;
        let data = self.data.clone();
        self.answer_task = Some(cx.spawn(async move |this, cx| {
            let result = data.answer_decision(input).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(_) => {
                        if this.state.finish_answer(command, Ok(())) {
                            this.notices
                                .confirm_action("Answer recorded", Instant::now());
                            this.reload(false, cx);
                        }
                    }
                    Err(AnswerSubmissionError::Rejected(reason)) => {
                        if this.state.finish_rejected_answer(command, reason) {
                            this.reload(false, cx);
                        }
                    }
                    Err(AnswerSubmissionError::RetrySameCommand(error)) => {
                        this.state.finish_answer(
                            command,
                            Err(format!("{}. Your draft is kept.", read_error(&error))),
                        );
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = self.state.retry_answer() {
            self.submit(input, cx);
        } else {
            self.reload(false, cx);
        }
    }
}

fn read_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Runtime is busy. Retry when it is ready",
        ProjectLoadError::ExecutorStopped => "Runtime disconnected. Reconnect before answering",
        ProjectLoadError::Runtime => {
            "Runtime could not confirm the result. Retry checks the same answer safely"
        }
    }
}

impl DecisionsView {
    fn render_tabs(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut tabs = div()
            .h(px(32.))
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .border_b_1()
            .border_color(theme.border);
        for (index, label, filter) in [
            (0usize, "Waiting on you", DecisionInboxFilter::WaitingOnYou),
            (1, "Elsewhere", DecisionInboxFilter::InProgressElsewhere),
            (2, "Answered", DecisionInboxFilter::Answered),
        ] {
            tabs = tabs.child(
                Button::new(("inbox-tab", index))
                    .label(label)
                    .small()
                    .ghost()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.filter = filter;
                        this.confirmation = None;
                        this.reload(false, cx);
                    })),
            );
        }
        tabs = tabs.child(div().flex_1()).child(
            Button::new("refresh-inbox")
                .label("Refresh")
                .small()
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| this.reload(false, cx))),
        );
        tabs
    }

    fn render_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let theme = *theme;
        let mut list = div()
            .w(px(330.))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme.border);
        if self.state.skeleton_visible(Instant::now()) {
            for _ in 0..3 {
                list = list.child(
                    div()
                        .h(px(45.))
                        .p_3()
                        .child(div().h(px(10.)).w_full().bg(theme.hover)),
                );
            }
        } else if self.state.rows.is_empty() && self.state.status == InboxStatus::Ready {
            list = list.child(
                div()
                    .p_6()
                    .text_color(theme.text_muted)
                    .child(self.state.empty_message()),
            );
        } else {
            let count = self.state.rows.len();
            list = list.child(
                uniform_list(
                    "decision-list",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let request = &this.state.rows[index].request;
                                let id = request.id;
                                div()
                                    .id(("decision", index))
                                    .h(px(45.))
                                    .px_3()
                                    .py_1()
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .overflow_hidden()
                                    .bg(if this.state.selected == Some(id) {
                                        theme.selected
                                    } else {
                                        theme.bg
                                    })
                                    .hover(|s| s.bg(theme.hover))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .truncate()
                                            .child(request.question.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.text_muted)
                                            .truncate()
                                            .child(format!(
                                                "{} · blocks {}",
                                                request.origin.requester, request.blocked.count
                                            )),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select(id, window, cx);
                                    }))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            );
        }
        if self.state.next.is_some() {
            list = list.child(
                Button::new("more-decisions")
                    .label("Load more")
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.reload(true, cx))),
            );
        }
        list
    }

    fn render_detail(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let mut detail = div()
            .id("decision-detail")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_3();
        if let Some(snapshot) = self.state.selected().cloned() {
            let request = snapshot.request;
            detail = detail
                .child(div().text_size(px(17.)).child(request.question.clone()))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Asked by {} · project {}",
                            request.origin.requester,
                            request.scope.project()
                        )),
                )
                .child(
                    div().text_size(px(11.)).text_color(theme.text_muted).child(
                        request
                            .route
                            .iter()
                            .map(|hop| match hop.holder {
                                Actor::User => "you".to_owned(),
                                Actor::Seat(id) => id.to_string(),
                                Actor::System => "system".to_owned(),
                            })
                            .collect::<Vec<_>>()
                            .join(" > "),
                    ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .child(if request.blocked.count == 0 {
                            "Doesn't block other work".into()
                        } else {
                            format!("Blocks {} tasks", request.blocked.count)
                        }),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .child(request.blocked.summary.clone()),
                );
            for item in &request.blocked.items {
                detail = detail.child(div().text_size(px(12.)).child(item.summary.clone()));
            }
            for evidence in &request.evidence {
                detail = detail.child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                    format!("Evidence: {} · {}", evidence.path, evidence.content_hash),
                ));
            }
            detail = detail.child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                if request.proposal.is_some() {
                    "A pinned proposal is attached"
                } else {
                    "No suggestion yet"
                },
            ));
            if let Some(banner) = self.notices.banner() {
                detail = detail.child(div().text_color(theme.status_waiting).child(banner));
            }
            if let Some(status) = &self.state.answer_status {
                detail = detail.child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(status.clone()),
                );
            }
            detail = self.render_answers(detail, &request, theme, cx);
        }
        self.render_detail_status(detail, theme, cx)
    }

    fn render_answers(
        &self,
        mut detail: gpui::Stateful<gpui::Div>,
        request: &hull_core::DecisionRequest,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        if self.state.can_answer() {
            detail = detail
                .child(div().text_size(px(12.)).child("Your answer"))
                .child(Textarea::new(&self.editor).h(px(76.)));
            for (index, option) in request.response_options.iter().enumerate() {
                if let Some(action) = &option.action {
                    detail = detail.child(div().p_3().bg(theme.surface).text_size(px(12.)).child(
                        format!(
                            "Exact action: {}\nArtifact: {}\nSource: {}\nRevision: {}",
                            action.artifact.path,
                            action.artifact.content_hash,
                            action.source_revision.path,
                            action.source_revision.content_hash
                        ),
                    ));
                }
                let payloads = option_payloads(option, &self.state.draft);
                for (value_index, payload) in payloads.into_iter().enumerate() {
                    let option_id = option.id;
                    let label = if let DecisionResponsePayload::Choose { value } = &payload {
                        format!("{}: {}", option.label, value_label(value))
                    } else {
                        option.label.clone()
                    };
                    detail = detail.child(
                        Button::new(gpui::SharedString::from(format!(
                            "answer-{index}-{value_index}"
                        )))
                        .label(label)
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose(option_id, payload.clone(), false, cx);
                        })),
                    );
                }
            }
        }
        if let Some(input) = self.confirmation.clone() {
            detail = detail
                .child(
                    div()
                        .text_size(px(12.))
                        .child("Approve this exact action? This permits the action shown above."),
                )
                .child(
                    Button::new("cancel-approval")
                        .label("Cancel")
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirmation = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("confirm-approval")
                        .label("Approve exact action")
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.begin_submission(input.clone(), cx);
                        })),
                );
        }
        detail
    }

    fn render_detail_status(
        &self,
        mut detail: gpui::Stateful<gpui::Div>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        for event in &self.history {
            detail = detail.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(event.clone()),
            );
        }
        if let Some(error) = self.state.error.as_ref().or(self.notices.error.as_ref()) {
            detail = detail.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.status_error)
                    .child(error.clone()),
            );
        }
        if self.state.error.is_some()
            || self.notices.error.is_some()
            || self.state.can_retry_answer()
        {
            detail = detail.child(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight)
                    .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
            );
        }
        detail
    }
}

impl Render for DecisionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.editor_decision != self.state.selected {
            self.editor_decision = self.state.selected;
            let draft = self.state.draft.clone();
            self.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
        }
        let theme = Theme::for_appearance(
            crate::theme::effective_appearance(window.appearance()),
            false,
        );
        let tabs = self.render_tabs(&theme, cx);
        let list = self.render_list(&theme, cx);
        let detail = self.render_detail(&theme, cx);
        let narrow = window.bounds().size.width < px(1100.);
        let content = if narrow && self.detail_open {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(
                    Button::new("inbox-back")
                        .label("Back to questions")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.detail_open = false;
                            cx.notify();
                        })),
                )
                .child(detail)
        } else if narrow {
            div().flex_1().min_h_0().flex().child(list.w_full())
        } else {
            div().flex_1().min_h_0().flex().child(list).child(detail)
        };
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .text_color(theme.text)
            .text_size(px(13.))
            .child(tabs)
            .child(content);
        if let Some(toast) = &self.notices.toast {
            root = root.child(
                div()
                    .id("inbox-toast")
                    .absolute()
                    .bottom_4()
                    .right_4()
                    .px_3()
                    .py_2()
                    .bg(theme.raised)
                    .border_1()
                    .border_color(theme.border)
                    .text_size(px(12.))
                    .child(toast.text.clone())
                    .on_hover(cx.listener(|this, hovered, _, _cx| {
                        if let Some(toast) = &mut this.notices.toast {
                            toast.set_interaction(*hovered, false, Instant::now());
                        }
                    })),
            );
        }
        root
    }
}

fn continuation_wake(payload: &DecisionResponsePayload) -> Option<WakeId> {
    matches!(payload, DecisionResponsePayload::ResolveBlock { .. }).then(WakeId::new)
}

fn value_label(value: &DecisionValue) -> String {
    match value {
        DecisionValue::Text(text) => text.clone(),
        DecisionValue::Count(count) => count.to_string(),
        DecisionValue::Scope(scope) => format!("{}", scope.project()),
    }
}
fn option_payloads(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Vec<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Choose => {
            let allowed = option.constraints.iter().find_map(|c| {
                if let DecisionConstraint::AllowedValues(values) = c {
                    Some(values.clone())
                } else {
                    None
                }
            });
            allowed
                .unwrap_or_else(|| vec![DecisionValue::Text(draft.to_owned())])
                .into_iter()
                .map(|value| DecisionResponsePayload::Choose { value })
                .collect()
        }
        DecisionResponseKind::Approve => vec![DecisionResponsePayload::Approve],
        DecisionResponseKind::Reject => vec![DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }],
        DecisionResponseKind::Defer => vec![DecisionResponsePayload::Defer { until: None }],
        DecisionResponseKind::ResolveBlock => vec![DecisionResponsePayload::ResolveBlock {
            answer: draft.to_owned(),
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_block_resolution_creates_a_continuation_wake() {
        for payload in [
            DecisionResponsePayload::Choose {
                value: DecisionValue::Count(1),
            },
            DecisionResponsePayload::Approve,
            DecisionResponsePayload::Reject { reason: None },
            DecisionResponsePayload::Defer { until: None },
        ] {
            assert!(continuation_wake(&payload).is_none());
        }
        assert!(
            continuation_wake(&DecisionResponsePayload::ResolveBlock {
                answer: "Continue".into(),
            })
            .is_some()
        );
    }

    #[test]
    fn choose_controls_preserve_allowed_types_and_request_order() {
        let option = hull_core::DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Capacity".into(),
            action: None,
            constraints: vec![DecisionConstraint::AllowedValues(vec![
                DecisionValue::Count(4),
                DecisionValue::Count(2),
            ])],
        };
        assert_eq!(
            option_payloads(&option, "unrelated"),
            vec![
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Count(4)
                },
                DecisionResponsePayload::Choose {
                    value: DecisionValue::Count(2)
                },
            ]
        );
    }

    #[test]
    fn reply_keeps_unicode_draft_and_defer_never_invents_a_timestamp() {
        let mut option = hull_core::DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::ResolveBlock,
            label: "Send".into(),
            constraints: vec![],
            action: None,
        };
        assert_eq!(
            option_payloads(&option, "  回答  "),
            vec![DecisionResponsePayload::ResolveBlock {
                answer: "  回答  ".into()
            }]
        );
        option.response = DecisionResponseKind::Reject;
        assert_eq!(
            option_payloads(&option, "  "),
            vec![DecisionResponsePayload::Reject { reason: None }]
        );
        option.response = DecisionResponseKind::Defer;
        assert_eq!(
            option_payloads(&option, "tomorrow"),
            vec![DecisionResponsePayload::Defer { until: None }]
        );
    }
}
