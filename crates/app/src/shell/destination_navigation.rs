use gpui::{AppContext, Context, Window};
use hull_core::{ProjectId, Scope};

use crate::launch::AppLaunch;
use crate::routines_view::RoutinesView;

use super::AppShell;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(in crate::shell) enum AppDestination {
    Seats,
    HullConversation,
    Inbox,
    ProjectInbox(ProjectId),
    ProjectHome,
    ProjectScope(Scope),
    Routines,
    AwayBriefing,
    #[serde(alias = "UserModel")]
    Settings,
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

pub(super) fn initial_destination(
    #[cfg(test)] launch: &AppLaunch,
    #[cfg(not(test))] _: &AppLaunch,
) -> AppDestination {
    #[cfg(test)]
    let fixture_mode = launch.fixture.is_some();
    #[cfg(not(test))]
    let fixture_mode = false;
    if fixture_mode {
        AppDestination::Seats
    } else {
        AppDestination::HullConversation
    }
}

impl AppShell {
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
        #[cfg(test)]
        if !self.capture_mode && !self.destination_restore_finished {
            self.destination_restore_overridden = true;
        }
        #[cfg(not(test))]
        if !self.destination_restore_finished {
            self.destination_restore_overridden = true;
        }
        if self.destination == AppDestination::Settings && destination != AppDestination::Settings {
            self.settings_return = None;
            if let Some(view) = &self.settings_view {
                view.update(cx, |view, cx| view.leave(cx));
            }
        }
        if self.destination != destination {
            self.pending_inbox_seat = None;
            if let Some((notice, _task)) = self.lead_notice_task.take()
                && self.new_work_notice.as_deref() == Some(notice.as_str())
            {
                self.new_work_notice = None;
            }
            self.pending_lead_chat = None;
            self.pending_lead_command = None;
            self.destination_generation = self.destination_generation.wrapping_add(1);
            self.no_project_open_folder_focus_pending = self.snapshot.project_name.is_none()
                && (destination == AppDestination::ProjectHome || destination.is_inbox());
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
            seat: host.hull_seat_id(),
        };
        let view = match super::SeatViewEntity::new(host, target, None, window, cx) {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(%error, "could not open Hull chat");
                return;
            }
        };
        cx.subscribe(&view, |shell, _, event, cx| match event {
            crate::seat_view::SeatViewEvent::OpenFolder => shell.create_project_from_picker(cx),
        })
        .detach();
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
        cx.notify();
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

    pub(super) fn show_lead_notice(&mut self, message: &str, cx: &mut Context<Self>) {
        let notice = message.to_owned();
        self.new_work_notice = Some(notice.clone());
        let expected = notice.clone();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            this.update(cx, |shell, cx| {
                if shell.new_work_notice.as_deref() == Some(expected.as_str()) {
                    shell.new_work_notice = None;
                    cx.notify();
                }
                shell.lead_notice_task = None;
            })
            .ok();
        });
        self.lead_notice_task = Some((notice, task));
        cx.notify();
    }

    pub(super) fn open_lead_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.runtime_data.as_ref().map(|data| data.project()) else {
            let command = self.pending_lead_command.take();
            self.open_hull_conversation(window, cx);
            if let (Some(view), Some(command)) = (&self.hull_conversation, command) {
                view.update(cx, |view, cx| {
                    view.insert_palette_command(&command, window, cx)
                });
            }
            return;
        };
        if self.project_home.as_ref().is_none_or(|home| {
            home.project != project
                || matches!(
                    home.lead_designation,
                    crate::project_home::ProjectHomeSection::Loading
                )
        }) {
            self.pending_lead_chat = Some((project, self.destination));
            if self.project_home_task.is_none() {
                self.request_project_home_load(cx);
            }
            return;
        }
        self.pending_lead_chat = None;
        let Some(index) = self.project_lead_index(project, cx) else {
            self.pending_lead_command = None;
            return;
        };
        let command = self.pending_lead_command.take();
        self.selected_index = Some(index);
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| {
                if let Some(command) = command {
                    view.insert_palette_command(&command, window, cx);
                } else {
                    view.focus_composer(window, cx);
                }
            });
        }
        cx.notify();
    }

    fn project_lead_index(&mut self, project: ProjectId, cx: &mut Context<Self>) -> Option<usize> {
        let designation = self
            .project_home
            .as_ref()
            .filter(|home| home.project == project)
            .and_then(|home| match &home.lead_designation {
                crate::project_home::ProjectHomeSection::Ready(designation) => Some(*designation),
                _ => None,
            });
        let lead = match designation.map(|designation| designation.state) {
            Some(
                hull_core::ProjectLeadState::Uninitialized | hull_core::ProjectLeadState::Revoked,
            ) => {
                self.request_project_load(cx);
                self.show_lead_notice(
                    "The project lead is starting. Try again after the project loads.",
                    cx,
                );
                return None;
            }
            Some(hull_core::ProjectLeadState::Designated) => {
                designation.and_then(|designation| designation.seat)
            }
            None => None,
        };
        let Some(index) = lead.and_then(|lead| {
            self.snapshot
                .seats
                .iter()
                .position(|seat| seat.project == project && seat.seat == lead)
        }) else {
            self.show_lead_notice(
                "The project lead could not be confirmed. Try again after the project loads.",
                cx,
            );
            return None;
        };
        Some(index)
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opening = self.destination != AppDestination::Settings;
        if opening {
            self.settings_return = Some(super::SettingsReturnState {
                destination: self.destination,
                selected_index: self.selected_index,
                seat_view_target: self.seat_view_target,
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
                        crate::settings_view::SettingsEvent::ProviderChanged => {
                            for view in [shell.hull_conversation.as_ref(), shell.seat_view.as_ref()]
                                .into_iter()
                                .flatten()
                            {
                                view.update(cx, |view, cx| view.provider_settings_changed(cx));
                            }
                        }
                        crate::settings_view::SettingsEvent::ReturnToContext => {
                            shell.return_from_settings(window, cx);
                        }
                        crate::settings_view::SettingsEvent::AppearanceChanged(appearance) => {
                            shell.ui.appearance_override = *appearance;
                            shell.apply_theme(cx);
                            cx.notify();
                        }
                        crate::settings_view::SettingsEvent::ContrastChanged(increase) => {
                            shell.ui.increase_contrast = *increase;
                            shell.apply_theme(cx);
                            cx.notify();
                        }
                    }),
                );
            self.settings_view = Some(view);
        }
        self.set_destination(AppDestination::Settings, cx);
        self.selected_index = None;
        self.seat_view_target = None;
        if let Some(view) = &self.settings_view {
            let selected_project = self.runtime_data.as_ref().map(|data| data.project());
            view.update(cx, |view, cx| {
                view.set_project_context(selected_project, cx);
                view.set_appearance(self.ui.appearance_override, self.ui.increase_contrast, cx);
                view.set_runtime_state(provider_data, self.runtime_bootstrap_task.is_some(), cx);
                if opening {
                    view.focus_page_entry(window, cx);
                }
            });
        }
        cx.notify();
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
            return false;
        };
        self.set_destination(return_state.destination, cx);
        self.selected_index = return_state.selected_index;
        self.seat_view_target = return_state.seat_view_target;
        self.sync_seat_view(window, cx);
        if let Some(focus) = return_state.focus.and_then(|focus| focus.upgrade()) {
            focus.focus(window, cx);
        } else {
            self.main_content_focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn open_routines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.project_name.is_none() {
            self.show_project_home(cx);
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            self.new_work_notice = Some("Connect Hull to view routines".to_owned());
            cx.notify();
            return;
        };
        let seat_names = self
            .snapshot
            .seats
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

    pub(super) fn open_voice_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| {
                view.select_page(crate::settings_view::SettingsPage::Voice, cx);
                view.focus_page_entry(window, cx);
            });
        }
    }

    pub(super) fn open_user_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
        if let Some(view) = &self.settings_view {
            view.update(cx, |view, cx| view.show_learned(window, cx));
        }
    }

    pub(crate) fn show_project_home(&mut self, cx: &mut Context<Self>) {
        self.set_destination(AppDestination::ProjectHome, cx);
        cx.notify();
    }

    pub(super) fn initialize_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.destination.is_inbox()
            && self.inbox.is_none()
            && let Some(host) = self.host_runtime_data()
        {
            let project_scope = match self.destination {
                AppDestination::ProjectInbox(project) => Some(project),
                _ => None,
            };
            let filter = hull_runtime::DecisionInboxFilter::WaitingOnYou;
            let inbox = cx.new(|cx| match self.runtime_data.clone() {
                Some(data) => match project_scope {
                    Some(project) => crate::decisions_view::DecisionsView::new_scoped(
                        &data,
                        filter,
                        Some(project),
                        window,
                        cx,
                    ),
                    None => crate::decisions_view::DecisionsView::new(&data, filter, window, cx),
                },
                None => crate::decisions_view::DecisionsView::new_host(
                    host,
                    filter,
                    project_scope,
                    window,
                    cx,
                ),
            });
            self.inbox_subscription = Some(cx.subscribe(
                &inbox,
                |shell, _inbox, _: &crate::decisions_view::InboxCountInvalidated, cx| {
                    shell.refresh_inbox_count(cx);
                    cx.notify();
                },
            ));
            self.inbox_seat_subscription = Some(cx.subscribe_in(
                &inbox,
                window,
                |shell, _, event: &crate::decisions_view::OpenRequestingSeat, window, cx| {
                    shell.open_requesting_seat(event.project, event.seat, window, cx);
                },
            ));
            self.inbox = Some(inbox);
            self.refresh_inbox_count(cx);
        }
    }

    fn open_requesting_seat(
        &mut self,
        project: Option<ProjectId>,
        seat: hull_core::SeatId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = project {
            let name = self.project_name(project, cx);
            self.switch_project(project, name, false, cx);
            self.pending_inbox_seat = Some((project, seat));
            self.request_project_load(cx);
        } else if self
            .host_runtime_data()
            .is_some_and(|host| host.hull_seat_id() == seat)
        {
            self.open_hull_conversation(window, cx);
        } else {
            self.show_lead_notice("The requesting seat is unavailable.", cx);
        }
    }

    pub(super) fn enter_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let already_initialized = self.inbox.is_some();
        self.set_destination(AppDestination::Inbox, cx);
        self.initialize_inbox(window, cx);
        if already_initialized {
            if let Some(inbox) = &self.inbox {
                inbox.update(cx, |inbox, cx| inbox.set_project_scope(None, window, cx));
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
                inbox.update(cx, |inbox, cx| {
                    inbox.set_project_scope(Some(project), window, cx)
                });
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
                inbox.open_decision(Some(project), id, window, cx);
                inbox.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn open_inbox_decision(
        &mut self,
        project: Option<hull_core::ProjectId>,
        id: hull_core::DecisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.enter_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| {
                inbox.open_decision(project, id, window, cx);
                inbox.focus(window, cx);
            });
        }
        cx.notify();
    }
}
