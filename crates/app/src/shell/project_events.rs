use super::*;
use crate::seat_view::SeatViewTarget;
use gpui::SystemNotification;
use hull_core::{EventCursor, ViewAvailability};

struct ProjectEventProjection<'a> {
    project: ProjectId,
    generation: u64,
    snapshot: &'a hull_core::SeatViewSnapshot,
    home: &'a crate::shell::runtime_data::ProjectHomeLoadOutcome,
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
    let tag = format!("hull-decision-{}", snapshot.request.id);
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

fn project_event_changes_mission_usage(
    project: ProjectId,
    mission: hull_core::MissionId,
    events: &[hull_core::EventEnvelope],
) -> bool {
    events.iter().any(|envelope| {
        let matches_mission_scope = envelope.scope.project() == Some(project)
            && envelope
                .scope
                .project_scope()
                .is_some_and(|scope| scope.mission() == Some(mission));
        match &envelope.event {
            hull_core::DomainEvent::UsageRecorded { usage, .. } => {
                usage.scope.project() == project && usage.scope.mission() == Some(mission)
            }
            hull_core::DomainEvent::AttemptTransitioned {
                state: hull_core::AttemptState::Running,
                ..
            } => matches_mission_scope,
            _ => false,
        }
    })
}

fn project_event_selection_is_current(
    current_project: Option<ProjectId>,
    current_generation: u64,
    event_project: ProjectId,
    event_generation: u64,
) -> bool {
    current_project == Some(event_project) && current_generation == event_generation
}

