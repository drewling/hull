use gpui::{AppContext as _, Context, ParentElement as _, Window};
use gpui_component::WindowExt as _;
use hull_core::ProjectId;
use hull_runtime::{HostMcpImportAction, HostMcpSummary};
use tokio_util::sync::CancellationToken;

fn saved_refresh_failed(result: &Result<(), crate::runtime_data::ProjectCommandError>) -> bool {
    matches!(
        result,
        Err(crate::runtime_data::ProjectCommandError::Runtime(
            hull_runtime::RuntimeError::McpSavedRefreshFailed
        ))
    )
}

fn refresh_unavailable(result: &Result<(), crate::runtime_data::ProjectCommandError>) -> bool {
    matches!(
        result,
        Err(crate::runtime_data::ProjectCommandError::Runtime(
            hull_runtime::RuntimeError::McpRefreshUnavailable
        ))
    )
}

fn registry_changed(result: &Result<(), crate::runtime_data::ProjectCommandError>) -> bool {
    matches!(
        result,
        Err(crate::runtime_data::ProjectCommandError::Runtime(
            hull_runtime::RuntimeError::McpRegistryChanged
        ))
    )
}

use super::{
    McpSettingsView,
    editor::McpEditor,
    editor_render,
    import::{ImportDraft, ImportRetry},
    import_render,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PendingAction {
    Enable(HostMcpSummary),
    Remove(HostMcpSummary),
}

impl McpSettingsView {
    pub(super) fn close_draft(&mut self, cx: &mut Context<Self>) {
        self.dialog_context.cancel();
        if self.busy {
            self.task.take();
            self.busy = false;
        }
        self.editor = None;
        self.import_draft = None;
        self.error = None;
        cx.notify();
    }

    fn current(&self, item: &HostMcpSummary) -> bool {
        self.servers.as_ref().is_some_and(|servers| {
            servers.iter().any(|server| {
                server.name == item.name
                    && server.revision == item.revision
                    && server.enabled == item.enabled
            })
        })
    }

    pub(super) fn open_editor(
        &mut self,
        item: Option<HostMcpSummary>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.data.is_none() || item.as_ref().is_some_and(|item| !self.current(item))
        {
            return;
        }
        self.dialog_context.cancel();
        self.dialog_context = CancellationToken::new();
        self.error = None;
        self.editor = Some(McpEditor::new(
            item.as_ref(),
            window,
            cx,
            self.dialog_context.clone(),
        ));
        let weak = cx.weak_entity();
        editor_render::open(window, cx, weak);
        cx.notify();
    }

    pub(super) fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.restart_required {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let Ok((name, edit)) = editor.payload(cx) else {
            return;
        };
        let intent = editor.intent.clone();
        let (original, revision) = editor
            .original
            .clone()
            .map_or((None, None), |(name, revision)| {
                (Some(name), Some(revision))
            });
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .save_host_mcp_server(original, name, edit, revision)
                        .await
                })
                .await;
            if context.is_cancelled() || dialog.is_cancelled() {
                return;
            }
            drop(cx.update_window(handle, |_, window, cx| {
                drop(this.update(cx, |view, cx| {
                    view.task = None;
                    view.busy = false;
                    if result.is_ok() || saved_refresh_failed(&result) {
                        let refresh_failed = saved_refresh_failed(&result);
                        let unchanged = view.editor.as_ref().is_some_and(|editor| std::rc::Rc::ptr_eq(&editor.intent, &intent));
                        if unchanged {
                            view.close_draft(cx);
                            window.close_dialog(cx);
                        } else if let Some(editor) = &mut view.editor {
                            editor.stale = true;
                            editor.latest = None;
                            editor.reviewed = false;
                            view.set_error("Previous settings were saved. Review current settings before saving your newer draft.");
                        }
                        if refresh_failed {
                            view.restart_required = true;
                            view.notice = Some("MCP server was saved, but refresh failed. Restart Hull before changing MCP settings.".into());
                        }
                        view.refresh(cx);
                    } else if refresh_unavailable(&result) {
                        view.restart_required = true;
                        view.set_error("MCP server was not saved. Restart Hull before changing MCP settings; your draft is retained here.");
                    } else if registry_changed(&result) {
                        if let Some(editor) = &mut view.editor {
                            editor.stale = true;
                            editor.latest = None;
                            editor.reviewed = false;
                        }
                        view.error = None;
                    } else {
                        view.set_error("Couldn’t save MCP server.");
                    }
                    cx.notify();
                }));
            }));
        }));
        cx.notify();
    }

    pub(super) fn review_editor(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(name) = self
            .editor
            .as_ref()
            .and_then(|editor| editor.original.as_ref())
            .map(|(name, _)| name.clone())
        else {
            return;
        };
        self.busy = true;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(|runtime| async move { runtime.host_mcp_servers().await })
                .await;
            if context.is_cancelled() || dialog.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                view.task = None;
                view.busy = false;
                match result {
                    Ok(servers) => {
                        if let Some(editor) = &mut view.editor {
                            editor.latest =
                                servers.iter().find(|server| server.name == name).cloned();
                            editor.reviewed = true;
                            view.error = None;
                        }
                        view.servers = Some(servers);
                    }
                    Err(_) => view.set_error("Couldn’t read current MCP settings."),
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    pub(super) fn set_enabled(&mut self, item: HostMcpSummary, cx: &mut Context<Self>) {
        if self.busy || self.restart_required || !self.current(&item) {
            return;
        }
        self.run_action(PendingAction::Enable(item), cx);
    }

    pub(super) fn confirm_remove(
        &mut self,
        item: HostMcpSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.restart_required || !self.current(&item) {
            return;
        }
        let context = self.context.clone();
        let weak = cx.weak_entity();
        let label = super::safe_server_name(Some(&item.name));
        let consent = CancellationToken::new();
        window.open_dialog(cx, move |dialog, _, _| {
            let (weak, item, context) = (weak.clone(), item.clone(), context.clone());
            let consent = consent.clone();
            let cancel_consent = consent.clone();
            let close_consent = consent.clone();
            dialog
                .title("Remove MCP server?")
                .on_cancel(move |_, _, _| !cancel_consent.is_cancelled())
                .on_close(move |_, _, _| close_consent.cancel())
                .width(gpui::px(crate::components::STANDARD_DIALOG_WIDTH))
                .child(format!(
                    "Remove {label}? After removal and refresh succeed, new requests will no longer use its tools."
                ))
                .footer(
                    gpui_component::dialog::DialogFooter::new()
                        .child(crate::components::dialog_close_action("Cancel", false))
                        .child(
                            crate::components::action_button(
                                "confirm-remove-mcp",
                                crate::components::ActionVariant::Destructive,
                                crate::components::ActionSize::Default,
                            )
                            .label("Remove")
                            .on_click(move |_, window, app| {
                                let accepted = weak
                                    .update(app, |view, cx| {
                                        if consent.is_cancelled()
                                            || context.is_cancelled()
                                            || view.busy
                                            || view.restart_required
                                            || !view.current(&item)
                                        {
                                            return false;
                                        }
                                        consent.cancel();
                                        view.run_action(PendingAction::Remove(item.clone()), cx);
                                        true
                                    })
                                    .unwrap_or(false);
                                if accepted {
                                    window.close_dialog(app);
                                }
                            }),
                        ),
                )
                .on_ok(|_, _, _| false)
        });
    }

    fn run_action(&mut self, action: PendingAction, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let item = match &action {
            PendingAction::Enable(item) | PendingAction::Remove(item) => item.clone(),
        };
        if self.busy || self.restart_required || !self.current(&item) {
            return;
        }
        self.busy = true;
        self.error = None;
        self.pending_action = None;
        let context = self.context.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let retry = action.clone();
            let result = data
                .submit_project_command(move |runtime| async move {
                    match action {
                        PendingAction::Enable(item) => {
                            runtime
                                .set_host_mcp_enabled(item.name, !item.enabled, item.revision)
                                .await
                        }
                        PendingAction::Remove(item) => {
                            runtime
                                .remove_host_mcp_server(item.name, item.revision)
                                .await
                        }
                    }
                })
                .await;
            if context.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                view.task = None;
                view.busy = false;
                if result.is_ok() || saved_refresh_failed(&result) {
                    if saved_refresh_failed(&result) {
                        view.restart_required = true;
                        view.notice = Some("MCP settings were saved, but refresh failed. Restart Hull before changing MCP settings.".into());
                    }
                    view.refresh(cx);
                } else if refresh_unavailable(&result) {
                    view.restart_required = true;
                    view.notice = Some("MCP settings were not changed. Restart Hull before changing MCP settings.".into());
                    view.refresh(cx);
                } else if registry_changed(&result) {
                    view.notice = Some(
                        "MCP settings changed. Review the current server before trying again."
                            .into(),
                    );
                    view.refresh(cx);
                } else {
                    view.set_error("Couldn’t update MCP server.");
                    view.pending_action = Some(retry);
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    pub(super) fn retry_action(&mut self, cx: &mut Context<Self>) {
        if let Some(action) = self.pending_action.clone() {
            self.run_action(action, cx);
        } else {
            self.refresh(cx);
        }
    }

    pub(super) fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.data.is_none() {
            return;
        }
        self.dialog_context.cancel();
        self.dialog_context = CancellationToken::new();
        self.error = None;
        self.import_result.clear();
        self.import_draft = Some(ImportDraft::new());
        self.load_import_projects(cx);
        let weak = cx.weak_entity();
        import_render::open(window, cx, weak);
        cx.notify();
    }

    pub(super) fn load_import_projects(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(draft) = &self.import_draft else {
            return;
        };
        let offset = draft.next_offset.unwrap_or(0);
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_projects(offset, 100).await;
            if context.is_cancelled() || dialog.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                view.task = None;
                view.busy = false;
                if let Some(draft) = &mut view.import_draft {
                    match result {
                        Ok(page) => {
                            draft.projects.extend(page.projects);
                            draft.next_offset = page.next_offset;
                            draft.retry = None;
                        }
                        Err(_) => {
                            draft.retry = Some(ImportRetry::Projects);
                            view.set_error("Couldn’t load projects.");
                        }
                    }
                }
                cx.notify();
            }));
        }));
        cx.notify();
    }

    pub(super) fn preview_import(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(name) = self
            .import_draft
            .as_ref()
            .and_then(|draft| draft.projects.iter().find(|item| item.id == project))
            .map(|item| item.name.clone())
        else {
            return;
        };
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.preview_project_mcp_import(project).await
                })
                .await;
            if context.is_cancelled() || dialog.is_cancelled() {
                return;
            }
            drop(cx.update_window(handle, |_, window, cx| {
                drop(this.update(cx, |view, cx| {
                    view.task = None;
                    view.busy = false;
                    if let Some(mut draft) = view.import_draft.take() {
                        match result {
                            Ok(preview) => {
                                draft.source_name = Some(name);
                                draft.source_project = Some(project);
                                draft.set_preview(preview, window, cx, view.dialog_context.clone());
                            }
                            Err(_) => {
                                draft.retry = Some(ImportRetry::Preview(project));
                                view.set_error("Couldn’t preview MCP servers.");
                            }
                        }
                        view.import_draft = Some(draft);
                    }
                    cx.notify();
                }));
            }));
        }));
        cx.notify();
    }

    pub(super) fn retry_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.import_draft.as_ref().and_then(|draft| draft.retry) {
            Some(ImportRetry::Projects) => self.load_import_projects(cx),
            Some(ImportRetry::Preview(project)) => self.preview_import(project, window, cx),
            None => {}
        }
    }

    pub(super) fn confirm_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.restart_required {
            return;
        }
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(draft) = &mut self.import_draft else {
            return;
        };
        if draft.preview_expired {
            return;
        }
        let Some(decisions) = draft.decisions(cx) else {
            return;
        };
        if !decisions
            .iter()
            .any(|decision| !matches!(decision.action, HostMcpImportAction::Skip))
        {
            return;
        }
        if !draft.confirm_replace
            && decisions
                .iter()
                .any(|decision| matches!(decision.action, HostMcpImportAction::Replace))
        {
            draft.confirm_replace = true;
            cx.notify();
            return;
        }
        let Some(token) = draft.preview.as_ref().map(|preview| preview.token.clone()) else {
            return;
        };
        let results = decisions
            .iter()
            .map(|decision| {
                let source = super::safe_server_name(Some(&decision.source_name));
                match &decision.action {
                    HostMcpImportAction::Skip => format!("{source}: skipped"),
                    HostMcpImportAction::Import => format!("{source}: imported"),
                    HostMcpImportAction::Rename(name) => format!(
                        "{source}: imported as {}",
                        super::safe_server_name(Some(name))
                    ),
                    HostMcpImportAction::Replace => format!("{source}: replaced"),
                }
            })
            .collect();
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.confirm_project_mcp_import(token, decisions).await
                })
                .await;
            if context.is_cancelled() || dialog.is_cancelled() {
                return;
            }
            drop(cx.update_window(handle, |_, window, cx| {
                drop(this.update(cx, |view, cx| {
                    view.task = None;
                    view.busy = false;
                    if result.is_ok() || saved_refresh_failed(&result) {
                        let refresh_failed = saved_refresh_failed(&result);
                        view.close_draft(cx);
                        view.import_result = results;
                        if refresh_failed { view.restart_required = true; view.notice = Some("MCP servers were imported, but refresh failed. Restart Hull before changing MCP settings.".into()); }
                        window.close_dialog(cx);
                        view.refresh(cx);
                    } else if refresh_unavailable(&result) {
                        view.restart_required = true;
                        if let Some(draft) = &mut view.import_draft { draft.preview_expired = true; draft.retry = None; }
                        view.set_error("MCP servers were not imported. Restart Hull before changing MCP settings; choices will need a new preview.");
                    } else {
                        if let Some(draft) = &mut view.import_draft {
                            draft.preview_expired = true;
                            draft.retry = draft.source_project.map(ImportRetry::Preview);
                        }
                        view.set_error("Couldn’t import MCP servers. Retry for a fresh preview; choices will reset.");
                    }
                    cx.notify();
                }));
            }));
        }));
        cx.notify();
    }
}
