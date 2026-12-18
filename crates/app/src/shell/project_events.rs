use super::*;

pub(super) struct LeadReadFailure {
    pub(super) selection: ProjectSelection,
    pub(super) host: crate::runtime_data::RuntimeHostData,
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
            Ok(
                hull_runtime::RuntimeChange::Data {
                    project: changed, ..
                }
                | hull_runtime::RuntimeChange::Todo { project: changed },
            ) if changed.is_none_or(|id| id == project) => return Ok(true),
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

type PendingRetry = Option<(ProjectSelection, Task<()>)>;

impl AppShell {
    pub(super) fn retry_project_metadata(
        &mut self,
        selection: ProjectSelection,
        failed_read: ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        self.retry_project_section(
            (selection, failed_read, AppDestination::ProjectHome),
            |home| (&mut home.metadata_read, &mut home.metadata),
            |shell| &mut shell.project_metadata_task,
            |data| async move { data.load_project_metadata().await },
            |home, result| home.metadata = result.into(),
            cx,
        );
    }

    pub(super) fn retry_project_seats(
        &mut self,
        selection: ProjectSelection,
        failed_read: ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        self.retry_project_section(
            (selection, failed_read, AppDestination::ProjectHome),
            |home| (&mut home.seats_read, &mut home.seats),
            |shell| &mut shell.project_seats_task,
            |data| async move { data.load_project_home_seats().await },
            |home, result| match result {
                Ok((snapshot, roster)) => home.apply_retried_seats(snapshot, roster),
                Err(error) => home.seats = ProjectHomeSection::Failed(error),
            },
            cx,
        );
    }

    pub(super) fn retry_project_mission_tree(
        &mut self,
        selection: ProjectSelection,
        failed_read: ProjectSelection,
        destination: AppDestination,
        cx: &mut Context<Self>,
    ) {
        self.retry_project_section(
            (selection, failed_read, destination),
            |home| (&mut home.mission_tree_read, &mut home.mission_tree),
            |shell| &mut shell.project_mission_tree_task,
            |data| async move { data.load_project_mission_tree().await },
            |home, result| home.mission_tree = result.into(),
            cx,
        );
    }

    /// Re-reads one failed Project Home section. Each section owns its task, so retrying
    /// a second section never cancels the first. A result is shown only while the user
    /// is still on `destination` in the same project; otherwise the earlier error returns.
    fn retry_project_section<
        T: 'static,
        R: 'static,
        F: Future<Output = Result<R, ProjectLoadError>> + 'static,
    >(
        &mut self,
        (selection, failed_read, destination): (ProjectSelection, ProjectSelection, AppDestination),
        section: fn(&mut ProjectHomeModel) -> (&mut ProjectSelection, &mut ProjectHomeSection<T>),
        task: fn(&mut Self) -> &mut PendingRetry,
        load: impl FnOnce(RuntimeProjectData) -> F + 'static,
        apply: fn(&mut ProjectHomeModel, Result<R, ProjectLoadError>),
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self
            .runtime_data
            .as_ref()
            .filter(|data| data.project() == selection.project())
            .cloned()
        else {
            return;
        };
        let Some(home) = self.project_home.as_mut().filter(|home| {
            self.destination == destination
                && home.selection == selection
                && matches!(
                    home.root_recovery_issue,
                    None | Some(crate::runtime_data::ProjectRecoveryIssue::ContextUnavailable)
                )
        }) else {
            return;
        };
        let (read_slot, state) = section(home);
        let ProjectHomeSection::Failed(failure) = state else {
            return;
        };
        if *read_slot != failed_read {
            return;
        }
        let failure = failure.clone();
        let read = ProjectSelection::new(selection.project(), CommandId::new());
        *read_slot = read;
        *state = ProjectHomeSection::Loading;
        drop(task(self).take());
        let pending = cx.spawn(async move |this, cx| {
            let result = load(data).await;
            this.update(cx, |shell, cx| {
                if task(shell)
                    .as_ref()
                    .is_none_or(|(current, _)| *current != read)
                {
                    return;
                }
                drop(task(shell).take());
                let on_destination = shell.destination == destination;
                let Some(home) = shell.project_home.as_mut() else {
                    return;
                };
                if home.selection != selection {
                    return;
                }
                let (current, state) = section(home);
                if *current != read || !matches!(state, ProjectHomeSection::Loading) {
                    return;
                }
                if on_destination {
                    apply(home, result);
                } else {
                    *section(home).1 = ProjectHomeSection::Failed(failure);
                }
                shell.sync_project_home_rows(cx);
                cx.notify();
            })
            .ok();
        });
        *task(self) = Some((read, pending));
        cx.notify();
    }

