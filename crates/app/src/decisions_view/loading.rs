//! Inbox loading: reload, history refresh and direct decision lookup.
use std::collections::HashMap;

use tokio::sync::oneshot;

use super::{
    CommandId, Context, DecisionId, DecisionsView, InboxStatus, ProjectId, ProjectLoadError,
    inbox_query_project_ids, load_project_seat_names, load_workspace_projects, read_error,
};

impl DecisionsView {
    pub(crate) fn refresh_inline_answer(&mut self, cx: &mut Context<Self>) {
        if !self.inline {
            return;
        }
        self.inline_refresh_pending = true;
        self.refresh_pending_inline_answer(cx);
        cx.notify();
    }

    pub(crate) fn refresh_inline_projects(
        &mut self,
        projects: &[ProjectId],
        cx: &mut Context<Self>,
    ) {
        if self
            .direct_decision_target
            .is_some_and(|(project, _)| project.is_none_or(|project| projects.contains(&project)))
        {
            self.refresh_inline_answer(cx);
        }
    }

    pub(super) fn refresh_pending_inline_answer(&mut self, cx: &mut Context<Self>) {
        if !self.inline_refresh_pending
            || self.state.answer_in_flight
            || self.direct_decision_loading.is_some()
        {
            return;
        }
        if let Some((project, decision)) = self.direct_decision_target {
            self.inline_refresh_pending = false;
            if let Some(snapshot) = self.state.selected().cloned() {
                self.reconcile_decision(&snapshot, cx);
            } else {
                self.load_direct_decision(project, decision, cx);
            }
        }
    }

    pub(super) fn reload(&mut self, append: bool, cx: &mut Context<Self>) {
        self.reload_with_completion(append, None, cx);
    }

