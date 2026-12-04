//! Inbox loading: reload, history refresh and direct decision lookup.
use gpui::AppContext as _;
use std::collections::HashMap;

use tokio::sync::oneshot;

use super::{
    CommandId, Context, DecisionId, DecisionsView, InboxStatus, InboxTab, ProjectId,
    ProjectLoadError, inbox_query_project_ids, load_project_seat_names, load_workspace_projects,
    read_error,
};

impl DecisionsView {
    #[cfg(feature = "offscreen-capture")]
    pub(super) fn capture_retained_refresh(&self) -> bool {
        std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_INBOX_REFRESH_FAILURE").as_deref() == Ok("1")
            && self.data.data_dir().is_some_and(|path| {
                crate::offscreen_capture::is_marked_scratch(path)
                    && path.join(".hull-inbox-refresh-fail").is_file()
            })
            && !self.state.rows.is_empty()
            && self.state.selected.is_some()
            && !self.state.draft.is_empty()
    }

    pub(super) fn retained_load_failure(&self) -> Option<CommandId> {
        let (request, _) = self.failed_load?;
        (!self.inline
            && self.state.status == InboxStatus::Failed
            && self.state.error.as_deref() != Some(super::INBOX_DISCONNECTED)
            && (!self.state.rows.is_empty() || !self.state.handling_rows.is_empty()))
        .then_some(request)
    }