    /// Shows `results` on Project Home; Follow up on one of them opens its seat.
    pub(super) fn set_completed_results(
        &mut self,
        results: gpui::Entity<super::completed_results::CompletedResults>,
        cx: &mut Context<Self>,
    ) {
        let window = self.window_handle;
        self.completed_results_subscription = Some(cx.subscribe(
            &results,
            move |_, _, event: &super::completed_results::FollowUpResult, cx| {
                let shell = cx.entity();
                let seat = event.seat;
                let follow_up = event.follow_up.clone();
                // Opening a seat needs the window, which a plain subscription does not lend. The
                // window may have closed by then.
                cx.defer(move |cx| {
                    window
                        .update(cx, |_, window, cx| {
                            shell.update(cx, |shell, cx| {
                                shell.follow_up_result(seat, follow_up, window, cx);
                            });
                        })
                        .ok();
                });
            },
        ));
        self.completed_results = Some(results);
    }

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
            home.root_recovery_checking = previous.root_recovery_checking;
            home.root_recovery_result = previous.root_recovery_result;
        }
        if let Some(previous) = self.completed_results.take() {
            let window = self.window_handle;
            let key = ("completed-results-load", previous.entity_id());
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        use crate::toast_stack::ToastWindowExt as _;
                        window.remove_toast1::<super::completed_results::CompletedResults>(key, cx);
                    })
                    .ok();
            });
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
        let results = cx.new(|cx| {
            super::completed_results::CompletedResults::new(
                data.clone(),
                selection,
                self.window_handle,
                cx,
            )
        });
        if let Some(scope) = scope {
            results.update(cx, |results, cx| results.set_scope(scope, cx));
        }
        self.set_completed_results(results, cx);
        self.project_home = Some(home);
        self.sync_project_home_rows(cx);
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
                    #[cfg(feature = "offscreen-capture")]
                    let outcome = crate::offscreen_capture::CaptureScenario::project_home_outcome(
                        outcome, cx,
                    );
                    if let Some(results) = &shell.completed_results {
                        results.update(cx, |results, cx| {
                            results.apply_initial(&outcome.completed_work, cx);
                        });
                    }
                    if let Some(model) = shell.project_home.as_mut()
                        && model.apply_sections(outcome)
                    {
                        shell.sync_project_home_rows(cx);
                        shell.reconcile_project_lead_failure();
                        let selected_seat = shell
                            .selected_index
                            .and_then(|index| shell.snapshot.seats.get(index))
                            .map(|seat| seat.seat);
                        let roster = seat_snapshot.map_or_else(
                            || SeatRoster::load_error(project_name.clone()),
                            |snapshot| SeatRoster::from_runtime(project_name.clone(), snapshot),
                        );
                        shell.set_roster(roster, cx);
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
            } else if had_command {
                self.lead_read_failure = None;
                self.retain_pending_palette_draft(cx);
                self.show_palette_draft_notice(window, cx);
            } else {
                Self::show_seat_notice("Couldn’t load project lead.", window, cx);
            }
        } else {
            self.open_lead_chat(window, cx);
        }
    }

    pub(super) fn reconcile_project_lead_failure(&mut self) {
        let Some(failure) = self.lead_read_failure.take() else {
            return;
        };
        drop(self.lead_read_retry_task.take());
        if self.project_home.as_ref().is_some_and(|home| {
            home.selection == failure.selection
                && matches!(
                    home.lead_designation,
                    crate::project_home::ProjectHomeSection::Failed(_)
                )
        }) && self.runtime_data.as_ref().is_some_and(|data| {
            data.project() == failure.selection.project()
                && data.host_data().same_host(&failure.host)
        }) {
            self.lead_read_failure = Some(Rc::new(LeadReadFailure {
                selection: failure.selection,
                host: failure.host.clone(),
            }));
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
            drop(shell.update_in(cx, |shell, _, cx| {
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

    pub(super) fn sync_mission_usage_toast(&self, cx: &mut Context<Self>) {
        let window = self.window_handle;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |shell, cx| shell.show_mission_usage_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_mission_usage_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("mission-usage", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let (Some(scope), Some(failure), Some(home)) = (
            self.destination.scope(),
            self.mission_usage_failure.clone(),
            self.project_home.as_ref(),
        ) else {
            return;
        };
        if scope.slice().is_some()
            || home.project != scope.project()
            || home.mission_usage_mission != scope.mission()
            || !matches!(
                home.mission_usage,
                crate::project_home::ProjectHomeSection::Failed(_)
            )
        {
            return;
        }
        let selection = home.selection;
        let weak = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load mission usage.")
                .action(move |_, _| {
                    let weak = weak.clone();
                    let failure = failure.clone();
                    crate::components::toast_retry("mission-usage-retry").on_click(
                        move |_, _, cx| {
                            weak.update(cx, |shell, cx| {
                                if shell.destination.scope() == Some(scope)
                                    && shell
                                        .mission_usage_failure
                                        .as_ref()
                                        .is_some_and(|current| Rc::ptr_eq(current, &failure))
                                    && shell.project_home.as_ref().is_some_and(|home| {
                                        home.selection == selection
                                            && home.mission_usage_mission == scope.mission()
                                            && matches!(
                                                home.mission_usage,
                                                crate::project_home::ProjectHomeSection::Failed(_)
                                            )
                                    })
                                {
                                    shell.refresh_selected_mission_usage(cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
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
        self.mission_usage_failure = None;
        self.sync_mission_usage_toast(cx);
        self.mission_usage_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_mission_usage(mission).await;
            let failed = result.is_err();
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
                if applied {
                    shell.mission_usage_failure = failed.then(|| Rc::new(()));
                    shell.sync_mission_usage_toast(cx);
                    cx.notify();
                }
                if shell.mission_usage_refresh.finish() {
                    shell.refresh_selected_mission_usage(cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn apply_project_event_seat_snapshot(
        &mut self,
        snapshot: &hull_core::SeatViewSnapshot,
        cx: &mut Context<Self>,
    ) {
        let previously_selected = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.seat);
        let project_name = self
            .runtime_data
            .as_ref()
            .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned());
        self.set_roster(SeatRoster::from_runtime(project_name, snapshot.clone()), cx);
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

    /// Ends every Terminal of an archived or deleted project, including one on screen.
    pub(super) fn end_project_terminals(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        for view in [self.seat_view.clone(), self.outgoing_seat_view.clone()]
            .into_iter()
            .flatten()
        {
            if view.read(cx).target().project == Some(project) {
                view.update(cx, |view, cx| view.end_terminal(cx));
            }
        }
        self.seat_terminals
            .retain(|target, _| target.project != Some(project));
    }

    /// Applies a loaded roster. A deleted seat's Terminal has nobody left to show it, so its
    /// session ends, on screen or not.
    pub(super) fn set_roster(&mut self, roster: SeatRoster, cx: &mut Context<Self>) {
        let project = self.runtime_data.as_ref().map(RuntimeProjectData::project);
        if let Some(project) = project
            && roster.availability == crate::view_model::RosterAvailability::Available
        {
            let deleted = |target: &SeatViewTarget| {
                target.project == Some(project)
                    && !roster.seats.iter().any(|seat| seat.seat == target.seat)
            };
            for view in [self.seat_view.clone(), self.outgoing_seat_view.clone()]
                .into_iter()
                .flatten()
            {
                if deleted(&view.read(cx).target()) {
                    view.update(cx, |view, cx| view.end_terminal(cx));
                }
            }
            self.seat_terminals.retain(|target, _| !deleted(target));
        }
        self.snapshot = roster;
    }
}

#[cfg(test)]
pub(super) mod tests;
