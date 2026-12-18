use super::{AppDestination, AppShell, WideFocusTarget};
use crate::dialogs::WindowDialogExt as _;
use crate::project_home::{ProjectHomeModel, ProjectHomeSection};
use crate::runtime_data::ProjectRecoveryIssue;
use crate::sidebar::{Active, SeatList, Sidebar, SidebarEvent, SidebarProps, WideFocus};
use crate::toast_stack::{Notice, ToastWindowExt as _};
use gpui::{AppContext as _, Context, Entity, ParentElement as _, Styled as _, Window};
use gpui_component::WindowExt as _;
use hull_core::ProjectId;

struct ArchiveFailureToast;
struct DeleteFailureToast;
struct DeleteDraftCleanupToast;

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
            SidebarEvent::OpenProjectInstructions(id) | SidebarEvent::OpenProjectSecrets(id) => {
                if let Some(data) = self.host_runtime_data() {
                    let open = if matches!(event, SidebarEvent::OpenProjectSecrets(_)) {
                        super::project_secrets::open
                    } else {
                        super::project_instructions::open
                    };
                    open(data, *id, self.project_name(*id, cx), window, cx);
                }
            }
            SidebarEvent::AddProjectFolder(id) => self.add_project_folder(*id, cx),
            SidebarEvent::RemoveProjectFolder(id, folder) => {
                self.remove_project_folder(*id, folder.clone(), cx);
            }
            SidebarEvent::ArchiveProject {
                id,
                archived,
                expected,
                context_focus,
            } => {
                self.submit_archive_project(
                    *id,
                    *archived,
                    *expected,
                    context_focus.clone(),
                    window,
                    cx,
                );
            }
            SidebarEvent::DeleteProject(id) => self.confirm_delete_project(*id, window, cx),
            SidebarEvent::StopTeam(id) => {
                // The menu only offers this for the open project; a stale menu does nothing.
                if self.runtime_data.as_ref().map(|data| data.project()) == Some(*id) {
                    self.stop_team(window, cx);
                }
            }
            SidebarEvent::LocateProjectFolder(id) => {
                // The menu only offers this for the open project; a stale menu does nothing.
                if self.runtime_data.as_ref().map(|data| data.project()) == Some(*id) {
                    self.locate_project_folder(cx);
                }
            }
            SidebarEvent::OpenRoutines(id) => {
                let current = self.runtime_data.as_ref().map(|data| data.project());
                if current != Some(*id) {
                    let name = self.project_name(*id, cx);
                    self.switch_project(*id, name, false, cx);
                }
                self.open_routines(window, cx);
            }
            SidebarEvent::OpenSeat(id) => self.open_seat(*id, None, window, cx),
            SidebarEvent::OpenHullChat => self.open_hull_conversation(window, cx),
            SidebarEvent::OpenSettings => self.open_settings(window, cx),
            SidebarEvent::ShowAwayBriefing => self.open_away_briefing(window, cx),
            SidebarEvent::ClearAwayBriefing => {
                self.away.update(cx, |view, cx| view.dismiss_briefing(cx));
                if self.destination == AppDestination::AwayBriefing {
                    self.dismiss_away_briefing(window, cx);
                }
            }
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
                    .archive_failed
                    .is_some_and(|project| projects.contains(&project))
                {
                    self.archive_failed = None;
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
        project: ProjectId,
        archived: bool,
        expected: Option<hull_core::Timestamp>,
        focus: Option<gpui::FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            return;
        }
        window.remove_toast::<ArchiveFailureToast>(cx);
        self.archive_failed = None;
        self.project_notice = None;
        let Some(data) = self.host_runtime_data() else {
            self.show_archive_failure(project, archived, expected, window, cx);
            return;
        };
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
                    // The menu has handed focus back to the row by now; the row is about to
                    // reorder or disappear, so keyboard users continue from the navigation.
                    if focus.contains_focused(window, app) {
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
                    shell.finish_archive_project(
                        project,
                        archived,
                        expected,
                        result.ok(),
                        window,
                        cx,
                    );
                })
                .ok();
            })
            .ok();
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    fn confirm_delete_project(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            return;
        }
        let name = self.project_name(project, cx);
        let shell = cx.weak_entity();
        window.open_owned_dialog(cx, move |dialog, _, app| {
            let shell = shell.clone();
            dialog
                .title(format!("Delete {name} from Hull?"))
                .width(gpui::px(crate::components::STANDARD_DIALOG_WIDTH))
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    gpui::div()
                        .text_size(gpui::px(crate::theme::META_SIZE))
                        .line_height(gpui::px(15.0))
                        .child(
                            "Its seats and history will be permanently removed from Hull. The project folder and all its files stay on disk.",
                        ),
                )
                .footer(
                    crate::components::dialog_footer(app)
                        .child(crate::components::dialog_close_action("Cancel", false))
                        .child(
                            crate::components::action_button(
                                "confirm-delete-project",
                                crate::components::ActionVariant::Destructive,
                                crate::components::ActionSize::Default,
                            )
                            .label("Delete from Hull")
                            .on_click(move |_, window, app| {
                                window.close_dialog(app);
                                shell
                                    .update(app, |shell, cx| {
                                        shell.submit_delete_project(project, window, cx)
                                    })
                                    .ok();
                            }),
                        ),
                )
        });
    }

    fn submit_delete_project(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            return;
        }
        window.remove_toast::<DeleteFailureToast>(cx);
        let Some(data) = self.host_runtime_data() else {
            self.show_delete_failure(false, window, cx);
            return;
        };
        let window_handle = self.window_handle;
        self.project_command_task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.delete_project(project).await
                })
                .await;
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |shell, cx| {
                    shell.project_command_task = None;
                    match result {
                        Ok(()) => shell.finish_delete_project(project, window, cx),
                        Err(error) => shell.show_delete_failure(
                            matches!(
                                error,
                                crate::runtime_data::ProjectCommandError::Runtime(
                                    hull_runtime::RuntimeError::ProjectSecretRestoreFailed
                                )
                            ),
                            window,
                            cx,
                        ),
                    }
                })
                .ok();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Leaves the deleted project if it was open, then reloads the project list.
    fn finish_delete_project(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.end_project_terminals(project, cx);
        if let Some(data_dir) = self
            .host_runtime_data()
            .and_then(|data| data.data_dir().map(std::path::Path::to_path_buf))
        {
            let cleanup = cx.background_spawn(async move {
                let path = crate::voice_preferences::preferences_path(Some(&data_dir));
                crate::voice_preferences::remove_project_seat_composer_drafts(
                    &path, &data_dir, project,
                )
            });
            let window_handle = self.window_handle;
            cx.spawn(async move |_, cx| {
                if cleanup.await.is_err() {
                    tracing::warn!(%project, "could not remove deleted project drafts");
                    // The window may already be closed.
                    cx.update_window(window_handle, |_, window, cx| {
                        window.push_toast(
                            Notice::error()
                                .id::<DeleteDraftCleanupToast>()
                                .message(
                                    "Project deleted, but its saved draft could not be removed.",
                                )
                                .with_dismiss("dismiss-delete-project-draft-error"),
                            cx,
                        );
                    })
                    .ok();
                }
            })
            .detach();
        }
        if self.runtime_data.as_ref().map(|data| data.project()) == Some(project) {
            self.reset_project_event_consumer();
            self.runtime_data = None;
            self.project_home = None;
            self.sync_project_home_rows(cx);
            self.snapshot = crate::view_model::SeatRoster::loading("Hull".to_owned());
            self.open_hull_conversation(window, cx);
        }
        self.request_project_list(cx);
        cx.notify();
    }

    fn show_delete_failure(
        &mut self,
        error: Option<&crate::runtime_data::ProjectCommandError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = match error {
            Some(crate::runtime_data::ProjectCommandError::Runtime(error)) => error.to_string(),
            _ => "Could not delete the project.".to_owned(),
        };
        window.push_toast(
            Notice::error()
                .id::<DeleteFailureToast>()
                .message(message)
                .with_dismiss("dismiss-delete-project-error"),
            cx,
        );
        cx.notify();
    }

    fn show_archive_failure(
        &mut self,
        project: ProjectId,
        archived: bool,
        expected: Option<hull_core::Timestamp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.archive_failed = Some(project);
        let retry_shell = cx.weak_entity();
        let dismiss_shell = retry_shell.clone();
        window.push_toast(
            Notice::error()
                .id::<ArchiveFailureToast>()
                .message("Could not save project changes.")
                .with_dismiss("dismiss-archive-project-error")
                .on_dismiss(move |_, cx| {
                    drop(dismiss_shell.update(cx, |shell, cx| {
                        if shell.archive_failed == Some(project) {
                            shell.archive_failed = None;
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, cx| {
                    let shell = retry_shell.clone();
                    let notification = cx.weak_entity();
                    crate::components::toast_retry("retry-archive-project-error").on_click(
                        move |_, window, cx| {
                            drop(shell.update(cx, |shell, cx| {
                                if shell.archive_failed != Some(project)
                                    || shell.project_command_task.is_some()
                                {
                                    return;
                                }
                                if window.last_input_was_keyboard() {
                                    shell.sidebar_toggle_focus.focus(window, cx);
                                }
                                notification
                                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                                    .ok();
                                shell.submit_archive_project(
                                    project, archived, expected, None, window, cx,
                                );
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
        project: ProjectId,
        archived: bool,
        expected: Option<hull_core::Timestamp>,
        outcome: Option<hull_runtime::ArchiveProjectOutcome>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_command_task = None;
        match outcome {
            Some(hull_runtime::ArchiveProjectOutcome::Applied) => {
                if archived {
                    self.end_project_terminals(project, cx);
                }
                self.request_project_list(cx);
            }
            Some(hull_runtime::ArchiveProjectOutcome::Stale) => {
                self.project_notice = Some("Project changed. Review it and try again.".to_owned());
                self.request_project_list(cx);
            }
            None => self.show_archive_failure(project, archived, expected, window, cx),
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
        use crate::view_model::RosterAvailability;
        let seats = match (home.map(|home| &home.seats), self.snapshot.availability) {
            (None | Some(ProjectHomeSection::Loading), _) => SeatList::Loading,
            (Some(ProjectHomeSection::Failed(_)), _) | (_, RosterAvailability::Unavailable) => {
                SeatList::Unavailable
            }
            (_, RosterAvailability::Loading) => SeatList::Loading,
            (Some(ProjectHomeSection::Ready(_)), RosterAvailability::Available) => {
                let unconfirmed = home.is_some_and(|home| {
                    home.folder_issue.is_some() || home.recovery_issue.is_some()
                });
                SeatList::Ready(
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
                        .collect(),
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
            screen_loading: self.snapshot.availability == RosterAvailability::Loading,
            root_issue: home
                .filter(|home| {
                    destination != AppDestination::ProjectHome
                        || !home.shows_unavailable_folder_recovery()
                })
                .and_then(root_issue_copy),
            locate_folder: home.is_some_and(ProjectHomeModel::shows_missing_folder_recovery),
            needs_you: home.and_then(ProjectHomeModel::exact_visible_needs_you_count),
            inbox: self.workspace_inbox_count.read(cx).state,
            chat_unread: self
                .hull_conversation
                .as_ref()
                .is_some_and(|view| view.read(cx).has_unread()),
            away: self.away.read(cx).footer_state(),
            command_busy: self.project_command_task.is_some(),
            stop_team: self.stop_team_state(),
            notice: self
                .project_notice
                .clone()
                .filter(|_| self.rename_project.is_none()),
            switcher_active: destination == AppDestination::Seats && self.selected_index.is_none(),
        };
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_props(props, cx));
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
