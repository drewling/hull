use super::*;
use crate::dialogs::WindowDialogExt as _;
use gpui::Focusable as _;

use crate::toast_stack::ToastWindowExt as _;
use hull_runtime::ProjectFolderAdded;

struct ProjectPickerToast;

pub(super) struct PortableImportToast;

impl AppShell {
    pub(super) fn owns_project_picker_failure(&self, failure: &Rc<()>) -> bool {
        self.project_picker_failure
            .as_ref()
            .is_some_and(|current| Rc::ptr_eq(current, failure))
    }

    pub(super) fn retry_project_picker(
        &mut self,
        failure: &Rc<()>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.owns_project_picker_failure(failure) || self.project_picker_task.is_some() {
            return false;
        }
        self.create_project_from_picker(cx);
        true
    }

    pub(super) fn create_project_from_picker(&mut self, cx: &mut Context<Self>) {
        if self.project_picker_task.is_some() {
            return;
        }
        self.project_notice = None;
        let window_handle = self.window_handle;
        if let Some(superseded) = self.project_picker_failure.take() {
            cx.defer(move |cx| {
                // The picker may have opened from a callback that already borrows the window.
                window_handle
                    .update(cx, |_, window, cx| {
                        let key = ("folder-picker-error", Rc::as_ptr(&superseded) as usize);
                        window.remove_toast1::<ProjectPickerToast>(key, cx);
                    })
                    .ok();
            });
        }
        #[cfg(not(feature = "offscreen-capture"))]
        let picker_error = false;
        #[cfg(feature = "offscreen-capture")]
        let picker_error = self.runtime_data.is_none()
            && cx
                .try_global::<crate::offscreen_capture::CaptureScenario>()
                .is_some_and(|scenario| scenario.project_picker_error)
            && self
                .runtime_data_dir
                .as_deref()
                .is_some_and(crate::offscreen_capture::is_marked_scratch);
        let response = (!picker_error).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Add project".into()),
            })
        });
        self.project_picker_task = Some(cx.spawn(async move |this, cx| {
            let response = match response {
                Some(response) => response.await.ok().and_then(Result::ok),
                None => None,
            };
            // The picker can outlive the window or a navigation away from Hull.
            cx.update_window(window_handle, |_, window, cx| {
                let failure = response.is_none().then(|| Rc::new(()));
                if let Some(displayed) = failure.clone() {
                    let retry = this.clone();
                    let dismiss = this.clone();
                    let dismissed = displayed.clone();
                    let key = Rc::as_ptr(&displayed) as usize;
                    window.push_toast(
                        crate::toast_stack::Notice::error()
                            .id1::<ProjectPickerToast>(("folder-picker-error", key))
                            .message("Couldn’t open folder.")
                            .with_dismiss("folder-picker-error-dismiss")
                            .on_dismiss(move |_, cx| {
                                dismiss
                                    .update(cx, |shell, cx| {
                                        if shell.owns_project_picker_failure(&dismissed) {
                                            shell.project_picker_failure = None;
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                            })
                            .action(move |_, cx| {
                                let retry = retry.clone();
                                let notice = cx.weak_entity();
                                let failure = displayed.clone();
                                crate::components::toast_retry(("retry-folder-picker", key))
                                    .on_click(move |_, window, cx| {
                                        if retry
                                            .update(cx, |shell, cx| {
                                                shell.retry_project_picker(&failure, cx)
                                            })
                                            .unwrap_or(false)
                                        {
                                            notice
                                                .update(cx, |notice, cx| notice.dismiss(window, cx))
                                                .ok();
                                        }
                                    })
                            }),
                        cx,
                    );
                }
                this.update(cx, |shell, cx| {
                    shell.project_picker_task = None;
                    shell.project_picker_failure = failure;
                    if let Some(Some(paths)) = response
                        && let Some(root) = paths.into_iter().next()
                    {
                        shell.create_project_from_root(root, cx);
                    }
                    cx.notify();
                    if shell.destination == AppDestination::HullConversation
                        && let Some(chat) = &shell.hull_conversation
                    {
                        chat.update(cx, |chat, cx| chat.focus_composer(window, cx));
                    }
                })
                .ok();
            })
            .ok();
        }));
    }

    /// Shows the outcome of opening a folder as a project in the shared toast.
    fn push_import_toast(
        &self,
        toast: crate::toast_stack::Notice,
        message: impl Into<gpui::SharedString>,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        let window = self.window_handle;
        // Folder opening can start inside a callback that already borrows the window.
        cx.defer(move |cx| {
            // The window may have closed before this deferred update.
            window
                .update(cx, |_, window, cx| {
                    window.push_toast(
                        toast
                            .id1::<PortableImportToast>(message.clone())
                            .message(message)
                            .with_dismiss("portable-import-dismiss"),
                        cx,
                    );
                })
                .ok();
        });
    }

    fn choose_another_folder(&self, cx: &Context<Self>) -> crate::toast_stack::Notice {
        let shell = cx.weak_entity();
        crate::toast_stack::Notice::error().action(move |_, cx| {
            let shell = shell.clone();
            let notice = cx.weak_entity();
            crate::components::action_button(
                "portable-import-choose-folder",
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Default,
            )
            .label("Choose another folder")
            .flex_shrink_0()
            .on_click(move |_, window, cx| {
                shell
                    .update(cx, |shell, cx| shell.create_project_from_picker(cx))
                    .ok();
                notice
                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                    .ok();
            })
        })
    }

    pub(super) fn create_project_from_root(
        &mut self,
        root: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            self.push_import_toast(
                crate::toast_stack::Notice::default(),
                "A project change is still running. Try again shortly.",
                cx,
            );
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            self.push_import_toast(
                crate::toast_stack::Notice::error(),
                "Hull is not connected",
                cx,
            );
            return;
        };
        let folder_name = root
            .file_name()
            .map(|name| name.to_string_lossy())
            .map(|name| {
                name.chars()
                    .filter(|ch| !ch.is_control())
                    .collect::<String>()
            })
            .map(|name| Self::compact_folder_name(&name))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "selected folder".to_owned());
        self.project_notice = None;
        let preserve_hull = self.destination == AppDestination::HullConversation;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.add_folder_as_project(root).await;
            // The view or window may already be closed.
            this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match outcome {
                    PortableProjectFolderOutcome::Added(ProjectFolderAdded::Imported(import)) => {
                        shell.switch_project(
                            import.project,
                            import.name.clone(),
                            preserve_hull,
                            cx,
                        );
                        shell.request_project_list(cx);
                        let message = if import.created {
                            format!("Imported {} and its team.", import.name)
                        } else {
                            format!("{} is already up to date.", import.name)
                        };
                        shell.push_import_toast(crate::toast_stack::Notice::default(), message, cx);
                    }
                    PortableProjectFolderOutcome::Added(ProjectFolderAdded::Created {
                        project,
                        name,
                    }) => shell.submit_project_command(
                        move |_| async move { Ok(ProjectCommandOutcome::Created(project)) },
                        Some((name, preserve_hull)),
                        None,
                        cx,
                    ),
                    PortableProjectFolderOutcome::Added(ProjectFolderAdded::AlreadyExists(
                        project,
                    )) => shell.submit_project_command(
                        move |_| async move { Ok(ProjectCommandOutcome::AlreadyExists(project)) },
                        Some((folder_name, preserve_hull)),
                        None,
                        cx,
                    ),
                    PortableProjectFolderOutcome::InvalidDefinition => {
                        shell.push_import_toast(
                            shell.choose_another_folder(cx),
                            format!("{folder_name} has an invalid project definition."),
                            cx,
                        );
                    }
                    PortableProjectFolderOutcome::Conflict => {
                        shell.push_import_toast(
                            shell.choose_another_folder(cx),
                            format!("{folder_name} conflicts with an existing project."),
                            cx,
                        );
                    }
                    PortableProjectFolderOutcome::Unavailable => {
                        shell.push_import_toast(
                            shell.choose_another_folder(cx),
                            format!("Couldn’t open {folder_name}. Nothing changed."),
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    pub(super) fn compact_folder_name(name: &str) -> String {
        let characters = name.chars().collect::<Vec<_>>();
        if characters.len() <= 36 {
            return name.to_owned();
        }
        let prefix = characters.iter().take(16).collect::<String>();
        let suffix = characters.iter().rev().take(16).rev().collect::<String>();
        format!("{prefix}…{suffix}")
    }

    pub(super) fn switch_project(
        &mut self,
        project: ProjectId,
        name: String,
        preserve_hull: bool,
        cx: &mut Context<Self>,
    ) {
        self.pending_inbox_seat = None;
        self.pending_lead_chat = None;
        self.retain_pending_palette_draft(cx);
        self.pending_lead_command = None;
        let keep_hull = preserve_hull && self.destination == AppDestination::HullConversation;
        if self
            .runtime_data
            .as_ref()
            .is_some_and(|data| data.project() == project)
        {
            if !keep_hull {
                self.set_destination(AppDestination::ProjectHome, cx);
            }
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.request_project_entry_load(cx);
            cx.notify();
            return;
        }
        if let Some(data) = self.host_runtime_data() {
            self.reset_project_event_consumer();
            self.runtime_data = Some(data.for_project(project, name));
            if !keep_hull {
                self.set_destination(AppDestination::ProjectHome, cx);
            }
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.request_project_entry_load(cx);
            cx.notify();
        }
    }

    /// Opens a mission or slice and moves focus into the page, so Tab starts at Back
    /// rather than on the row that opened it, which is no longer drawn.
    pub(super) fn return_to_scope(
        &mut self,
        scope: hull_core::Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project_scope(scope, window, cx);
        if self.destination != AppDestination::ProjectScope(scope) {
            self.show_project_home(cx);
            self.main_content_focus.focus(window, cx);
        }
    }

    pub(crate) fn open_project_scope(
        &mut self,
        scope: hull_core::Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope_is_present = self.project_home.as_ref().is_some_and(|home| {
            home.project == scope.project()
                && matches!(
                    &home.mission_tree,
                    crate::project_home::ProjectHomeSection::Ready(snapshot)
                        if crate::project_home::scope_is_in_mission_snapshot(scope, snapshot)
                )
        });
        if !scope_is_present
            || self
                .runtime_data
                .as_ref()
                .is_none_or(|data| data.project() != scope.project())
        {
            return;
        }
        if let Some(results) = &self.completed_results {
            results.update(cx, |results, cx| results.set_scope(scope, cx));
        }
        self.set_destination(AppDestination::ProjectScope(scope), cx);
        self.selected_index = None;
        self.started_seat_to_select = None;
        self.request_project_home_load(cx);
        self.main_content_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn apply_theme(&self, cx: &mut Context<Self>) {
        crate::theme::Theme::set_active(
            self.ui
                .appearance_override
                .unwrap_or_else(|| crate::theme::effective_appearance(cx.window_appearance(), cx)),
            self.ui.increase_contrast,
            cx,
        );
    }

    pub(super) fn reset_project_event_consumer(&mut self) {
        drop(self.project_home_task.take());
    }

    /// Asks for an existing folder and adds it to the project; cancelling changes nothing.
    pub(super) fn add_project_folder(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        if self.project_command_task.is_some() || self.project_picker_task.is_some() {
            return;
        }
        let project_name = self.project_name(project, cx);
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add Folder".into()),
        });
        self.project_picker_task = Some(cx.spawn(async move |this, cx| {
            let picked = match response.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Ok(None)) | Err(_) => Ok(None),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "folder picker failed");
                    Err(())
                }
            };
            // The window may close while the picker is open.
            this.update(cx, |shell, cx| {
                shell.project_picker_task = None;
                let folder = match picked {
                    Ok(Some(folder)) => folder,
                    Ok(None) => return,
                    Err(()) => {
                        shell.push_import_toast(
                            crate::toast_stack::Notice::error(),
                            "Couldn’t open the folder picker. Try Add Folder again.",
                            cx,
                        );
                        return;
                    }
                };
                shell.submit_project_command(
                    move |runtime| async move {
                        Ok(match runtime.add_project_folder(project, folder).await {
                            Ok(added) => ProjectCommandOutcome::FolderChanged {
                                project,
                                message: format!("Added {} to {project_name}.", added.name),
                                view: true,
                            },
                            Err(error) => {
                                tracing::warn!(%error, "could not add the project folder");
                                ProjectCommandOutcome::FolderFailed(match error.store_error_kind() {
                                    Some(hull_runtime::RuntimeStoreErrorKind::ProjectFolderNameTaken) => format!(
                                        "{project_name} already has a folder with that name."
                                    ),
                                    _ => format!(
                                        "Couldn’t add that folder to {project_name}. Check that it exists, then try again."
                                    ),
                                })
                            }
                        })
                    },
                    None,
                    None,
                    cx,
                );
            })
            .ok();
        }));
    }

    /// Removes an added folder from the project. Its files stay on disk.
    pub(super) fn remove_project_folder(
        &mut self,
        project: ProjectId,
        folder: hull_core::ProjectFolder,
        cx: &mut Context<Self>,
    ) {
        let project_name = self.project_name(project, cx);
        self.submit_project_command(
            move |runtime| async move {
                let name = folder.name;
                Ok(match runtime.remove_project_folder(project, name.clone()).await {
                    Ok(()) => ProjectCommandOutcome::FolderChanged {
                        project,
                        message: format!("Removed {name} from {project_name}. Its files stay on disk."),
                        view: false,
                    },
                    Err(error) => {
                        tracing::warn!(%error, "could not remove the project folder");
                        ProjectCommandOutcome::FolderFailed(format!(
                            "Couldn’t remove {name} from {project_name}. It’s still listed. Try again."
                        ))
                    }
                })
            },
            None,
            None,
            cx,
        );
    }

    /// The toast after a folder change: a button to open the project when `view` is set.
    fn folder_changed_notice(
        project: ProjectId,
        view: bool,
        cx: &Context<Self>,
    ) -> crate::toast_stack::Notice {
        let shell = cx.weak_entity();
        let notice = crate::toast_stack::Notice::default();
        if !view {
            return notice;
        }
        notice.action(move |_, cx| {
            let shell = shell.clone();
            let notice = cx.weak_entity();
            crate::components::action_button(
                "project-folder-view",
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Default,
            )
            .label("View")
            .flex_shrink_0()
            .on_click(move |_, window, cx| {
                shell
                    .update(cx, |shell, cx| {
                        let name = shell.project_name(project, cx);
                        shell.switch_project(project, name, false, cx);
                    })
                    .ok();
                notice
                    .update(cx, |notice, cx| notice.dismiss(window, cx))
                    .ok();
            })
        })
    }

    pub(super) fn rename_project(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() || self.rename_dialog.is_some() {
            return;
        }
        let name = self.project_name(project, cx);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.rename_project = Some(project);
        self.project_notice = None;
        let intent = Rc::new(());
        let owner = super::project_rename::open_project_rename(
            cx.weak_entity(),
            project,
            intent.clone(),
            window,
            cx,
        );
        self.rename_dialog = Some((owner.clone(), intent.clone()));
        cx.on_next_frame(window, move |this, window, cx| {
            if this.rename_project == Some(project)
                && this
                    .rename_dialog
                    .as_ref()
                    .is_some_and(|(_, live)| Rc::ptr_eq(live, &intent))
                && owner.is_focused(window)
            {
                let input_focus = this.rename_input.read(cx).focus_handle(cx);
                input_focus.focus(window, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn cancel_project_rename(
        &mut self,
        project: ProjectId,
        intent: &Rc<()>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::FocusHandle> {
        if self.project_command_task.is_some()
            || self.rename_project != Some(project)
            || !self
                .rename_dialog
                .as_ref()
                .is_some_and(|(_, live)| Rc::ptr_eq(live, intent))
        {
            return None;
        }
        self.rename_project = None;
        self.project_notice = None;
        self.clear_project_rename_failure(cx);
        cx.notify();
        self.rename_dialog.take().map(|(owner, _)| owner)
    }

    pub(super) fn save_project_rename(
        &mut self,
        project: ProjectId,
        intent: &Rc<()>,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some()
            || self.rename_project != Some(project)
            || !self
                .rename_dialog
                .as_ref()
                .is_some_and(|(_, live)| Rc::ptr_eq(live, intent))
        {
            return;
        }
        let name = self.rename_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.project_notice = None;
        self.clear_project_rename_failure(cx);
        self.submit_project_command(
            move |runtime| async move {
                runtime
                    .rename_project(project, name)
                    .await
                    .map(|()| ProjectCommandOutcome::Saved)
            },
            None,
            None,
            cx,
        );
    }

    pub(super) fn submit_project_command<F, Fut>(
        &mut self,
        operation: F,
        select_created: Option<(String, bool)>,
        focus_after_save: Option<gpui::FocusHandle>,
        cx: &mut Context<Self>,
    ) where
        F: FnOnce(hull_runtime::Runtime) -> Fut + 'static,
        Fut: std::future::Future<Output = Result<ProjectCommandOutcome, hull_runtime::RuntimeError>>
            + Send
            + 'static,
    {
        let Some(data) = self.host_runtime_data() else {
            if self.rename_project.is_some() {
                self.show_project_rename_failure(cx);
            } else {
                self.project_notice = Some("Hull is not connected".to_owned());
            }
            cx.notify();
            return;
        };
        if self.project_command_task.is_some() {
            return;
        }
        self.project_notice = None;
        let window_handle = self.window_handle;
        let task = cx.spawn(async move |this, cx| {
            let result = data.submit_project_command(operation).await;
            // The window can close while the project command runs.
            if matches!(result, Ok(ProjectCommandOutcome::Saved))
                && let Some(focus) = focus_after_save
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
            let mut rename_owner = None;
            this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match result {
                    Ok(ProjectCommandOutcome::Created(project)) => {
                        if let Some((name, preserve_hull)) = select_created {
                            shell.reset_project_event_consumer();
                            if let Some(data) = shell.host_runtime_data() {
                                shell.runtime_data = Some(data.for_project(project, name));
                            }
                            if !preserve_hull
                                || shell.destination != AppDestination::HullConversation
                            {
                                shell.set_destination(AppDestination::ProjectHome, cx);
                            }
                            shell.selected_index = None;
                            shell.request_project_entry_load(cx);
                        }
                        shell.request_project_list(cx);
                    }
                    Ok(ProjectCommandOutcome::AlreadyExists(existing_project)) => {
                        if let Some((requested_name, preserve_hull)) = select_created {
                            let existing_name = shell.project_name(existing_project, cx);
                            let name = if existing_name.is_empty() {
                                requested_name
                            } else {
                                existing_name
                            };
                            shell.switch_project(existing_project, name, preserve_hull, cx);
                            shell.request_project_list(cx);
                            shell.push_import_toast(
                                crate::toast_stack::Notice::default(),
                                "This folder is already open.",
                                cx,
                            );
                        } else {
                            shell.project_notice =
                                Some("Could not save project changes. Try again.".to_owned());
                        }
                    }
                    Ok(ProjectCommandOutcome::FolderChanged {
                        project,
                        message,
                        view,
                    }) => {
                        shell.request_project_list(cx);
                        let notice = Self::folder_changed_notice(project, view, cx);
                        shell.push_import_toast(notice, message, cx);
                    }
                    Ok(ProjectCommandOutcome::FolderFailed(message)) => {
                        shell.push_import_toast(crate::toast_stack::Notice::error(), message, cx);
                    }
                    Ok(ProjectCommandOutcome::Saved) => {
                        if let Some(renamed) = shell.rename_project.take() {
                            // Seat headers read the name from here, so keep it current.
                            let name = shell.rename_input.read(cx).value().trim().to_owned();
                            if shell
                                .runtime_data
                                .as_ref()
                                .is_some_and(|data| data.project() == renamed)
                                && let Some(host) = shell.host_runtime_data()
                            {
                                shell.runtime_data = Some(host.for_project(renamed, name));
                            }
                            shell.project_notice = None;
                            shell.clear_project_rename_failure(cx);
                            rename_owner = shell.rename_dialog.take().map(|(owner, _)| owner);
                        }
                        shell.request_project_list(cx);
                    }
                    Err(_) => {
                        if shell.rename_project.is_some() {
                            shell.show_project_rename_failure(cx);
                        } else {
                            shell.project_notice =
                                Some("Could not save project changes. Try again.".to_owned());
                        }
                    }
                }
                cx.notify();
            })
            .ok();
            if let Some(owner) = rename_owner {
                cx.update_window(window_handle, |_, window, app| {
                    window.close_owned_dialog(&owner, app);
                    // An open seat view shows the project name, so refresh it.
                    this.update(app, |shell, cx| shell.sync_seat_view(window, cx))
                        .ok();
                })
                .ok();
            }
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    pub(super) fn request_project_load(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.runtime_data.clone() else {
            self.snapshot = SeatRoster::loading("Hull".to_owned());
            self.start_runtime_host(cx);
            return;
        };
        let selection = self.selection_epochs.select(data.project());
        if self.load_in_flight {
            self.load_pending = true;
            return;
        }
        self.start_project_load(selection, cx);
    }

    pub(super) fn start_project_load(
        &mut self,
        selection: ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        let window_handle = self.window_handle;
        self.load_in_flight = true;
        self.snapshot = SeatRoster::loading(data.project_name().to_owned());
        self.sync_routines_roster(cx);
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_project(selection).await;
            cx.update_window(window_handle, |_, window, app| {
                this.update(app, |shell, cx| {
                    shell.finish_project_load(outcome, window, cx);
                    shell.sync_seat_view(window, cx);
                })
            })
            .ok();
        });
        self.project_load_task = Some(task);
        cx.notify();
    }

    pub(super) fn finish_project_load(
        &mut self,
        outcome: ProjectLoadOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.load_in_flight = false;
        if self.selection_epochs.is_current(outcome.selection) {
            let previously_selected = self
                .selected_index
                .and_then(|index| self.snapshot.seats.get(index))
                .map(|seat| seat.seat);
            let roster = if let Ok(snapshot) = outcome.result {
                SeatRoster::from_runtime(
                    self.runtime_data
                        .as_ref()
                        .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned()),
                    snapshot,
                )
            } else {
                SeatRoster::load_error(
                    self.runtime_data
                        .as_ref()
                        .map_or_else(|| "Hull".to_owned(), |data| data.project_name().to_owned()),
                )
            };
            self.set_roster(roster, cx);
            self.sync_routines_roster(cx);
            self.selected_index = selected_seat_position(
                &self.snapshot.seats,
                &mut self.started_seat_to_select,
                previously_selected,
            );
            if let Some((project, seat)) = self.pending_inbox_seat.take()
                && self
                    .runtime_data
                    .as_ref()
                    .is_some_and(|data| data.project() == project)
                && self.destination == AppDestination::ProjectHome
            {
                if let Some(index) = self
                    .snapshot
                    .seats
                    .iter()
                    .position(|item| item.project == project && item.seat == seat)
                {
                    self.selected_index = Some(index);
                    self.set_destination(AppDestination::Seats, cx);
                } else {
                    Self::show_seat_notice("Requesting seat unavailable.", window, cx);
                }
            }
            self.rail_index = self
                .selected_index
                .unwrap_or(0)
                .min(self.snapshot.seats.len().saturating_sub(1));
        }
        drop(self.project_load_task.take());
        cx.notify();
        if self.load_pending {
            self.load_pending = false;
            self.request_project_load(cx);
        }
    }
}
