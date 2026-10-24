//! Native inbox. Presentation is disposable, every answer goes through Runtime.
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use gpui::{
    Context, Entity, Focusable, Render, Subscription, Task, Window, actions, div, prelude::*, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, Textarea, TextareaState},
};
use hull_core::{
    Actor, AnswerOrigin, CommandId, DecisionAnswer, DecisionConstraint, DecisionId,
    DecisionOptionId, DecisionResponseKind, DecisionResponsePayload, DecisionValue,
    EvidenceEpisode, EvidenceTrust, ModelProposalContent, ModelProposalStatus, ProjectId, SeatId,
    Timestamp, UserModelProposal, UserModelProposalId, WakeId,
};
use hull_runtime::TransitionDecisionProposalInput;
use hull_store::{AnswerDecisionInput, DecisionInboxFilter, ProposalTerminalTransition};

use crate::{
    decisions::{InboxState, InboxStatus},
    notices::Notices,
    shell::runtime_data::{
        AnswerSubmissionError, ProjectLoadError, ProjectSelection, ProposalTransitionError,
        RuntimeProjectData,
    },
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
    snoozed_toast: Option<DecisionId>,
    pending_decision: Option<DecisionId>,
    _editor_subscription: Subscription,
    load_task: Option<Task<()>>,
    answer_task: Option<Task<()>>,
    proposal_evidence: HashMap<(DecisionId, UserModelProposalId), Vec<EvidenceEpisode>>,
    proposal_evidence_errors: HashMap<(DecisionId, UserModelProposalId), &'static str>,
    proposal_transition: Option<TransitionDecisionProposalInput>,
    proposal_transition_in_flight: bool,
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
                            if this.notices.toast.is_none() {
                                this.snoozed_toast = None;
                            }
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
            snoozed_toast: None,
            pending_decision: None,
            _editor_subscription: subscription,
            load_task: None,
            answer_task: None,
            proposal_evidence: HashMap::new(),
            proposal_evidence_errors: HashMap::new(),
            proposal_transition: None,
            proposal_transition_in_flight: false,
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
        let existing_projects = self.state.authorized_projects.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let projects = if append {
                Ok((existing_projects, HashMap::new()))
            } else {
                load_workspace_projects(&data).await
            };
            let (ids, project_names) = match projects {
                Ok((ids, names)) => (ids, names),
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        let _ = this.state.finish_load(
                            request,
                            Err(read_error(&error).to_owned()),
                            append,
                        );
                        this.state.inbox_count = crate::decisions::InboxCountState::Failed;
                        cx.notify();
                    });
                    return;
                }
            };
            let result = data.load_inbox(request, ids.clone(), filter, cursor).await;
            let seat_names = match result.result.as_ref() {
                Ok(page) => {
                    load_project_seat_names(
                        &data,
                        page.decisions
                            .iter()
                            .map(|decision| decision.request.scope.project()),
                    )
                    .await
                }
                Err(_) => HashMap::new(),
            };
            let count = if append {
                None
            } else {
                Some(data.load_inbox_count(ids.clone()).await)
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(count) = count {
                    this.state.set_project_names(project_names);
                    this.state.set_authorized_projects(ids);
                    this.state.inbox_count = count.result.map_or(
                        crate::decisions::InboxCountState::Failed,
                        crate::decisions::InboxCountState::Ready,
                    );
                    this.state.seat_names = seat_names;
                } else {
                    this.state.seat_names.extend(seat_names);
                }
                let disconnected = matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                let accepted = this.state.finish_load(
                    result.request,
                    result.result.map_err(|e| read_error(&e).to_owned()),
                    append,
                );
                if !accepted {
                    return;
                }
                if let Some(id) = this.pending_decision.take()
                    && this.state.rows.iter().any(|row| row.request.id == id)
                {
                    this.state.select(Some(id));
                    this.detail_open = true;
                    this.editor_decision = None;
                    this.refresh_history(cx);
                }
                this.refresh_proposal_evidence(cx);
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

    fn snooze_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.state.snooze_selected() {
            self.snoozed_toast = Some(id);
            self.confirmation = None;
            self.notices.confirm_action(
                "Snoozed for this session. It returns on restart.",
                Instant::now(),
            );
            cx.notify();
        }
    }

    fn undo_snooze(&mut self, id: DecisionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.undo_snooze(id) {
            self.snoozed_toast = None;
            self.notices.toast = None;
            self.select(id, window, cx);
            cx.notify();
        }
    }

    fn accept_selected(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        if let Some(proposal) = snapshot.model_proposal.as_ref()
            && matches!(&proposal.status, ModelProposalStatus::Proposed)
            && proposal.request_revision == snapshot.request.revision
        {
            self.accept_model_proposal(proposal.clone(), cx);
            return;
        }
        let Some(option) = snapshot.request.response_options.first() else {
            return;
        };
        if snapshot.request.response_options.len() != 1 {
            self.state.answer_status =
                Some("Choose the answer you want before accepting this question.".into());
            cx.notify();
            return;
        }
        let Some(payload) = default_accept_payload(option, &self.state.draft) else {
            self.state.answer_status =
                Some("Add an answer or choose an option before accepting this question.".into());
            cx.notify();
            return;
        };
        self.choose(option.id, payload, true, cx);
    }

    fn handle_inbox_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor.read(cx).focus_handle(cx).is_focused(window)
            || event.is_held
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
            || event.keystroke.modifiers.alt
        {
            return;
        }
        match event.keystroke.key.to_ascii_lowercase().as_str() {
            "j" | "down" => {
                if let Some(id) = self.state.move_selection(1) {
                    self.select(id, window, cx);
                }
                window.prevent_default();
            }
            "k" | "up" => {
                if let Some(id) = self.state.move_selection(-1) {
                    self.select(id, window, cx);
                }
                window.prevent_default();
            }
            "h" if self.state.can_answer() => {
                self.snooze_selected(cx);
                window.prevent_default();
            }
            "enter" if self.current_proposal_is_actionable() => {
                self.accept_selected(cx);
                window.prevent_default();
            }
            "x" if self.current_proposal_is_actionable() => {
                self.reject_model_proposal(cx);
                window.prevent_default();
            }
            _ => {}
        }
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
            self.refresh_proposal_evidence(cx);
            cx.notify();
        }
    }

    fn current_proposal_is_actionable(&self) -> bool {
        self.state.can_answer()
            && self.state.selected().is_some_and(|snapshot| {
                snapshot.model_proposal.as_ref().is_some_and(|proposal| {
                    matches!(&proposal.status, ModelProposalStatus::Proposed)
                        && proposal.request_revision == snapshot.request.revision
                })
            })
    }

    pub(crate) fn open_decision(&mut self, id: DecisionId, cx: &mut Context<Self>) {
        self.pending_decision = Some(id);
        if self.state.rows.iter().any(|row| row.request.id == id) {
            self.pending_decision = None;
            self.state.select(Some(id));
            self.detail_open = true;
            self.editor_decision = None;
            self.confirmation = None;
            self.refresh_history(cx);
            self.refresh_proposal_evidence(cx);
        }
        cx.notify();
    }

    fn refresh_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        let project = selected.request.scope.project();
        self.history_for = Some(id);
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let history = data
                .load_decision_history(projects.clone(), project, id, None)
                .await;
            let outbox = data.load_decision_notifications(projects, None).await;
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

    fn refresh_proposal_evidence(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        let decision = snapshot.request.id;
        if self
            .proposal_evidence
            .contains_key(&(decision, proposal.id))
            || self
                .proposal_evidence_errors
                .contains_key(&(decision, proposal.id))
        {
            return;
        }
        let model = proposal.model;
        let scope = proposal.scope.clone();
        let ids = answer.evidence.clone();
        let proposal_id = proposal.id;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.load_proposal_evidence(model, scope, ids).await.result;
            let _ = this.update(cx, |this, cx| {
                if this.state.selected != Some(decision)
                    || this
                        .state
                        .selected()
                        .and_then(|row| row.model_proposal.as_ref())
                        .map(|p| p.id)
                        != Some(proposal_id)
                {
                    return;
                }
                match result {
                    Ok(evidence) => {
                        this.proposal_evidence
                            .insert((decision, proposal_id), evidence);
                    }
                    Err(error) => {
                        this.proposal_evidence_errors
                            .insert((decision, proposal_id), read_error(&error));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::needless_pass_by_value)]
    fn accept_model_proposal(&mut self, proposal: UserModelProposal, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return;
        };
        if proposal.request_revision != snapshot.request.revision || !self.state.can_answer() {
            return;
        }
        let input = AnswerDecisionInput {
            answer: DecisionAnswer {
                decision: snapshot.request.id,
                expected_revision: proposal.request_revision,
                command: CommandId::new(),
                actor: Actor::User,
                origin: AnswerOrigin::Manual,
                selected_option: answer.option,
                payload: answer.payload.clone(),
                proposal: None,
                model_proposal: Some(proposal.pin()),
                note: None,
            },
            fence: None,
            continuation_wake: continuation_wake(&answer.payload),
        };
        self.begin_submission(input, cx);
    }

    fn reject_model_proposal(&mut self, cx: &mut Context<Self>) {
        let Some(snapshot) = self.state.selected() else {
            return;
        };
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return;
        };
        if !self.state.can_answer() || !matches!(&proposal.status, ModelProposalStatus::Proposed) {
            return;
        }
        self.proposal_transition = Some(TransitionDecisionProposalInput {
            command_id: CommandId::new(),
            decision: snapshot.request.id,
            expected_request_revision: proposal.request_revision,
            expected_proposal: proposal.pin(),
            at: Timestamp::now(),
            transition: ProposalTerminalTransition::Reject,
        });
        self.submit_proposal_transition(cx);
    }

    fn submit_proposal_transition(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.proposal_transition.clone() else {
            return;
        };
        if self.proposal_transition_in_flight {
            return;
        }
        self.proposal_transition_in_flight = true;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = data.transition_model_proposal(input).await;
            let _ = this.update(cx, |this, cx| {
                this.proposal_transition_in_flight = false;
                match result {
                    Ok(_) => {
                        this.proposal_transition = None;
                        this.state.answer_status = Some("Suggestion rejected".into());
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Stale) => {
                        this.proposal_transition = None;
                        this.state.answer_status =
                            Some("Suggestion is out of date. Review the updated question.".into());
                        this.reload(false, cx);
                    }
                    Err(ProposalTransitionError::Retry(error)) => {
                        this.state.answer_status =
                            Some(format!("{}. Retry the same request.", read_error(&error)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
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
                model_proposal: None,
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
        if self.proposal_transition.is_some() {
            self.submit_proposal_transition(cx);
        } else if let Some(input) = self.state.retry_answer() {
            self.submit(input, cx);
        } else if let Some(key) = self.state.selected().and_then(|snapshot| {
            snapshot
                .model_proposal
                .as_ref()
                .map(|proposal| (snapshot.request.id, proposal.id))
        }) && self.proposal_evidence_errors.remove(&key).is_some()
        {
            self.reload(false, cx);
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

async fn load_workspace_projects(
    data: &RuntimeProjectData,
) -> Result<(Vec<ProjectId>, HashMap<ProjectId, String>), ProjectLoadError> {
    const PAGE_SIZE: usize = 100;
    let mut offset = 0;
    let mut projects = Vec::new();
    loop {
        let page = data.load_projects(offset, PAGE_SIZE).await.result?;
        projects.extend(page.projects);
        let Some(next) = page.next_offset else {
            break;
        };
        offset = next;
    }
    let names = projects
        .iter()
        .map(|project| (project.id, project.name.clone()))
        .collect();
    Ok((
        projects.into_iter().map(|project| project.id).collect(),
        names,
    ))
}

async fn load_project_seat_names(
    data: &RuntimeProjectData,
    projects: impl IntoIterator<Item = ProjectId>,
) -> HashMap<(ProjectId, SeatId), String> {
    let projects = projects.into_iter().collect::<HashSet<_>>();
    let mut names = HashMap::new();
    for project in projects {
        let selection = ProjectSelection::new(project, CommandId::new());
        if let Ok(snapshot) = data.load_project(selection).await.result {
            names.extend(
                snapshot
                    .seats
                    .into_iter()
                    .map(|seat| ((project, seat.seat), seat.display_name)),
            );
        }
    }
    names
}

fn seat_name(
    project: ProjectId,
    seat: SeatId,
    names: &HashMap<(ProjectId, SeatId), String>,
) -> &str {
    names
        .get(&(project, seat))
        .map_or("Unknown seat", String::as_str)
}

fn option_button_label(option_label: &str, payload: &DecisionResponsePayload) -> String {
    match payload {
        DecisionResponsePayload::Choose { value } => {
            let value = value_label(value);
            if value.is_empty() {
                option_label.to_owned()
            } else {
                format!("{option_label} {value}")
            }
        }
        _ => option_label.to_owned(),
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
        let waiting_label = match self.state.inbox_count {
            crate::decisions::InboxCountState::Ready(count) => format!("Waiting on you  {count}"),
            crate::decisions::InboxCountState::Loading
            | crate::decisions::InboxCountState::Failed => "Waiting on you".to_owned(),
        };
        for (index, label, filter) in [
            (
                0usize,
                waiting_label.as_str(),
                DecisionInboxFilter::WaitingOnYou,
            ),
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
        let proposal_hint = if self.current_proposal_is_actionable() {
            "J/K move · Enter accept suggestion · X reject · H snooze"
        } else {
            "J/K move · H snooze"
        };
        tabs = tabs.child(
            div()
                .text_size(px(10.))
                .text_color(theme.text_muted)
                .child(proposal_hint),
        );
        tabs
    }

    fn grouped_visible_ids(&self) -> Vec<(String, Vec<DecisionId>)> {
        let mut groups: Vec<(ProjectId, String, Vec<DecisionId>)> = Vec::new();
        for row in self.state.visible_rows() {
            let project = row.request.scope.project();
            let name = self
                .state
                .project_names
                .get(&project)
                .cloned()
                .unwrap_or_else(|| project.to_string());
            if let Some((_, _, ids)) = groups.iter_mut().find(|(id, _, _)| *id == project) {
                ids.push(row.request.id);
            } else {
                groups.push((project, name, vec![row.request.id]));
            }
        }
        groups.sort_by(|(left_id, left, _), (right_id, right, _)| {
            left.to_lowercase()
                .cmp(&right.to_lowercase())
                .then_with(|| left_id.cmp(right_id))
        });
        groups
            .into_iter()
            .map(|(_, name, ids)| (name, ids))
            .collect()
    }

    fn render_decision_row(
        &self,
        id: DecisionId,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let snapshot = self.state.rows.iter().find(|row| row.request.id == id)?;
        let request = &snapshot.request;
        let requester = seat_name(
            request.scope.project(),
            request.origin.requester,
            &self.state.seat_names,
        );
        let summary = request.blocked.summary.trim();
        let subtitle = if summary.is_empty() {
            requester.to_owned()
        } else {
            format!("{requester} · {summary}")
        };
        Some(
            div()
                .id(("decision", index))
                .h(px(68.))
                .px_3()
                .py_1()
                .flex()
                .flex_col()
                .justify_center()
                .overflow_hidden()
                .bg(if self.state.selected == Some(id) {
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
                        .child(subtitle),
                )
                .when_some(snapshot.model_proposal.as_ref(), |row, proposal| {
                    let status = match (&proposal.content, &proposal.status) {
                        (ModelProposalContent::Suggested(_), ModelProposalStatus::Proposed)
                            if proposal.request_revision == request.revision =>
                        {
                            "✦ Suggested"
                        }
                        (
                            _,
                            ModelProposalStatus::Expired { .. }
                            | ModelProposalStatus::Invalidated { .. }
                            | ModelProposalStatus::Superseded { .. },
                        )
                        | (ModelProposalContent::Suggested(_), ModelProposalStatus::Proposed) => {
                            "Suggestion out of date"
                        }
                        _ => "",
                    };
                    if status.is_empty() {
                        row
                    } else if status == "✦ Suggested" {
                        row.child(
                            div().flex().child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme.accent)
                                    .text_size(px(10.))
                                    .text_color(theme.accent)
                                    .child(status),
                            ),
                        )
                    } else {
                        row.child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.text_faint)
                                .child(status),
                        )
                    }
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select(id, window, cx);
                }))
                .into_any_element(),
        )
    }

    fn render_list(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let theme = *theme;
        let mut list = div()
            .w(px(350.))
            .min_w(px(280.))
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
        } else if self.state.visible_rows().next().is_none()
            && self.state.status == InboxStatus::Ready
        {
            list = list.child(
                div()
                    .p_6()
                    .text_color(theme.text_muted)
                    .child(self.state.empty_message()),
            );
        } else {
            let mut entries = Vec::new();
            for (name, ids) in self.grouped_visible_ids() {
                entries.push((Some((name, ids.len())), None));
                entries.extend(ids.into_iter().map(|id| (None, Some(id))));
            }
            let mut rows = Vec::with_capacity(entries.len());
            for (index, (header, decision)) in entries.into_iter().enumerate() {
                if let Some((name, count)) = header {
                    rows.push(
                        div()
                            .id(("decision-project", index))
                            .h(px(32.))
                            .px_3()
                            .pt_2()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(format!("{name}  {count}"))
                            .into_any_element(),
                    );
                    continue;
                }
                let Some(id) = decision else { continue };
                if let Some(row) = self.render_decision_row(id, index, &theme, cx) {
                    rows.push(row);
                }
            }
            list = list.child(
                div()
                    .id("inbox-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(rows),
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
            let request = snapshot.request.clone();
            detail = detail
                .child(div().text_size(px(17.)).child(request.question.clone()))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "Asked by {} · project {}",
                            seat_name(
                                request.scope.project(),
                                request.origin.requester,
                                &self.state.seat_names,
                            ),
                            self.state
                                .project_names
                                .get(&request.scope.project())
                                .map_or("Unknown project", String::as_str)
                        )),
                )
                .child(
                    div().text_size(px(11.)).text_color(theme.text_muted).child(
                        request
                            .route
                            .iter()
                            .map(|hop| match hop.holder {
                                Actor::User => "you".to_owned(),
                                Actor::Seat(id) => {
                                    seat_name(request.scope.project(), id, &self.state.seat_names)
                                        .to_owned()
                                }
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
            detail = self.render_model_proposal(detail, &snapshot, theme, cx);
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
            if self
                .state
                .selected()
                .is_some_and(|snapshot| snapshot.model_proposal.is_some())
            {
                detail = detail.child(
                    div()
                        .py_2()
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_faint)
                        .child("OR ANSWER YOURSELF"),
                );
            }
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
                    let label = option_button_label(&option.label, &payload);
                    detail = detail.child(
                        Button::new(gpui::SharedString::from(format!(
                            "answer-{index}-{value_index}"
                        )))
                        .accessibility_label(label.clone())
                        .child(div().w_full().text_left().child(label))
                        .small()
                        .w_full()
                        .justify_start()
                        .text_left()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.choose(option_id, payload.clone(), false, cx);
                        })),
                    );
                }
            }
            detail = detail.child(
                div().flex().items_center().gap_2().child(
                    Button::new("snooze-decision")
                        .label("Snooze (H)")
                        .small()
                        .ghost()
                        .disabled(self.state.answer_in_flight)
                        .on_click(cx.listener(|this, _, _, cx| this.snooze_selected(cx))),
                ),
            );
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

    #[allow(clippy::too_many_lines)]
    fn render_model_proposal(
        &self,
        mut detail: gpui::Stateful<gpui::Div>,
        snapshot: &hull_core::DecisionSnapshot,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(proposal) = snapshot.model_proposal.as_ref() else {
            return detail;
        };
        if let ModelProposalContent::Abstained { reason } = &proposal.content {
            return detail.child(
                div()
                    .mt_2()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(format!("Hull didn’t suggest an answer: {reason}")),
            );
        }
        if matches!(
            &proposal.status,
            ModelProposalStatus::Accepted { .. } | ModelProposalStatus::Rejected { .. }
        ) {
            let text = match &proposal.status {
                ModelProposalStatus::Accepted { at } => {
                    format!("Suggestion accepted · {}", at.as_utc().format("%b %e"))
                }
                ModelProposalStatus::Rejected { at } => {
                    format!("Suggestion rejected · {}", at.as_utc().format("%b %e"))
                }
                _ => unreachable!(),
            };
            return detail.child(
                div()
                    .mt_2()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(text),
            );
        }
        let ModelProposalContent::Suggested(answer) = &proposal.content else {
            return detail;
        };
        let current = matches!(&proposal.status, ModelProposalStatus::Proposed)
            && proposal.request_revision == snapshot.request.revision;
        let stale_note = match &proposal.status {
            ModelProposalStatus::Expired { .. } => {
                Some("Expired before it could be reviewed".to_owned())
            }
            ModelProposalStatus::Invalidated { reason, .. } => {
                Some(format!("Out of date · {reason}"))
            }
            ModelProposalStatus::Superseded { .. } => {
                Some("Out of date · replaced by a newer suggestion".to_owned())
            }
            ModelProposalStatus::Proposed if !current => {
                Some("Out of date · this question has changed".to_owned())
            }
            _ => None,
        };
        let option_label = snapshot
            .request
            .response_options
            .iter()
            .find(|option| option.id == answer.option)
            .map_or_else(
                || "Option no longer available".to_owned(),
                |option| option_button_label(&option.label, &answer.payload),
            );
        let mut card = div()
            .mt_2()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.raised)
            .p_3()
            .flex()
            .flex_col()
            .gap_2();
        if current {
            card = card.border_l_2().border_color(theme.accent);
        }
        let attribution = if current {
            "✦ Suggested by Hull"
        } else {
            "Suggested by Hull"
        };
        let mut heading = div().flex().items_center().justify_between().gap_2().child(
            div()
                .text_size(px(11.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(attribution),
        );
        if current {
            heading = heading.child(
                Button::new("proposal-confidence")
                    .label("Unevaluated")
                    .small()
                    .ghost()
                    .border_1()
                    .border_dashed()
                    .border_color(theme.border_strong)
                    .tooltip("Confidence has not been checked against past answers. No score is available."),
            );
        }
        card = card.child(heading);
        if let Some(note) = stale_note {
            card = card.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_muted)
                    .child(note),
            );
        }
        let option = div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(12.))
            .child(option_label);
        card = card.child(if current {
            option
        } else {
            option.line_through().text_color(theme.text_faint)
        });
        card = card.child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_muted)
                .child(answer.basis.clone()),
        );
        let evidence_key = (snapshot.request.id, proposal.id);
        if let Some(evidence) = self.proposal_evidence.get(&evidence_key) {
            for episode in evidence.iter().take(3) {
                let label = match episode.trust() {
                    EvidenceTrust::ObservedUserChoice => "You chose",
                    EvidenceTrust::ExplicitUser => "You said",
                    EvidenceTrust::ImportedAttributed => "Imported choice",
                    EvidenceTrust::AgentInference => "Observed pattern",
                };
                let when = episode
                    .occurred_at()
                    .unwrap_or_else(|| episode.recorded_at());
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(px(11.))
                                .child(format!("{label} · {}", episode.selection_or_correction())),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme.text_faint)
                                .child(when.as_utc().format("%b %e").to_string()),
                        ),
                );
            }
            if answer.evidence.len() > 3 {
                card = card.child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.text_faint)
                        .child(format!("{} more", answer.evidence.len() - 3)),
                );
            }
        } else if !answer.evidence.is_empty() {
            let label = if self.proposal_evidence_errors.contains_key(&evidence_key) {
                "Couldn’t load cited choices. Use Retry to try again."
            } else if self.proposal_evidence.contains_key(&evidence_key) {
                "Cited choices are no longer available"
            } else {
                "Loading cited choices…"
            };
            card = card.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_faint)
                    .child(label),
            );
        }
        detail = detail
            .child(
                div()
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_faint)
                    .child("HULL’S SUGGESTION"),
            )
            .child(card);
        if current {
            let actions = div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("accept-model-proposal")
                        .label(if self.state.answer_in_flight {
                            "Accepting…"
                        } else {
                            "Accept suggestion ↵"
                        })
                        .small()
                        .primary()
                        .disabled(self.state.answer_in_flight || self.proposal_transition_in_flight)
                        .on_click(cx.listener(|this, _, _, cx| this.accept_selected(cx))),
                )
                .child(
                    Button::new("reject-model-proposal")
                        .label("Reject X")
                        .small()
                        .ghost()
                        .disabled(self.state.answer_in_flight || self.proposal_transition_in_flight)
                        .on_click(cx.listener(|this, _, _, cx| this.reject_model_proposal(cx))),
                );
            detail = detail.child(actions);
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
            || self.proposal_transition.is_some()
            || self.state.selected().is_some_and(|snapshot| {
                snapshot.model_proposal.as_ref().is_some_and(|proposal| {
                    self.proposal_evidence_errors
                        .contains_key(&(snapshot.request.id, proposal.id))
                })
            })
        {
            detail = detail.child(
                Button::new("retry-inbox")
                    .label("Retry")
                    .small()
                    .disabled(self.state.answer_in_flight || self.proposal_transition_in_flight)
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
            let mut toast_view = div()
                .id("inbox-toast")
                .absolute()
                .bottom_4()
                .right_4()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .bg(theme.raised)
                .border_1()
                .border_color(theme.border)
                .text_size(px(12.))
                .child(toast.text.clone())
                .on_hover(cx.listener(|this, hovered, _, _cx| {
                    if let Some(toast) = &mut this.notices.toast {
                        toast.set_interaction(*hovered, false, Instant::now());
                    }
                }));
            if let Some(id) = self.snoozed_toast {
                toast_view = toast_view.child(
                    Button::new("undo-snooze")
                        .label("Undo")
                        .small()
                        .ghost()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.undo_snooze(id, window, cx);
                        })),
                );
            }
            root = root.child(toast_view);
        }
        root.on_key_down(cx.listener(|this, event, window, cx| {
            this.handle_inbox_key(event, window, cx);
        }))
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

