use super::*;

impl AppShell {
    pub(super) fn start_run_change_consumer(
        &mut self,
        data: &crate::runtime_data::RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        let mut changes = data.subscribe_changes();
        let window_handle = self.window_handle;
        self.actionable_decisions = None;
        self.refresh_inbox_count(cx);
        self.unread = Default::default();
        self.refresh_unread(cx);
        self.run_change_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let change = match changes.recv().await {
                    Ok(
                        hull_runtime::RuntimeChange::Tools { .. }
                        | hull_runtime::RuntimeChange::Transcript(_)
                        | hull_runtime::RuntimeChange::Todo { .. }
                        | hull_runtime::RuntimeChange::Settled,
                    ) => continue,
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
                    this.update(app, |shell, cx| {
                        shell.refresh_unread(cx);
                        match change {
                            Some(hull_runtime::RuntimeChange::Run(change)) => {
                                shell.refresh_run_change(Some(change), cx)
                            }
                            Some(hull_runtime::RuntimeChange::Data { project, decision }) => {
                                if decision.is_some() || project.is_none() {
                                    shell.refresh_inbox_count(cx);
                                }
                                shell.refresh_data_change((project, decision), false, window, cx)
                            }
                            Some(_) => None,
                            None => {
                                shell.refresh_inbox_count(cx);
                                drop(shell.refresh_data_change((None, None), true, window, cx));
                                shell.refresh_run_change(None, cx)
                            }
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

    pub(super) fn reconcile_decision_notifications(
        &mut self,
        current: std::collections::HashSet<(Option<hull_core::ProjectId>, hull_core::DecisionId)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(previous) = self.actionable_decisions.replace(current.clone()) {
            for (project, decision) in previous.difference(&current) {
                let scope = project.map_or_else(|| "host".to_owned(), |id| id.to_string());
                cx.dismiss_system_notification(&format!("hull-decision-{scope}-{decision}"))
                    .detach();
            }
            for (project, decision) in current.difference(&previous) {
                let scope = project.map_or_else(|| "host".to_owned(), |id| id.to_string());
                let tag = format!("hull-decision-{scope}-{decision}");
                if window.is_window_active() {
                    cx.dismiss_system_notification(&tag).detach();
                } else {
                    cx.show_system_notification(gpui::SystemNotification {
                        tag: tag.into(),
                        title: "Hull needs your input".into(),
                        body: "A decision is waiting for your answer. Open Hull to review it."
                            .into(),
                        actions: Vec::new(),
                    });
                }
            }
        }
    }

    pub(super) fn refresh_change_home(
        &mut self,
        data: RuntimeProjectData,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if self.lead_read_failure.as_ref().is_some_and(|failure| {
            failure.selection.project() == data.project()
                && failure.host.same_host(&data.host_data())
        }) {
            drop(self.lead_read_retry_task.take());
        }
        #[cfg(feature = "offscreen-capture")]
        if crate::offscreen_capture::CaptureScenario::hold_project_home_loading(cx) {
            return;
        }
        // One load at a time with one more queued: restarting on each change would leave a busy
        // team's status behind for as long as it stays busy.
        if self.project_home_task.is_some() {
            self.project_home_refresh_queued = true;
            return;
        }
        self.project_home_refresh_queued = false;
        let project = data.project();
        let selection = ProjectSelection::new(project, CommandId::new());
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
            cx.update_window(window, |_, window, app| {
                this.update(app, |shell, cx| {
                    // A replaced load is dropped, so the stored task is this one.
                    drop(shell.project_home_task.take());
                    shell.apply_run_change_home(project, &outcome, window, cx);
                    shell.run_queued_home_refresh(&mut changes, project, cx);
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
        if let Some(view) = self.active_seat_view(cx)
            && project.is_none_or(|project| view.read(cx).target().project == Some(project))
        {
            view.update(cx, |view, cx| {
                view.refresh_questions(decisions.as_ref().map(|ids| ids.as_slice()), cx)
            });
        }
        if project.is_none()
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| {
                view.refresh_questions(decisions.as_ref().map(|ids| ids.as_slice()), cx);
                view.refresh_todo(window, cx);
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
        let data = self.runtime_data.clone()?;
        let project = data.project();
        if change.is_some_and(|change| change.project != Some(project)) {
            return None;
        }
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
        if self
            .project_home
            .as_mut()
            .is_some_and(|home| home.apply_event_sections(outcome))
        {
            self.sync_project_home_rows(cx);
            self.reconcile_project_lead_failure();
        }
        if let Some(results) = &self.completed_results {
            results.update(cx, |results, cx| {
                results.apply_initial(&outcome.completed_work, cx);
                results.refresh(cx);
            });
        }
        self.apply_project_event_seat_snapshot(snapshot, cx);
        self.sync_routines_roster(cx);
        self.sync_seat_view(window, cx);
        if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| view.refresh_todo(window, cx));
        }
        cx.notify();
    }
}
