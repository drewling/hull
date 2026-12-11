use crate::dialogs::WindowDialogExt as _;
use crate::theme::{ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE};
use gpui::{AppContext as _, Context, ParentElement as _, Styled as _, Window, div, px};
use gpui_component::WindowExt as _;
use hull_runtime::{HostMcpSummary, HostMcpTestFailure, HostMcpTestResult};
use tokio_util::sync::CancellationToken;

#[cfg(unix)]
pub(super) fn prepare_mcp_json(path: &std::path::Path) -> std::io::Result<()> {
    use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(mut file) => file.write_all(b"{\"mcpServers\": {}}\n"),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if std::fs::symlink_metadata(path)?.is_file() {
                Ok(())
            } else {
                Err(std::io::Error::other(
                    "MCP configuration is not a regular file",
                ))
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(not(unix))]
pub(super) fn prepare_mcp_json(_path: &std::path::Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Private MCP configuration editing is unavailable on this platform",
    ))
}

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

/// What Test last found for one server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TestOutcome {
    pub(super) line: String,
    pub(super) failed: bool,
    pub(super) needs_sign_in: bool,
}

fn test_line(
    result: &Result<HostMcpTestResult, crate::runtime_data::ProjectCommandError>,
) -> TestOutcome {
    use HostMcpTestFailure::{
        CommandNotFound, CouldNotConnect, InvalidConfig, NeedsSignIn, NoValidTools, TimedOut,
    };
    let failure = match result {
        Ok(HostMcpTestResult::Connected(tools)) => {
            let names = tools
                .iter()
                .map(|tool| super::strip_unsafe(tool))
                .collect::<Vec<_>>()
                .join(", ");
            let count = tools.len();
            let noun = if count == 1 { "tool" } else { "tools" };
            return TestOutcome {
                line: format!("Connected · {count} {noun}: {names}"),
                failed: false,
                needs_sign_in: false,
            };
        }
        Ok(HostMcpTestResult::Failed(NeedsSignIn)) => "Sign in needed. Use Sign in.".to_owned(),
        Ok(HostMcpTestResult::Failed(CommandNotFound(command))) => format!(
            "Command not found: {}. Install it or fix the command.",
            super::safe_server_name(Some(command))
        ),
        Ok(HostMcpTestResult::Failed(InvalidConfig)) => {
            "Configuration is invalid. Fix it in mcp.json.".to_owned()
        }
        Ok(HostMcpTestResult::Failed(TimedOut)) => {
            "The server didn’t answer in 20 seconds.".to_owned()
        }
        Ok(HostMcpTestResult::Failed(CouldNotConnect)) => {
            "Couldn’t connect. Check the command or URL.".to_owned()
        }
        Ok(HostMcpTestResult::Failed(NoValidTools)) => {
            "Connected, but the server listed no usable tools.".to_owned()
        }
        Err(_) => "Couldn’t test this server.".to_owned(),
    };
    TestOutcome {
        line: failure,
        failed: true,
        needs_sign_in: matches!(result, Ok(HostMcpTestResult::Failed(NeedsSignIn))),
    }
}

use super::{McpSettingsView, editor::McpEditor, editor_render};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum PendingAction {
    Enable(HostMcpSummary),
    Remove(HostMcpSummary),
}

