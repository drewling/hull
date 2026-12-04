use super::{AppDestination, AppShell, WideFocusTarget};
use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
use crate::runtime_data::ProjectRecoveryIssue;
use crate::sidebar::{Active, SeatList, Sidebar, SidebarEvent, SidebarProps, WideFocus};
use crate::toast_stack::{Notice, ToastWindowExt as _};
use gpui::{AppContext as _, Context, Entity, Window};
use hull_core::ProjectId;

struct ArchiveFailureToast;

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
                expected,
                context_focus,
            } => {
                let intent = std::rc::Rc::new(crate::sidebar::ArchiveRetry {
                    project: *id,
                    archived: *archived,
                    expected: *expected,
                });
                let focus = context_focus
                    .as_ref()
                    .filter(|owner| owner.contains_focused(window, cx))
                    .and_then(|_| window.focused(cx));
                self.submit_archive_project(intent, focus, window, cx);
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
            SidebarEvent::ProjectLifecycleChanged(projects) => {
                if self
                    .archive_retry
                    .as_ref()
                    .is_some_and(|intent| projects.contains(&intent.project))
                {
                    self.archive_retry = None;
                    self.archive_retry_visible = false;
                    window.remove_toast::<ArchiveFailureToast>(cx);
                }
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

    fn submit_archive_project(
        &mut self,
        intent: std::rc::Rc<crate::sidebar::ArchiveRetry>,
        focus: Option<gpui::FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            return;
        }
        window.remove_toast::<ArchiveFailureToast>(cx);
        let intent = std::rc::Rc::new((*intent).clone());
        self.archive_retry = Some(intent.clone());
        self.archive_retry_visible = false;
        self.project_notice = None;
        let Some(data) = self.host_runtime_data() else {
            self.show_archive_failure(intent, window, cx);
            return;
        };
        let project = intent.project;
        let expected = intent.expected;
        let archived = intent.archived;
        let window_handle = self.window_handle;
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .archive_project_if(project, expected, archived)
                        .await
                })
                .await;
            if matches!(result, Ok(hull_runtime::ArchiveProjectOutcome::Applied))
                && let Some(focus) = focus
            {
                cx.update_window(window_handle, |_, window, app| {
                    if focus.is_focused(window) {
                        this.update(app, |shell, cx| {
                            shell.sidebar_toggle_focus.focus(window, cx)
                        })
                        .ok();
                    }
                })
                .ok();
            }
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |shell, cx| {
                    shell.finish_archive_project(&intent, result.ok(), window, cx);
                })
                .ok();
            })
            .ok();
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    fn show_archive_failure(
        &mut self,
        intent: std::rc::Rc<crate::sidebar::ArchiveRetry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.archive_retry_visible = true;
        let retry_shell = cx.weak_entity();
        let dismiss_shell = retry_shell.clone();
        let dismiss_intent = intent.clone();
        window.push_toast(
            Notice::error()
                .id::<ArchiveFailureToast>()
                .message("Could not save project changes.")
                .persistent()
                .with_dismiss("dismiss-archive-project-error")
                .on_dismiss(move |_, cx| {
                    drop(dismiss_shell.update(cx, |shell, cx| {
                        if shell
                            .archive_retry
                            .as_ref()
                            .is_some_and(|current| std::rc::Rc::ptr_eq(current, &dismiss_intent))
                        {
                            shell.archive_retry = None;
                            shell.archive_retry_visible = false;
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, cx| {
                    let shell = retry_shell.clone();
                    let intent = intent.clone();
                    let notification = cx.weak_entity();
                    crate::theme::toast_retry("retry-archive-project-error").on_click(
                        move |_, window, cx| {
                            drop(shell.update(cx, |shell, cx| {
                                if !shell.archive_retry_visible
                                    || shell.project_command_task.is_some()
                                    || !shell.archive_retry.as_ref().is_some_and(|current| {
                                        std::rc::Rc::ptr_eq(current, &intent)
                                    })
                                {
                                    return;
                                }
                                if window.last_input_was_keyboard() {
                                    shell.sidebar_toggle_focus.focus(window, cx);
                                }
                                notification
                                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                                    .ok();
                                shell.submit_archive_project(intent.clone(), None, window, cx);
                            }));
                        },
                    )
                }),
            cx,
        );
        cx.notify();
    }

    fn finish_archive_project(
        &mut self,
        intent: &std::rc::Rc<crate::sidebar::ArchiveRetry>,
        outcome: Option<hull_runtime::ArchiveProjectOutcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_command_task = None;
        if self
            .archive_retry
            .as_ref()
            .is_some_and(|current| std::rc::Rc::ptr_eq(current, intent))
        {
            match outcome {
                Some(hull_runtime::ArchiveProjectOutcome::Applied) => {
                    self.archive_retry = None;
                    self.archive_retry_visible = false;
                    self.request_project_list(cx);
                }
                Some(hull_runtime::ArchiveProjectOutcome::Stale) => {
                    self.archive_retry = None;
                    self.archive_retry_visible = false;
                    self.project_notice =
                        Some("Project changed. Review it and try again.".to_owned());
                    self.request_project_list(cx);
                }
                None => self.show_archive_failure(intent.clone(), window, cx),
            }
        }
        cx.notify();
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
            project_name: selected_project
                .and_then(|project| {
                    self.sidebar
                        .read(cx)
                        .projects()
                        .iter()
                        .find(|item| item.id == project)
                        .map(|item| item.name.clone())
                })
                .or_else(|| self.snapshot.project_name.clone())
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