fn home_projection_covers_page(
    outcome: &crate::shell::runtime_data::ProjectHomeLoadOutcome,
    project: ProjectId,
    page_cursor: EventCursor,
) -> bool {
    outcome.selection.project() == project
        && outcome.seat_view.as_ref().is_ok_and(|snapshot| {
            snapshot.project == project
                && snapshot.availability == ViewAvailability::Available(())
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
        && outcome.todo_plans.is_ok()
        && outcome.recently_done.as_ref().is_ok_and(|snapshot| {
            snapshot.project == project && snapshot.work_cursor >= page_cursor
        })
        && outcome
            .needs_you
            .as_ref()
            .is_ok_and(|page| page.high_water >= page_cursor)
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
        let snoozed = self.session_snoozed_decisions.clone();
        let previous_root_recovery = self
            .project_home
            .as_ref()
            .filter(|home| home.project == selection.project())
            .map(|home| {
                (
                    home.root_recovery_issue,
                    home.root_recovery_path.clone(),
                    home.root_recovery_feedback,
                    home.legacy_rootless_fallback_path.clone(),
                )
            });
        let mut home = ProjectHomeModel::new(selection, data.project_name().to_owned());
        if let Some((issue, path, feedback, legacy_fallback_path)) = previous_root_recovery {
            home.root_recovery_issue = issue;
            home.root_recovery_path = path;
            home.root_recovery_feedback = feedback;
            home.legacy_rootless_fallback_path = legacy_fallback_path;
        }
        home.snoozed = snoozed;
        self.project_home = Some(home);
        self.refresh_selected_mission_usage(cx);
        let project_name = data.project_name().to_owned();
        let event_generation = self.project_event_generation;
        let task = cx.spawn(async move |this, cx| {
            if ensure_project_context {
                let _ = data.ensure_project_context().await;
            }
            let outcome = data.load_project_home(selection).await;
            let _ = this.update(cx, |shell, cx| {
                let seat_snapshot = outcome.seat_view.as_ref().ok().cloned();
                let snapshot_cursor = seat_snapshot
                    .as_ref()
                    .filter(|snapshot| snapshot.project == selection.project())
                    .map(|snapshot| snapshot.cursor);
                let selection_is_current = shell.project_event_generation == event_generation
                    && shell
                        .runtime_data
                        .as_ref()
                        .is_some_and(|data| data.project() == selection.project())
                    && shell
                        .project_home
                        .as_ref()
                        .is_some_and(|model| model.selection == selection);
                let apply_home_projection = crate::project_home::home_seat_snapshot_is_current(
                    snapshot_cursor,
                    shell.project_event_progress.applied_cursor(),
                );
                if selection_is_current
                    && let Some(model) = shell.project_home.as_mut()
                    && model.apply_sections(outcome, apply_home_projection)
                {
                    if apply_home_projection {
                        let selected_seat = shell
                            .selected_index
                            .and_then(|index| shell.snapshot.seats.get(index))
                            .map(|seat| seat.id.clone());
                        shell.snapshot = if let Some(snapshot) = seat_snapshot {
                            shell.runtime_seats.clone_from(&snapshot.seats);
                            if let Some(cursor) = snapshot_cursor {
                                shell.project_event_progress.try_apply_projection(cursor);
                            }
                            AppSnapshot::from_runtime(project_name, snapshot)
                        } else {
                            shell.runtime_seats.clear();
                            AppSnapshot::load_error(project_name)
                        };
                        shell.selected_index = selected_seat.and_then(|id| {
                            shell.snapshot.seats.iter().position(|seat| seat.id == id)
                        });
                        shell.rail_index = shell
                            .selected_index
                            .unwrap_or(0)
                            .min(shell.snapshot.seats.len().saturating_sub(1));
                    }
                    drop(shell.project_home_task.take());
                    cx.notify();
                }
                if let (Some(cursor), Some(data)) = (snapshot_cursor, shell.runtime_data.clone())
                    && data.project() == selection.project()
                    && shell.project_event_generation == event_generation
                    && shell.project_event_task.is_none()
                {
                    let cursor = shell.project_event_progress.resume_cursor(cursor);
                    shell.start_project_event_consumer(data, cursor, event_generation, cx);
                }
            });
        });
        self.project_home_task = Some(task);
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
            let _ = this.update(cx, |shell, cx| {
                if shell.project_event_generation == generation {
                    shell.project_event_task = None;
                    cx.notify();
                }
            });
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
            let _ = this.update(cx, |shell, cx| {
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
            });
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
        let Some(mission) = scope.mission() else {
            return;
        };
        if project_event_changes_mission_usage(project, mission, events) {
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
        if !project_event_selection_is_current(
            current_project,
            self.project_event_generation,
            *project,
            *generation,
        ) || snapshot.project != *project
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
        super::project_recently_done_detail::refresh_if_changed(self, cx);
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

        self.refresh_model_pickers(&page.events, cx);
        self.apply_project_event_selected_seat(
            projection,
            *project,
            projection_is_current,
            window,
            cx,
        );
        cx.notify();
        true
    }

    fn apply_project_event_selected_seat(
        &mut self,
        projection: &ProjectEventProjection<'_>,
        project: ProjectId,
        projection_is_current: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected_seat = self.selected_index.and_then(|index| {
            let selected_id = self.snapshot.seats.get(index)?.id.as_str();
            self.runtime_seats
                .iter()
                .find(|seat| seat.seat.to_string() == selected_id)
                .cloned()
        });
        if let (Some(data), Some(seat)) = (self.runtime_data.clone(), selected_seat) {
            let target_changed = self.seat_view_target.is_none_or(|target| {
                target.project != seat.project
                    || target.seat != seat.seat
                    || self
                        .seat_view_dto
                        .as_ref()
                        .is_none_or(|previous| previous.generation != seat.generation)
            });
            if target_changed {
                self.seat_view_epoch = self.seat_view_epoch.wrapping_add(1);
            }
            let target = SeatViewTarget {
                project: seat.project,
                seat: seat.seat,
                epoch: self.seat_view_epoch,
            };
            if let Some(view) = &self.seat_view {
                view.update(cx, |view, cx| {
                    view.set_target(data, target, seat.clone(), window, cx);
                    if projection_is_current
                        && let Some(plan) =
                            projection.home.todo_plans.as_ref().ok().and_then(|plans| {
                                plans.iter().find(|plan| plan.seat == target.seat)
                            })
                    {
                        view.apply_todo_plan(target, plan.plan.clone(), cx);
                    }
                });
            }
            self.seat_view_target = Some(target);
            self.seat_view_dto = Some(seat);
        }

        let selected_run = self.selected_index.and_then(|index| {
            let selected_id = self.snapshot.seats.get(index)?.id.as_str();
            self.runtime_seats
                .iter()
                .find(|seat| seat.seat.to_string() == selected_id)
                .and_then(|seat| match seat.current_run {
                    ViewAvailability::Available(Some(run)) => Some(run),
                    _ => None,
                })
        });
        let selected_transcript_changed = selected_run.is_some_and(|run| {
            projection.page.events.iter().any(|envelope| {
                matches!(
                    &envelope.event,
                    hull_core::DomainEvent::TranscriptCommitted { run: committed, .. }
                        if *committed == run
                )
            })
        });
        if selected_transcript_changed
            && let (Some(target), Some(view)) = (self.seat_view_target, self.seat_view.as_ref())
            && target.project == project
        {
            view.update(cx, |view, cx| view.refresh_transcript_for(target, cx));
        }
    }

    fn refresh_model_pickers(&self, events: &[hull_core::EventEnvelope], cx: &mut Context<Self>) {
        if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| {
                view.refresh_model_selection(events, cx);
            });
        }
        if let Some(composer) = &self.new_work {
            composer.update(cx, |composer, cx| {
                composer.refresh_model_selection(events, cx);
            });
        }
    }

    fn apply_project_event_seat_snapshot(&mut self, snapshot: &hull_core::SeatViewSnapshot) {
        let previously_selected = self
            .selected_index
            .and_then(|index| self.snapshot.seats.get(index))
            .map(|seat| seat.id.clone());
        let project_name = self
            .runtime_data
            .as_ref()
            .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned());
        self.runtime_seats.clone_from(&snapshot.seats);
        self.snapshot = AppSnapshot::from_runtime(project_name, snapshot.clone());
        self.selected_index = selected_seat_position(
            &self.snapshot.seats,
            &mut self.started_seat_to_select,
            previously_selected.as_deref(),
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
mod tests {
    use super::{
        DecisionNotificationEffect, ProjectEventProgress, decision_notification_effect,
        home_projection_covers_page, project_event_changes_mission_usage,
        project_event_selection_is_current,
    };
    use crate::shell::PROJECT_PAGE_SIZE;
    use crate::shell::ProjectSelection;
    use gpui::{AppContext as _, IntoElement, ParentElement, Render, Styled};
    use hull_core::{
        Actor, AggregateId, AttemptId, AttemptState, BlockedWorkContext, CommandId, DecisionId,
        DecisionOption, DecisionOptionId, DecisionOrigin, DecisionQuestionKind, DecisionRequest,
        DecisionResponseKind, DecisionRevision, DecisionRouteHop, DecisionSnapshot, DecisionState,
        DecisionUrgency, DomainEvent, EventCursor, EventEnvelope, EventId, Generation,
        JournalScope, MissionId, OwnerFence, ProjectId, RunId, Scope, SeatId, Timestamp,
    };
    use hull_runtime::{Runtime, RuntimeCommand, ShutdownMode, Store};
    use std::{
        sync::mpsc,
        time::{Duration, Instant},
    };

    struct EventConsumerHarness {
        shell: gpui::Entity<super::super::AppShell>,
    }

    impl Render for EventConsumerHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            gpui::div().size_full().child(self.shell.clone())
        }
    }

    fn open_test_project(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        root: &std::path::Path,
        name: &str,
    ) -> (ProjectId, EventCursor) {
        let project = ProjectId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateProject {
                command_id: CommandId::new(),
                project,
                name: name.to_owned(),
                root: Some(root.to_path_buf()),
            }))
            .expect("project is created in the Runtime");
        let cursor = executor
            .block_on(runtime.events_after(project, EventCursor::ZERO))
            .expect("initial journal cursor loads")
            .next_cursor;
        (project, cursor)
    }

    fn add_test_seat(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        project: ProjectId,
        name: &str,
    ) {
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: SeatId::new(),
                name: name.to_owned(),
                role: "implementer".to_owned(),
            }))
            .expect("test seat is created");
    }

    fn create_routed_decision(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        project: ProjectId,
        name: &str,
    ) -> DecisionId {
        let requester = SeatId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: requester,
                name: format!("{name} requester"),
                role: "worker".to_owned(),
            }))
            .expect("decision requester is created");

        let task = hull_core::TaskId::new();
        let obligation = hull_core::QueueItemId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateWork {
                input: hull_runtime::CreateWorkInput {
                    command_id: CommandId::new(),
                    task,
                    scope: Scope::new(project, None, None).expect("project scope is valid"),
                    title: name.to_owned(),
                    outcome: "The question is answered".to_owned(),
                    done_condition: "The selected option is recorded".to_owned(),
                    first_obligation: obligation,
                    owner: requester,
                    source_revision: None,
                },
            }))
            .expect("decision work is created");

        let now = Timestamp::now();
        let holder = "project-event-inbox-test";
        let fence = executor
            .block_on(runtime.acquire_owner(
                project,
                requester,
                holder.to_owned(),
                Timestamp::from_utc(now.as_utc() + std::time::Duration::from_secs(300)),
            ))
            .expect("requester acquires its work")
            .fence;
        let mut request = match inbox_decision_event(project).event {
            DomainEvent::DecisionCreated { snapshot } => snapshot.request,
            _ => unreachable!("decision fixture has a create event"),
        };
        request.created_at = now;
        request.origin = DecisionOrigin {
            task: Some(task),
            obligation: Some(obligation),
            requester,
            requester_generation: fence.generation,
        };
        request.route = vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: hull_core::DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: hull_core::DecisionHopState::Waiting,
            },
        ];
        request.current_hop = Some(0);
        let decision = request.id;
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateDecision(
                hull_runtime::CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(requester),
                    fence,
                    request,
                },
            )))
            .expect("decision is created in Runtime");
        executor
            .block_on(runtime.submit(RuntimeCommand::AdvanceDecisionRoute(
                hull_runtime::AdvanceDecisionRouteInput {
                    command_id: CommandId::new(),
                    decision,
                    expected_revision: DecisionRevision::FIRST,
                    actor: Actor::Seat(requester),
                    fence: Some(fence),
                    user_override_reason: None,
                },
            )))
            .expect("decision is routed to the user");
        executor
            .block_on(runtime.release_owner(project, fence, holder.to_owned()))
            .expect("requester releases its work");
        decision
    }

    fn create_inbox_count_fixture_owner(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        project: ProjectId,
    ) -> (SeatId, OwnerFence) {
        let requester = SeatId::new();
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateSeat {
                command_id: CommandId::new(),
                project,
                seat: requester,
                name: "Inbox count requester".to_owned(),
                role: "worker".to_owned(),
            }))
            .expect("inbox count requester is created");

        let now = Timestamp::now();
        let fence = executor
            .block_on(runtime.acquire_owner(
                project,
                requester,
                "project-event-inbox-count-test".to_owned(),
                Timestamp::from_utc(now.as_utc() + std::time::Duration::from_secs(300)),
            ))
            .expect("inbox count requester acquires its owner fence")
            .fence;
        (requester, fence)
    }

    fn create_inbox_count_fixture_decision(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        project: ProjectId,
        requester: SeatId,
        fence: OwnerFence,
        name: &str,
    ) {
        let mut request = match inbox_decision_event(project).event {
            DomainEvent::DecisionCreated { snapshot } => snapshot.request,
            _ => unreachable!("decision fixture has a create event"),
        };
        let now = Timestamp::now();
        request.created_at = now;
        request.question = name.to_owned();
        request.origin = DecisionOrigin {
            task: None,
            obligation: None,
            requester,
            requester_generation: fence.generation,
        };
        request.route = vec![
            DecisionRouteHop {
                holder: Actor::Seat(requester),
                entered_at: now,
                state: hull_core::DecisionHopState::Current,
            },
            DecisionRouteHop {
                holder: Actor::User,
                entered_at: now,
                state: hull_core::DecisionHopState::Waiting,
            },
        ];
        request.current_hop = Some(0);
        let decision = request.id;
        executor
            .block_on(runtime.submit(RuntimeCommand::CreateDecision(
                hull_runtime::CreateDecisionInput {
                    command_id: CommandId::new(),
                    actor: Actor::Seat(requester),
                    fence,
                    request,
                },
            )))
            .expect("inbox count fixture decision is created");
        executor
            .block_on(runtime.submit(RuntimeCommand::AdvanceDecisionRoute(
                hull_runtime::AdvanceDecisionRouteInput {
                    command_id: CommandId::new(),
                    decision,
                    expected_revision: DecisionRevision::FIRST,
                    actor: Actor::Seat(requester),
                    fence: Some(fence),
                    user_override_reason: None,
                },
            )))
            .expect("inbox count fixture decision is routed to the user");
    }

    fn seat_view(
        executor: &tokio::runtime::Runtime,
        runtime: &Runtime,
        project: ProjectId,
    ) -> hull_core::SeatViewSnapshot {
        executor
            .block_on(runtime.seat_view_snapshot(project, 100))
            .expect("project seat view loads")
    }

    fn app_seat_fingerprint(shell: &super::super::AppShell) -> Vec<(String, String)> {
        shell
            .snapshot
            .seats
            .iter()
            .map(|seat| (seat.id.clone(), seat.name.clone()))
            .collect()
    }

    fn runtime_seat_fingerprint(shell: &super::super::AppShell) -> Vec<(SeatId, String)> {
        shell
            .runtime_seats
            .iter()
            .map(|seat| (seat.seat, seat.display_name.clone()))
            .collect()
    }

    fn home_seat_fingerprint(shell: &super::super::AppShell) -> Vec<(SeatId, String)> {
        shell
            .project_home
            .as_ref()
            .and_then(|home| match &home.seats {
                crate::project_home::ProjectHomeSection::Ready(seats) => Some(seats.as_slice()),
                crate::project_home::ProjectHomeSection::Loading
                | crate::project_home::ProjectHomeSection::Failed(_) => None,
            })
            .into_iter()
            .flatten()
            .map(|seat| (seat.view.seat, seat.view.display_name.clone()))
            .collect()
    }

    fn shell_harness_view(
        window: &mut gpui::Window,
        cx: &mut gpui::Context<EventConsumerHarness>,
    ) -> EventConsumerHarness {
        EventConsumerHarness {
            shell: cx.new(|cx| {
                super::super::AppShell::new(
                    window,
                    cx,
                    crate::launch::AppLaunch {
                        data_dir: None,
                        fixture: Some(crate::fixtures::fixture_snapshot(
                            crate::fixtures::AppScreen::NoSeats,
                        )),
                        capture_decision: None,
                        capture_answered: false,
                    },
                )
            }),
        }
    }

    fn receive_with_window<T>(receiver: &mpsc::Receiver<T>, mut pump: impl FnMut()) -> T {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            pump();
            match receiver.recv_timeout(
                Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now())),
            ) {
                Ok(value) => return value,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("AppShell event consumer channel closed before reporting")
                }
            }
            assert!(
                Instant::now() < deadline,
                "AppShell event consumer did not report in time"
            );
        }
    }

    fn wait_for_inbox_decision(mut contains_decision: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if contains_decision() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "mounted Inbox did not load the decision refreshed by AppShell"
            );
        }
    }

    fn pump_runtime_window(
        executor: &tokio::runtime::Runtime,
        window: &mut gpui::VisualTestContext,
    ) {
        executor.block_on(async {
            for _ in 0..16 {
                tokio::task::yield_now().await;
            }
        });
        window.run_until_parked();
    }

    fn wait_for_inbox_count(
        executor: &tokio::runtime::Runtime,
        window: &mut gpui::VisualTestContext,
        harness: &gpui::Entity<EventConsumerHarness>,
        expected: crate::decisions::InboxCountState,
        failure: &str,
    ) {
        for _ in 0..128 {
            pump_runtime_window(executor, window);
            let count_state = window.update(|_, cx| harness.read(cx).shell.read(cx).inbox_count);
            if count_state == expected {
                return;
            }
        }
        let count_state = window.update(|_, cx| harness.read(cx).shell.read(cx).inbox_count);
        panic!("{failure}, last state after 128 executor pumps: {count_state:?}");
    }

    fn mounted_inbox_contains(
        window: &mut gpui::VisualTestContext,
        harness: &gpui::Entity<EventConsumerHarness>,
        decision: DecisionId,
    ) -> bool {
        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            let shell = shell_entity.read(cx);
            shell
                .inbox
                .as_ref()
                .is_some_and(|inbox| inbox.read(cx).contains_decision_for_test(decision))
        })
    }

    fn runtime_and_executor(root: &std::path::Path) -> (tokio::runtime::Runtime, Runtime) {
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Runtime executor starts");
        let runtime = Runtime::new(
            Store::open(root.join("hull.sqlite")).expect("test Store opens"),
            root.join("artifacts"),
            vec![],
            vec![],
        )
        .expect("Runtime starts");
        (executor, runtime)
    }

    fn runtime_data(
        runtime: Runtime,
        executor: &tokio::runtime::Runtime,
        project: ProjectId,
        name: &str,
    ) -> crate::shell::runtime_data::RuntimeProjectData {
        crate::shell::runtime_data::RuntimeProjectData::for_test(
            runtime,
            executor.handle().clone(),
            project,
            name,
        )
    }

    fn inbox_decision_event(project: ProjectId) -> EventEnvelope {
        let scope = Scope::new(project, None, None).expect("project scope is valid");
        let now = Timestamp::now();
        EventEnvelope {
            id: EventId::new(),
            cursor: EventCursor::new(1),
            schema_version: 1,
            scope: JournalScope::Project(scope),
            aggregate: AggregateId::Project(project),
            aggregate_version: 1,
            correlation: CommandId::new(),
            causation: None,
            actor: Actor::User,
            occurred_at: now,
            event: DomainEvent::DecisionCreated {
                snapshot: DecisionSnapshot {
                    request: DecisionRequest {
                        id: DecisionId::new(),
                        revision: DecisionRevision::FIRST,
                        scope,
                        created_at: now,
                        origin: DecisionOrigin {
                            task: None,
                            obligation: None,
                            requester: SeatId::new(),
                            requester_generation: Generation::FIRST,
                        },
                        route: vec![DecisionRouteHop {
                            holder: Actor::User,
                            entered_at: now,
                            state: hull_core::DecisionHopState::Current,
                        }],
                        current_hop: Some(0),
                        state: DecisionState::Open,
                        urgency: DecisionUrgency::Normal,
                        blocked: BlockedWorkContext {
                            count: 0,
                            items: Vec::new(),
                            summary: String::new(),
                        },
                        question_kind: DecisionQuestionKind::Choose,
                        question: "Choose a route".into(),
                        response_options: vec![DecisionOption {
                            id: DecisionOptionId::new(),
                            response: DecisionResponseKind::Choose,
                            label: "Continue".into(),
                            constraints: Vec::new(),
                            action: None,
                        }],
                        evidence: Vec::new(),
                        proposal: None,
                        review_links: Vec::new(),
                    },
                    blocker_pin: None,
                    source_run: None,
                    model_proposal: None,
                },
            },
        }
    }

    #[test]
    fn decision_event_resolves_only_its_project_and_decision_ids() {
        let project = ProjectId::new();
        let foreign_project = ProjectId::new();
        let event = inbox_decision_event(project);

        let expected = match &event.event {
            DomainEvent::DecisionCreated { snapshot } => snapshot.request.id,
            _ => unreachable!("fixture is a decision-created event"),
        };
        let changed = super::project_event_decision_changes(project, std::slice::from_ref(&event));
        assert_eq!(changed, vec![expected]);
        assert_eq!(
            super::project_event_decision_changes(foreign_project, &[event]),
            Vec::<DecisionId>::new()
        );
    }

    #[test]
    fn decision_notification_effect_tracks_the_current_user_route() {
        let mut event = inbox_decision_event(ProjectId::new());
        let Some(DecisionNotificationEffect::Show(notification)) =
            decision_notification_effect(&event.event)
        else {
            panic!("a current user decision should notify");
        };
        let tag = notification.tag.to_string();
        assert_eq!(notification.title.as_ref(), "Hull needs your input");
        assert_eq!(
            notification.body.as_ref(),
            "A decision is waiting for your answer. Open Hull to review it."
        );
        assert!(!notification.body.contains("Choose a route"));

        let DomainEvent::DecisionCreated { snapshot } = &mut event.event else {
            panic!("fixture is a decision-created event");
        };
        snapshot.request.route[0].holder = Actor::Seat(SeatId::new());
        assert!(matches!(
            decision_notification_effect(&event.event),
            Some(DecisionNotificationEffect::Dismiss(candidate)) if candidate == tag
        ));

        let DomainEvent::DecisionCreated { snapshot } = &event.event else {
            panic!("fixture remains a decision-created event");
        };
        event.event = DomainEvent::DecisionCancelled {
            snapshot: snapshot.clone(),
            reason: "cancelled".into(),
        };
        assert!(matches!(
            decision_notification_effect(&event.event),
            Some(DecisionNotificationEffect::Dismiss(candidate)) if candidate == tag
        ));
    }

    #[test]
    fn running_mission_attempt_invalidates_complete_usage_before_a_report_exists() {
        let project = ProjectId::new();
        let mission = MissionId::new();
        let scope = Scope::new(project, Some(mission), None).expect("mission scope is valid");
        let run = RunId::new();
        let event = EventEnvelope {
            id: EventId::new(),
            cursor: EventCursor::new(1),
            schema_version: 1,
            scope: JournalScope::Project(scope),
            aggregate: AggregateId::Run(run),
            aggregate_version: 1,
            correlation: CommandId::new(),
            causation: None,
            actor: Actor::User,
            occurred_at: Timestamp::now(),
            event: DomainEvent::AttemptTransitioned {
                run,
                attempt: AttemptId::new(),
                state: AttemptState::Running,
            },
        };

        assert!(project_event_changes_mission_usage(
            project,
            mission,
            std::slice::from_ref(&event)
        ));

        let foreign_scope = Scope::new(ProjectId::new(), Some(mission), None)
            .expect("foreign mission scope is valid");
        let mut foreign_event = event.clone();
        foreign_event.scope = JournalScope::Project(foreign_scope);
        assert!(!project_event_changes_mission_usage(
            project,
            mission,
            &[foreign_event]
        ));

        let mut completed_event = event;
        completed_event.event = DomainEvent::AttemptTransitioned {
            run,
            attempt: AttemptId::new(),
            state: AttemptState::Completed,
        };
        assert!(!project_event_changes_mission_usage(
            project,
            mission,
            &[completed_event]
        ));
    }

    #[gpui::test]
    fn app_shell_decision_event_refreshes_mounted_inbox_and_preserves_unrelated_confirmation(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let (executor, runtime) = runtime_and_executor(root.path());
        let (project, _) = open_test_project(&executor, &runtime, root.path(), "Inbox events");
        let first_decision = create_routed_decision(&executor, &runtime, project, "First question");
        let last_ack = executor
            .block_on(runtime.events_after(project, EventCursor::ZERO))
            .expect("initial Inbox event cursor loads")
            .next_cursor;
        let data = runtime_data(runtime.clone(), &executor, project, "Inbox events");
        let (applied_tx, applied_rx) = mpsc::channel();
        data.observe_event_apply_for_test(applied_tx);
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(shell_harness_view);

        window.update(|window, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.project_event_generation = 9;
                shell.destination = super::super::AppDestination::Inbox;
                shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                    ProjectSelection::new(project, CommandId::new()),
                    "Inbox events",
                ));
                shell.initialize_inbox(window, cx);
                shell.project_event_progress.seed(last_ack);
                shell.start_project_event_consumer(data.clone(), last_ack, 9, cx);
            });
        });

        wait_for_inbox_decision(|| {
            pump_runtime_window(&executor, window);
            mounted_inbox_contains(window, &harness, first_decision)
        });
        window.update(|window, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, cx| {
                let inbox = shell.inbox.as_ref().expect("Inbox is mounted");
                inbox.update(cx, |inbox, cx| {
                    assert!(inbox.prepare_confirmation_for_test(first_decision, window, cx));
                });
            });
        });

        let second_decision =
            create_routed_decision(&executor, &runtime, project, "Second question");
        let expected_cursor = executor
            .block_on(runtime.events_after(project, last_ack))
            .expect("new decision event page loads")
            .next_cursor;
        assert!(receive_with_window(&applied_rx, || pump_runtime_window(
            &executor, window
        )));
        wait_for_inbox_decision(|| {
            pump_runtime_window(&executor, window);
            mounted_inbox_contains(window, &harness, second_decision)
        });

        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            let shell = shell_entity.read(cx);
            assert_eq!(shell.project_event_generation, 9);
            assert_eq!(
                shell
                    .runtime_data
                    .as_ref()
                    .map(crate::shell::runtime_data::RuntimeProjectData::project),
                Some(project)
            );
            assert_eq!(
                shell
                    .project_event_progress
                    .resume_cursor(EventCursor::ZERO),
                expected_cursor
            );
            let inbox = shell
                .inbox
                .as_ref()
                .expect("Inbox remains mounted")
                .read(cx);
            assert!(inbox.contains_decision_for_test(first_decision));
            assert!(inbox.contains_decision_for_test(second_decision));
            assert_eq!(inbox.confirmation_decision_for_test(), Some(first_decision));
        });
        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, _| shell.reset_project_event_consumer());
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after Inbox event refresh");
    }

    #[gpui::test]
    fn global_inbox_count_refreshes_full_membership_on_startup_and_navigation(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Runtime executor starts");
        let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
        for index in 0..PROJECT_PAGE_SIZE {
            store
                .create_project(
                    CommandId::new(),
                    ProjectId::new(),
                    &format!("Filler {index:03}"),
                )
                .expect("filler project is persisted");
        }
        let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![])
            .expect("Runtime starts");
        let (project, _) = open_test_project(&executor, &runtime, root.path(), "Global Inbox");
        let (requester, fence) = create_inbox_count_fixture_owner(&executor, &runtime, project);
        create_inbox_count_fixture_decision(
            &executor,
            &runtime,
            project,
            requester,
            fence,
            "First question",
        );
        let data = runtime_data(runtime.clone(), &executor, project, "Global Inbox");
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(shell_harness_view);

        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.destination = super::super::AppDestination::ProjectHome;
                shell.request_project_list(cx);
            });
        });

        wait_for_inbox_count(
            &executor,
            window,
            &harness,
            crate::decisions::InboxCountState::Ready(1),
            "initial full-membership count did not load",
        );

        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            let shell = shell_entity.read(cx);
            assert!(shell.destination == super::super::AppDestination::ProjectHome);
            assert!(shell.project_list_next_offset.is_some());
            assert!(
                shell.inbox.is_none(),
                "startup must not initialize the Inbox view"
            );
            assert!(!shell.project_items.iter().any(|item| item.id == project));
        });

        for index in 1..105 {
            create_inbox_count_fixture_decision(
                &executor,
                &runtime,
                project,
                requester,
                fence,
                &format!("Question {index}"),
            );
        }

        wait_for_inbox_count(
            &executor,
            window,
            &harness,
            crate::decisions::InboxCountState::Ready(105),
            "event refresh did not load all projects",
        );

        window.update(|window, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, cx| shell.enter_inbox(window, cx));
        });
        assert_eq!(
            window.update(|_, cx| harness.read(cx).shell.read(cx).inbox_count),
            crate::decisions::InboxCountState::Loading,
            "re-entering Inbox starts a fresh full-membership count"
        );
        wait_for_inbox_count(
            &executor,
            window,
            &harness,
            crate::decisions::InboxCountState::Ready(105),
            "navigation refresh did not restore the full count",
        );

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert!(shell.destination == super::super::AppDestination::Inbox);
            assert!(!shell.project_items.iter().any(|item| item.id == project));
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after global Inbox refresh");
    }

    #[gpui::test]
    fn snoozing_and_undo_update_project_home_session_rollup(test_cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().expect("test data directory");
        let (executor, runtime) = runtime_and_executor(root.path());
        let (project, _) = open_test_project(&executor, &runtime, root.path(), "Snooze rollup");
        let decision = create_routed_decision(&executor, &runtime, project, "Question");
        let data = runtime_data(runtime.clone(), &executor, project, "Snooze rollup");
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(shell_harness_view);

        window.update(|window, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            shell_entity.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                    ProjectSelection::new(project, CommandId::new()),
                    "Snooze rollup",
                ));
                shell.enter_inbox(window, cx);
            });
        });

        let deadline = Instant::now() + Duration::from_secs(30);
        while !mounted_inbox_contains(window, &harness, decision) {
            pump_runtime_window(&executor, window);
            assert!(
                Instant::now() < deadline,
                "mounted Inbox did not load the decision used for snooze Undo"
            );
        }

        window.update(|_, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            let inbox = shell_entity
                .read(cx)
                .inbox
                .clone()
                .expect("entering Inbox mounts its view");
            inbox.update(cx, |inbox, cx| inbox.snooze_from_project_home(decision, cx));
        });

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert!(shell.session_snoozed_decisions.contains(&decision));
            assert!(
                shell
                    .project_home
                    .as_ref()
                    .is_some_and(|home| home.snoozed.contains(&decision))
            );
        });

        window.update(|window, cx| {
            let shell_entity = harness.read(cx).shell.clone();
            let inbox = shell_entity
                .read(cx)
                .inbox
                .clone()
                .expect("Inbox remains mounted");
            inbox.update(cx, |inbox, cx| inbox.undo_snooze(decision, window, cx));
        });
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.read(cx);
            assert!(!shell.session_snoozed_decisions.contains(&decision));
            assert!(
                shell
                    .project_home
                    .as_ref()
                    .is_some_and(|home| !home.snoozed.contains(&decision))
            );
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after snooze rollup check");
    }

    #[test]
    fn reconnect_uses_last_ack_while_applied_projection_can_be_ahead() {
        let acknowledged = EventCursor::new(10);
        let page = EventCursor::new(11);
        let projection = EventCursor::new(12);
        let mut progress = ProjectEventProgress::default();
        progress.seed(acknowledged);

        assert!(progress.try_apply_projection(projection));
        assert_eq!(progress.applied_cursor(), Some(projection));
        assert_eq!(progress.resume_cursor(EventCursor::ZERO), acknowledged);

        progress.acknowledge(page);
        assert_eq!(progress.resume_cursor(EventCursor::ZERO), page);
        assert_eq!(progress.applied_cursor(), Some(projection));
    }

    #[test]
    fn stale_event_projection_is_skipped_without_blocking_page_ack() {
        let acknowledged = EventCursor::new(10);
        let page = EventCursor::new(11);
        let newer_projection = EventCursor::new(12);
        let mut progress = ProjectEventProgress::default();
        progress.seed(acknowledged);
        assert!(progress.try_apply_projection(newer_projection));

        assert!(!progress.try_apply_projection(page));
        progress.acknowledge(page);
        assert_eq!(progress.applied_cursor(), Some(newer_projection));
        assert_eq!(progress.resume_cursor(EventCursor::ZERO), page);
    }

    #[test]
    fn stale_project_home_projection_does_not_cover_a_newer_event_page() {
        let root = tempfile::tempdir().expect("test data directory");
        let (executor, runtime) = runtime_and_executor(root.path());
        let (project, _) = open_test_project(&executor, &runtime, root.path(), "Mission cursor");
        let data = runtime_data(runtime.clone(), &executor, project, "Mission cursor");
        let stale_mission_tree = executor
            .block_on(runtime.project_mission_snapshot(project))
            .expect("initial mission tree loads");

        executor
            .block_on(runtime.submit(RuntimeCommand::CreateMission {
                input: hull_runtime::CreateMissionInput {
                    command_id: CommandId::new(),
                    project,
                    mission: MissionId::new(),
                    name: "Committed after the tree read".into(),
                    goal: None,
                    done_condition: None,
                },
            }))
            .expect("mission event is committed");
        let page_cursor = executor
            .block_on(runtime.events_after(project, EventCursor::ZERO))
            .expect("durable event page loads")
            .next_cursor;
        let selection = ProjectSelection::new(project, CommandId::new());
        let mut outcome = executor.block_on(data.load_project_home(selection));
        assert!(home_projection_covers_page(&outcome, project, page_cursor));

        outcome.mission_tree = Ok(stale_mission_tree);
        assert!(!home_projection_covers_page(&outcome, project, page_cursor));

        outcome = executor.block_on(data.load_project_home(selection));
        outcome
            .active_work
            .as_mut()
            .expect("active-work projection loads")
            .work_cursor = EventCursor::ZERO;
        assert!(!home_projection_covers_page(&outcome, project, page_cursor));

        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after the projection test");
    }

    #[test]
    fn project_event_completion_from_old_selection_is_rejected() {
        let old_project = hull_core::ProjectId::new();
        let selected_project = hull_core::ProjectId::new();
        assert!(!project_event_selection_is_current(
            Some(selected_project),
            8,
            old_project,
            7,
        ));
        assert!(!project_event_selection_is_current(
            Some(selected_project),
            8,
            selected_project,
            7,
        ));
        assert!(project_event_selection_is_current(
            Some(selected_project),
            8,
            selected_project,
            8,
        ));
    }

    #[gpui::test]
    fn app_shell_consumer_retries_page_read_from_last_ack_cursor(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let (executor, runtime) = runtime_and_executor(root.path());
        let (project, last_ack) = open_test_project(&executor, &runtime, root.path(), "Replay");
        let data = runtime_data(runtime.clone(), &executor, project, "Replay");
        let (subscribed_tx, subscribed_rx) = mpsc::channel();
        let (applied_tx, applied_rx) = mpsc::channel();
        data.observe_event_subscriptions_for_test(subscribed_tx);
        data.observe_event_apply_for_test(applied_tx);
        data.fail_next_event_page_for_test();
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(shell_harness_view);

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.runtime_data = Some(data.clone());
                shell.project_home = Some(crate::project_home::ProjectHomeModel::new(
                    ProjectSelection::new(project, CommandId::new()),
                    "Replay",
                ));
                shell.project_event_progress.seed(last_ack);
                shell.start_project_event_consumer(data.clone(), last_ack, 0, cx);
            });
        });
        assert_eq!(
            receive_with_window(&subscribed_rx, || {
                executor.block_on(tokio::task::yield_now());
                window.run_until_parked();
            }),
            last_ack
        );
        assert_eq!(
            receive_with_window(&subscribed_rx, || {
                executor.block_on(tokio::task::yield_now());
                window.run_until_parked();
            }),
            last_ack,
            "page-read failure retries from the last acknowledged cursor"
        );
        executor
            .block_on(runtime.submit(RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project,
                name: "Changed after consumer start".into(),
            }))
            .expect("project event is committed");
        let expected_page_cursor = executor
            .block_on(runtime.events_after(project, last_ack))
            .expect("changed journal page loads")
            .next_cursor;

        assert!(receive_with_window(&applied_rx, || {
            executor.block_on(tokio::task::yield_now());
            window.run_until_parked();
        }));
        assert_eq!(
            receive_with_window(&subscribed_rx, || {
                executor.block_on(tokio::task::yield_now());
                window.run_until_parked();
            }),
            expected_page_cursor
        );
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, _| {
                assert_eq!(
                    shell
                        .project_event_progress
                        .resume_cursor(EventCursor::ZERO),
                    expected_page_cursor
                );
                assert_eq!(
                    shell.project_event_progress.applied_cursor(),
                    Some(expected_page_cursor)
                );
                assert_eq!(
                    shell
                        .project_home
                        .as_ref()
                        .map(crate::project_home::ProjectHomeModel::project_name),
                    Some("Changed after consumer start")
                );
                shell.reset_project_event_consumer();
            });
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after consumer cancellation");
    }

    #[gpui::test]
    #[allow(clippy::too_many_lines)] // Keeps the valid-before-switch and rejected-after-switch race in one scenario.
    fn app_shell_consumer_rejects_held_old_selection_completion_without_ack(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("test data directory");
        let (executor, runtime) = runtime_and_executor(root.path());
        let (old_project, _) = open_test_project(&executor, &runtime, root.path(), "Old project");
        add_test_seat(&executor, &runtime, old_project, "Old seat");
        let old_cursor = executor
            .block_on(runtime.events_after(old_project, EventCursor::ZERO))
            .expect("old project cursor loads")
            .next_cursor;
        let (new_project, _) = open_test_project(&executor, &runtime, root.path(), "New project");
        add_test_seat(&executor, &runtime, new_project, "New seat");
        let new_cursor = executor
            .block_on(runtime.events_after(new_project, EventCursor::ZERO))
            .expect("new project cursor loads")
            .next_cursor;
        let old_data = runtime_data(runtime.clone(), &executor, old_project, "Old project");
        let new_data = runtime_data(runtime.clone(), &executor, new_project, "New project");
        let (applied_tx, applied_rx) = mpsc::channel();
        let (subscribed_tx, subscribed_rx) = mpsc::channel();
        old_data.observe_event_apply_for_test(applied_tx);
        old_data.observe_event_subscriptions_for_test(subscribed_tx);
        let old_snapshot = seat_view(&executor, &runtime, old_project);
        let new_snapshot = seat_view(&executor, &runtime, new_project);
        test_cx.update(gpui_kit::init);
        let (harness, window) = test_cx.add_window_view(shell_harness_view);

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, cx| {
                shell.runtime_data = Some(old_data.clone());
                shell.project_event_generation = 4;
                shell.snapshot = crate::fixtures::AppSnapshot::from_runtime(
                    "Old project".to_owned(),
                    old_snapshot.clone(),
                );
                shell.runtime_seats.clone_from(&old_snapshot.seats);
                let mut home = crate::project_home::ProjectHomeModel::new(
                    crate::shell::runtime_data::ProjectSelection::new(
                        old_project,
                        CommandId::new(),
                    ),
                    "Old project",
                );
                home.apply_seat_snapshot(&old_snapshot);
                shell.project_home = Some(home);
                shell.project_event_progress.seed(old_cursor);
                shell.start_project_event_consumer(old_data.clone(), old_cursor, 4, cx);
            });
        });
        assert_eq!(
            receive_with_window(&subscribed_rx, || {
                executor.block_on(tokio::task::yield_now());
                window.run_until_parked();
            }),
            old_cursor
        );
        executor
            .block_on(runtime.submit(RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project: old_project,
                name: "Old project initial event".into(),
            }))
            .expect("initial old project event is committed");
        let first_event_cursor = executor
            .block_on(runtime.events_after(old_project, old_cursor))
            .expect("initial old project page loads")
            .next_cursor;
        assert!(receive_with_window(&applied_rx, || {
            executor.block_on(tokio::task::yield_now());
            window.run_until_parked();
        }));
        assert_eq!(
            receive_with_window(&subscribed_rx, || {
                executor.block_on(tokio::task::yield_now());
                window.run_until_parked();
            }),
            first_event_cursor
        );
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, _| {
                assert_eq!(shell.project_event_generation, 4);
                assert_eq!(
                    shell
                        .runtime_data
                        .as_ref()
                        .map(crate::shell::runtime_data::RuntimeProjectData::project),
                    Some(old_project)
                );
                assert_eq!(shell.snapshot.project_name.as_deref(), Some("Old project"));
                assert_eq!(
                    app_seat_fingerprint(shell),
                    vec![(
                        old_snapshot.seats[0].seat.to_string(),
                        "Old seat".to_owned(),
                    )]
                );
                assert_eq!(
                    runtime_seat_fingerprint(shell),
                    vec![(old_snapshot.seats[0].seat, "Old seat".to_owned(),)]
                );
            });
        });

        let (projection_started, projection_started_rx) = mpsc::channel();
        let projection_release = std::sync::Arc::new(tokio::sync::Notify::new());
        old_data.hold_event_projection_for_test(projection_started, projection_release.clone());
        executor
            .block_on(runtime.submit(RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project: old_project,
                name: "Old project pending event".into(),
            }))
            .expect("old project event is committed");
        let expected_old_cursor = executor
            .block_on(runtime.events_after(old_project, old_cursor))
            .expect("old project event page loads")
            .next_cursor;
        receive_with_window(&projection_started_rx, || {
            executor.block_on(tokio::task::yield_now());
            window.run_until_parked();
        });

        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, _| {
                shell.runtime_data = Some(new_data);
                shell.project_event_generation = 5;
                shell.snapshot = crate::fixtures::AppSnapshot::from_runtime(
                    "New project".to_owned(),
                    new_snapshot.clone(),
                );
                shell.runtime_seats.clone_from(&new_snapshot.seats);
                let mut home = crate::project_home::ProjectHomeModel::new(
                    crate::shell::runtime_data::ProjectSelection::new(
                        new_project,
                        CommandId::new(),
                    ),
                    "New project",
                );
                home.apply_seat_snapshot(&new_snapshot);
                shell.project_home = Some(home);
                shell.project_event_progress = ProjectEventProgress::default();
                shell.project_event_progress.seed(new_cursor);
            });
        });
        let (expected_app_seats, expected_runtime_seats, expected_home_seats) =
            window.update(|_, cx| {
                let shell_entity = harness.read(cx).shell.clone();
                let shell = shell_entity.read(cx);
                (
                    app_seat_fingerprint(shell),
                    runtime_seat_fingerprint(shell),
                    home_seat_fingerprint(shell),
                )
            });
        assert_eq!(expected_app_seats.len(), 1);
        assert_eq!(expected_runtime_seats.len(), 1);
        assert_eq!(expected_home_seats.len(), 1);
        assert_eq!(expected_app_seats[0].1, "New seat");
        projection_release.notify_one();
        assert!(!receive_with_window(&applied_rx, || {
            executor.block_on(tokio::task::yield_now());
            window.run_until_parked();
        }));
        window.update(|_, cx| {
            let shell = harness.read(cx).shell.clone();
            shell.update(cx, |shell, _| {
                assert_eq!(
                    shell
                        .runtime_data
                        .as_ref()
                        .map(crate::shell::runtime_data::RuntimeProjectData::project),
                    Some(new_project)
                );
                assert_eq!(
                    shell
                        .project_event_progress
                        .resume_cursor(EventCursor::ZERO),
                    new_cursor
                );
                assert_eq!(
                    shell.project_event_progress.applied_cursor(),
                    Some(new_cursor)
                );
                assert_eq!(app_seat_fingerprint(shell), expected_app_seats);
                assert_eq!(runtime_seat_fingerprint(shell), expected_runtime_seats);
                assert_eq!(home_seat_fingerprint(shell), expected_home_seats);
                assert_ne!(new_cursor, expected_old_cursor);
                shell.reset_project_event_consumer();
            });
        });
        executor
            .block_on(runtime.shutdown(ShutdownMode::Drain))
            .expect("Runtime drains after stale completion rejection");
    }
}
