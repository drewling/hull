use super::*;
use crate::seat_view::SeatViewTarget;
use hull_core::{EventCursor, ViewAvailability};

struct ProjectEventProjection<'a> {
    project: ProjectId,
    generation: u64,
    snapshot: &'a hull_core::SeatViewSnapshot,
    page: &'a hull_runtime::EventPage,
}

#[derive(Default)]
pub(super) struct ProjectEventProgress {
    acknowledged_cursor: Option<EventCursor>,
    applied_cursor: Option<EventCursor>,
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

fn project_event_selection_is_current(
    current_project: Option<ProjectId>,
    current_generation: u64,
    event_project: ProjectId,
    event_generation: u64,
) -> bool {
    current_project == Some(event_project) && current_generation == event_generation
}

impl AppShell {
    pub(super) fn request_project_home_load(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let selection = ProjectSelection::new(data.project(), CommandId::new());
        let snoozed = self
            .project_home
            .as_ref()
            .map(|home| home.snoozed.clone())
            .unwrap_or_default();
        let mut home = ProjectHomeModel::new(selection, data.project_name().to_owned());
        home.snoozed = snoozed;
        self.project_home = Some(home);
        let project_name = data.project_name().to_owned();
        let event_generation = self.project_event_generation;
        let task = cx.spawn(async move |this, cx| {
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
                        .is_some_and(|data| data.project() == selection.project());
                let apply_seat_snapshot = crate::project_home::home_seat_snapshot_is_current(
                    snapshot_cursor,
                    shell.project_event_progress.applied_cursor(),
                );
                if selection_is_current
                    && let Some(model) = shell.project_home.as_mut()
                    && model.apply_sections(outcome, apply_seat_snapshot)
                {
                    if apply_seat_snapshot {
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

                let snapshot = loop {
                    let selection = ProjectSelection::new(project, CommandId::new());
                    let outcome = data.load_project(selection).await;
                    match outcome.result {
                        Ok(snapshot)
                            if snapshot.project == project
                                && snapshot.availability == ViewAvailability::Available(())
                                && snapshot.cursor >= page.next_cursor =>
                        {
                            break snapshot;
                        }
                        _ => {
                            if data.wait_for_project_event_retry().await.is_err() {
                                break 'consumer;
                            }
                        }
                    }
                };
                let projection = ProjectEventProjection {
                    project,
                    generation,
                    snapshot: &snapshot,
                    page: &page,
                };
                let applied = cx.update_window(window_handle, |_, window, app| {
                    this.update(app, |shell, cx| {
                        shell.apply_project_event_snapshot(&projection, window, cx)
                    })
                });
                if !matches!(applied, Ok(Ok(true))) {
                    break 'consumer;
                }
                if !subscription.acknowledge(page.next_cursor) {
                    break 'consumer;
                }
                cursor = page.next_cursor;
                let cursor_saved = this.update(cx, |shell, _| {
                    if shell.project_event_generation != generation
                        || shell
                            .runtime_data
                            .as_ref()
                            .is_none_or(|data| data.project() != project)
                    {
                        return false;
                    }
                    shell.project_event_progress.acknowledge(cursor);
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
        if projection_is_current {
            self.apply_project_event_seat_snapshot(snapshot);
        }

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
            page.events.iter().any(|envelope| {
                matches!(
                    &envelope.event,
                    hull_core::DomainEvent::TranscriptCommitted { run: committed, .. }
                        if *committed == run
                )
            })
        });
        if selected_transcript_changed
            && let (Some(target), Some(view)) = (self.seat_view_target, self.seat_view.as_ref())
            && target.project == *project
        {
            view.update(cx, |view, cx| view.refresh_transcript_for(target, cx));
        }
        cx.notify();
        true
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
    use super::{ProjectEventProgress, project_event_selection_is_current};
    use hull_core::EventCursor;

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
}
