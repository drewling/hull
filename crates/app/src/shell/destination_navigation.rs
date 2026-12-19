use gpui::{AppContext, Context, Window};
use hull_core::{ProjectId, Scope};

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
        if destination == AppDestination::ProjectHome {
            self.sync_project_home_rows(cx);
        }
        if destination.is_inbox()
            && !self.destination.is_inbox()
            && let Some(inbox) = &self.inbox
        {
            inbox.update(cx, |inbox, cx| inbox.set_detail_active(true, cx));
        }
        if destination != AppDestination::ProjectHome {
            drop(self.lead_read_retry_task.take());
        }
        if !self.destination_restore_finished {
            self.destination_restore_overridden = true;
        }
        if self.destination.is_inbox()
            && destination != self.destination
            && let Some(inbox) = &self.inbox
        {
            inbox.update(cx, |inbox, cx| {
                inbox.cancel_pending_focus();
                if !destination.is_inbox() {
                    inbox.set_detail_active(false, cx);
                }
            });
        }
        if self.destination == AppDestination::Settings && destination != AppDestination::Settings {
            self.settings_return = None;
            if let Some(view) = &self.settings_view {
                view.update(cx, |view, cx| view.leave(cx));
            }
        }
        if self.destination == AppDestination::ProjectHome
            && destination != AppDestination::ProjectHome
            && let Some(results) = &self.completed_results
        {
            results.update(cx, |results, cx| {
                results.action_context.cancel();
                results.action_context = tokio_util::sync::CancellationToken::new();
                cx.notify();
            });
        }
        if self.lead_navigation_task.take().is_some() {
            self.retain_pending_palette_draft(cx);
            self.pending_lead_command = None;
        }
        if self.destination != destination {
            self.destination_restore_error = None;
            self.pending_inbox_seat = None;
            self.retain_pending_palette_draft(cx);
            self.pending_lead_command = None;
            self.no_project_open_folder_focus_pending = self.snapshot.project_name.is_none()
                && (destination == AppDestination::ProjectHome || destination.is_inbox());
        }
        if destination != AppDestination::AwayBriefing && destination != self.destination {
            let leaving_briefing = self.destination == AppDestination::AwayBriefing;
            if leaving_briefing {
                let window = self.window_handle;
                let shell = cx.weak_entity();
                cx.defer(move |cx| {
                    // The window may close, or the user may return before this runs.
                    window
                        .update(cx, |_, window, cx| {
                            use crate::toast_stack::ToastWindowExt as _;
                            if shell.upgrade().is_some_and(|shell| {
                                shell.read(cx).destination != AppDestination::AwayBriefing
                            }) {
                                window.remove_toast::<crate::away::AwayPageNotice>(cx);
                            }
                        })
                        .ok();
                });
            }
            self.away.update(cx, |away, _| {
                away.cancel_return();
                if leaving_briefing {
                    away.leave_briefing();
                }
            });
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
            view.update(cx, |view, cx| {
                view.set_active(false, cx);
                view.set_back_to(None, cx);
            });
        }
        if self.destination != AppDestination::HullConversation
            && destination == AppDestination::HullConversation
            && let Some(view) = &self.hull_conversation
        {
            view.update(cx, |view, cx| view.set_active(true, cx));
        }
        let routines_visibility_changed = (self.destination == AppDestination::Routines)
            != (destination == AppDestination::Routines);
        self.destination = destination;
        self.sync_mission_usage_toast(cx);
        if routines_visibility_changed && let Some(view) = self.routines_view.clone() {
            let shell = cx.weak_entity();
            let window_handle = self.window_handle;
            cx.defer(move |cx| {
                let current = shell.upgrade().is_some_and(|shell| {
                    shell.read(cx).destination == destination
                        && shell.read(cx).routines_view.as_ref() == Some(&view)
                });
                if current {
                    let result = window_handle.update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| {
                            view.set_paging_visible(
                                destination == AppDestination::Routines,
                                window,
                                cx,
                            );
                            view.set_editor_visible(
                                destination == AppDestination::Routines,
                                window,
                                cx,
                            );
                            view.set_delete_visible(
                                destination == AppDestination::Routines,
                                window,
                                cx,
                            );
                        });
                    });
                    if let Err(error) = result {
                        tracing::warn!(?error, "could not update routine dialog visibility");
                    }
                }
            });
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
            seat: host.hull_seat_id(),
        };
        let view = match super::SeatViewEntity::new(host, target, None, window, cx) {
            Ok(view) => view,
            Err(error) => {
                tracing::warn!(%error, "could not open Hull chat");
                return;
            }
        };
        cx.subscribe_in(&view, window, |shell, _, event, window, cx| match event {
            crate::seat_view::SeatViewEvent::OpenFolder => shell.create_project_from_picker(cx),
            crate::seat_view::SeatViewEvent::FileBrowserVisibilityChanged => {}
            crate::seat_view::SeatViewEvent::OpenSeat {
                project,
                seat,
                task,
            } => shell.open_handoff(*project, *seat, *task, window, cx),
            crate::seat_view::SeatViewEvent::Back => shell.return_from_handoff(window, cx),
            // Hull chat has no project folder or team, so it never opens a Terminal or tiles.
            crate::seat_view::SeatViewEvent::TerminalOpened(_)
            | crate::seat_view::SeatViewEvent::TerminalClosed
            | crate::seat_view::SeatViewEvent::ToggleTeamChats => {}
        })
        .detach();
        let active = self.destination == AppDestination::HullConversation;
        view.update(cx, |view, cx| view.set_active(active, cx));
        if !active && let Some(focus) = previous_focus {
            focus.focus(window, cx);
        }
        self.hull_conversation_subscription = Some(cx.observe(&view, |shell, view, cx| {
            let unread = view.read(cx).has_unread();
            if shell.sidebar.read(cx).projected_hull_unread() != unread {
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
        cx.notify();
    }

    pub(super) fn show_seat_notice(message: &'static str, window: &mut Window, cx: &mut gpui::App) {
        use crate::toast_stack::{Notice, ToastWindowExt as _};
        struct SeatNotice;
        window.push_toast(Notice::default().id::<SeatNotice>().message(message), cx);
    }

    pub(super) fn open_lead_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.runtime_data.as_ref().map(|data| data.project()) else {
            let command = self.pending_lead_command.take();
            let draft = self.pending_palette_draft.take();
            self.open_hull_conversation(window, cx);
            if let Some(command) = command {
                let inserted = self.hull_conversation.as_ref().is_some_and(|view| {
                    view.update(cx, |view, cx| {
                        view.insert_palette_command(&command, window, cx)
                    })
                });
                if !inserted && let Some(draft) = draft {
                    self.pending_palette_draft = Some(draft);
                    self.retain_pending_palette_draft(cx);
                    self.show_palette_draft_notice(window, cx);
                }
            }
            return;
        };
        let Some(host) = self.host_runtime_data() else {
            self.show_lead_unavailable("Couldn’t load project lead.", window, cx);
            self.retain_pending_palette_draft(cx);
            self.pending_lead_command = None;
            return;
        };
        drop(self.lead_navigation_task.take());
        self.lead_navigation_task = Some(cx.spawn_in(window, async move |shell, cx| {
            let result = host
                .submit_project_command(move |runtime| async move {
                    runtime.project_lead_designation(project).await
                })
                .await;
            drop(shell.update_in(cx, |shell, window, cx| {
                drop(shell.lead_navigation_task.take());
                match result {
                    Ok(designation) => shell.open_designated_lead(project, designation, window, cx),
                    Err(_) => {
                        shell.show_lead_unavailable("Couldn’t load project lead.", window, cx);
                        shell.retain_pending_palette_draft(cx);
                        shell.pending_lead_command = None;
                    }
                }
            }));
        }));
    }

    fn open_designated_lead(
        &mut self,
        project: ProjectId,
        designation: hull_core::ProjectLeadDesignation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.project_lead_index(project, designation, window, cx) else {
            self.retain_pending_palette_draft(cx);
            self.pending_lead_command = None;
            return;
        };
        let command = self.pending_lead_command.take();
        let draft = self.pending_palette_draft.take();
        self.selected_index = Some(index);
        self.set_destination(AppDestination::Seats, cx);
        self.sync_seat_view(window, cx);
        if let Some(command) = command {
            let inserted = self.seat_view.as_ref().is_some_and(|view| {
                view.update(cx, |view, cx| {
                    view.insert_palette_command(&command, window, cx)
                })
            });
            if !inserted && let Some(draft) = draft {
                self.pending_palette_draft = Some(draft);
                self.retain_pending_palette_draft(cx);
                self.show_palette_draft_notice(window, cx);
            }
        } else if let Some(view) = &self.seat_view {
            view.update(cx, |view, cx| view.focus_composer(window, cx));
        }
        cx.notify();
    }

    fn project_lead_index(
        &mut self,
        project: ProjectId,
        designation: hull_core::ProjectLeadDesignation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let lead = match designation.state {
            hull_core::ProjectLeadState::Uninitialized => {
                self.request_project_load(cx);
                self.show_lead_unavailable("Project lead is still starting.", window, cx);
                return None;
            }
            hull_core::ProjectLeadState::Designated => designation.seat,
        };
        let Some(index) = lead.and_then(|lead| {
            self.snapshot
                .seats
                .iter()
                .position(|seat| seat.project == project && seat.seat == lead)
        }) else {
            self.show_lead_unavailable("Couldn’t confirm project lead.", window, cx);
            return None;
        };
        Some(index)
    }

    fn show_lead_unavailable(
        &self,
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_palette_draft.is_some() {
            self.show_palette_draft_notice(window, cx);
        } else {
            Self::show_seat_notice(message, window, cx);
        }
    }

    /// Creates the settings view on first use, so palette commands can run its operations
    /// without opening Settings.
    pub(super) fn ensure_settings_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_view.is_some() {
            return;
        }
        let view = cx.new(|cx| crate::settings_view::SettingsView::new(window, cx));
        self.settings_subscription =
            Some(
                cx.subscribe_in(&view, window, |shell, _, event, window, cx| {
                    shell.handle_settings_event(event, window, cx);
                }),
            );
        view.update(cx, |view, cx| {
            view.set_appearance(self.ui.appearance_override, cx)
        });
        self.settings_view = Some(view);
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opening = self.destination != AppDestination::Settings;
        if opening {
            self.settings_return = Some(super::SettingsReturnState {
                destination: self.destination,
                selected_seat: self.selected_index.and_then(|index| {
                    self.snapshot
                        .seats
                        .get(index)
                        .map(|seat| (seat.project, seat.seat))
                }),
                focus: window.focused(cx).map(|focus| focus.downgrade()),
            });
        }
        let provider_data = self
            .runtime_host
            .as_ref()
            .map(|host| host.data())
            .or_else(|| self.runtime_data.clone().map(|data| data.host_data()));
        self.ensure_settings_view(window, cx);
        self.set_destination(AppDestination::Settings, cx);
        self.selected_index = None;
        if !opening && self.destination_write_failed.is_some() {
            self.persist_current_destination();
        }
        if let Some(view) = &self.settings_view {
            let selected_project = self
                .runtime_data
                .as_ref()
                .map(|data| (data.project(), data.project_name().to_owned()));
            view.update(cx, |view, cx| {
                view.enter(cx);
                view.set_project_context(selected_project, cx);
                view.set_appearance(self.ui.appearance_override, cx);
                view.set_runtime_state(provider_data, self.runtime_bootstrap_task.is_some(), cx);
                if opening {
                    view.focus_page_entry(window, cx);
                }
            });
        }
        cx.notify();
    }

    fn handle_settings_event(
        &mut self,
        event: &crate::settings_view::SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            crate::settings_view::SettingsEvent::RetryRuntime => self.retry_runtime_host(cx),
            crate::settings_view::SettingsEvent::ProviderChanged => {
                for view in [self.hull_conversation.as_ref(), self.seat_view.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    view.update(cx, |view, cx| view.provider_settings_changed(cx));
                }
            }
            crate::settings_view::SettingsEvent::ProviderCredentialsChanged => {
                for view in [self.hull_conversation.as_ref(), self.seat_view.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    view.update(cx, |view, cx| view.provider_credentials_changed(cx));
                }
            }
            crate::settings_view::SettingsEvent::ReturnToContext => {
                self.return_from_settings(window, cx);
            }
            crate::settings_view::SettingsEvent::PageSelected => {
                if self.ui.roster.sidebar_overlay {
                    self.ui.roster.sidebar_overlay = false;
                    self.sidebar_toggle_focus.focus(window, cx);
                    cx.notify();
                }
            }
            crate::settings_view::SettingsEvent::AppearanceChanged(appearance) => {
                self.ui.appearance_override = *appearance;
                self.apply_theme(cx);
                cx.notify();
            }
            crate::settings_view::SettingsEvent::ContrastChanged(increase) => {
                self.ui.increase_contrast = *increase;
                self.apply_theme(cx);
                cx.notify();
            }
        }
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
        self.selected_index = return_state.selected_seat.and_then(|(project, seat)| {
            self.snapshot
                .seats
                .iter()
                .position(|row| row.project == project && row.seat == seat)
        });
        let seat_missing = return_state.destination == AppDestination::Seats
            && return_state.selected_seat.is_some()
            && self.selected_index.is_none();
        self.set_destination(
            if seat_missing {
                AppDestination::ProjectHome
            } else {
                return_state.destination
            },
            cx,
        );
        self.sync_seat_view(window, cx);
        if let Some(focus) = return_state
            .focus
            .filter(|_| !seat_missing)
            .and_then(|focus| focus.upgrade())
        {
            focus.focus(window, cx);
        } else {
            self.main_content_focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn sync_routines_roster(&self, cx: &mut Context<Self>) {
        if let (Some(data), Some(view)) = (&self.runtime_data, &self.routines_view) {
            view.update(cx, |view, cx| {
                view.set_roster(data.project(), &self.snapshot, cx)
            });
        }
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
        let seat_names = (self.snapshot.availability
            == crate::view_model::RosterAvailability::Available)
            .then(|| {
                self.snapshot
                    .seats
                    .iter()
                    .map(|seat| (seat.seat, (seat.display_name.clone(), seat.icon.clone())))
                    .collect()
            });
        if let Some(view) = &self.routines_view {
            view.update(cx, |view, cx| view.set_target(data, seat_names, window, cx));
        } else {
            let view =
                cx.new(|cx| RoutinesView::new(data, seat_names.unwrap_or_default(), window, cx));
            self.routines_subscription =
                Some(
                    cx.subscribe_in(&view, window, |shell, _, event, window, cx| match event {
                        crate::routines_view::RoutinesEvent::ShowProjectHome => {
                            shell.show_project_home(cx);
                        }
                        crate::routines_view::RoutinesEvent::OpenConversation { seat, task } => {
                            shell.open_seat(*seat, Some(*task), window, cx);
                        }
                    }),
                );
            self.routines_view = Some(view);
        }
        self.sync_routines_roster(cx);
        self.set_destination(AppDestination::Routines, cx);
        self.selected_index = None;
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
        if let (Some(project), Some(results)) = (
            self.runtime_data
                .as_ref()
                .map(super::RuntimeProjectData::project),
            &self.completed_results,
        ) {
            results.update(cx, |results, cx| {
                results.set_scope(hull_core::Scope::of_project(project), cx)
            });
        }
        self.set_destination(AppDestination::ProjectHome, cx);
        cx.notify();
    }

    /// Creates the view the current destination shows once its runtime is ready. The transitions
    /// that can make it ready call this; rendering never starts work.
    pub(super) fn sync_destination_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.initialize_inbox(window, cx);
        if self.destination == AppDestination::HullConversation
            && self.hull_conversation.is_none()
            && self.runtime_host.is_some()
        {
            self.open_hull_conversation(window, cx);
        }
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
            let count = self.workspace_inbox_count.clone();
            let inbox = cx.new(|cx| {
                crate::decisions_view::DecisionsView::new_workspace(
                    host,
                    project_scope,
                    count,
                    window,
                    cx,
                )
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

    pub(super) fn open_requesting_seat(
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
            Self::show_seat_notice("Requesting seat unavailable.", window, cx);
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
                    inbox.set_project_scope(Some(Scope::of_project(project)), window, cx)
                });
            }
            self.refresh_inbox_count(cx);
        }
    }

    pub(super) fn enter_scope_inbox(
        &mut self,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_destination(AppDestination::ProjectInbox(scope.project()), cx);
        self.initialize_inbox(window, cx);
        if let Some(inbox) = &self.inbox {
            inbox.update(cx, |inbox, cx| {
                inbox.set_project_scope(Some(scope), window, cx);
                inbox.focus(window, cx);
            });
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