    pub(super) fn refresh_answer_continuation(
        &mut self,
        project: Option<ProjectId>,
        decision: DecisionId,
        cx: &mut Context<Self>,
    ) {
        self.pending_continuation_reads.insert(decision, project);
        if self.continuation_read_task.is_some() {
            return;
        }
        self.continuation_read_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = this
                    .update(cx, |this, _| {
                        let Some(decision) = this.pending_continuation_reads.keys().next().copied()
                        else {
                            this.continuation_read_task = None;
                            return None;
                        };
                        let project = this.pending_continuation_reads.remove(&decision)?;
                        Some((
                            this.data.clone(),
                            this.state.authorized_projects.clone(),
                            project,
                            decision,
                        ))
                    })
                    .ok()
                    .flatten();
                let Some((data, projects, project, decision)) = next else {
                    return;
                };
                let result = data
                    .load_decision_snapshot(projects, project, decision)
                    .await;
                this.update(cx, |this, cx| {
                    if (this.submitted_decisions.contains_key(&decision)
                        || this.state.selected == Some(decision))
                        && result.is_ok_and(|record| {
                            record.is_some_and(|record| {
                                record.continuation_stop
                                    == Some(hull_core::WakeStopReason::SourceInterrupted)
                            })
                        })
                    {
                        this.interrupted_decisions.insert(decision);
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    pub(crate) fn refresh_inline_answer(&mut self, cx: &mut Context<Self>) {
        if self.inline {
            self.inline_refresh_pending = true;
            self.refresh_pending_inline_answer(cx);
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
            self.load_direct_decision(project, decision, cx);
        }
    }

    pub(super) fn load_more_handling(&mut self, cx: &mut Context<Self>) {
        let Some(cursor) = self.state.handling_next else {
            return;
        };
        if self.state.handling_load.loading {
            return;
        }
        let projects = inbox_query_project_ids(&self.state.authorized_projects, self.project_scope);
        let data = self.data.clone();
        let scope = self.project_scope;
        let window_handle = self.window_handle;
        let query = crate::runtime_data::InboxQuery {
            projects,
            include_host: scope.is_none(),
        };
        self.state.handling_load.loading = true;
        self.handling_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .load_inbox(
                    CommandId::new(),
                    query,
                    hull_runtime::DecisionInboxFilter::InProgressElsewhere,
                    Some(cursor),
                )
                .await
                .result;
            let failed = result.is_err();
            let seat_names = load_project_seat_names(
                &data,
                result
                    .iter()
                    .flat_map(|page| &page.decisions)
                    .filter_map(|row| row.request.scope.project()),
            )
            .await;
            let applied = this.update(cx, |this, cx| {
                if this.project_scope != scope || this.state.handling_next != Some(cursor) {
                    return false;
                }
                this.state.handling_load.loading = false;
                match result {
                    Ok(page) => {
                        this.state.handling_rows.extend(page.decisions);
                        this.state.seat_names.extend(seat_names);
                        this.state.handling_next = page.next_after_id;
                        this.state.handling_load.error = false;
                    }
                    Err(_) => this.state.handling_load.error = true,
                }
                cx.notify();
                true
            });
            if failed && matches!(applied, Ok(true)) {
                cx.update_window(window_handle, |_, window, cx| {
                    super::retry_toast(
                        window,
                        cx,
                        this.clone(),
                        "Couldn’t load more questions.",
                        move |view, _, cx| {
                            if view.project_scope == scope
                                && view.state.handling_next == Some(cursor)
                                && view.state.handling_load.error
                            {
                                view.load_more_handling(cx);
                            }
                        },
                    );
                })
                .ok();
            }
        }));
        cx.notify();
    }

    pub(super) fn reload(&mut self, append: bool, cx: &mut Context<Self>) {
        self.reload_with_completion(append, None, cx);
    }

    pub(super) fn retry_list_load(&mut self, request: CommandId, cx: &mut Context<Self>) {
        if let Some((failed_request, append)) = self.failed_load
            && request == failed_request
        {
            self.reload(append, cx);
        }
    }

    pub(super) fn reload_with_completion(
        &mut self,
        append: bool,
        completion: Option<oneshot::Sender<bool>>,
        cx: &mut Context<Self>,
    ) {
        self.handling_task = None;
        self.failed_load = None;
        self.state.handling_load.loading = false;
        let cursor = if append { self.state.next } else { None };
        let ready_page = append && self.state.status == InboxStatus::Ready && cursor.is_some();
        #[cfg(feature = "offscreen-capture")]
        static PAGE_FAILED_ONCE: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        #[cfg(feature = "offscreen-capture")]
        let capture_page_failure = ready_page
            && std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_INBOX_PAGE_ERROR").as_deref() == Ok("once")
            && self
                .data
                .data_dir()
                .is_some_and(crate::offscreen_capture::is_marked_scratch)
            && !PAGE_FAILED_ONCE.swap(true, std::sync::atomic::Ordering::Relaxed);
        #[cfg(feature = "offscreen-capture")]
        let capture_failure = !append
            && self.capture_retained_refresh()
            && self.data.data_dir().is_some_and(|path| {
                std::fs::remove_file(path.join(".hull-inbox-refresh-fail")).is_ok()
            });
        let request = self.state.begin_load(self.state.filter);
        let filter = self.state.filter;
        let project_scope = self.project_scope;
        let data = self.data.clone();
        let window_handle = self.window_handle;
        let existing_projects = self.state.authorized_projects.clone();
        let previously_loaded = self.state.handling_rows.len();
        let load_count = !append && (project_scope.is_some() || self.workspace_count.is_none());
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
                    Self::finish_failed_load(
                        &this,
                        cx,
                        window_handle,
                        request,
                        &error,
                        append,
                        &mut completion,
                    );
                    return;
                }
            };
            let query_ids = inbox_query_project_ids(&ids, project_scope);
            let query = || crate::runtime_data::InboxQuery {
                projects: query_ids.clone(),
                include_host: project_scope.is_none(),
            };
            let result = data
                .load_inbox(request, query(), filter.runtime_filter(), cursor)
                .await;
            #[cfg(feature = "offscreen-capture")]
            let result = if capture_failure || capture_page_failure {
                let mut failed = result;
                failed.result = Err(ProjectLoadError::Busy);
                failed
            } else {
                result
            };
            let handling = if !append && filter == InboxTab::NeedsYou {
                Some(data.load_handling_inbox(query(), previously_loaded).await)
            } else {
                None
            };
            let seat_names = load_project_seat_names(
                &data,
                result
                    .result
                    .iter()
                    .flat_map(|page| &page.decisions)
                    .chain(
                        handling
                            .iter()
                            .filter_map(|result| result.as_ref().ok())
                            .flat_map(|(_, page)| &page.decisions),
                    )
                    .filter_map(|decision| decision.request.scope.project()),
            )
            .await;
            let count = if load_count {
                Some(data.load_inbox_count(query()).await)
            } else {
                None
            };
            let page_busy = ready_page && matches!(&result.result, Err(ProjectLoadError::Busy));
            let load_succeeded = result.result.is_ok() && count.as_ref().is_none_or(Result::is_ok);
            let handling_failed = handling.as_ref().is_some_and(Result::is_err);
            let applied = cx.update_window(window_handle, |_, window, app| {
                let applied = this.update(app, |this, cx| {
                    if this.project_scope != project_scope || this.state.filter != filter {
                        return None;
                    }
                    let disconnected =
                        matches!(&result.result, Err(ProjectLoadError::ExecutorStopped));
                    let selected_before_load = this.state.selected;
                    let accepted = this.state.finish_load(
                        result.request,
                        result.result.map_err(|e| read_error(&e).to_owned()),
                        append,
                        page_busy,
                    );
                    if !accepted {
                        return None;
                    }
                    if this.state.selected != selected_before_load {
                        this.sync_answer_editor(window, cx);
                    }
                    if let Some(handling) = handling {
                        match handling {
                            Ok((count, page)) => {
                                this.state.handling_count = Some(count);
                                this.state.handling_rows = page.decisions;
                                this.state.handling_next = page.next_after_id;
                                this.state.handling_load.error = false;
                            }
                            Err(_) => this.state.handling_load.error = true,
                        }
                    }
                    if this.state.selected.is_some()
                        && this.state.direct_detail_id() != this.state.selected
                        && this.state.selected().is_none()
                    {
                        this.state.select(None);
                        this.sync_answer_editor(window, cx);
                    }
                    let seat_names = if !load_succeeded || handling_failed {
                        let mut retained = this.state.seat_names.clone();
                        retained.extend(seat_names);
                        retained
                    } else {
                        seat_names
                    };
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
                    this.failed_load =
                        (!load_succeeded || handling_failed).then_some((result.request, append));
                    this.notices.disconnected = disconnected;
                    if disconnected {
                        this.state.status = InboxStatus::Disconnected;
                    }
                    this.refresh_history(cx);
                    this.schedule_pending_row_focus(window, cx);
                    cx.notify();
                    Some((load_succeeded, this.retained_load_failure().is_some()))
                });
                if matches!(&applied, Ok(Some((true, _)))) && !handling_failed {
                    use crate::toast_stack::ToastWindowExt as _;
                    window.remove_toast1::<Self>("Couldn’t refresh the Inbox.", app);
                }
                if let Ok(Some((success, retained))) = &applied
                    && (!success || handling_failed)
                {
                    super::retry_toast(
                        window,
                        app,
                        this.clone(),
                        if *retained {
                            "Couldn’t refresh the Inbox."
                        } else if page_busy {
                            "Couldn’t load more questions."
                        } else {
                            "Couldn’t load the Inbox."
                        },
                        move |view, _, cx| view.retry_list_load(request, cx),
                    );
                }
                applied
            });
            if let Some(completion) = completion.take()
                && completion
                    .send(
                        applied
                            .ok()
                            .and_then(Result::ok)
                            .flatten()
                            .is_some_and(|(success, _)| success),
                    )
                    .is_err()
            {
                tracing::debug!("Completion receiver was dropped");
            }
        }));
        cx.notify();
    }

    pub(super) fn finish_failed_load(
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        window_handle: gpui::AnyWindowHandle,
        request: CommandId,
        error: &ProjectLoadError,
        append: bool,
        completion: &mut Option<oneshot::Sender<bool>>,
    ) {
        cx.update_window(window_handle, |_, window, app| {
            let accepted = this.update(app, |this, cx| {
                let accepted = this.state.finish_load(
                    request,
                    Err(read_error(error).to_owned()),
                    append,
                    false,
                );
                if accepted {
                    this.failed_load = Some((request, append));
                    this.state.inbox_count = crate::decisions::InboxCountState::Failed;
                    this.schedule_pending_row_focus(window, cx);
                    cx.notify();
                }
                (accepted, this.retained_load_failure().is_some())
            });
            if let Ok((true, retained)) = &accepted {
                super::retry_toast(
                    window,
                    app,
                    this.clone(),
                    if *retained {
                        "Couldn’t refresh the Inbox."
                    } else {
                        "Couldn’t load the Inbox."
                    },
                    move |view, _, cx| view.retry_list_load(request, cx),
                );
            }
            accepted
        })
        .ok();
        if let Some(completion) = completion.take()
            && completion.send(false).is_err()
        {
            tracing::debug!("Completion receiver was dropped");
        }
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
        self.direct_decision_target = Some((project, decision));
        self.direct_decision_loading = Some(decision);
        self.notices.error = None;
        self.clear_detail_read_error(cx);
        let data = self.data.clone();
        let inline = self.inline;
        self.direct_decision_task = Some(cx.spawn(async move |this, cx| {
            let result = match load_workspace_projects(&data).await {
                Ok((projects, names)) => {
                    let candidates = if inline || project.is_some() {
                        vec![project]
                    } else {
                        std::iter::once(None).chain(projects.iter().copied().map(Some)).collect()
                    };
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
                Ok((_, _, Some(record))) => {
                    load_project_seat_names(&data, record.snapshot.request.scope.project()).await
                }
                _ => HashMap::new(),
            };
            this.update(cx, |this, cx| {
                if this.direct_decision_target != Some((project, decision))
                    || this.state.selected != Some(decision)
                {
                    return;
                }
                this.direct_decision_loading = None;
                match result {
                    Ok((projects, names, Some(record))) => {
                        if record.continuation_stop == Some(hull_core::WakeStopReason::SourceInterrupted) {
                            this.interrupted_decisions.insert(decision);
                        }
                        let snapshot = record.snapshot;
                        if this.inline_source.is_some_and(|(seat, run, message, call)| {
                            snapshot.request.scope.project() != project
                                || snapshot.request.origin.requester != seat
                                || !matches!(snapshot.source, Some(hull_core::DecisionSource::ToolCall {
                                    run: source_run, assistant_message, call: source_call, ..
                                }) if source_run == run && assistant_message == message && source_call == call)
                        }) {
                            this.state.finish_direct_detail(decision, None);
                            this.notices.error =
                                Some("This question does not belong to this seat.".to_owned());
                            cx.notify();
                            return;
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
                        this.set_detail_read_error(read_error(&error), cx);
                        if matches!(error, ProjectLoadError::ExecutorStopped) {
                            this.notices.disconnected = true;
                            this.state.status = InboxStatus::Disconnected;
                        }
                    }
                }
                this.refresh_pending_inline_answer(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.state.selected() else {
            self.history.clear();
            let direct_selected = self.direct_decision_target.is_some_and(|(_, id)| {
                self.state.selected == Some(id) && self.state.direct_detail_id() == Some(id)
            });
            if !direct_selected {
                self.clear_detail_read_error(cx);
            }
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
        self.history.clear();
        self.clear_detail_read_error(cx);
        let Some(selected) = self.state.selected() else {
            return;
        };
        let id = selected.request.id;
        let project = selected.request.scope.project();
        self.recorded_answer = None;
        if self
            .correction
            .as_ref()
            .is_some_and(|correction| correction.decision != id)
        {
            self.clear_correction(cx);
        }
        self.history_for = Some(id);
        let data = self.data.clone();
        self.history_task = Some(cx.spawn(async move |this, cx| {
            let history = data
                .load_decision_history(projects.clone(), project, id, None)
                .await;
            let answered = history.as_ref().is_ok_and(|page| {
                page.items
                    .iter()
                    .any(|activity| activity.kind == hull_core::DecisionActivityKind::Answered)
            });
            let answer = if answered {
                data.load_decision_snapshot(projects, project, id)
                    .await
                    .map(|record| record.and_then(|record| record.answer))
            } else {
                Ok(None)
            };
            // The view or window may already be closed.
            this.update(cx, |this, cx| {
                if this.state.selected != Some(id) || this.history_for != Some(id) {
                    return;
                }
                match history {
                    Ok(page) => {
                        let answer = match answer {
                            Ok(Some(answer)) => {
                                this.notices.error = None;
                                Some(answer)
                            }
                            Ok(None) if answered => {
                                this.set_detail_read_error("Couldn’t load the answer.", cx);
                                None
                            }
                            Ok(None) => {
                                this.notices.error = None;
                                None
                            }
                            Err(error) => {
                                this.set_detail_read_error(read_error(&error), cx);
                                None
                            }
                        };
                        let automatic = answer.as_ref().is_some_and(|answer| {
                            matches!(answer.origin, hull_core::AnswerOrigin::Automatic { .. })
                        });
                        let manual_answer = answer
                            .as_ref()
                            .filter(|answer| {
                                matches!(answer.origin, hull_core::AnswerOrigin::Manual)
                            })
                            .and_then(|answer| {
                                this.state.selected().and_then(|snapshot| {
                                    super::correction::answer_text(&snapshot.request, answer)
                                })
                            });
                        this.recorded_answer = answer.map(|answer| (id, answer));
                        this.history = page
                            .items
                            .iter()
                            .map(|activity| {
                                format_history_activity(
                                    activity,
                                    automatic,
                                    manual_answer.as_deref(),
                                )
                            })
                            .collect();
                    }
                    Err(error) => {
                        this.set_detail_read_error(read_error(&error), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

fn format_history_activity(
    activity: &hull_core::DecisionActivity,
    automatic: bool,
    manual_answer: Option<&str>,
) -> String {
    let label = match activity.kind {
        hull_core::DecisionActivityKind::Opened => "Question opened".to_owned(),
        hull_core::DecisionActivityKind::Routed => "Question passed along".to_owned(),
        hull_core::DecisionActivityKind::Answered => format!(
            "{} · {}",
            if automatic {
                "Answered automatically while you were away"
            } else {
                "Answered"
            },
            manual_answer
                .or(activity.answer_label.as_deref())
                .unwrap_or("Answer")
        ),
        hull_core::DecisionActivityKind::Cancelled => "Question cancelled".to_owned(),
    };
    format!(
        "{label} · {}",
        crate::format::relative_age_since(activity.at)
    )
}
