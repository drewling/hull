use super::*;
use gpui::SystemNotification;
use hull_core::{DomainEvent, EventCursor, RunState};

struct ProjectEventProjection<'a> {
    project: ProjectId,
    generation: u64,
    snapshot: &'a hull_core::SeatViewSnapshot,
    home: &'a crate::runtime_data::ProjectHomeLoadOutcome,
    page: &'a hull_runtime::EventPage,
}

#[derive(Default)]
pub(super) struct ProjectEventProgress {
    acknowledged_cursor: Option<EventCursor>,
    applied_cursor: Option<EventCursor>,
}

enum DecisionNotificationEffect {
    Show(SystemNotification),
    Dismiss(String),
}

fn decision_notification_effect(
    event: &hull_core::DomainEvent,
) -> Option<DecisionNotificationEffect> {
    use hull_core::{Actor, DecisionHopState, DecisionState, DomainEvent};

    let (snapshot, can_notify) = match event {
        DomainEvent::DecisionCreated { snapshot }
        | DomainEvent::DecisionRouteAdvanced { snapshot, .. } => (snapshot, true),
        DomainEvent::DecisionAnswered { snapshot, .. } => (snapshot.as_ref(), false),
        DomainEvent::DecisionCancelled { snapshot, .. } => (snapshot, false),
        _ => return None,
    };
    let tag = format!(
        "hull-decision-{}-{}",
        snapshot.request.scope.project(),
        snapshot.request.id
    );
    let waiting_for_user = can_notify
        && snapshot.request.state == DecisionState::Open
        && snapshot
            .request
            .current_hop
            .and_then(|hop| usize::try_from(hop).ok())
            .and_then(|hop| snapshot.request.route.get(hop))
            .is_some_and(|hop| hop.holder == Actor::User && hop.state == DecisionHopState::Current);

    if waiting_for_user {
        Some(DecisionNotificationEffect::Show(SystemNotification {
            tag: tag.into(),
            title: "Hull needs your input".into(),
            body: "A decision is waiting for your answer. Open Hull to review it.".into(),
            actions: Vec::new(),
        }))
    } else {
        Some(DecisionNotificationEffect::Dismiss(tag))
    }
}

/// Reads the project and decision back out of a tag made by `decision_notification_effect`.
pub(super) fn parse_decision_notification_tag(
    tag: &str,
) -> Option<(hull_core::ProjectId, hull_core::DecisionId)> {
    let ids = tag.strip_prefix("hull-decision-")?;
    // A UUID is 36 characters: `<project>-<decision>`.
    let (project, decision) = ids.split_at_checked(36)?;
    let decision = decision.strip_prefix('-')?;
    Some((
        hull_core::ProjectId::from_uuid(project.parse().ok()?),
        hull_core::DecisionId::from_uuid(decision.parse().ok()?),
    ))
}

impl ProjectEventProgress {
    pub(super) fn seed(&mut self, cursor: EventCursor) {
        self.acknowledged_cursor = Some(cursor);
        if self.applied_cursor.is_none() {
            self.applied_cursor = Some(cursor);
        }
    }

    pub(super) fn applied_cursor(&self) -> Option<EventCursor> {
        self.applied_cursor
    }

    pub(super) fn resume_cursor(&self, fallback: EventCursor) -> EventCursor {
        self.acknowledged_cursor.unwrap_or(fallback)
    }

    pub(super) fn try_apply_projection(&mut self, cursor: EventCursor) -> bool {
        if !crate::project_home::projection_cursor_is_current(cursor, self.applied_cursor) {
            return false;
        }
        self.applied_cursor = Some(cursor);
        true
    }

    pub(super) fn acknowledge(&mut self, cursor: EventCursor) {
        if self
            .acknowledged_cursor
            .is_none_or(|acknowledged| cursor >= acknowledged)
        {
            self.acknowledged_cursor = Some(cursor);
        }
    }
}

fn project_event_decision_changes(
    project: ProjectId,
    events: &[hull_core::EventEnvelope],
) -> Vec<hull_core::DecisionId> {
    events
        .iter()
        .filter(|envelope| envelope.scope.project() == Some(project))
        .filter_map(|envelope| match &envelope.event {
            hull_core::DomainEvent::DecisionCreated { snapshot }
            | hull_core::DomainEvent::DecisionRouteAdvanced { snapshot, .. }
            | hull_core::DomainEvent::DecisionCancelled { snapshot, .. } => {
                Some(snapshot.request.id)
            }
            hull_core::DomainEvent::DecisionAnswered { snapshot, .. } => Some(snapshot.request.id),
            _ => None,
        })
        .collect()
}

