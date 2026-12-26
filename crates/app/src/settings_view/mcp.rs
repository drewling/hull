mod actions;
mod editor;
mod editor_render;
#[cfg(test)]
mod tests;

use gpui::{Anchor, Context, Render, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable as _,
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
};
use hull_runtime::{HostMcpRecordedStatus, HostMcpSummary};
use std::{collections::HashMap, rc::Rc};
use tokio_util::sync::CancellationToken;

use crate::{
    components::{
        ActionSize, ActionVariant, action_button, empty_state, loading_status, muted_note,
        settings_group, settings_page, settings_row, settings_row_shell, settings_row_text,
        settings_section, settings_tile,
    },
    runtime_data::RuntimeHostData,
    theme::{ActiveHullTheme as _, spacing},
};

/// The server chose these bytes, so only a small still picture is handed to the renderer.
fn icon_image(bytes: Vec<u8>) -> Option<std::sync::Arc<gpui::Image>> {
    let format = if bytes.trim_ascii_start().starts_with(b"<") {
        // An embedded image would be decoded at whatever size it claims.
        let embeds = bytes
            .windows(6)
            .any(|tag| tag.eq_ignore_ascii_case(b"<image") || tag.eq_ignore_ascii_case(b":image"));
        if bytes.len() > 64 * 1024 || embeds {
            return None;
        }
        gpui::ImageFormat::Svg
    } else {
        let format = image::guess_format(&bytes).ok()?;
        let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(&bytes), format)
            .into_dimensions()
            .ok()?;
        if width.max(height) > 1024 || format == image::ImageFormat::Gif {
            return None;
        }
        gpui::ImageFormat::from_mime_type(format.to_mime_type())?
    };
    Some(std::sync::Arc::new(gpui::Image::from_bytes(format, bytes)))
}

