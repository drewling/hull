mod actions;
mod editor;
mod editor_render;
#[cfg(test)]
mod tests;

use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use gpui_component::{Disableable as _, tooltip::Tooltip};
use hull_runtime::{HostMcpRecordedStatus, HostMcpSummary, HostMcpTransport};
use std::{collections::HashMap, rc::Rc};
use tokio_util::sync::CancellationToken;

use crate::{
    components::{
        ActionSize, ActionVariant, action_button, empty_state_note, loading_status,
        settings_section,
    },
    runtime_data::RuntimeHostData,
    theme::{ActiveHullTheme as _, spacing},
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
    /// The server being tested and its task; dropping the task discards a stale result.
    testing: Option<(String, Task<()>)>,
    /// Last test line per server name, and whether it is a failure.
    test_results: HashMap<String, actions::TestOutcome>,
    /// The client configuration was just copied.
    config_copied: bool,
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
            testing: None,
            test_results: HashMap::new(),
            config_copied: false,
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
            self.notice = None;
            self.restart_required = false;
            self.task.take();
            self.testing = None;
            self.test_results.clear();
            self.servers = None;
            self.busy = false;
            self.error = None;
            self.read_error = None;
            self.read_dismissed = false;
            self.sync_read_toast(cx);
            self.editor = None;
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

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else {
            return;
        };
        self.read_error = None;
        self.read_dismissed = false;
        self.testing = None;
        self.test_results.clear();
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
                view.pending_action = None;
                view.error = None;
                match result {
                    Ok(servers) => view.servers = Some(servers),
                    Err(_) => {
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

    /// The "Hull MCP server" switch and, when on, the configuration another app pastes in.
    fn render_hull_server(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let on = cx
            .try_global::<crate::voice_preferences::VoicePreferences>()
            .is_some_and(|preferences| preferences.hull_mcp_server);
        let weak = cx.weak_entity();
        let switch = crate::components::toggle("mcp-hull-server", on, false, cx)
            .accessibility_label("Hull MCP server")
            .on_change(move |checked, _, _, cx| {
                // The view or window may already be closed.
                weak.update(cx, |view, cx| {
                    view.config_copied = false;
                    view.notice = cx
                        .has_global::<crate::voice_preferences::VoicePreferences>()
                        .then(|| {
                            cx.global_mut::<crate::voice_preferences::VoicePreferences>()
                                .set_hull_mcp_server(checked)
                                .err()
                        })
                        .flatten()
                        .map(|error| {
                            format!("Could not save the Hull MCP server setting: {error}")
                        });
                    cx.notify();
                })
                .ok();
            });
        let config = hull_client_config();
        let copy_text = config.clone();
        let row = super::tools::settings_row_shell(SERVER_ROW_MIN_HEIGHT, cx)
            .border_b_0()
            .child(
                super::tools::settings_row_stack()
                    .child(super::tools::settings_row_title("Hull MCP server", cx))
                    .child(super::tools::settings_row_meta(
                        "Lets other apps on this Mac work with your running Hull team.",
                        cx,
                    )),
            )
            .child(switch);
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(row)
            .when(on, |column| {
                column
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(spacing::MD))
                            .child(
                                super::tools::settings_row_stack().child(
                                    super::tools::settings_row_meta(
                                        "Add this to the other app’s MCP settings. It starts the installed Hull app, so no shell PATH is needed. Hull must be open for the other app to connect.",
                                        cx,
                                    ),
                                ),
                            )
                            .child(
                                action_button(
                                    "mcp-hull-copy",
                                    ActionVariant::Default,
                                    ActionSize::Small,
                                )
                                .label(if self.config_copied { "Copied" } else { "Copy" })
                                .flex_shrink_0()
                                .accessibility_label("Copy Hull MCP server configuration")
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    view.config_copied = true;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .id("mcp-hull-config")
                            .w_full()
                            .mt(px(spacing::XS))
                            .p(px(spacing::MD))
                            .rounded(px(crate::theme::CONTROL_RADIUS))
                            .bg(theme.surface)
                            .font_family(gpui_component::ActiveTheme::theme(&**cx).mono_font_family.clone())
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(theme.text)
                            .child(config),
                    )
            })
            .into_any_element()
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
            return render_no_servers(cx).into_any_element();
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
            HostMcpRecordedStatus::ToolsListed => "Registered",
            HostMcpRecordedStatus::Skipped => "Skipped",
            HostMcpRecordedStatus::NeedsSignIn => "Sign in needed",
        };
        let name = safe_server_name(Some(&server.name));
        let name_tooltip = name.clone();
        let failed = self
            .test_results
            .get(&server.name)
            .is_some_and(|r| r.failed);
        // A disabled server is never connected, so only Test can find that it needs a sign-in.
        let needs_sign_in = server.status == HostMcpRecordedStatus::NeedsSignIn
            || self
                .test_results
                .get(&server.name)
                .is_some_and(|result| result.needs_sign_in);
        let status_label = self.test_results.get(&server.name).map_or_else(
            || format!("Last recorded: {status} · {transport}"),
            |result| result.line.clone(),
        );
        let status_tooltip = status_label.clone();
        let remove = server.clone();
        let toggle = server.clone();
        let sign_in = server.clone();
        let test = server.clone();
        let testing = self
            .testing
            .as_ref()
            .is_some_and(|(n, _)| *n == server.name);
        let test_context = self.context.clone();
        let sign_in_context = self.context.clone();
        let weak = cx.weak_entity();
        let toggle_context = self.context.clone();
        let remove_context = self.context.clone();
        super::tools::settings_row_shell(SERVER_ROW_MIN_HEIGHT, cx)
            .child(
                super::tools::settings_row_stack()
                    .child(
                        super::tools::settings_row_title(name.clone(), cx)
                            .id(("mcp-server-name", index))
                            .truncate()
                            .role(gpui::Role::Label)
                            .aria_label(name.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(name_tooltip.clone()).build(window, cx)
                            }),
                    )
                    .child(
                        super::tools::settings_row_meta(status_label.clone(), cx)
                            .id(("mcp-server-status", index))
                            .truncate()
                            .role(gpui::Role::Label)
                            .aria_label(status_label)
                            .tooltip(move |window, cx| {
                                Tooltip::new(status_tooltip.clone()).build(window, cx)
                            })
                            .when(failed, |meta| meta.text_color(theme.status_error)),
                    ),
            )
            .when(needs_sign_in, |row| {
                row.child(
                    action_button(
                        format!("mcp-sign-in-{index}"),
                        ActionVariant::Primary,
                        ActionSize::Small,
                    )
                    .label("Sign in")
                    .flex_shrink_0()
                    .accessibility_label(format!("Sign in to {name}"))
                    .disabled(self.busy || self.restart_required || self.testing.is_some())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !sign_in_context.is_cancelled() {
                            view.sign_in(sign_in.clone(), cx);
                        }
                    })),
                )
            })
            .child(
                crate::components::toggle(
                    format!("mcp-enabled-{index}"),
                    server.enabled,
                    self.busy || self.restart_required || self.testing.is_some(),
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
                    format!("mcp-test-{index}"),
                    ActionVariant::Default,
                    ActionSize::Small,
                )
                .label(if testing { "Testing…" } else { "Test" })
                .flex_shrink_0()
                .accessibility_label(format!("Test {name}"))
                .disabled(self.busy || self.restart_required || self.testing.is_some())
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !test_context.is_cancelled() {
                        view.test_server(test.clone(), cx);
                    }
                })),
            )
            .when(!server.built_in, |row| {
                row.child(
                    action_button(
                        format!("mcp-remove-{index}"),
                        ActionVariant::Icon,
                        ActionSize::Small,
                    )
                    .icon(gpui_kit::assets::IconName::Trash)
                    .tooltip("Remove")
                    .accessibility_label(format!("Remove {name}"))
                    .disabled(self.busy || self.restart_required || self.testing.is_some())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        if !remove_context.is_cancelled() {
                            view.confirm_remove(remove.clone(), window, cx);
                        }
                    })),
                )
            })
            .into_any_element()
    }
}