    pub(super) fn reload_with_completion(
        &mut self,
        append: bool,
        completion: Option<oneshot::Sender<bool>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(snapshot) = self.state.selected().cloned()
            && self.state.needs_reconciliation(snapshot.request.id)
        {
            self.reconcile_decision(&snapshot, cx);
        }
        self.confirmation = None;
        let cursor = if append {
            self.state.next.clone()
        } else {
            None
        };
        let request = self.state.begin_load(self.state.filter);
        let filter = self.state.filter;
        let project_scope = self.project_scope;
        let data = self.data.clone();
        let existing_projects = self.state.authorized_projects.clone();
        let snoozed = self.state.snoozed.clone();
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let mut completion = completion;
            let projects = if append {
                Ok((existing_projects, HashMap::new()))
            } else {
                load_workspace_projects(&data).await
            };
            let (ids, project_names) = match projects {
                Ok((ids, names)) => (ids, names),
                Err(error) => {
                    Self::finish_failed_load(&this, cx, request, &error, append, &mut completion);
                    return;
                }
            };
            let query_ids = inbox_query_project_ids(&ids, project_scope);
            let result = data
                .load_inbox(request, query_ids.clone(), filter, cursor)
                .await;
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
                Some(data.load_inbox_count_excluding(query_ids, snoozed).await)
            };
            let load_succeeded = result.result.is_ok() && count.as_ref().is_none_or(Result::is_ok);
            let applied = this.update(cx, |this, cx| {
                let disconnected = matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                let selected_before_load = this.state.selected;
                let accepted = this.state.finish_load(
                    result.request,
                    result.result.map_err(|e| read_error(&e).to_owned()),
                    append,
                );
                if !accepted {
                    return false;
                }
                if this.state.selected != selected_before_load {
                    this.invalidate_review_link_activation();
                }
                this.state.apply_load_metadata(
                    result.request,
                    (!append).then_some(project_names),
                    (!append).then_some(ids),
                    seat_names,
                    count.map(|result| {
                        result.map_or(
                            crate::decisions::InboxCountState::Failed,
                            crate::decisions::InboxCountState::Ready,
                        )
                    }),
                    append,
                );
                this.notices.disconnected = disconnected;
                if disconnected {
                    this.state.status = InboxStatus::Disconnected;
                }
                this.refresh_history(cx);
                cx.notify();
                load_succeeded
            });
            if let Some(completion) = completion.take() {
                let _ = completion.send(applied.unwrap_or(false));
            }
        }));
        cx.notify();
    }

    pub(super) fn finish_failed_load(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        request: CommandId,
        error: &ProjectLoadError,
        append: bool,
        completion: &mut Option<oneshot::Sender<bool>>,
    ) {
        let _ = this.update(cx, |this, cx| {
            let accepted =
                this.state
                    .finish_load(request, Err(read_error(error).to_owned()), append);
            if !accepted {
                return;
            }
            this.state.inbox_count = crate::decisions::InboxCountState::Failed;
            cx.notify();
        });
        if let Some(completion) = completion.take() {
            let _ = completion.send(false);
        }
    }

    pub(super) fn reconcile_decision(
        &mut self,
        snapshot: &hull_core::DecisionSnapshot,
        cx: &mut Context<Self>,
    ) {
        let decision = snapshot.request.id;
        let project = snapshot.request.scope.project();
        let projects = self.state.authorized_projects.clone();
        let data = self.data.clone();
        let pending_answer_status = self
            .state
            .pending_answer
            .as_ref()
            .map(|input| (input.answer.command, self.state.answer_status.clone()));
        let Some(request) = self.state.begin_reconciliation(decision) else {
            return;
        };
        if self.inline {
            self.invalidate_review_link_activation();
            self.direct_decision_loading = Some(decision);
        }
        cx.spawn(async move |this, cx| {
            let result = data
                .load_decision_snapshot(projects, project, decision)
                .await
                .map_err(|error| read_error(&error).to_owned());
            let _ = this.update(cx, |this, cx| {
                if this.state.finish_reconciliation(decision, request, result) {
                    if this.inline {
                        this.direct_decision_loading = None;
                        if let Some((command, status)) = pending_answer_status
                            && this
                                .state
                                .pending_answer
                                .as_ref()
                                .is_some_and(|input| input.answer.command == command)
                        {
                            this.state.answer_status = status;
                        }
                        this.refresh_history(cx);
                        this.refresh_pending_inline_answer(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn load_direct_decision(
        &mut self,
        project: Option<ProjectId>,
        decision: DecisionId,
        cx: &mut Context<Self>,
    ) {
        if !self.state.begin_direct_detail_refresh(decision) {
            return;
        }
        self.direct_decision_request_id = self.direct_decision_request_id.wrapping_add(1);
        let request_id = self.direct_decision_request_id;
        self.direct_decision_target = Some((project, decision));
        self.direct_decision_loading = Some(decision);
        self.notices.error = None;
        let data = self.data.clone();
        cx.spawn(async move |this, cx| {
            let result = match load_workspace_projects(&data).await {
                Ok((projects, names)) => {
                    let candidates = project.map_or_else(|| projects.clone(), |id| vec![id]);
                    let mut snapshot = None;
                    let mut error = None;
                    for candidate in candidates {
                        match data
                            .load_decision_snapshot(projects.clone(), candidate, decision)
                            .await
                        {
                            Ok(Some(found)) => {
                                snapshot = Some(found);
                                break;
                            }
                            Ok(None) => {}
                            Err(load_error) => {
                                error = Some(load_error);
                                break;
                            }
                        }
                    }
                    match error {
                        Some(error) => Err(error),
                        None => Ok((projects, names, snapshot)),
                    }
                }
                Err(error) => Err(error),
            };
            let seat_names = match &result {
                Ok((_, _, Some(snapshot))) => {
                    load_project_seat_names(&data, [snapshot.request.scope.project()]).await
                }
                _ => HashMap::new(),
            };
            let _ = this.update(cx, |this, cx| {
                if this.direct_decision_request_id != request_id
                    || this.direct_decision_target != Some((project, decision))
                    || this.state.selected != Some(decision)
                {
                    return;
                }
                this.direct_decision_loading = None;
                match result {
                    Ok((projects, names, Some(snapshot))) => {
                        if this.inline {
                            this.direct_decision_target =
                                Some((Some(snapshot.request.scope.project()), decision));
                        }
                        this.state.project_names.extend(names);
                        this.state.seat_names.extend(seat_names);
                        this.state.authorized_projects.clone_from(&projects);
                        this.direct_decision_projects.clone_from(&projects);
                        if this.state.finish_direct_detail(decision, Some(snapshot)) {
                            this.notices.error = None;
                            this.refresh_history_with_projects(projects, cx);
                        }
                    }
                    Ok((projects, _, None)) => {
                        this.direct_decision_projects = projects;
                        this.state.finish_direct_detail(decision, None);
                        this.notices.error =
                            Some("This decision is no longer available.".to_owned());
                    }
                    Err(error) => {
                        this.state.finish_direct_detail(decision, None);
                        this.notices.error = Some(read_error(&error).to_owned());
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        }
                    }
                }
                this.refresh_pending_inline_answer(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.state.selected() else {
            self.history.clear();
            return;
        };
        let id = selected.request.id;
        let projects = if self.state.direct_detail_id() == Some(id) {
            self.direct_decision_projects.clone()
        } else {
            self.state.authorized_projects.clone()
        };
        self.refresh_history_with_projects(projects, cx);
    }

    pub(super) fn refresh_history_with_projects(
        &mut self,
        projects: Vec<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_loop_stop_retry(cx);
        self.history.clear();
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        self.history_for = Some(id);
        let project = selected.request.scope.project();
        let data = self.data.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let history = data
                .load_decision_history(projects, project, id, None)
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
                                    hull_core::DomainEvent::DecisionAnswered {
                                        snapshot,
                                        answer,
                                    } => {
                                        let option = snapshot
                                            .request
                                            .response_options
                                            .iter()
                                            .find(|option| option.id == answer.selected_option)
                                            .map_or("Answer", |option| option.label.as_str());
                                        return Some(format!(
                                            "Answered · {option} · {}",
                                            crate::format::relative_age_since(event.occurred_at)
                                        ));
                                    }
                                    hull_core::DomainEvent::DecisionCancelled { .. } => {
                                        "Question cancelled"
                                    }
                                    _ => return None,
                                };
                                Some(format!(
                                    "{label} · {}",
                                    crate::format::relative_age_since(event.occurred_at)
                                ))
                            })
                            .collect();
                    }
                    Err(error) => {
                        this.notices.error =
                            Some(format!("Couldn't load history. {}", read_error(&error)));
                    }
                }
                cx.notify();
            });
        }));
    }
}