/// Usage is written while a run is in flight, so a run changing state is when totals settle.
fn project_event_changes_mission_usage(
    project: ProjectId,
    events: &[hull_core::EventEnvelope],
) -> bool {
    events.iter().any(|envelope| {
        envelope.scope.project() == Some(project)
            && matches!(
                envelope.event,
                hull_core::DomainEvent::RunTransitioned { .. }
            )
    })
}

fn home_projection_covers_page(
    outcome: &crate::runtime_data::ProjectHomeLoadOutcome,
    project: ProjectId,
    page_cursor: EventCursor,
) -> bool {
    outcome.selection.project() == project
        && outcome.seat_view.as_ref().is_ok_and(|snapshot| {
            snapshot.project == project
                && snapshot.availability == Ok(())
                && snapshot.cursor >= page_cursor
        })
        && outcome
            .roster
            .as_ref()
            .is_ok_and(|roster| roster.project.id == project && roster.cursor >= page_cursor)
        && outcome
            .mission_tree
            .as_ref()
            .is_ok_and(|snapshot| snapshot.project == project && snapshot.cursor >= page_cursor)
        && outcome.active_work.as_ref().is_ok_and(|snapshot| {
            snapshot.project == project && snapshot.work_cursor >= page_cursor
        })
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
        drop(self.completed_work_task.take());
        self.completed_work_refresh_pending = false;
        self.project_home = Some(home);
        self.refresh_selected_mission_usage(cx);
        let project_name = data.project_name().to_owned();
        let event_generation = self.project_event_generation;
        let window_handle = self.window_handle;
        self.project_home_task = Some(cx.spawn(async move |this, cx| {
            if ensure_project_context && data.ensure_project_context().await.is_err() {
                tracing::warn!("Could not open project context before loading its home");
            }
            let outcome = data.load_project_home(selection).await;
            #[cfg(test)]
            tests::wait_for_request(selection.project(), tests::RequestKind::Home).await;
            cx.update_window(window_handle, |_, window, app| {
                this.update(app, |shell, cx| {
                    let seat_snapshot = outcome.seat_view.as_ref().ok().cloned();
                    let snapshot_cursor = seat_snapshot
                        .as_ref()
                        .filter(|snapshot| snapshot.project == selection.project())
                        .map(|snapshot| snapshot.cursor);
                    let selection_is_current = shell.project_event_generation == event_generation
                        && shell.runtime_data.as_ref().map(RuntimeProjectData::project)
                            == Some(selection.project())
                        && shell
                            .project_home
                            .as_ref()
                            .is_some_and(|model| model.selection == selection);
                    let apply_home_projection = crate::project_home::home_seat_snapshot_is_current(
                        snapshot_cursor,
                        shell.project_event_progress.applied_cursor(),
                    );
                    let apply_completed_work = shell.completed_work_task.is_none()
                        && shell.project_home.as_ref().is_some_and(|home| {
                            matches!(home.completed_work, ProjectHomeSection::Loading)
                        });
                    if selection_is_current
                        && apply_completed_work
                        && let Some(model) = shell.project_home.as_mut()
                        && model.completed_work_offset == 0
                        && model.accepting_work.is_none()
                    {
                        model.completed_work = match &outcome.completed_work {
                            Ok(work) => ProjectHomeSection::Ready(work.clone()),
                            Err(error) => ProjectHomeSection::Failed(error.clone()),
                        };
                    }
                    if selection_is_current
                        && let Some(model) = shell.project_home.as_mut()
                        && model.apply_sections(outcome, apply_home_projection)
                    {
                        if apply_home_projection {
                            let selected_seat = shell
                                .selected_index
                                .and_then(|index| shell.snapshot.seats.get(index))
                                .map(|seat| seat.seat);
                            shell.snapshot = if let Some(snapshot) = seat_snapshot {
                                if let Some(cursor) = snapshot_cursor {
                                    shell.project_event_progress.try_apply_projection(cursor);
                                }
                                SeatRoster::from_runtime(project_name, snapshot)
                            } else {
                                SeatRoster::load_error(project_name)
                            };
                            shell.selected_index = selected_seat.and_then(|id| {
                                shell.snapshot.seats.iter().position(|seat| seat.seat == id)
                            });
                            shell.rail_index = shell
                                .selected_index
                                .unwrap_or(0)
                                .min(shell.snapshot.seats.len().saturating_sub(1));
                        }
                        #[cfg(feature = "offscreen-capture")]
                        crate::offscreen_capture::CaptureScenario::initialize_project_home(
                            shell.project_home.as_mut(),
                            cx,
                        );
                        drop(shell.project_home_task.take());
                        cx.notify();
                    }
                    if let (Some(cursor), Some(data)) =
                        (snapshot_cursor, shell.runtime_data.clone())
                        && data.project() == selection.project()
                        && shell.project_event_generation == event_generation
                        && shell.project_event_task.is_none()
                    {
                        let cursor = shell.project_event_progress.resume_cursor(cursor);
                        shell.start_project_event_consumer(data, cursor, event_generation, cx);
                    }
                    shell.sync_seat_view(window, cx);
                    if shell.pending_lead_chat == Some((selection.project(), shell.destination)) {
                        shell.pending_lead_chat = None;
                        if shell
                            .runtime_data
                            .as_ref()
                            .is_none_or(|data| data.project() != selection.project())
                        {
                            return;
                        }
                        if shell.project_home.as_ref().is_some_and(|home| {
                            matches!(
                                home.lead_designation,
                                crate::project_home::ProjectHomeSection::Loading
                            )
                        }) {
                            shell.pending_lead_command = None;
                            shell.show_lead_notice(
                                "The project lead could not be loaded. Try again.",
                                cx,
                            );
                        } else {
                            shell.open_lead_chat(window, cx);
                        }
                    }
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    fn start_project_event_consumer(
        &mut self,
        data: RuntimeProjectData,
        cursor: EventCursor,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let project = data.project();
        let window_handle = self.window_handle;
        self.project_event_progress.seed(cursor);
        self.project_event_task = Some(cx.spawn(async move |this, cx| {
            let mut cursor = cursor;
            'consumer: loop {
                let Ok(subscription) = data.subscribe_project_events(cursor) else {
                    if data.wait_for_project_event_retry().await.is_err() {
                        break 'consumer;
                    }
                    continue 'consumer;
                };
                let Ok((mut subscription, page)) = data.next_project_event_page(subscription).await
                else {
                    if data.wait_for_project_event_retry().await.is_err() {
                        break 'consumer;
                    }
                    continue 'consumer;
                };
                if !valid_project_event_page(&page, project, subscription.cursor()) {
                    break 'consumer;
                }

                let home_outcome = loop {
                    let selection = ProjectSelection::new(project, CommandId::new());
                    let outcome = data.load_project_home(selection).await;
                    if home_projection_covers_page(&outcome, project, page.next_cursor) {
                        break outcome;
                    }
                    if data.wait_for_project_event_retry().await.is_err() {
                        break 'consumer;
                    }
                };
                let Ok(snapshot) = &home_outcome.seat_view else {
                    break 'consumer;
                };
                let projection = ProjectEventProjection {
                    project,
                    generation,
                    snapshot,
                    home: &home_outcome,
                    page: &page,
                };
                #[cfg(test)]
                data.wait_event_projection_barrier_for_test().await;
                let applied = cx.update_window(window_handle, |_, window, app| {
                    this.update(app, |shell, cx| {
                        shell.apply_project_event_snapshot(&projection, window, cx)
                    })
                });
                #[cfg(test)]
                data.report_event_apply_for_test(matches!(applied, Ok(Ok(true))));
                if !matches!(applied, Ok(Ok(true))) {
                    break 'consumer;
                }
                if !subscription.acknowledge(page.next_cursor) {
                    break 'consumer;
                }
                cursor = page.next_cursor;
                let cursor_saved = this.update(cx, |shell, shell_cx| {
                    if shell.project_event_generation != generation
                        || shell
                            .runtime_data
                            .as_ref()
                            .is_none_or(|data| data.project() != project)
                    {
                        return false;
                    }
                    shell.project_event_progress.acknowledge(cursor);
                    shell.refresh_mission_usage_after_ack(project, &page.events, shell_cx);
                    true
                });
                if !matches!(cursor_saved, Ok(true)) {
                    break 'consumer;
                }
            }
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                if shell.project_event_generation == generation {
                    shell.project_event_task = None;
                    cx.notify();
                }
            })
            .ok();
        }));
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
        let generation = model.begin_mission_usage_load(mission);
        let destination_generation = self.destination_generation;
        self.mission_usage_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_mission_usage(mission).await;
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                let is_current = shell.destination_generation == destination_generation
                    && shell.destination.scope().is_some_and(|current| {
                        current.project() == project
                            && current.mission() == Some(mission)
                            && current.slice().is_none()
                    });
                let applied = is_current
                    && shell.project_home.as_mut().is_some_and(|model| {
                        model.apply_mission_usage(&selection, mission, generation, result)
                    });
                drop(shell.mission_usage_task.take());
                let refresh_again = shell.mission_usage_refresh.finish();
                if refresh_again {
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

    fn refresh_mission_usage_after_ack(
        &mut self,
        project: ProjectId,
        events: &[hull_core::EventEnvelope],
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.destination.scope() else {
            return;
        };
        if scope.project() != project || scope.slice().is_some() {
            return;
        }
        if scope.mission().is_some() && project_event_changes_mission_usage(project, events) {
            self.refresh_selected_mission_usage(cx);
        }
    }

    fn refresh_inbox_for_project_events(
        &mut self,
        project: ProjectId,
        events: &[hull_core::EventEnvelope],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed_decisions = project_event_decision_changes(project, events);
        if !changed_decisions.is_empty() {
            self.refresh_inbox_count(cx);
            if let Some(view) = &self.seat_view {
                view.update(cx, |view, cx| {
                    view.refresh_questions(&changed_decisions, cx)
                });
            }
            if let Some(inbox) = &self.inbox {
                inbox.update(cx, |inbox, cx| {
                    inbox.refresh_external(&changed_decisions, window, cx);
                });
            }
        }
    }

    fn apply_project_event_snapshot(
        &mut self,
        projection: &ProjectEventProjection<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ProjectEventProjection {
            project,
            generation,
            snapshot,
            home: _,
            page,
        } = projection;
        let current_project = self.runtime_data.as_ref().map(RuntimeProjectData::project);
        if current_project != Some(*project)
            || self.project_event_generation != *generation
            || snapshot.project != *project
            || snapshot.cursor < page.next_cursor
            || snapshot.seats.iter().any(|seat| seat.project != *project)
        {
            return false;
        }
        let projection_is_current = self
            .project_event_progress
            .try_apply_projection(snapshot.cursor);
        if let Some(home) = self.project_home.as_mut() {
            home.apply_event_sections(projection.home, projection_is_current);
        }
        self.refresh_completed_work(cx);
        if projection_is_current {
            self.apply_project_event_seat_snapshot(snapshot);
        }

        for envelope in &page.events {
            match decision_notification_effect(&envelope.event) {
                Some(DecisionNotificationEffect::Show(notification))
                    if window.is_window_active() =>
                {
                    cx.dismiss_system_notification(&notification.tag);
                }
                Some(DecisionNotificationEffect::Show(notification)) => {
                    cx.show_system_notification(notification);
                }
                Some(DecisionNotificationEffect::Dismiss(tag)) => {
                    cx.dismiss_system_notification(&tag);
                }
                None => {}
            }
        }

        self.refresh_inbox_for_project_events(*project, &page.events, window, cx);

        if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| {
                view.refresh_model_selection(&page.events, cx);
            });
        }
        if page.events.iter().any(|envelope| {
            matches!(
                &envelope.event,
                DomainEvent::RunTransitioned {
                    state: RunState::Completed | RunState::Cancelled | RunState::Failed,
                    ..
                }
            )
        }) && let Some(view) = &self.routines_view
        {
            view.update(cx, |view, cx| {
                view.refresh_after_run_terminal_event(*project, cx);
            });
        }
        self.apply_project_event_selected_seat(projection, *project, window, cx);
        cx.notify();
        true
    }

    fn apply_project_event_selected_seat(
        &mut self,
        projection: &ProjectEventProjection<'_>,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The run transitions and plan edits below go to the view, so it must match the selection first.
        self.sync_seat_view(window, cx);
        if let (Some(target), Some(view)) = (self.seat_view_target, &self.seat_view) {
            view.update(cx, |view, cx| {
                for envelope in &projection.page.events {
                    if envelope.scope.project() == Some(project)
                        && let hull_core::DomainEvent::RunTransitioned { run, state } =
                            &envelope.event
                    {
                        view.apply_run_transition(target, *run, *state, cx);
                    }
                }
                // The plan strip loads its own plan on target change; later edits arrive
                // in the event itself.
                let replaced = projection.page.events.iter().rev().find_map(|envelope| {
                    match &envelope.event {
                        hull_core::DomainEvent::SeatTodoPlanReplaced { plan }
                            if plan.seat == target.seat =>
                        {
                            Some(plan.clone())
                        }
                        _ => None,
                    }
                });
                if let Some(plan) = replaced {
                    view.apply_todo_plan(target, Ok(plan), window, cx);
                }
            });
        }

        // Any commit may be this seat's: a run that starts and finishes between two snapshots
        // has no current run to match, and its entries must still replace "No transcript entries".
        let selected_transcript_changed = projection.page.events.iter().any(|envelope| {
            matches!(
                &envelope.event,
                hull_core::DomainEvent::TranscriptCommitted { .. }
            )
        });
        if selected_transcript_changed
            && let (Some(target), Some(view)) = (self.seat_view_target, self.seat_view.as_ref())
            && target.project == Some(project)
        {
            view.update(cx, |view, cx| view.refresh_transcript_for(target, cx));
        }
    }

    fn apply_project_event_seat_snapshot(&mut self, snapshot: &hull_core::SeatViewSnapshot) {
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