pub(super) struct McpSettingsView {
    data: Option<RuntimeHostData>,
    runtime_starting: bool,
    servers: Option<Vec<HostMcpSummary>>,
    /// The servers' own icons by name, for light and dark.
    icons: HashMap<String, [std::sync::Arc<gpui::Image>; 2]>,
    task: Option<Task<()>>,
    /// Kept separately so clearing the loaded server-list task does not cancel icon loading.
    icons_task: Option<Task<()>>,
    context: CancellationToken,
    dialog_context: CancellationToken,
    pending_action: Option<actions::PendingAction>,
    notice: Option<String>,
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
    /// The configuration to paste elsewhere is open.
    show_setup: bool,
    /// The client configuration was just copied.
    config_copied: crate::copy_feedback::CopyFeedback<()>,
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
            icons: HashMap::new(),
            task: None,
            icons_task: None,
            context: CancellationToken::new(),
            dialog_context: CancellationToken::new(),
            pending_action: None,
            notice: None,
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
            show_setup: false,
            config_copied: Default::default(),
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
            self.task.take();
            self.icons_task.take();
            self.testing = None;
            self.test_results.clear();
            self.servers = None;
            self.icons.clear();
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
        self.icons_task.take();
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
                view.icons_task = view.task.take();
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
            // Icons may come from the network, so the list never waits for them.
            let icons = data
                .submit_project_command(|runtime| async move { runtime.host_mcp_icons().await })
                .await;
            if !context.is_cancelled() {
                drop(this.update(cx, |view, cx| {
                    view.icons_task = None;
                    if let Ok(icons) = icons {
                        view.icons = icons
                            .into_iter()
                            .filter_map(|icon| {
                                let images = [icon_image(icon.light)?, icon_image(icon.dark)?];
                                Some((icon.server, images))
                            })
                            .collect();
                    }
                    cx.notify();
                }));
            }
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
                    crate::components::toast_retry("mcp-read-retry").on_click(move |_, _, cx| {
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

    /// The "Hull MCP server" switch and, when on and asked for, the configuration another app pastes in.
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
                    view.config_copied.clear();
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
        let row = settings_row(
            "Hull MCP server",
            Some("Lets other apps on this Mac work with your running Hull team."),
            cx,
        )
        .when(on, |row| {
            row.child(
                action_button("mcp-hull-setup", ActionVariant::Default, ActionSize::Default)
                    .label(if self.show_setup {
                        "Hide setup"
                    } else {
                        "Show setup"
                    })
                    .flex_shrink_0()
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.show_setup = !view.show_setup;
                        cx.notify();
                    })),
            )
        })
        .child(switch)
        .when(on && self.show_setup, |row| {
            row.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(spacing::MD))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(crate::theme::META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Add this to the other app’s MCP settings. Hull must be open for it to connect."),
                    )
                    .child(
                        action_button("mcp-hull-copy", ActionVariant::Default, ActionSize::Default)
                            .label(if self.config_copied.get().is_some() {
                                "Copied"
                            } else {
                                "Copy"
                            })
                            .flex_shrink_0()
                            .accessibility_label("Copy Hull MCP server configuration")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copy_text.clone(),
                                ));
                                view.config_copied.show(
                                    (),
                                    |view: &mut Self| &mut view.config_copied,
                                    cx,
                                );
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("mcp-hull-config")
                    .w_full()
                    .p(px(spacing::MD))
                    .rounded(px(crate::theme::CONTROL_RADIUS))
                    .bg(theme.bg)
                    .font_family(
                        gpui_component::ActiveTheme::theme(&**cx)
                            .mono_font_family
                            .clone(),
                    )
                    .text_size(px(crate::theme::META_SIZE))
                    .text_color(theme.text)
                    .child(config),
            )
        });
        settings_section(
            "Use Hull from other apps",
            None,
            settings_group(cx).child(row),
            cx,
        )
        .into_any_element()
    }

    /// "Your servers": the ones added here, whatever state the list is in.
    fn render_servers(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let section = |rows: Vec<gpui::AnyElement>, cx: &gpui::App| {
            settings_section("Your servers", None, settings_group(cx).children(rows), cx)
                .into_any_element()
        };
        // A state shown in place of the rows sits in the group with a row's padding.
        let instead = |state: gpui::AnyElement, cx: &gpui::App| {
            section(
                vec![settings_row_shell().child(state).into_any_element()],
                cx,
            )
        };
        let Some(servers) = &self.servers else {
            if self.error.is_some() || self.read_error.is_some() {
                return div().into_any_element();
            }
            let state = if self.data.is_some() || self.runtime_starting {
                loading_status("mcp-servers-loading", "Reading MCP servers…", cx).into_any_element()
            } else {
                muted_note("MCP servers are unavailable.", cx).into_any_element()
            };
            return instead(state, cx);
        };
        if servers.is_empty() {
            let state = empty_state(
                gpui_kit::assets::IconName::Server,
                "No MCP servers yet",
                "Add a server to give every seat more tools.",
                cx,
            )
            .into_any_element();
            return instead(state, cx);
        }
        let rows = servers
            .iter()
            .enumerate()
            .map(|(index, server)| self.render_server(index, server, cx))
            .collect();
        section(rows, cx)
    }

    fn render_server(
        &self,
        index: usize,
        server: &HostMcpSummary,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        let name = safe_server_name(Some(&server.name));
        let name_tooltip = name.clone();
        let failed = self
            .test_results
            .get(&server.name)
            .map_or(server.status == HostMcpRecordedStatus::Skipped, |result| {
                result.failed
            });
        // A disabled server is never connected, so only Test can find that it needs a sign-in.
        let needs_sign_in = server.status == HostMcpRecordedStatus::NeedsSignIn
            || self
                .test_results
                .get(&server.name)
                .is_some_and(|result| result.needs_sign_in);
        let testing = self
            .testing
            .as_ref()
            .is_some_and(|(n, _)| *n == server.name);
        // Nothing is said about a server Hull has not tried yet.
        let status_label = self.test_results.get(&server.name).map_or_else(
            || match server.status {
                HostMcpRecordedStatus::NotObserved => String::new(),
                HostMcpRecordedStatus::ToolsListed => "Connected".to_owned(),
                HostMcpRecordedStatus::Skipped => format!(
                    "Couldn’t connect. {}",
                    server.failure.as_deref().unwrap_or_default()
                ),
                HostMcpRecordedStatus::NeedsSignIn => "Sign in needed".to_owned(),
            },
            |result| result.line.clone(),
        );
        let status_label = if testing {
            "Testing…".to_owned()
        } else {
            status_label
        };
        let status_tooltip = status_label.clone();
        let remove = server.clone();
        let toggle = server.clone();
        let sign_in = server.clone();
        let test = server.clone();
        let test_context = self.context.clone();
        let sign_in_context = self.context.clone();
        let weak = cx.weak_entity();
        let toggle_context = self.context.clone();
        let remove_context = self.context.clone();
        let title = div()
            .id(("mcp-server-name", index))
            .truncate()
            .role(gpui::Role::Label)
            .aria_label(name.clone())
            .tooltip(move |window, cx| Tooltip::new(name_tooltip.clone()).build(window, cx))
            .child(name.clone());
        let status = (!status_label.is_empty()).then(|| {
            div()
                .id(("mcp-server-status", index))
                .truncate()
                .role(gpui::Role::Label)
                .aria_label(status_label.clone())
                .tooltip(move |window, cx| Tooltip::new(status_tooltip.clone()).build(window, cx))
                .when(needs_sign_in, |status| {
                    status.text_color(theme.status_waiting)
                })
                .when(failed, |status| status.text_color(theme.status_error))
                .child(status_label)
        });
        let mark = match self.icons.get(&server.name) {
            Some(images) => gpui::img(images[usize::from(theme.dark)].clone())
                .size(px(crate::theme::ICON_SIZE))
                .into_any_element(),
            None => gpui_component::Icon::new(gpui_kit::assets::IconName::Server)
                .text_color(theme.text_muted)
                .into_any_element(),
        };
        settings_row_shell()
            .child(settings_tile(cx).child(mark))
            .child(settings_row_text(title, status, cx))
            .when(needs_sign_in, |row| {
                row.child(
                    action_button(
                        format!("mcp-sign-in-{index}"),
                        ActionVariant::Primary,
                        ActionSize::Default,
                    )
                    .label("Sign in")
                    .flex_shrink_0()
                    .accessibility_label(format!("Sign in to {name}"))
                    .disabled(self.busy || self.testing.is_some())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !sign_in_context.is_cancelled() {
                            view.sign_in(sign_in.clone(), cx);
                        }
                    })),
                )
            })
            .child(
                action_button(
                    format!("mcp-more-{index}"),
                    ActionVariant::Quiet,
                    ActionSize::Icon,
                )
                .icon(gpui_kit::assets::IconName::Ellipsis)
                .tooltip("More actions")
                .accessibility_label(format!("More actions for {name}"))
                .disabled(self.busy || self.testing.is_some())
                .dropdown_menu_with_anchor(Anchor::TopRight, {
                    let (weak, built_in) = (cx.weak_entity(), server.built_in);
                    move |menu, _, _| {
                        let (view, test, context) =
                            (weak.clone(), test.clone(), test_context.clone());
                        let menu =
                            menu.item(PopupMenuItem::new("Test").on_click(move |_, _, app| {
                                if !context.is_cancelled() {
                                    drop(view.update(app, |view, cx| {
                                        view.test_server(test.clone(), cx)
                                    }));
                                }
                            }));
                        if built_in {
                            return menu;
                        }
                        let (view, remove, context) =
                            (weak.clone(), remove.clone(), remove_context.clone());
                        menu.item(
                            PopupMenuItem::new("Remove").on_click(move |_, window, app| {
                                if !context.is_cancelled() {
                                    drop(view.update(app, |view, cx| {
                                        view.confirm_remove(remove.clone(), window, cx);
                                    }));
                                }
                            }),
                        )
                    }
                }),
            )
            // Last, so switches line up whatever else a row offers.
            .child(
                crate::components::toggle(
                    format!("mcp-enabled-{index}"),
                    server.enabled,
                    self.busy || self.testing.is_some(),
                    cx,
                )
                .accessibility_label(format!("Enable {name}"))
                .on_change(move |_, _, _, app| {
                    if !toggle_context.is_cancelled() {
                        drop(weak.update(app, |view, cx| view.set_enabled(toggle.clone(), cx)));
                    }
                }),
            )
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
        let actions = div()
            .flex()
            .gap(px(spacing::XS))
            .child(edit_json)
            .child(add)
            .into_any_element();
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .when_some(self.notice.as_ref(), |body, message| {
                body.child(
                    muted_note(message.clone(), cx)
                        .id("mcp-settings-notice")
                        .role(gpui::Role::Status)
                        .aria_label(message.clone()),
                )
            })
            .child(self.render_servers(cx))
            .child(self.render_hull_server(cx))
            .when(self.read_error.is_some() && self.read_dismissed, |body| {
                body.child(
                    action_button(
                        "mcp-read-reload",
                        ActionVariant::Default,
                        ActionSize::Default,
                    )
                    .label("Reload MCP servers")
                    .disabled(self.busy || self.task.is_some())
                    .on_click(cx.listener(|view, _, _, cx| {
                        if view.active && view.read_dismissed && !view.busy && view.task.is_none() {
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
                        muted_note(error.clone(), cx)
                            .id("mcp-settings-error")
                            .role(gpui::Role::Status)
                            .aria_label(error.clone()),
                        action_button(
                            "mcp-settings-retry",
                            ActionVariant::Default,
                            ActionSize::Default,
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
        settings_page(
            "MCP servers",
            "Connect tools and services your agents can use.",
            Some(actions),
            cx,
        )
        .child(content)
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

fn safe_server_name(name: Option<&str>) -> String {
    let cleaned = crate::format::without_control_and_bidi(name.unwrap_or_default());
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Unnamed server".to_owned()
    } else {
        trimmed.to_owned()
    }
}
