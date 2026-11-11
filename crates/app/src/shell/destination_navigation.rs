use gpui::{AppContext, Context, Window};
use hull_core::{CommandId, EventCursor, ProjectId, Scope, SeatId, ViewAvailability};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::routines_view::RoutinesView;
use crate::user_model_view::UserModelView;

use super::{AppScreen, AppShell};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(in crate::shell) enum AppDestination {
    Seats,
    HullConversation,
    Inbox,
    ProjectInbox(ProjectId),
    ProjectHome,
    ProjectScope(Scope),
    Routines,
    AwayBriefing,
    UserModel,
    Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedDestination {
    destination: AppDestination,
    project: Option<ProjectId>,
    seat: Option<SeatId>,
}

fn preferences_path(data_dir: Option<&Path>) -> PathBuf {
    data_dir.map_or_else(crate::voice_preferences::preferences_path, |path| {
        path.join("preferences.json")
    })
}

fn load_destination(path: &Path) -> Result<Option<SavedDestination>, String> {
    let preferences = crate::voice_preferences::read_preferences(path)?;
    preferences
        .get("last_destination")
        .cloned()
        .map(|value| {
            serde_json::from_value(value)
                .map_err(|error| format!("Invalid saved destination: {error}"))
        })
        .transpose()
}

fn save_destination(path: &Path, destination: &SavedDestination) -> Result<(), String> {
    let value = serde_json::to_value(destination).map_err(|error| error.to_string())?;
    crate::voice_preferences::update_preferences(path, |preferences| {
        preferences.insert("last_destination".to_owned(), value);
        Ok(())
    })
}

async fn resolve_destination(
    host: &crate::runtime_data::RuntimeHostData,
    saved: &SavedDestination,
) -> Option<(
    Option<super::RuntimeProjectData>,
    Option<hull_core::SeatViewSnapshot>,
)> {
    let projects = crate::sidebar::load_consistent_project_window(host, None, EventCursor::ZERO)
        .await
        .ok();
    let find_project = |id| {
        projects.as_ref()?.projects.iter().find(|project| {
            project.id == id && project.archived_at.is_none() && project.root.is_dir()
        })
    };
    let project = saved.project.and_then(find_project);
    let project_required = matches!(
        saved.destination,
        AppDestination::Seats
            | AppDestination::ProjectHome
            | AppDestination::ProjectScope(_)
            | AppDestination::Routines
            | AppDestination::UserModel
    );
    if project_required && project.is_none() {
        return None;
    }
    match saved.destination {
        AppDestination::ProjectInbox(id) if find_project(id).is_none() => return None,
        AppDestination::ProjectScope(scope) if saved.project != Some(scope.project()) => {
            return None;
        }
        _ => {}
    }
    let data = project.map(|project| host.for_project(project.id, project.name.clone()));
    let mut seats = None;
    if let Some(data) = &data {
        let selection = super::ProjectSelection::new(data.project(), CommandId::new());
        match saved.destination {
            AppDestination::Seats => {
                let snapshot = data.load_project(selection).await.result.ok()?;
                if snapshot.availability != ViewAvailability::Available(())
                    || !snapshot
                        .seats
                        .iter()
                        .any(|seat| Some(seat.seat) == saved.seat)
                {
                    return None;
                }
                seats = Some(snapshot);
            }
            AppDestination::ProjectScope(scope) => {
                let snapshot = data.load_project_home(selection).await.mission_tree.ok()?;
                if !crate::project_home::scope_is_in_mission_snapshot(scope, &snapshot) {
                    return None;
                }
            }
            _ => {}
        }
    }
    Some((data, seats))
}

impl AppDestination {
    pub(super) const fn is_inbox(self) -> bool {
        matches!(self, Self::Inbox | Self::ProjectInbox(_))
    }

    pub(super) const fn scope(self) -> Option<Scope> {
        match self {
            Self::ProjectScope(scope) => Some(scope),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;

impl AppShell {
    pub(super) fn restore_destination(&mut self, cx: &mut Context<Self>) -> bool {
        if self.destination_generation != 0 {
            return false;
        }
        let path = preferences_path(self.runtime_data_dir.as_deref());
        let saved = match load_destination(&path) {
            Ok(Some(saved)) => saved,
            Ok(None) => return false,
            Err(error) => {
                tracing::warn!(%error, "could not read saved destination");
                return false;
            }
        };
        let Some(host) = self.host_runtime_data() else {
            return false;
        };
        let generation = self.destination_generation;
        cx.spawn(async move |this, cx| {
            let resolved = resolve_destination(&host, &saved).await;
            if let Err(error) = this.update(cx, |shell, cx| {
                if shell.destination_generation != generation {
                    shell.request_project_entry_load(cx);
                    return;
                }
                let Some((data, seat_snapshot)) = resolved else {
                    shell.set_destination(AppDestination::HullConversation, cx);
                    shell.request_project_entry_load(cx);
                    cx.notify();
                    return;
                };
                if let Some(data) = data {
                    let changed_project = shell
                        .runtime_data
                        .as_ref()
                        .is_none_or(|current| current.project() != data.project());
                    shell.runtime_data = Some(data.clone());
                    if let Some(snapshot) = seat_snapshot {
                        shell.runtime_seats.clone_from(&snapshot.seats);
                        shell.snapshot = crate::fixtures::AppSnapshot::from_runtime(
                            data.project_name().to_owned(),
                            snapshot,
                        );
                        shell.selected_index = shell.snapshot.seats.iter().position(|seat| {
                            saved.seat.is_some_and(|id| seat.id == id.to_string())
                        });
                    } else if changed_project || shell.snapshot.screen == AppScreen::NoProject {
                        shell.snapshot =
                            crate::fixtures::AppSnapshot::loading(data.project_name().to_owned());
                        shell.selected_index = None;
                    }
                }
                shell.set_destination(saved.destination, cx);
                if saved.destination == AppDestination::AwayBriefing {
                    shell.away.update(cx, |away, cx| away.show(cx));
                }
                shell.request_project_entry_load(cx);
                cx.notify();
            }) {
                tracing::debug!(?error, "shell closed while restoring destination");
            }
        })
        .detach();
        true
    }

    pub(super) fn host_runtime_data(&self) -> Option<crate::runtime_data::RuntimeHostData> {
        self.runtime_host
            .as_ref()
            .map(|host| host.data())
            .or_else(|| {
                self.runtime_data
                    .as_ref()
                    .map(super::RuntimeProjectData::host_data)
            })
    }

    pub(super) fn set_destination(&mut self, destination: AppDestination, cx: &mut Context<Self>) {
        self.destination_generation = self.destination_generation.wrapping_add(1);
        if self.destination == AppDestination::Settings && destination != AppDestination::Settings {
            self.settings_return = None;
        }
        if self.destination != destination {
            self.no_project_open_folder_focus_pending = self.snapshot.screen
                == AppScreen::NoProject
                && (destination == AppDestination::ProjectHome || destination.is_inbox());
        }
        if self.destination.is_inbox()
            && !destination.is_inbox()
            && let Some(inbox) = &self.inbox
        {
            inbox.update(cx, |inbox, _| inbox.invalidate_review_link_activation());
        }
        if destination != AppDestination::AwayBriefing && destination != self.destination {
            self.away.update(cx, |away, _| away.cancel_return());
        }
        if destination == AppDestination::AwayBriefing && self.destination != destination {
            self.away_return_destination = Some(self.destination);
        } else if destination != self.destination {
            self.away_return_destination = None;
        }
        if self.destination == AppDestination::HullConversation
            && destination != AppDestination::HullConversation
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| view.set_active(false, cx));
        }
        if self.destination != AppDestination::HullConversation
            && destination == AppDestination::HullConversation
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| view.set_active(true, cx));
        }
        self.destination = destination;
        if !self.capture_mode {
            let seat = self
                .selected_index
                .and_then(|index| self.snapshot.seats.get(index))
                .and_then(|selected| {
                    self.runtime_seats
                        .iter()
                        .find(|seat| seat.seat.to_string() == selected.id)
                })
                .map(|seat| seat.seat);
            let saved = SavedDestination {
                destination,
                project: self.runtime_data.as_ref().map(|data| data.project()),
                seat: if destination == AppDestination::Seats {
                    seat
                } else {
                    None
                },
            };
            if let Err(error) =
                save_destination(&preferences_path(self.runtime_data_dir.as_deref()), &saved)
            {
                tracing::warn!(%error, "could not save destination");
            }
        }
    }

    pub(super) fn ensure_hull_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hull_conversation.is_some() {
            return;
        }
        let Some(host) = self.host_runtime_data() else {
            return;
        };
        let previous_focus = window.focused(cx);
        let target = super::SeatViewTarget {
            project: None,
            seat: hull_core::SeatId::HULL_LEAD,
        };
        let view = match super::SeatViewEntity::new(host, target, None, window, cx) {
            Ok(view) => view,
            Err(error) => {
                self.runtime_startup_error = Some(error.to_owned());
                return;
            }
        };
        let active = self.destination == AppDestination::HullConversation;
        view.update(cx, |view, cx| view.set_active(active, cx));
        if !active && let Some(focus) = previous_focus {
            focus.focus(window, cx);
        }
        self.hull_conversation_subscription = Some(cx.observe(&view, |shell, view, cx| {
            let unread = view.read(cx).has_unread();
            if shell.hull_conversation_unread != unread {
                shell.hull_conversation_unread = unread;
                cx.notify();
            }
        }));
        self.hull_conversation = Some(view);
    }

    pub(super) fn open_hull_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ui.roster.sidebar_overlay = false;
        self.ensure_hull_view(window, cx);
        if let Some(view) = &self.hull_conversation {
            view.update(cx, |view, cx| {
                view.set_active(true, cx);
                view.focus_composer(window, cx);
            });
        }
        self.set_destination(AppDestination::HullConversation, cx);
        self.selected_index = None;
        self.seat_view_target = None;
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination != AppDestination::Settings {
            self.settings_return = Some(super::SettingsReturnState {
                destination: self.destination,
                selected_index: self.selected_index,
                seat_view_target: self.seat_view_target,
                reopen_new_work: self
                    .new_work
                    .as_ref()
                    .is_some_and(|composer| composer.read(cx).is_open()),
                focus: window.focused(cx).map(|focus| focus.downgrade()),
            });
        }
        let provider_data = self
            .runtime_host
            .as_ref()
            .map(|host| host.data())
            .or_else(|| self.runtime_data.clone().map(|data| data.host_data()));
        if self.settings_view.is_none() {
            let view = cx.new(|cx| crate::settings_view::SettingsView::new(window, cx));
            self.settings_subscription =
                Some(
                    cx.subscribe_in(&view, window, |shell, _, event, window, cx| match event {
                        crate::settings_view::SettingsEvent::RetryRuntime => {
                            shell.retry_runtime_host(cx)
                        }
                        crate::settings_view::SettingsEvent::ReturnToContext => {
                            shell.return_from_settings(window, cx);
                        }
                    }),
                );
            self.settings_view = Some(view);
        }
        self.set_destination(AppDestination::Settings, cx);
        self.selected_index = None;
        self.seat_view_target = None;
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| {
                view.set_runtime_state(provider_data, self.runtime_bootstrap_task.is_some(), cx);
            });
        }
        cx.notify();
    }

    pub(crate) fn open_settings_from_interaction(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self
            .new_work
            .clone()
            .filter(|composer| composer.read(cx).is_open())
        else {
            self.open_settings(window, cx);
            return;
        };

        let shell = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.open_settings(window, cx));
            composer.update(cx, |composer, cx| composer.close(window, cx));
        });
    }

    pub(crate) fn return_from_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.destination != AppDestination::Settings {
            return false;
        }
        let Some(return_state) = self.settings_return.take() else {
            self.open_hull_conversation(window, cx);
            return true;
        };
        self.selected_index = return_state.selected_index;
        self.seat_view_target = return_state.seat_view_target;
        self.set_destination(return_state.destination, cx);
        let resumed_new_work = return_state.reopen_new_work
            && self.new_work.as_ref().is_some_and(|composer| {
                composer.update(cx, |composer, cx| {
                    composer.resume_after_settings(window, cx);
                });
                true
            });
        if !resumed_new_work {
            if let Some(focus) = return_state.focus.and_then(|focus| focus.upgrade()) {
                focus.focus(window, cx);
            } else {
                self.main_content_focus.focus(window, cx);
            }
        }
        cx.notify();
        true
    }

    pub(super) fn open_routines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.screen == AppScreen::NoProject {
            self.show_project_home(cx);
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            self.new_work_notice = Some("Connect Hull to view routines".to_owned());
            cx.notify();
            return;
        };
        let seat_names = self
            .runtime_seats
            .iter()
            .map(|seat| (seat.seat, seat.display_name.clone()))
            .collect();
        if let Some(view) = &self.routines_view {
            view.update(cx, |view, cx| view.set_target(data, seat_names, cx));
        } else {
            let view = cx.new(|cx| RoutinesView::new(data, seat_names, window, cx));
            self.routines_subscription =
                Some(cx.subscribe(&view, |shell, _, event, cx| match event {
                    crate::routines_view::RoutinesEvent::ShowProjectHome => {
                        shell.show_project_home(cx);
                    }
                }));
            self.routines_view = Some(view);
        }
        self.set_destination(AppDestination::Routines, cx);
        self.selected_index = None;
        self.seat_view_target = None;
        cx.notify();
    }

    pub(super) fn open_user_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            self.new_work_notice = Some("Connect Hull to view what it has learned".to_owned());
            cx.notify();
            return;
        };
        if let Some(view) = &self.user_model_view {
            view.update(cx, |view, cx| view.set_target(data, window, cx));
        } else {
            self.user_model_view = Some(cx.new(|cx| UserModelView::new(data, window, cx)));
        }
        self.set_destination(AppDestination::UserModel, cx);
        self.selected_index = None;
        self.seat_view_target = None;
        if let Some(view) = &self.user_model_view {
            view.update(cx, |view, cx| view.focus_scope(window, cx));
        }
        cx.notify();
    }

    pub(crate) fn show_project_home(&mut self, cx: &mut Context<Self>) {
        self.set_destination(AppDestination::ProjectHome, cx);
        cx.notify();
    }

    pub(super) fn initialize_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination.is_inbox()
            && self.inbox.is_none()
            && let Some(data) = self.runtime_data.clone()
        {
            let project_scope = match self.destination {
                AppDestination::ProjectInbox(project) => Some(project),
                _ => None,
            };
            let filter = hull_runtime::DecisionInboxFilter::WaitingOnYou;
            let inbox = cx.new(|cx| {
                let mut view = match project_scope {
                    Some(project) => crate::decisions_view::DecisionsView::new_scoped(
                        data,
                        filter,
                        Some(project),
                        window,
                        cx,
                    ),
                    None => crate::decisions_view::DecisionsView::new(data, filter, window, cx),
                };
                view.restore_session_snoozes(
                    self.session_snoozed_decisions.clone(),
                    self.session_snooze_undo,
                );
                view
            });
            self.inbox_subscription = Some(cx.subscribe(
                &inbox,
                |shell, _inbox, event: &crate::decisions_view::InboxCountInvalidated, cx| {
                    shell
                        .session_snoozed_decisions
                        .clone_from(&event.snoozed_decisions);
                    if shell
                        .session_snooze_undo
                        .is_some_and(|decision| !event.snoozed_decisions.contains(&decision))
                    {
                        shell.session_snooze_undo = None;
                    }
                    if let Some(home) = shell.project_home.as_mut() {
                        home.snoozed.clone_from(&shell.session_snoozed_decisions);
                    }
                    shell.refresh_inbox_count(cx);
                    cx.notify();
                },
            ));
            self.inbox = Some(inbox);
            self.refresh_inbox_count(cx);
        }
    }

    pub(super) fn enter_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_initialized = self.inbox.is_some();
        self.set_destination(AppDestination::Inbox, cx);
        self.initialize_inbox(window, cx);
        if already_initialized {
            if let Some(inbox) = &self.inbox {
                inbox.update(cx, |inbox, cx| inbox.set_project_scope(None, cx));
            }
            self.refresh_inbox_count(cx);
        }
    }

    pub(super) fn enter_project_inbox(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let already_initialized = self.inbox.is_some();
        self.set_destination(AppDestination::ProjectInbox(project), cx);
        self.initialize_inbox(window, cx);
        if already_initialized {
            if let Some(inbox) = &self.inbox {
                inbox.update(cx, |inbox, cx| inbox.set_project_scope(Some(project), cx));
            }
            self.refresh_inbox_count(cx);
        }
    }

    /// Notification click: the project's Inbox with that question selected.
    pub(super) fn open_notified_decision(
        &mut self,
        project: hull_core::ProjectId,
        id: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enter_project_inbox(project, window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| {
                inbox.open_decision(Some(project), id, cx);
                inbox.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn open_inbox_decision(
        &mut self,
        project: hull_core::ProjectId,
        id: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enter_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| {
                inbox.open_decision(Some(project), id, cx);
                inbox.focus(window, cx);
            });
        }
        cx.notify();
    }
}
