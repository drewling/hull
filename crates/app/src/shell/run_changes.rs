use super::*;

impl AppShell {
    pub(super) fn start_run_change_consumer(
        &mut self,
        data: &crate::runtime_data::RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        let mut changes = data.subscribe_changes();
        let window_handle = self.window_handle;
        self.refresh_decision_notifications(data.clone(), true, cx);
        self.run_change_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let change = match changes.recv().await {
                    Ok(change) => Some(change),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        this.update(cx, |shell, cx| {
                            shell.new_work_notice =
                                Some("Updates are unavailable. Reopen Hull to refresh.".to_owned());
                            cx.notify();
                        })
                        .ok();
                        break;
                    }
                };
                let Ok(Ok(refresh)) = cx.update_window(window_handle, |_, window, app| {
                    this.update(app, |shell, cx| match change {
                        Some(hull_runtime::RuntimeChange::Run(change)) => {
                            shell.refresh_run_change(Some(change), cx)
                        }
                        Some(hull_runtime::RuntimeChange::Data { project, decision }) => {
                            if let Some(data) = shell.host_runtime_data() {
                                shell.refresh_decision_notifications(data, false, cx);
                            }
                            shell.refresh_data_change((project, decision), false, window, cx)
                        }
                        None => {
                            if let Some(data) = shell.host_runtime_data() {
                                shell.refresh_decision_notifications(data, true, cx);
                            }
                            drop(shell.refresh_data_change((None, None), true, window, cx));
                            shell.refresh_run_change(None, cx)
                        }
                    })
                }) else {
                    break;
                };
                if let Some((data, window)) = refresh
                    && this
                        .update(cx, |shell, cx| {
                            shell.refresh_change_home(data, window, cx);
                        })
                        .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn refresh_decision_notifications(
        &mut self,
        data: crate::runtime_data::RuntimeHostData,
        baseline: bool,
        cx: &mut Context<Self>,
    ) {
        if baseline {
            self.actionable_decisions = None;
        }
        drop(self.decision_notification_task.take());
        let window = self.window_handle;
        self.decision_notification_task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let projects = crate::sidebar::load_consistent_project_window(&data, None).await?
                    .projects.into_iter().map(|project| project.id).collect::<Vec<_>>();
                let mut after = None;
                let mut decisions = std::collections::HashSet::new();
                loop {
                    let page = data.load_inbox(CommandId::new(), crate::runtime_data::InboxQuery {
                        projects: projects.clone(), include_host: true,
                    }, hull_runtime::DecisionInboxFilter::WaitingOnYou, after).await.result?;
                    decisions.extend(page.decisions.into_iter().map(|snapshot| {
                        (snapshot.request.scope.project(), snapshot.request.id)
                    }));
                    after = page.next_after_id;
                    if after.is_none() { break; }
                }
                Ok::<_, crate::runtime_data::ProjectLoadError>(decisions)
            }.await;
            // A closed window no longer needs notifications.
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    drop(shell.decision_notification_task.take());
                    let Ok(current) = result else { return; };
                    if let Some(previous) = shell.actionable_decisions.replace(current.clone()) {
                        for (project, decision) in previous.difference(&current) {
                            let scope = project.map_or_else(|| "host".to_owned(), |id| id.to_string());
                            cx.dismiss_system_notification(&format!("hull-decision-{scope}-{decision}"));
                        }
                        for (project, decision) in current.difference(&previous) {
                            let scope = project.map_or_else(|| "host".to_owned(), |id| id.to_string());
                            let tag = format!("hull-decision-{scope}-{decision}");
                            if window.is_window_active() {
                                cx.dismiss_system_notification(&tag);
                            } else {
                                cx.show_system_notification(gpui::SystemNotification {
                                    tag: tag.into(), title: "Hull needs your input".into(),
                                    body: "A decision is waiting for your answer. Open Hull to review it.".into(),
                                    actions: Vec::new(),
                                });
                            }
                        }
                    }
                    cx.notify();
                }).ok();
            }).ok();
        }));
    }

    pub(super) fn refresh_change_home(
        &mut self,
        data: RuntimeProjectData,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        drop(self.project_home_task.take());
        let project = data.project();
        let selection = ProjectSelection::new(project, CommandId::new());
        let window_handle = window;
        let needs_context = self
            .project_home
            .as_ref()
            .is_some_and(|home| matches!(home.metadata, ProjectHomeSection::Loading));
        self.project_home_task = Some(cx.spawn(async move |this, cx| {
            if needs_context && data.ensure_project_context().await.is_err() {
                tracing::warn!("Could not open project context before loading its home");
            }
            let mut changes = data.subscribe_changes();
            let outcome = data.load_project_home(selection).await;
            // Dropping the previous task prevents an older load applying after this one.
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    match super::project_events::project_changed(&mut changes, project) {
                        Ok(true) => {
                            shell.refresh_change_home(data.clone(), window_handle, cx);
                            return;
                        }
                        Ok(false) => {}
                        Err(()) => {
                            shell.new_work_notice =
                                Some("Updates are unavailable. Reopen Hull to refresh.".to_owned());
                            drop(shell.project_home_task.take());
                            cx.notify();
                            return;
                        }
                    }
                    shell.apply_run_change_home(project, &outcome, window, cx);
                    drop(shell.project_home_task.take());
                })
                .ok();
            })
            .ok();
        }));
    }

    pub(super) fn refresh_data_change(
        &mut self,
        change: (Option<ProjectId>, Option<hull_core::DecisionId>),
        conservative: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(RuntimeProjectData, gpui::AnyWindowHandle)> {
        let (project, decision) = change;
        self.refresh_inbox_count(cx);
        let projects = project.map(|project| [project]);
        if let Some(inbox) = &self.inbox {
            if conservative {
                drop(inbox.update(cx, |inbox, cx| {
                    inbox.refresh_external_projects(projects.as_ref().map(|ids| ids.as_slice()), cx)
                }));
            } else {
                let decisions = decision.map(|decision| [decision]);
                inbox.update(cx, |inbox, cx| {
                    inbox.refresh_external(
                        decisions.as_ref().map_or(&[], |ids| ids.as_slice()),
                        window,
                        cx,
                    )
                });
            }
        }
        let decisions = decision.map(|decision| [decision]);
        if let Some((target, view)) = self.seat_view_target.zip(self.seat_view.as_ref())
            && project.is_none_or(|project| target.project == Some(project))
        {
            view.update(cx, |view, cx| {
                view.refresh_questions(decisions.as_ref().map(|ids| ids.as_slice()), cx)
            });
        }
        if project.is_none()
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| {
                view.refresh_questions(decisions.as_ref().map(|ids| ids.as_slice()), cx)
            });
        }
        let data = self.runtime_data.clone()?;
        if project.is_some_and(|project| data.project() != project) {
            return None;
        }
        Some((data, self.window_handle))
    }

    fn refresh_run_change(
        &mut self,
        change: Option<hull_runtime::RunChange>,
        cx: &mut Context<Self>,
    ) -> Option<(RuntimeProjectData, gpui::AnyWindowHandle)> {
        let selected = self.seat_view_target.zip(self.seat_view.as_ref());
        let host = self
            .hull_conversation
            .as_ref()
            .zip(self.host_runtime_data())
            .map(|(view, data)| {
                (
                    SeatViewTarget {
                        project: None,
                        seat: data.hull_seat_id(),
                    },
                    view,
                )
            });
        for (target, view) in selected.into_iter().chain(host) {
            if !change.is_none_or(|change| {
                change.project == target.project && change.owner == target.seat
            }) {
                continue;
            }
            view.update(cx, |view, cx| {
                view.refresh_transcript_for(target, cx);
                view.refresh_run_state(cx);
                if let Some(change) = change
                    && let Some(state) = change.state
                {
                    view.apply_run_transition(target, change.run, state, cx);
                }
            });
        }
        let data = self.runtime_data.clone()?;
        let project = data.project();
        if change.is_some_and(|change| change.project != Some(project)) {
            return None;
        }
        self.refresh_selected_mission_usage(cx);
        if let Some(view) = &self.routines_view {
            view.update(cx, |view, cx| {
                view.refresh_after_run_terminal_event(project, cx)
            });
        }
        Some((data, self.window_handle))
    }

    fn apply_run_change_home(
        &mut self,
        project: ProjectId,
        outcome: &crate::runtime_data::ProjectHomeLoadOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_data
            .as_ref()
            .is_none_or(|data| data.project() != project)
        {
            return;
        }
        let Some(snapshot) = outcome
            .seat_view
            .as_ref()
            .ok()
            .filter(|snapshot| snapshot.project == project)
        else {
            self.new_work_notice = Some(
                "Project updates could not be loaded. Refresh the project to try again.".to_owned(),
            );
            cx.notify();
            return;
        };
        if let Some(home) = self.project_home.as_mut() {
            if self.completed_work_task.is_none()
                && home.completed_work_offset == 0
                && home.accepting_work.is_none()
                && matches!(home.completed_work, ProjectHomeSection::Loading)
            {
                home.completed_work = match &outcome.completed_work {
                    Ok(work) => ProjectHomeSection::Ready(work.clone()),
                    Err(error) => ProjectHomeSection::Failed(error.clone()),
                };
            }
            home.apply_event_sections(outcome);
        }
        self.apply_project_event_seat_snapshot(snapshot);
        self.refresh_completed_work(cx);
        self.sync_seat_view(window, cx);
        if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| view.refresh_project_state(window, cx));
        }
        self.finish_pending_lead_chat(project, window, cx);
        cx.notify();
    }
}