impl Render for McpSettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = action_button("mcp-add", ActionVariant::Default, ActionSize::Default)
            .label("Add server")
            .disabled(self.data.is_none() || self.busy)
            .on_click(cx.listener(|view, _, window, cx| view.open_editor(window, cx)));
        let edit_json = action_button("mcp-edit-json", ActionVariant::Default, ActionSize::Default)
            .label("Edit in mcp.json")
            .disabled(self.data.is_none() || self.busy)
            .on_click(cx.listener(|view, _, window, cx| view.edit_json(window, cx)));
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .justify_start()
                    .gap(px(spacing::XS))
                    .child(edit_json)
                    .child(add),
            )
            .when_some(self.notice.as_ref(), |body, message| {
                body.child(
                    empty_state_note(message.clone(), cx)
                        .id("mcp-settings-notice")
                        .role(gpui::Role::Status)
                        .aria_label(message.clone()),
                )
            })
            .child(self.render_hull_server(cx))
            .child(self.render_servers(cx))
            .when(self.read_error.is_some() && self.read_dismissed, |body| {
                body.child(
                    action_button("mcp-read-reload", ActionVariant::Default, ActionSize::Small)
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
                self.error.as_ref().filter(|_| self.editor.is_none()),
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
                            ActionVariant::Default,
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
            "Available to every seat. Status is last recorded.",
            None,
            content,
            cx,
        )
    }
}

// The installed app's bundled `hull`, so a client with no shell PATH can start it.
fn hull_client_config() -> String {
    let command = std::env::current_exe()
        .ok()
        .and_then(|app| Some(app.parent()?.join("hull")))
        .unwrap_or_else(|| "hull".into());
    let config = serde_json::json!({
        "mcpServers": { "hull": { "command": command, "args": ["mcp"] } }
    });
    serde_json::to_string_pretty(&config).unwrap_or_default()
}

fn strip_unsafe(text: &str) -> String {
    text.chars().filter(|character| {
        !character.is_control() && !matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    }).collect()
}

fn safe_server_name(name: Option<&str>) -> String {
    let cleaned = strip_unsafe(name.unwrap_or_default());
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Unnamed server".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// The Learned-style empty state: an icon disc, a title and two centred lines.
fn render_no_servers(cx: &mut Context<McpSettingsView>) -> gpui::Div {
    use crate::theme::{ActiveHullTheme as _, BODY_SIZE, INLINE_ICON_SIZE};
    let theme = cx.hull_theme();
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(spacing::MD))
        .pt(px(spacing::XXXL))
        .pb(px(spacing::XXXL))
        .child(
            div()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.surface)
                .child(
                    gpui_component::Icon::new(gpui_kit::assets::IconName::Server)
                        .size(px(INLINE_ICON_SIZE))
                        .text_color(theme.text_muted),
                ),
        )
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("No MCP servers yet"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .text_size(px(BODY_SIZE))
                .line_height(px(21.))
                .text_color(theme.text_muted)
                .text_center()
                .child("Add a server to give every seat")
                .child("more tools."),
        )
}
