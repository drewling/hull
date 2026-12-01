mod actions;
mod editor;
mod editor_render;
mod import;
mod import_render;
#[cfg(test)]
mod tests;

use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable as _,
    tooltip::{ManagedTooltipExt as _, Tooltip},
};
use hull_runtime::{HostMcpRecordedStatus, HostMcpSummary, HostMcpTransport};
use std::rc::Rc;
use tokio_util::sync::CancellationToken;

use crate::{
    components::{
        ActionSize, ActionVariant, action_button, empty_state_note, loading_status,
        settings_section,
    },
    runtime_data::RuntimeHostData,
    theme::{
        ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE,
        SETTINGS_ROW_META_LINE_HEIGHT, SETTINGS_ROW_TEXT_GAP, spacing,
    },
};

const SERVER_ROW_MIN_HEIGHT: f32 = 72.0;

pub(super) struct McpSettingsView {
    data: Option<RuntimeHostData>,
    runtime_starting: bool,
    servers: Option<Vec<HostMcpSummary>>,
    task: Option<Task<()>>,
    context: CancellationToken,
    dialog_context: CancellationToken,
    pending_action: Option<actions::PendingAction>,
    import_result: Vec<String>,
    notice: Option<String>,
    restart_required: bool,
    busy: bool,
    error: Option<String>,
    error_id: Rc<()>,
    read_error: Option<Rc<()>>,
    read_dismissed: bool,
    active: bool,
    window: gpui::AnyWindowHandle,
    editor: Option<editor::McpEditor>,
    import_draft: Option<import::ImportDraft>,
}

