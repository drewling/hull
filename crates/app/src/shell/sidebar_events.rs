use super::{AppDestination, AppShell, ProjectCommandOutcome, WideFocusTarget};
use crate::decisions::InboxCountState;
use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
use crate::runtime_data::ProjectRecoveryIssue;
use crate::sidebar::{
    Active, SeatList, Sidebar, SidebarEvent, SidebarProps, WideFocus,
    load_consistent_project_window,
};
use gpui::{Context, Entity, Window};
use hull_core::ProjectId;

impl AppShell {
    pub(super) fn on_sidebar_event(
        &mut self,
        _: &Entity<Sidebar>,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SidebarEvent::OpenProject { id, name } => {
                self.switch_project(*id, name.clone(), false, cx);
                self.focus_handle.focus(window, cx);
            }
            SidebarEvent::AddProject => self.create_project_from_picker(cx),
            SidebarEvent::RenameProject(id) => self.rename_project(*id, window, cx),
            SidebarEvent::ArchiveProject { id, archived } => {
                let (project, archived) = (*id, *archived);
                self.submit_project_command(
                    move |runtime| async move {
                        runtime
                            .archive_project(project, archived)
                            .await
                            .map(|()| ProjectCommandOutcome::Saved)
                    },
                    None,
                    cx,
                );
            }
            SidebarEvent::OpenRoutines(id) => {
                let current = self.runtime_data.as_ref().map(|data| data.project());
                if current != Some(*id) {
                    let name = self.project_name(*id, cx);
                    self.switch_project(*id, name, false, cx);
                }
                self.open_routines(window, cx);
            }
            SidebarEvent::OpenSeat(id) => {
                let Some(index) = self.snapshot.seats.iter().position(|seat| seat.seat == *id)
                else {
                    return;
                };
                self.selected_index = Some(index);
                self.started_seat_to_select = None;
                self.rail_index = index;
                self.set_destination(AppDestination::Seats, cx);
                self.sync_seat_view(window, cx);
                cx.notify();
            }
            SidebarEvent::OpenHullChat => self.open_hull_conversation(window, cx),
            SidebarEvent::OpenSettings => self.open_settings(window, cx),
            SidebarEvent::ShowAwayBriefing => self.open_away_briefing(window, cx),
            SidebarEvent::SetAway(away) => {
                self.away
                    .update(cx, |view, cx| view.request_mode(*away, cx));
            }
            SidebarEvent::SetAppearance(appearance) => {
                self.set_appearance_override(*appearance, cx)
            }
            SidebarEvent::ToggleIncreaseContrast => {
                self.ui.increase_contrast = !self.ui.increase_contrast;
                cx.notify();
            }
            SidebarEvent::ProjectListLoaded => self.refresh_inbox_count(cx),
            SidebarEvent::ProjectListFailed => {
                self.inbox_count = InboxCountState::Failed;
                cx.notify();
            }
            SidebarEvent::ProjectsChanged(projects) => {
                if let Some(inbox) = &self.inbox {
                    drop(inbox.update(cx, |inbox, cx| {
                        inbox.refresh_external_projects(Some(projects), cx)
                    }));
                }
                self.refresh_inbox_count(cx);
            }
        }
    }

    pub(super) fn request_project_list(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = self.host_runtime_data() {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.reload(data, cx));
        }
    }

    pub(super) fn project_name(&self, project: ProjectId, cx: &gpui::App) -> String {
        self.sidebar
            .read(cx)
            .projects()
            .iter()
            .find(|item| item.id == project)
            .map(|item| item.name.clone())
            .unwrap_or_default()
    }

    pub(super) fn refresh_inbox_count(&mut self, cx: &mut Context<Self>) {
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        let epoch = self.inbox_count_epoch;
        drop(self.inbox_count_task.take());
        self.inbox_count = InboxCountState::Loading;
        let Some(data) = self.host_runtime_data() else {
            self.inbox_count = InboxCountState::Failed;
            cx.notify();
            return;
        };
        self.inbox_count_task = Some(cx.spawn(async move |this, cx| {
            let result = match load_consistent_project_window(&data, None).await {
                Ok(window) => Some(
                    data.load_inbox_count(crate::runtime_data::InboxQuery {
                        projects: window.projects.iter().map(|project| project.id).collect(),
                        include_host: true,
                    })
                    .await,
                ),
                Err(_) => None,
            };
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                if shell.inbox_count_epoch != epoch {
                    return;
                }
                drop(shell.inbox_count_task.take());
                shell.inbox_count = match result {
                    Some(Ok(count)) => InboxCountState::Ready(count),
                    Some(Err(_)) | None => InboxCountState::Failed,
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Hands the sidebar what it draws; runs after every shell state change.
    pub(super) fn sync_sidebar(&mut self, cx: &mut Context<Self>) {
        let selected_project = self
            .runtime_data
            .as_ref()
            .map(super::RuntimeProjectData::project)
            .or_else(|| {
                self.capture_mode
                    .then(|| self.sidebar.read(cx).projects().first().map(|item| item.id))
                    .flatten()
            });
        let home = self
            .project_home
            .as_ref()
            .filter(|home| Some(home.project) == selected_project);
        let seats = match home.map(|home| &home.seats) {
            None | Some(ProjectHomeSection::Loading) => SeatList::Loading,
            Some(ProjectHomeSection::Failed(_)) => SeatList::Unavailable,
            Some(ProjectHomeSection::Ready(_)) => {
                let unconfirmed = home.is_some_and(|home| {
                    home.folder_issue.is_some() || home.recovery_issue.is_some()
                });
                SeatList::Ready(
                    if self.snapshot.availability == crate::view_model::RosterAvailability::Loading
                    {
                        Vec::new()
                    } else {
                        self.snapshot
                            .seats
                            .iter()
                            .cloned()
                            .map(|mut seat| {
                                if unconfirmed {
                                    seat.attention = hull_core::SeatAttention::Unknown;
                                    seat.last_activity = hull_core::LastActivity::Unknown;
                                }
                                seat
                            })
                            .collect()
                    },
                )
            }
        };
        let destination = self.destination;
        let roster = &self.ui.roster;
        let props = SidebarProps {
            project_name: self
                .snapshot
                .project_name
                .clone()
                .unwrap_or_else(|| "Hull".to_owned()),
            selected_project,
            active: match destination {
                AppDestination::HullConversation => Active::HullChat,
                AppDestination::Inbox | AppDestination::ProjectInbox(_) => Active::Inbox,
                AppDestination::ProjectHome | AppDestination::ProjectScope(_) => Active::Project,
                AppDestination::Seats => Active::Seat,
                AppDestination::Settings => Active::Settings,
                _ => Active::Other,
            },
            selected_seat: self
                .selected_index
                .filter(|_| !destination.is_inbox())
                .and_then(|index| self.snapshot.seats.get(index))
                .map(|seat| seat.seat),
            rail_index: self.rail_index,
            keyboard_navigation: roster.keyboard_navigation_active,
            narrow_detail_focus: roster.narrow_detail_focus_active,
            overlay: roster.sidebar_overlay,
            collapsed: roster.wide_sidebar_visibility == super::WideSidebarVisibility::Hidden
                && !roster.sidebar_overlay,
            wide_focus: match roster.wide_focus_target {
                Some(WideFocusTarget::ProjectSwitcher) => WideFocus::Switcher,
                Some(WideFocusTarget::Roster) => WideFocus::Roster,
                _ => WideFocus::Other,
            },
            roster_focus: self.overlay_focus_handle.clone(),
            seats,
            no_seats: self.snapshot.availability
                == crate::view_model::RosterAvailability::Available
                && self.snapshot.seats.is_empty(),
            screen_loading: self.snapshot.availability
                == crate::view_model::RosterAvailability::Loading,
            root_issue: home.and_then(root_issue_copy),
            needs_you: home.and_then(ProjectHomeModel::exact_visible_needs_you_count),
            inbox: self.inbox_count,
            chat_unread: self.hull_conversation_unread,
            away: self.away.read(cx).footer_state(),
            command_busy: self.project_command_task.is_some(),
            notice: self.project_notice.clone(),
            appearance: self.ui.appearance_override,
            increase_contrast: self.ui.increase_contrast,
            switcher_active: destination == AppDestination::Seats && self.selected_index.is_none(),
        };
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_width(self.sidebar_width, cx);
            sidebar.set_props(props);
        });
    }
}

fn root_issue_copy(home: &ProjectHomeModel) -> Option<(&'static str, &'static str)> {
    Some(match home.root_recovery_issue? {
        ProjectRecoveryIssue::MissingRoot if home.root_recovery_path.is_some() => (
            "Project folder not found",
            "Select the project above to open Project Home and try again.",
        ),
        ProjectRecoveryIssue::MissingRoot => (
            "Project folder not saved",
            "Select the project above to open Project Home for recovery options.",
        ),
        ProjectRecoveryIssue::RootUnavailable => (
            "Project folder unavailable",
            "Select the project above to open Project Home for recovery steps.",
        ),
        ProjectRecoveryIssue::ContextUnavailable => return None,
    })
}