impl McpSettingsView {
    pub(super) fn edit_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self
            .data
            .as_ref()
            .and_then(|data| data.data_dir())
            .map(|root| root.join("mcp.json"))
        else {
            return;
        };
        let Some(label) = path.to_str() else {
            return;
        };
        if !path.is_absolute() || crate::transcript::without_control_and_bidi(label) != label {
            return;
        }
        let response = window.prompt(
            gpui::PromptLevel::Info,
            "Open MCP configuration in its default app?",
            Some(label),
            &[
                gpui::PromptButton::cancel("Cancel"),
                gpui::PromptButton::new("Open"),
            ],
            cx,
        );
        let context = self.context.clone();
        cx.spawn(async move |this, cx| {
            if response.await != Ok(1) || context.is_cancelled() {
                return;
            }
            let file_path = path.clone();
            let result = cx
                .background_spawn(async move { prepare_mcp_json(&file_path) })
                .await;
            if context.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| match result {
                Ok(()) => cx.open_with_system(&path),
                Err(_) => {
                    view.set_error("Couldn’t open MCP configuration.");
                    cx.notify();
                }
            }));
        })
        .detach();
    }

    pub(super) fn close_draft(&mut self, cx: &mut Context<Self>) {
        self.dialog_context.cancel();
        if self.busy {
            self.task.take();
            self.busy = false;
        }
        self.editor = None;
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

    pub(in crate::settings_view) fn open_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cwd) = self
            .data
            .as_ref()
            .and_then(|data| data.data_dir())
            .map(std::path::Path::to_path_buf)
        else {
            return;
        };
        if self.busy {
            return;
        }
        self.dialog_context.cancel();
        self.dialog_context = CancellationToken::new();
        self.error = None;
        self.editor = Some(McpEditor::new(cwd, window, cx, self.dialog_context.clone()));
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

        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        let dialog = self.dialog_context.clone();
        let handle = window.window_handle();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime
                        .save_host_mcp_server(None, name, edit, None)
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
                            // The dialog reads the draft while it leaves, so clear it after.
                            let weak = cx.weak_entity();
                            window.close_dialog_then(cx, move |_, cx| {
                                weak.update(cx, |view, cx| view.close_draft(cx)).ok();
                            });
                        } else {
                            view.set_error("The earlier draft was saved. Review your new draft before adding another server.");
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
                        view.set_error("MCP settings changed. Review the server name and try again.");
                    } else {
                        view.set_error("Couldn’t save MCP server.");
                    }
                    cx.notify();
                }));
            }));
        }));
        cx.notify();
    }

    pub(super) fn set_enabled(&mut self, item: HostMcpSummary, cx: &mut Context<Self>) {
        if self.busy || self.restart_required || self.testing.is_some() || !self.current(&item) {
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
        if self.busy || self.restart_required || self.testing.is_some() || !self.current(&item) {
            return;
        }
        let context = self.context.clone();
        let weak = cx.weak_entity();
        let label = super::safe_server_name(Some(&item.name));
        let consent = CancellationToken::new();
        window.open_owned_dialog(cx, move |dialog, _, app| {
            let (weak, item, context) = (weak.clone(), item.clone(), context.clone());
            let consent = consent.clone();
            let cancel_consent = consent.clone();
            let close_consent = consent.clone();
            dialog
                .title("Remove MCP server?")
                .on_cancel(move |_, _, _| !cancel_consent.is_cancelled())
                .on_close(move |_, _, _| close_consent.cancel())
                .width(gpui::px(crate::components::STANDARD_DIALOG_WIDTH))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(BODY_LINE_HEIGHT))
                        .text_color(app.hull_theme().text_muted)
                        .child(format!(
                            "Remove {label}? After removal and refresh succeed, new requests will no longer use its tools."
                        )),
                )
                .footer(
                    crate::components::dialog_footer(app)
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
                                            || view.testing.is_some()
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

    pub(super) fn sign_in(&mut self, item: HostMcpSummary, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        if self.busy || self.restart_required || self.testing.is_some() || !self.current(&item) {
            return;
        }
        self.busy = true;
        self.error = None;
        let context = self.context.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.sign_in_host_mcp(item.name).await
                })
                .await;
            if context.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                view.task = None;
                view.busy = false;
                if saved_refresh_failed(&result) {
                    view.restart_required = true;
                    view.notice = Some(
                        "Signed in, but refresh failed. Restart Hull before changing MCP settings."
                            .into(),
                    );
                } else if result.is_err() {
                    view.set_error("Couldn’t sign in to MCP server.");
                }
                view.refresh(cx);
                cx.notify();
            }));
        }));
        cx.notify();
    }

    pub(super) fn test_server(&mut self, item: HostMcpSummary, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        if self.busy || self.restart_required || self.testing.is_some() || !self.current(&item) {
            return;
        }
        self.test_results.remove(&item.name);
        let name = item.name.clone();
        let context = self.context.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(move |runtime| async move {
                    runtime.test_host_mcp_server(item.name).await
                })
                .await;
            if context.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                if let Some((name, _)) = view.testing.take() {
                    view.test_results.insert(name, test_line(&result));
                }
                cx.notify();
            }));
        });
        self.testing = Some((name, task));
        cx.notify();
    }

    fn run_action(&mut self, action: PendingAction, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let item = match &action {
            PendingAction::Enable(item) | PendingAction::Remove(item) => item.clone(),
        };
        if self.busy || self.restart_required || self.testing.is_some() || !self.current(&item) {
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
}
