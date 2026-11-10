use super::*;

impl AppShell {
    pub(super) fn request_project_list(&mut self, cx: &mut Context<Self>) {
        self.request_project_page(0, cx);
    }

    pub(super) fn request_more_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(offset) = self.project_list_next_offset {
            self.request_project_page(offset, cx);
        }
    }

    pub(super) fn retry_project_list(&mut self, cx: &mut Context<Self>) {
        if self.project_list_next_offset.is_some() && !self.project_items.is_empty() {
            self.request_more_projects(cx);
        } else {
            self.request_project_list(cx);
        }
    }

    pub(super) fn request_project_page(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.project_list_task.is_some() || self.project_list_refreshing {
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            return;
        };
        self.inbox_count_epoch = self.inbox_count_epoch.wrapping_add(1);
        self.inbox_count = crate::decisions::InboxCountState::Loading;
        self.project_list_loading = true;
        self.project_list_error = false;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data
                .load_project_list_snapshot(offset, PROJECT_PAGE_SIZE)
                .await;
            let _ = this.update(cx, |shell, cx| shell.finish_project_list_load(outcome, cx));
        });
        self.project_list_task = Some(task);
        cx.notify();
    }

    pub(super) fn create_project_from_picker(&mut self, cx: &mut Context<Self>) {
        if self.project_picker_task.is_some() {
            return;
        }
        self.project_notice = None;
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project".into()),
        });
        self.project_picker_task = Some(cx.spawn(async move |this, cx| {
            let response = response.await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_picker_task = None;
                match response {
                    Ok(Ok(Some(paths))) => {
                        if let Some(root) = paths.into_iter().next() {
                            shell.create_project_from_root(root, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!("Could not open folder picker: {error}"),
                            choose_folder: true,
                        });
                    }
                    Err(_) => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: "Folder picker stopped before returning a selection"
                                .to_owned(),
                            choose_folder: true,
                        });
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn create_project_from_root(
        &mut self,
        root: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.project_command_task.is_some() {
            self.portable_import_notice = Some(PortableImportNotice {
                message: "A project change is still in progress. Try opening this folder again when it finishes.".to_owned(),
                choose_folder: false,
            });
            cx.notify();
            return;
        }
        let Some(data) = self.host_runtime_data() else {
            self.portable_import_notice = Some(PortableImportNotice {
                message: "Hull is not connected".to_owned(),
                choose_folder: false,
            });
            cx.notify();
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
        self.portable_import_notice = None;
        self.project_notice = None;
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.import_project_folder(root.clone()).await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match outcome {
                    PortableProjectFolderOutcome::NotDefined => {
                        let (command, selection) = project_creation_from_root(root);
                        shell.submit_project_command(command, Some(selection), cx);
                    }
                    PortableProjectFolderOutcome::Imported(import) => {
                        shell.switch_project(import.project, import.name.clone(), cx);
                        shell.request_project_list(cx);
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: if import.created {
                                format!("{} and its team were imported.", import.name)
                            } else {
                                format!("{} is already up to date.", import.name)
                            },
                            choose_folder: false,
                        });
                    }
                    PortableProjectFolderOutcome::InvalidDefinition => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Could not import {folder_name}: its project definition or referenced files are invalid."
                            ),
                            choose_folder: true,
                        });
                    }
                    PortableProjectFolderOutcome::Conflict => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Your local projects and seats are unchanged. {folder_name} conflicts with an existing project definition."
                            ),
                            choose_folder: true,
                        });
                    }
                    PortableProjectFolderOutcome::Unavailable => {
                        shell.portable_import_notice = Some(PortableImportNotice {
                            message: format!(
                                "Could not open {folder_name} right now. Your local projects and seats are unchanged."
                            ),
                            choose_folder: true,
                        });
                    }
                }
                cx.notify();
            });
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
        cx: &mut Context<Self>,
    ) {
        if self
            .runtime_data
            .as_ref()
            .is_some_and(|data| data.project() == project)
        {
            self.set_destination(AppDestination::ProjectHome, cx);
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_entry_load(cx);
            cx.notify();
            return;
        }
        if let Some(data) = self.host_runtime_data() {
            self.reset_project_event_consumer();
            self.runtime_data = Some(data.for_project(project, name));
            self.set_destination(AppDestination::ProjectHome, cx);
            self.selected_index = None;
            self.started_seat_to_select = None;
            self.seat_view_target = None;
            self.request_project_entry_load(cx);
            cx.notify();
        }
    }

    pub(crate) fn open_project_scope(&mut self, scope: hull_core::Scope, cx: &mut Context<Self>) {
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
        self.set_destination(AppDestination::ProjectScope(scope), cx);
        self.selected_index = None;
        self.started_seat_to_select = None;
        self.seat_view_target = None;
        self.request_project_home_load(cx);
        cx.notify();
    }

    pub(super) fn set_appearance_override(
        &mut self,
        appearance: Option<WindowAppearance>,
        cx: &mut Context<Self>,
    ) {
        self.ui.appearance_override = appearance;
        self.apply_theme(cx);
    }

    pub(super) fn apply_theme(&self, cx: &mut Context<Self>) {
        let appearance = self
            .ui
            .appearance_override
            .unwrap_or_else(|| crate::theme::effective_appearance(cx.window_appearance()));
        crate::theme::Theme::set_active(appearance, self.ui.increase_contrast, cx);
    }

    pub(super) fn reset_project_event_consumer(&mut self) {
        self.project_event_generation = self.project_event_generation.wrapping_add(1);
        drop(self.project_event_task.take());
        self.project_event_progress = project_events::ProjectEventProgress::default();
    }

    pub(super) fn rename_project(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.project_items.iter().find(|item| item.id == project) else {
            return;
        };
        let name = item.name.clone();
        self.rename_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
        });
        self.rename_project = Some(project);
        self.project_menu = None;
        cx.notify();
    }

    pub(super) fn commit_project_rename(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.rename_project else {
            return;
        };
        let name = self.rename_input.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.project_notice = Some("Project name cannot be empty".to_owned());
            cx.notify();
            return;
        }
        self.rename_project = None;
        self.submit_project_command(
            RuntimeCommand::RenameProject {
                command_id: CommandId::new(),
                project,
                name: name.trim().to_owned(),
            },
            None,
            cx,
        );
    }

    pub(super) fn submit_project_command(
        &mut self,
        command: RuntimeCommand,
        select_created: Option<(ProjectId, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.host_runtime_data() else {
            self.project_notice = Some("Hull is not connected".to_owned());
            cx.notify();
            return;
        };
        if self.project_command_task.is_some() {
            return;
        }
        self.project_notice = None;
        let task = cx.spawn(async move |this, cx| {
            let result = data.submit_project_command(command).await;
            let _ = this.update(cx, |shell, cx| {
                shell.project_command_task = None;
                match result {
                    Ok(()) => {
                        if let Some((project, name)) = select_created {
                            shell.reset_project_event_consumer();
                            if let Some(data) = shell.host_runtime_data() {
                                shell.runtime_data = Some(data.for_project(project, name));
                            }
                            shell.set_destination(AppDestination::ProjectHome, cx);
                            shell.selected_index = None;
                            shell.seat_view_target = None;
                            shell.request_project_entry_load(cx);
                        }
                        shell.request_project_list(cx);
                    }
                    Err(_) => {
                        shell.project_notice =
                            Some("Could not save project changes. Try again.".to_owned());
                    }
                }
                cx.notify();
            });
        });
        self.project_command_task = Some(task);
        cx.notify();
    }

    pub(super) fn finish_project_list_load(
        &mut self,
        outcome: ProjectListSnapshotLoadOutcome,
        cx: &mut Context<Self>,
    ) {
        self.project_list_loading = false;
        let mut should_refresh_inbox_count = false;
        let mut snapshot_cursor = None;
        if let Ok(snapshot) = outcome.result {
            if outcome.offset == 0 {
                snapshot_cursor = Some(snapshot.cursor);
            }
            let page = snapshot.page;
            if outcome.offset == 0 {
                self.project_items = page.projects;
            } else if outcome.offset == self.project_items.len() {
                self.project_items.extend(page.projects);
            }
            self.project_list_next_offset = page.next_offset;
            self.project_list_error = false;
            should_refresh_inbox_count = outcome.offset == 0;
        } else {
            self.project_list_error = true;
            self.inbox_count = crate::decisions::InboxCountState::Failed;
        }
        drop(self.project_list_task.take());
        if should_refresh_inbox_count {
            self.refresh_inbox_count(cx);
        }
        if let (Some(cursor), Some(data)) = (snapshot_cursor, self.host_runtime_data())
            && self.project_list_event_task.is_none()
        {
            self.start_project_list_event_consumer(data, cursor, cx);
        }
        cx.notify();
    }

    pub(super) fn request_project_load(&mut self, cx: &mut Context<Self>) {
        if self.capture_mode {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            self.snapshot = AppSnapshot::loading("Hull".to_owned());
            self.start_runtime_host(cx);
            return;
        };
        let selection = self.selection_epochs.select(data.project());
        drop(self.capacity_wait_task.take());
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
        self.load_in_flight = true;
        self.snapshot = AppSnapshot::loading(data.project_name().to_owned());
        let task = cx.spawn(async move |this, cx| {
            let outcome = data.load_project(selection).await;
            let _ = this.update(cx, |shell, cx| shell.finish_project_load(outcome, cx));
        });
        self.project_load_task = Some(task);
        cx.notify();
    }

    pub(super) fn finish_project_load(
        &mut self,
        outcome: ProjectLoadOutcome,
        cx: &mut Context<Self>,
    ) {
        self.load_in_flight = false;
        if self.selection_epochs.is_current(outcome.selection) {
            if matches!(outcome.result, Err(ProjectLoadError::Busy)) {
                self.wait_for_read_capacity(outcome.selection, cx);
            } else {
                let previously_selected = self
                    .selected_index
                    .and_then(|index| self.snapshot.seats.get(index))
                    .map(|seat| seat.id.clone());
                self.snapshot =
                    if let Ok(snapshot) = outcome.result {
                        self.runtime_seats.clone_from(&snapshot.seats);
                        AppSnapshot::from_runtime(
                            self.runtime_data.as_ref().map_or_else(
                                || "Hull".to_owned(),
                                |data| data.project_name().to_owned(),
                            ),
                            snapshot,
                        )
                    } else {
                        self.runtime_seats.clear();
                        AppSnapshot::load_error(self.runtime_data.as_ref().map_or_else(
                            || "Hull".to_owned(),
                            |data| data.project_name().to_owned(),
                        ))
                    };
                self.selected_index = selected_seat_position(
                    &self.snapshot.seats,
                    &mut self.started_seat_to_select,
                    previously_selected.as_deref(),
                );
                self.rail_index = self
                    .selected_index
                    .unwrap_or(0)
                    .min(self.snapshot.seats.len().saturating_sub(1));
            }
        }
        drop(self.project_load_task.take());
        cx.notify();
        if self.load_pending {
            self.load_pending = false;
            self.request_project_load(cx);
        }
    }

    pub(super) fn wait_for_read_capacity(
        &mut self,
        selection: ProjectSelection,
        cx: &mut Context<Self>,
    ) {
        if self.capacity_wait_task.is_some() {
            return;
        }
        let Some(data) = self.runtime_data.clone() else {
            return;
        };
        self.capacity_wait_task = Some(cx.spawn(async move |this, cx| {
            let available = data.wait_for_read_capacity().await;
            let _ = this.update(cx, |shell, cx| {
                drop(shell.capacity_wait_task.take());
                if !shell.selection_epochs.is_current(selection) {
                    return;
                }
                if available {
                    shell.start_project_load(selection, cx);
                } else {
                    shell.snapshot = AppSnapshot::load_error("Hull".to_owned());
                    cx.notify();
                }
            });
        }));
    }
}
