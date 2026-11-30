use super::*;

pub(super) struct LeadReadFailure {
    pub(super) selection: ProjectSelection,
    host: crate::runtime_data::RuntimeHostData,
}

impl LeadReadFailure {
    pub(super) fn is_current(self: &Rc<Self>, shell: &AppShell) -> bool {
        shell.destination == AppDestination::ProjectHome
            && shell.runtime_data.as_ref().is_some_and(|data| {
                data.project() == self.selection.project() && data.host_data().same_host(&self.host)
            })
            && shell
                .project_home
                .as_ref()
                .is_some_and(|home| home.selection == self.selection)
            && shell
                .lead_read_failure
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, self))
    }
}

pub(super) fn project_changed(
    changes: &mut tokio::sync::broadcast::Receiver<hull_runtime::RuntimeChange>,
    project: ProjectId,
) -> Result<bool, ()> {
    loop {
        match changes.try_recv() {
            Ok(hull_runtime::RuntimeChange::Data {
                project: changed, ..
            }) if changed.is_none_or(|id| id == project) => return Ok(true),
            Ok(hull_runtime::RuntimeChange::Run(change)) if change.project == Some(project) => {
                return Ok(true);
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => return Ok(true),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => return Ok(false),
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => return Err(()),
        }
    }
}

pub(super) fn parse_decision_notification_tag(
    tag: &str,
) -> Option<(hull_core::ProjectId, hull_core::DecisionId)> {
    let ids = tag.strip_prefix("hull-decision-")?;
    let (project, decision) = ids.split_at_checked(36)?;
    let decision = decision.strip_prefix('-')?;
    Some((
        hull_core::ProjectId::from_uuid(project.parse().ok()?),
        hull_core::DecisionId::from_uuid(decision.parse().ok()?),
    ))
}

impl AppShell {
    pub(super) fn request_project_home_load(&mut self, cx: &mut Context<Self>) {
        self.request_project_home_load_inner(false, cx);
    }

    pub(super) fn request_project_entry_load(&mut self, cx: &mut Context<Self>) {
        self.request_project_home_load_inner(true, cx);
    }

    fn request_project_home_load_inner(
        &mut self,
        ensure_project_context: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let scope = self
            .destination
            .scope()
            .filter(|scope| scope.project() == data.project());
        let selection = ProjectSelection::new_with_scope(data.project(), scope, CommandId::new());
        drop(self.lead_read_retry_task.take());
        self.lead_read_failure = self.lead_read_failure.take().and_then(|failure| {
            (failure.selection.project() == selection.project()
                && failure.host.same_host(&data.host_data()))
            .then(|| {
                Rc::new(LeadReadFailure {
                    selection,
                    host: failure.host.clone(),
                })
            })
        });
        let mut home = ProjectHomeModel::new(selection, data.project_name().to_owned());
        if let Some(previous) = self
            .project_home
            .as_ref()
            .filter(|home| home.project == selection.project())
        {
            home.root_recovery_issue = previous.root_recovery_issue;
            home.root_recovery_path
                .clone_from(&previous.root_recovery_path);
            home.root_recovery_feedback = previous.root_recovery_feedback;
        }
        if let Some(previous) = self.completed_results.take() {
            previous.update(cx, |results, _| {
                results.action_context.cancel();
                drop(results.task.take());
                results.refresh_pending = false;
                // A last-painted Retry can still refer to the outgoing results entity.
                if matches!(
                    results.items,
                    completed_results::CompletedResultsPage::Failed(_)
                ) {
                    results.items = completed_results::CompletedResultsPage::Loading;
                }
            });
        }
        self.completed_results = Some(cx.new(|cx| {
            super::completed_results::CompletedResults::new(data.clone(), selection, cx)
        }));
        self.project_home = Some(home);
        self.refresh_selected_mission_usage(cx);
        let project_name = data.project_name().to_owned();
        let window_handle = self.window_handle;
        drop(self.project_home_task.take());
        #[cfg(feature = "offscreen-capture")]
        if crate::offscreen_capture::CaptureScenario::hold_project_home_loading(cx) {
            cx.notify();
            return;
        }
        self.project_home_task = Some(cx.spawn(async move |this, cx| {
            if ensure_project_context && data.ensure_project_context().await.is_err() {
                tracing::warn!("Could not open project context before loading its home");
            }
            let mut changes = data.subscribe_changes();
            let outcome = data.load_project_home(selection).await;
            #[cfg(test)]
            tests::wait_for_request(selection.project(), tests::RequestKind::Home).await;
            // A dropped task or released window no longer owns this projection.
            cx.update_window(window_handle, |_, window, app| {
                this.update(app, |shell, cx| {
                    match project_changed(&mut changes, selection.project()) {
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
                    let seat_snapshot = outcome.seat_view.as_ref().ok().cloned();
                    let current = shell.runtime_data.as_ref().map(RuntimeProjectData::project)
                        == Some(selection.project())
                        && shell
                            .project_home
                            .as_ref()
                            .is_some_and(|model| model.selection == selection);
                    if !current {
                        return;
                    }
                    if let Some(results) = &shell.completed_results {
                        results.update(cx, |results, cx| {
                            results.apply_initial(&outcome.completed_work, cx);
                        });
                    }
                    if let Some(model) = shell.project_home.as_mut()
                        && model.apply_sections(outcome)
                    {
                        if let Some(failure) = shell
                            .lead_read_failure
                            .as_ref()
                            .filter(|failure| failure.selection == selection)
                        {
                            shell.lead_read_failure = matches!(
                                &model.lead_designation,
                                crate::project_home::ProjectHomeSection::Failed(_)
                            )
                            .then(|| {
                                Rc::new(LeadReadFailure {
                                    selection,
                                    host: failure.host.clone(),
                                })
                            });
                        }
                        let selected_seat = shell
                            .selected_index
                            .and_then(|index| shell.snapshot.seats.get(index))
                            .map(|seat| seat.seat);
                        shell.snapshot = seat_snapshot.map_or_else(
                            || SeatRoster::load_error(project_name.clone()),
                            |snapshot| SeatRoster::from_runtime(project_name.clone(), snapshot),
                        );
                        shell.sync_routines_roster(cx);
                        shell.selected_index = selected_seat.and_then(|id| {
                            shell.snapshot.seats.iter().position(|seat| seat.seat == id)
                        });
                        shell.rail_index = shell
                            .selected_index
                            .unwrap_or(0)
                            .min(shell.snapshot.seats.len().saturating_sub(1));
                        #[cfg(feature = "offscreen-capture")]
                        crate::offscreen_capture::CaptureScenario::initialize_project_home(
                            shell.project_home.as_mut(),
                            cx,
                        );
                        drop(shell.project_home_task.take());
                        cx.notify();
                    }
                    shell.sync_seat_view(window, cx);
                    shell.finish_pending_lead_chat(selection.project(), window, cx);
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn finish_pending_lead_chat(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_lead_chat != Some((project, self.destination)) {
            return;
        }
        self.pending_lead_chat = None;
        if self
            .runtime_data
            .as_ref()
            .is_none_or(|data| data.project() != project)
        {
            return;
        }
        if self.project_home.as_ref().is_some_and(|home| {
            matches!(
                home.lead_designation,
                crate::project_home::ProjectHomeSection::Loading
                    | crate::project_home::ProjectHomeSection::Failed(_)
            )
        }) {
            let had_command = self.pending_lead_command.take().is_some();
            if self.destination == AppDestination::ProjectHome && !had_command {
                if let (Some(home), Some(data)) = (&self.project_home, &self.runtime_data) {
                    self.lead_read_failure = Some(Rc::new(LeadReadFailure {
                        selection: home.selection,
                        host: data.host_data(),
                    }));
                    cx.notify();
                }
            } else {
                if had_command {
                    self.lead_read_failure = None;
                }
                Self::show_seat_notice(
                    "The project lead could not be loaded. Try again.",
                    window,
                    cx,
                );
            }
        } else {
            self.open_lead_chat(window, cx);
        }
    }

    pub(super) fn retry_project_lead_read(
        &mut self,
        failure: Rc<LeadReadFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = failure.selection;
        if !failure.is_current(self)
            || self.project_home_task.is_some()
            || self.lead_read_retry_task.is_some()
        {
            return;
        }
        let (host, read_host) = (failure.host.clone(), failure.host.clone());
        let task_id = Rc::new(());
        let owner = task_id.clone();
        let task = cx.spawn_in(window, async move |shell, cx| {
            let project = selection.project();
            let result = read_host
                .submit_project_command(move |runtime| async move {
                    runtime.project_lead_designation(project).await
                })
                .await;
            drop(shell.update_in(cx, |shell, window, cx| {
                if !shell
                    .lead_read_retry_task
                    .as_ref()
                    .is_some_and(|(current, _)| Rc::ptr_eq(current, &owner))
                {
                    return;
                }
                drop(shell.lead_read_retry_task.take());
                if !failure.is_current(shell) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(designation) => {
                        if let Some(home) = &mut shell.project_home {
                            home.lead_designation =
                                crate::project_home::ProjectHomeSection::Ready(designation);
                        }
                        shell.lead_read_failure = None;
                        if shell.pending_lead_chat.is_none() && shell.pending_lead_command.is_none()
                        {
                            shell.open_lead_chat(window, cx);
                        }
                    }
                    Err(_) => {
                        shell.lead_read_failure = Some(Rc::new(LeadReadFailure {
                            selection,
                            host: host.clone(),
                        }))
                    }
                }
                cx.notify();
            }));
        });
        self.lead_read_retry_task = Some((task_id, task));
        cx.notify();
    }

    pub(super) fn refresh_selected_mission_usage(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.destination.scope() else {
            return;
        };
        if scope.slice().is_some() {
            return;
        }
        let project = scope.project();
        let Some(mission) = scope.mission() else {
            return;
        };
        let Some(data) = self
            .runtime_data
            .as_ref()
            .filter(|data| data.project() == project)
            .cloned()
        else {
            return;
        };
        let Some(model) = self
            .project_home
            .as_mut()
            .filter(|model| model.project == project)
        else {
            return;
        };
        if !self.mission_usage_refresh.request() {
            return;
        }
        let selection = model.selection;
        model.begin_mission_usage_load(mission);
        self.mission_usage_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_mission_usage(mission).await;
            // The view may have been closed.
            this.update(cx, |shell, cx| {
                let is_current = shell.destination.scope().is_some_and(|current| {
                    current.project() == project
                        && current.mission() == Some(mission)
                        && current.slice().is_none()
                });
                let applied = is_current
                    && shell.project_home.as_mut().is_some_and(|model| {
                        model.apply_mission_usage(&selection, mission, result)
                    });
                drop(shell.mission_usage_task.take());
                if shell.mission_usage_refresh.finish() {
                    shell.refresh_selected_mission_usage(cx);
                }
                if applied {
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn apply_project_event_seat_snapshot(
        &mut self,
        snapshot: &hull_core::SeatViewSnapshot,
    ) {
        let previously_selected = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.seat);
        let project_name = self
            .runtime_data
            .as_ref()
            .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned());
        self.snapshot = SeatRoster::from_runtime(project_name, snapshot.clone());
        self.selected_index = selected_seat_position(
            &self.snapshot.seats,
            &mut self.started_seat_to_select,
            previously_selected,
        );
        self.rail_index = self
            .selected_index
            .unwrap_or(0)
            .min(self.snapshot.seats.len().saturating_sub(1));
        if let Some(home) = self.project_home.as_mut() {
            home.apply_seat_snapshot(snapshot);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