fn default_accept_payload(
    option: &hull_core::DecisionOption,
    draft: &str,
) -> Option<DecisionResponsePayload> {
    match option.response {
        DecisionResponseKind::Approve => Some(DecisionResponsePayload::Approve),
        DecisionResponseKind::Reject => Some(DecisionResponsePayload::Reject {
            reason: (!draft.trim().is_empty()).then(|| draft.to_owned()),
        }),
        DecisionResponseKind::Defer => Some(DecisionResponsePayload::Defer { until: None }),
        DecisionResponseKind::ResolveBlock if !draft.trim().is_empty() => {
            Some(DecisionResponsePayload::ResolveBlock {
                answer: draft.to_owned(),
            })
        }
        DecisionResponseKind::Choose => option.constraints.iter().find_map(|constraint| {
            if let DecisionConstraint::AllowedValues(values) = constraint
                && values.len() == 1
            {
                Some(DecisionResponsePayload::Choose {
                    value: values[0].clone(),
                })
            } else {
                None
            }
        }),
        DecisionResponseKind::ResolveBlock => None,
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
    fn accept_payload_never_guesses_between_allowed_values_or_empty_block_answers() {
        let mut option = hull_core::DecisionOption {
            id: DecisionOptionId::new(),
            response: DecisionResponseKind::Choose,
            label: "Route".into(),
            action: None,
            constraints: vec![DecisionConstraint::AllowedValues(vec![
                DecisionValue::Text("left".into()),
                DecisionValue::Text("right".into()),
            ])],
        };
        assert!(default_accept_payload(&option, "").is_none());
        option.constraints = vec![DecisionConstraint::AllowedValues(vec![
            DecisionValue::Count(3),
        ])];
        assert_eq!(
            default_accept_payload(&option, ""),
            Some(DecisionResponsePayload::Choose {
                value: DecisionValue::Count(3)
            })
        );
        option.response = DecisionResponseKind::ResolveBlock;
        assert!(default_accept_payload(&option, "  ").is_none());
        assert_eq!(
            default_accept_payload(&option, "Continue"),
            Some(DecisionResponsePayload::ResolveBlock {
                answer: "Continue".into()
            })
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

    #[test]
    fn requester_and_route_seats_use_names_instead_of_identifiers() {
        let project = ProjectId::new();
        let reviewer = SeatId::new();
        let names = HashMap::from([((project, reviewer), "Reviewer".to_owned())]);

        assert_eq!(seat_name(project, reviewer, &names), "Reviewer");
        assert_eq!(seat_name(project, SeatId::new(), &names), "Unknown seat");
    }

    #[test]
    fn choose_option_labels_do_not_leave_a_trailing_colon_or_separator() {
        let empty = DecisionResponsePayload::Choose {
            value: DecisionValue::Text(String::new()),
        };
        let value = DecisionResponsePayload::Choose {
            value: DecisionValue::Text("Merge".into()),
        };

        assert_eq!(option_button_label("Approve", &empty), "Approve");
        assert_eq!(option_button_label("Action", &value), "Action Merge");
    }
}
