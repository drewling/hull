use super::{AppDestination, AppShell, ProjectCommandOutcome, WideFocusTarget};
use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
use crate::runtime_data::ProjectRecoveryIssue;
use crate::sidebar::{Active, SeatList, Sidebar, SidebarEvent, SidebarProps, WideFocus};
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
            SidebarEvent::ArchiveProject {
                id,
                archived,
                keyboard,
                owner,
            } => {
                let (project, archived) = (*id, *archived);
                let focus = (*keyboard && owner.contains_focused(window, cx))
                    .then(|| window.focused(cx))
                    .flatten();
                self.submit_project_command(
                    move |runtime| async move {
                        runtime
                            .archive_project(project, archived)
                            .await
                            .map(|()| ProjectCommandOutcome::Saved)
                    },
                    None,
                    focus,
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
            SidebarEvent::ProjectListLoaded => self.refresh_inbox_count(cx),
            SidebarEvent::ProjectListFailed => {
                self.workspace_inbox_count
                    .update(cx, |count, cx| count.fail(cx));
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
        let data = self.host_runtime_data();
        self.workspace_inbox_count
            .update(cx, |count, cx| match data {
                Some(data) => count.refresh(data, cx),
                None => count.fail(cx),
            });
    }

    /// Hands the sidebar what it draws; runs after every shell state change.
    pub(super) fn sync_sidebar(&mut self, cx: &mut Context<Self>) {
        let selected_project = self
            .runtime_data
            .as_ref()
            .map(super::RuntimeProjectData::project);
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
            root_issue: home
                .filter(|home| {
                    destination != AppDestination::ProjectHome
                        || !home.shows_unavailable_folder_recovery()
                })
                .and_then(root_issue_copy),
            needs_you: home.and_then(ProjectHomeModel::exact_visible_needs_you_count),
            inbox: self.workspace_inbox_count.read(cx).state,
            chat_unread: self
                .hull_conversation
                .as_ref()
                .is_some_and(|view| view.read(cx).has_unread()),
            away: self.away.read(cx).footer_state(),
            command_busy: self.project_command_task.is_some(),
            notice: self
                .project_notice
                .clone()
                .filter(|_| self.rename_project.is_none()),
            switcher_active: destination == AppDestination::Seats && self.selected_index.is_none(),
        };
        self.sidebar
            .update(cx, |sidebar, _| sidebar.set_props(props));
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
