use super::*;

impl AppShell {
    pub(super) fn start_run_change_consumer(
        &mut self,
        data: &crate::runtime_data::RuntimeHostData,
        cx: &mut Context<Self>,
    ) {
        let mut changes = data.subscribe_changes();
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
                let Ok(refresh) = this.update(cx, |shell, cx| match change {
                    Some(hull_runtime::RuntimeChange::Run(change)) => {
                        shell.refresh_run_change(Some(change), cx)
                    }
                    Some(hull_runtime::RuntimeChange::Data { project, decision }) => {
                        shell.refresh_data_change(project, decision, cx)
                    }
                    None => {
                        drop(shell.refresh_data_change(None, None, cx));
                        shell.refresh_run_change(None, cx)
                    }
                }) else {
                    break;
                };
                if let Some((data, generation, window)) = refresh
                    && this
                        .update(cx, |shell, cx| {
                            shell.refresh_change_home(data, generation, window, cx);
                        })
                        .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn refresh_change_home(
        &mut self,
        data: RuntimeProjectData,
        generation: u64,
        window: gpui::AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if self.run_change_home_task.is_some() {
            self.run_change_home_pending = true;
            return;
        }
        let project = data.project();
        let selection = ProjectSelection::new(project, CommandId::new());
        self.run_change_home_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let mut changes = data.subscribe_changes();
                let outcome = data.load_project_home(selection).await;
                let applied = cx.update_window(window, |_, window, app| {
                    let pending = this
                        .update(app, |shell, _| {
                            std::mem::take(&mut shell.run_change_home_pending)
                        })
                        .unwrap_or(true);
                    match data.changes_since(&mut changes) {
                        Ok(true) => return false,
                        Ok(false) if pending => return false,
                        Ok(false) => {}
                        Err(_) => {
                            this.update(app, |shell, cx| {
                                shell.new_work_notice = Some(
                                    "Updates are unavailable. Reopen Hull to refresh.".to_owned(),
                                );
                                drop(shell.run_change_home_task.take());
                                cx.notify();
                            })
                            .ok();
                            return true;
                        }
                    }
                    this.update(app, |shell, cx| {
                        shell.apply_run_change_home((project, generation), &outcome, window, cx);
                        drop(shell.run_change_home_task.take());
                    })
                    .ok();
                    true
                });
                if !matches!(applied, Ok(false)) {
                    break;
                }
            }
        }));
    }

    fn refresh_data_change(
        &mut self,
        project: Option<ProjectId>,
        decision: Option<hull_core::DecisionId>,
        cx: &mut Context<Self>,
    ) -> Option<(RuntimeProjectData, u64, gpui::AnyWindowHandle)> {
        self.refresh_inbox_count(cx);
        let projects = project.map(|project| [project]);
        if let Some(inbox) = &self.inbox {
            drop(inbox.update(cx, |inbox, cx| {
                inbox.refresh_external_projects(projects.as_ref().map(|ids| ids.as_slice()), cx)
            }));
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
        Some((data, self.project_event_generation, self.window_handle))
    }

    fn refresh_run_change(
        &mut self,
        change: Option<hull_runtime::RunChange>,
        cx: &mut Context<Self>,
    ) -> Option<(RuntimeProjectData, u64, gpui::AnyWindowHandle)> {
        let selected = self.seat_view_target.zip(self.seat_view.as_ref());
        let host = self.hull_conversation.as_ref().map(|view| {
            (
                SeatViewTarget {
                    project: None,
                    seat: hull_core::SeatId::HULL_LEAD,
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
        Some((data, self.project_event_generation, self.window_handle))
    }

    fn apply_run_change_home(
        &mut self,
        identity: (ProjectId, u64),
        outcome: &crate::runtime_data::ProjectHomeLoadOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (project, generation) = identity;
        if self.project_event_generation != generation
            || self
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
        let current = self
            .project_event_progress
            .try_apply_projection(snapshot.cursor);
        if let Some(home) = self.project_home.as_mut() {
            home.apply_event_sections(outcome, current);
        }
        if current {
            self.apply_project_event_seat_snapshot(snapshot);
        }
        self.sync_seat_view(window, cx);
        cx.notify();
    }
}