impl McpSettingsView {
    pub(super) fn new(
        data: Option<RuntimeHostData>,
        runtime_starting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data: None,
            runtime_starting: false,
            servers: None,
            task: None,
            context: CancellationToken::new(),
            dialog_context: CancellationToken::new(),
            pending_action: None,
            import_result: Vec::new(),
            notice: None,
            restart_required: false,
            busy: false,
            error: None,
            error_id: Rc::new(()),
            read_error: None,
            read_dismissed: false,
            active: false,
            window: window.window_handle(),
            editor: None,
            import_draft: None,
        };
        view.set_context(data, runtime_starting, cx);
        view
    }

    pub(super) fn set_context(
        &mut self,
        data: Option<RuntimeHostData>,
        runtime_starting: bool,
        cx: &mut Context<Self>,
    ) {
        let same_host = self
            .data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if !same_host {
            self.context.cancel();
            self.dialog_context.cancel();
            self.context = CancellationToken::new();
            self.dialog_context = CancellationToken::new();
            self.pending_action = None;
            self.import_result.clear();
            self.notice = None;
            self.restart_required = false;
            self.task.take();
            self.servers = None;
            self.busy = false;
            self.error = None;
            self.read_error = None;
            self.read_dismissed = false;
            self.sync_read_toast(cx);
            self.editor = None;
            self.import_draft = None;
        }
        self.data = data;
        self.runtime_starting = runtime_starting;
        if !same_host {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn set_error(&mut self, message: &'static str) {
        self.pending_action = None;
        self.error = Some(message.into());
        self.error_id = Rc::new(());
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.read_error = None;
        self.read_dismissed = false;
        self.sync_read_toast(cx);
        let context = self.context.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = data
                .submit_project_command(|runtime| async move { runtime.host_mcp_servers().await })
                .await;
            if context.is_cancelled() {
                return;
            }
            drop(this.update(cx, |view, cx| {
                view.task = None;
                match result {
                    Ok(servers) => {
                        view.servers = Some(servers);
                        view.pending_action = None;
                        view.error = None;
                    }
                    Err(_) => {
                        view.pending_action = None;
                        view.error = None;
                        view.read_error = Some(Rc::new(()));
                        view.read_dismissed = false;
                        view.sync_read_toast(cx);
                    }
                }
                cx.notify();
            }));
        }));
    }

    pub(super) fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.sync_read_toast(cx);
        }
    }

    fn sync_read_toast(&self, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        let window = self.window;
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.show_read_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_read_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::toast_stack::ToastWindowExt as _;
        let key = ("mcp-read", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let Some(failure) = self
            .read_error
            .clone()
            .filter(|_| self.active && !self.read_dismissed)
        else {
            return;
        };
        let dismiss_view = cx.weak_entity();
        let dismiss_failure = failure.clone();
        let retry_view = cx.weak_entity();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load MCP servers.")
                .persistent()
                .with_dismiss("mcp-read-dismiss")
                .on_dismiss(move |_, cx| {
                    dismiss_view
                        .update(cx, |view, cx| {
                            if view
                                .read_error
                                .as_ref()
                                .is_some_and(|live| Rc::ptr_eq(live, &dismiss_failure))
                            {
                                view.read_dismissed = true;
                                cx.notify();
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let view = retry_view.clone();
                    let failure = failure.clone();
                    crate::theme::toast_retry("mcp-read-retry").on_click(move |_, _, cx| {
                        view.update(cx, |view, cx| {
                            if view.active
                                && !view.read_dismissed
                                && !view.busy
                                && view.task.is_none()
                                && view
                                    .read_error
                                    .as_ref()
                                    .is_some_and(|live| Rc::ptr_eq(live, &failure))
                            {
                                view.refresh(cx);
                            }
                        })
                        .ok();
                    })
                }),
            cx,
        );
    }

    fn render_servers(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(servers) = &self.servers else {
            if self.error.is_some() || self.read_error.is_some() {
                return div().into_any_element();
            }
            return if self.data.is_some() || self.runtime_starting {
                loading_status("mcp-servers-loading", "Reading MCP servers…", cx).into_any_element()
            } else {
                empty_state_note("MCP servers are unavailable.", cx).into_any_element()
            };
        };
        if servers.is_empty() {
            return empty_state_note("No MCP servers added yet.", cx).into_any_element();
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(
                servers
                    .iter()
                    .enumerate()
                    .map(|(index, server)| self.render_server(index, server, cx)),
            )
            .into_any_element()
    }

    fn render_server(
        &self,
        index: usize,
        server: &HostMcpSummary,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let transport = match server.transport {
            HostMcpTransport::Stdio => "stdio",
            HostMcpTransport::Http => "Streamable HTTP",
            HostMcpTransport::Unknown => "Unknown transport",
        };
        let status = match server.status {
            HostMcpRecordedStatus::NotObserved => "Not observed",
            HostMcpRecordedStatus::Registered => "Registered",
            HostMcpRecordedStatus::Skipped => "Skipped",
        };
        let name = safe_server_name(Some(&server.name));
        let name_tooltip = name.clone();
        let status_label = format!("Last recorded: {status} · {transport}");
        let status_tooltip = status_label.clone();
        let edit = server.clone();
        let remove = server.clone();
        let toggle = server.clone();
        let weak = cx.weak_entity();
        let toggle_context = self.context.clone();
        let edit_context = self.context.clone();
        let remove_context = self.context.clone();
        div()
            .w_full()
            .min_w_0()
            .min_h(px(SERVER_ROW_MIN_HEIGHT))
            .flex()
            .items_center()
            .gap(px(spacing::MD))
            .py(px(spacing::XS))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(SETTINGS_ROW_TEXT_GAP))
                    .child(
                        div()
                            .id(("mcp-server-name", index))
                            .min_w_0()
                            .truncate()
                            .role(gpui::Role::Label)
                            .aria_label(name.clone())
                            .managed_tooltip(move |window, cx| {
                                Tooltip::new(name_tooltip.clone()).build(window, cx)
                            })
                            .text_size(px(BODY_SIZE))
                            .line_height(px(BODY_LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .id(("mcp-server-status", index))
                            .min_w_0()
                            .truncate()
                            .role(gpui::Role::Label)
                            .aria_label(status_label.clone())
                            .managed_tooltip(move |window, cx| {
                                Tooltip::new(status_tooltip.clone()).build(window, cx)
                            })
                            .text_size(px(META_SIZE))
                            .line_height(px(SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child(status_label),
                    ),
            )
            .child(
                crate::components::toggle(
                    format!("mcp-enabled-{index}"),
                    server.enabled,
                    self.busy || self.restart_required,
                    cx,
                )
                .accessibility_label(format!("Enable {name}"))
                .on_change(move |_, _, _, app| {
                    if !toggle_context.is_cancelled() {
                        drop(weak.update(app, |view, cx| view.set_enabled(toggle.clone(), cx)));
                    }
                }),
            )
            .child(
                action_button(
                    format!("mcp-edit-{index}"),
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label("Edit")
                .flex_shrink_0()
                .accessibility_label(format!("Edit {name}"))
                .disabled(self.busy)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if !edit_context.is_cancelled() {
                        view.open_editor(Some(edit.clone()), window, cx);
                    }
                })),
            )
            .child(
                action_button(
                    format!("mcp-remove-{index}"),
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label("Remove")
                .flex_shrink_0()
                .accessibility_label(format!("Remove {name}"))
                .disabled(self.busy || self.restart_required)
                .on_click(cx.listener(move |view, _, window, cx| {
                    if !remove_context.is_cancelled() {
                        view.confirm_remove(remove.clone(), window, cx);
                    }
                })),
            )
            .into_any_element()
    }
}

impl Render for McpSettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = action_button("mcp-add", ActionVariant::Primary, ActionSize::Default)
            .label("Add server")
            .disabled(self.data.is_none() || self.busy)
            .on_click(cx.listener(|view, _, window, cx| view.open_editor(None, window, cx)))
            .into_any_element();
        let import = action_button("mcp-import", ActionVariant::Outline, ActionSize::Default)
            .label("Import from project")
            .disabled(self.data.is_none() || self.busy)
            .on_click(cx.listener(|view, _, window, cx| view.open_import(window, cx)));
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::SM))
            .child(import)
            .when_some(self.notice.as_ref(), |body, message| {
                body.child(
                    empty_state_note(message.clone(), cx)
                        .id("mcp-settings-notice")
                        .role(gpui::Role::Status)
                        .aria_label(message.clone()),
                )
            })
            .children(
                self.import_result
                    .iter()
                    .enumerate()
                    .map(|(index, message)| {
                        empty_state_note(message.clone(), cx)
                            .id(format!("mcp-import-result-{index}"))
                            .role(gpui::Role::Status)
                            .aria_label(message.clone())
                    }),
            )
            .child(self.render_servers(cx))
            .when(self.read_error.is_some() && self.read_dismissed, |body| {
                body.child(
                    action_button("mcp-read-reload", ActionVariant::Outline, ActionSize::Small)
                        .label("Reload MCP servers")
                        .disabled(self.busy || self.task.is_some())
                        .on_click(cx.listener(|view, _, _, cx| {
                            if view.active
                                && view.read_dismissed
                                && !view.busy
                                && view.task.is_none()
                            {
                                view.refresh(cx);
                            }
                        })),
                )
            })
            .when_some(
                self.error
                    .as_ref()
                    .filter(|_| self.editor.is_none() && self.import_draft.is_none()),
                |body, error| {
                    let failure = error.clone();
                    let error_id = self.error_id.clone();
                    let pending = self.pending_action.clone();
                    let context = self.context.clone();
                    body.child(crate::components::error_row(
                        empty_state_note(error.clone(), cx)
                            .id("mcp-settings-error")
                            .role(gpui::Role::Status)
                            .aria_label(error.clone()),
                        action_button(
                            "mcp-settings-retry",
                            ActionVariant::Outline,
                            ActionSize::Small,
                        )
                        .label("Retry")
                        .disabled(self.busy)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if !context.is_cancelled()
                                && Rc::ptr_eq(&view.error_id, &error_id)
                                && view.error.as_ref() == Some(&failure)
                                && view.pending_action == pending
                            {
                                view.retry_action(cx);
                            }
                        })),
                    ))
                },
            );
        settings_section(
            "MCP servers",
            "Available to all seats.",
            Some(add),
            content,
            cx,
        )
    }
}

fn safe_server_name(name: Option<&str>) -> String {
    let cleaned = name.unwrap_or_default().chars().filter(|character| {
        !character.is_control() && !matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }).collect::<String>();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Unnamed server".to_owned()
    } else {
        trimmed.to_owned()
    }
}
