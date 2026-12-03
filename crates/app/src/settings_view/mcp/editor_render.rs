use gpui::{
    AnyElement, App, Focusable as _, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{
    Disableable as _,
    button::Button,
    dialog::DialogFooter,
    input::{Input, InputContentType},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::TestSupportExt as _;
use hull_runtime::HostMcpTransport;

use super::{
    McpSettingsView,
    editor::{FieldMode, McpEditor, SecretField},
};
use crate::{
    components::{ActionSize, ActionVariant, action_button},
    theme::{
        ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, RELAXED_LINE_HEIGHT, spacing,
    },
};

const CWD_HELP: &str = "Absolute path to an existing folder.";

#[derive(Clone, Copy)]
enum Field {
    Command,
    Args,
    Cwd,
    Endpoint,
    Env,
    Headers,
}

impl McpEditor {
    fn field_mut(&mut self, field: Field) -> &mut SecretField {
        match field {
            Field::Command => &mut self.command,
            Field::Args => &mut self.args,
            Field::Cwd => &mut self.cwd,
            Field::Endpoint => &mut self.endpoint,
            Field::Env => &mut self.env,
            Field::Headers => &mut self.headers,
        }
    }
}

pub(super) fn open(window: &mut Window, app: &mut App, weak: WeakEntity<McpSettingsView>) {
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, window, app| {
        let Some(entity) = weak.upgrade() else {
            return dialog;
        };
        let view = entity.read(app);
        let Some(editor) = view.editor.as_ref() else {
            return dialog;
        };
        let title = if editor.original.is_some() {
            "Edit MCP server"
        } else {
            "Add MCP server"
        };
        let busy = view.busy;
        let context = view.dialog_context.clone();
        let content = render(
            editor,
            view.busy,
            if view.restart_required {
                Some("Restart Hull before saving MCP settings. This draft is not saved.")
            } else {
                view.error.as_deref()
            },
            (weak.clone(), context.clone()),
            (window, app),
        );
        let footer = render_footer(
            editor,
            (
                busy,
                view.restart_required,
                view.error.is_some(),
                view.error_id.clone(),
            ),
            (weak.clone(), context.clone()),
            app,
        );
        let close_weak = weak.clone();
        let close_context = context.clone();
        dialog
            .title(title)
            .overlay_closable(!busy)
            .keyboard(!busy)
            .close_button(!busy)
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .child(content)
            .footer(footer)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, app| {
                if !close_context.is_cancelled() {
                    drop(close_weak.update(app, |view, cx| view.close_draft(cx)));
                }
            })
    });
}

fn render_footer(
    editor: &McpEditor,
    (busy, restart_required, failed, error_id): (bool, bool, bool, std::rc::Rc<()>),
    (weak, context): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
    ),
    app: &App,
) -> DialogFooter {
    let rendered = editor.payload(app).ok();
    let original = editor.original.clone();
    let new_entry = original.is_none();
    let intent = editor.intent.clone();
    let valid = rendered.is_some() && !editor.unchanged(app) && !busy && !restart_required;
    DialogFooter::new()
        .child(crate::components::dialog_close_action("Cancel", busy))
        .child(
            action_button(
                "mcp-editor-save",
                ActionVariant::Primary,
                ActionSize::Default,
            )
            .label(if failed && !restart_required {
                "Retry"
            } else if new_entry {
                "Add server"
            } else {
                "Save"
            })
            .accessibility_label(if failed && !restart_required {
                "Retry saving server"
            } else if new_entry {
                "Confirm add server"
            } else {
                "Save server"
            })
            .disabled(!valid)
            .on_click(move |_, window, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        let same = std::rc::Rc::ptr_eq(&view.error_id, &error_id)
                            && view.error.is_some() == failed
                            && view.editor.as_ref().is_some_and(|editor| {
                                std::rc::Rc::ptr_eq(&editor.intent, &intent)
                                    && editor.original == original
                                    && !editor.unchanged(cx)
                                    && editor.payload(cx).ok() == rendered
                            });
                        if same && !view.restart_required {
                            view.save_editor(window, cx);
                        }
                    }));
                }
            }),
        )
}

fn render(
    editor: &McpEditor,
    busy: bool,
    error: Option<&str>,
    (weak, context): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
    ),
    (window, app): (&Window, &App),
) -> AnyElement {
    let theme = app.hull_theme();
    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(
            div().text_size(px(BODY_SIZE)).line_height(px(BODY_LINE_HEIGHT)).text_color(theme.text_muted).child(
                if editor.original.is_none() {
                    "When added, enabled servers may start for all seats."
                } else {
                    "Existing values stay unchanged unless replaced or cleared. Enabled servers may start for all seats on Save."
                },
            ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child(div().text_size(px(BODY_SIZE)).line_height(px(RELAXED_LINE_HEIGHT)).font_weight(gpui::FontWeight::MEDIUM).child("Name"))
                .child(crate::components::text_input_state(
                    Input::new(&editor.name).aria_label("Server name"),
                    busy,
                    false,
                    app,
                )),
        )
        .child(render_transport(
            (editor.transport, editor.intent.clone()),
            busy,
            (weak.clone(), context.clone()),
            app,
        ));
    body = body.child(render_fields(
        editor,
        busy,
        (weak.clone(), context.clone()),
        (window, app),
    ));
    if editor.stale {
        body = body.child(render_stale(editor, busy, weak.clone(), context.clone()));
    }
    let enabled = editor.enabled;
    let intent = editor.intent.clone();
    body = body.child(
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_size(px(META_SIZE)).child("Enabled"))
            .child(
                crate::components::toggle("mcp-editor-enabled", enabled, busy, app)
                    .accessibility_label("Enable server for all seats")
                    .on_change(move |_, _, _, app| {
                        if !context.is_cancelled() {
                            drop(weak.update(app, |view, cx| {
                                if !view.busy
                                    && let Some(editor) = &mut view.editor
                                    && std::rc::Rc::ptr_eq(&editor.intent, &intent)
                                    && editor.enabled == enabled
                                {
                                    editor.intent = std::rc::Rc::new(());
                                    editor.enabled = !enabled;
                                    view.error = None;
                                    cx.notify();
                                }
                            }));
                        }
                    }),
            ),
    );
    if let Some(error) = error {
        body = body.child(
            div()
                .id("mcp-editor-error")
                .role(gpui::Role::Status)
                .aria_label(error.to_owned())
                .child(error.to_owned()),
        );
    }
    body.into_any_element()
}

fn render_transport(
    (selected, intent): (HostMcpTransport, std::rc::Rc<()>),
    busy: bool,
    (weak, context): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
    ),
    app: &App,
) -> AnyElement {
    let label = match selected {
        HostMcpTransport::Stdio => "Stdio",
        HostMcpTransport::Http => "Streamable HTTP",
        HostMcpTransport::Unknown => "Unknown transport",
    };
    let select = crate::components::select_trigger(Button::new("mcp-transport"), busy, app)
        .label(label)
        .accessibility_label("Transport")
        .w_full()
        .disabled(busy)
        .dropdown_menu(move |menu, _, _| {
            [
                ("Stdio", HostMcpTransport::Stdio),
                ("Streamable HTTP", HostMcpTransport::Http),
            ]
            .into_iter()
            .fold(menu, |menu, (label, transport)| {
                let weak = weak.clone();
                let context = context.clone();
                let intent = intent.clone();
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(selected == transport)
                        .on_click(move |_, _, app| {
                            if !context.is_cancelled() {
                                drop(weak.update(app, |view, cx| {
                                    if view.busy {
                                        return;
                                    }
                                    if let Some(editor) = &mut view.editor {
                                        if !std::rc::Rc::ptr_eq(&editor.intent, &intent) {
                                            return;
                                        }
                                        editor.intent = std::rc::Rc::new(());
                                        editor.transport = transport;
                                        view.error = None;
                                        cx.notify();
                                    }
                                }));
                            }
                        }),
                )
            })
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::ICON_GAP))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .line_height(px(RELAXED_LINE_HEIGHT))
                .child("Transport"),
        )
        .child(select)
        .into_any_element()
}

fn render_fields(
    editor: &McpEditor,
    busy: bool,
    (weak, context): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
    ),
    (window, app): (&Window, &App),
) -> AnyElement {
    let mut body = div().w_full().flex().flex_col().gap(px(spacing::SM));
    let mut incompatible = div().w_full().flex().flex_col().gap(px(spacing::SM));
    let mut advanced = div().w_full().flex().flex_col().gap(px(spacing::SM));
    let mut advanced_configured = false;
    let mut advanced_invalid = false;
    let mut has_incompatible = false;
    for (field, label, value, optional) in [
        (
            Field::Command,
            "Command",
            &editor.command,
            editor.transport != HostMcpTransport::Stdio,
        ),
        (Field::Args, "Arguments (JSON array)", &editor.args, true),
        (
            Field::Cwd,
            "Working directory",
            &editor.cwd,
            editor.transport != HostMcpTransport::Stdio,
        ),
        (
            Field::Endpoint,
            "Endpoint URL",
            &editor.endpoint,
            editor.transport != HostMcpTransport::Http,
        ),
        (Field::Env, "Environment (JSON object)", &editor.env, true),
        (
            Field::Headers,
            "Headers (JSON object)",
            &editor.headers,
            true,
        ),
    ] {
        let applicable = match editor.transport {
            HostMcpTransport::Stdio => matches!(
                field,
                Field::Command | Field::Args | Field::Cwd | Field::Env
            ),
            HostMcpTransport::Http => matches!(field, Field::Endpoint | Field::Headers),
            HostMcpTransport::Unknown => false,
        };
        if !applicable
            && (editor.direct_new || (!value.configured && value.mode == FieldMode::Preserve))
        {
            continue;
        }
        let is_advanced = applicable && matches!(field, Field::Args | Field::Env | Field::Headers);
        if is_advanced {
            advanced_configured |= value.configured
                || value.mode == FieldMode::Clear
                || !value.input.read(app).value().is_empty();
        }
        if editor.direct_new || (applicable && !value.configured && value.mode != FieldMode::Clear)
        {
            let (input_label, help) = match field {
                Field::Args => ("Arguments (optional)", Some("JSON array of strings.")),
                Field::Env => ("Environment (optional)", Some("JSON object of strings.")),
                Field::Headers => ("Headers (optional)", Some("JSON object of strings.")),
                Field::Cwd => (label, Some(CWD_HELP)),
                _ => (label, None),
            };
            let row = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(RELAXED_LINE_HEIGHT))
                        .child(input_label),
                )
                .child(crate::components::text_input_state(
                    Input::new(&value.input)
                        .aria_label(input_label)
                        .content_type(InputContentType::Password),
                    busy,
                    false,
                    app,
                ))
                .when_some(help, |row, help| {
                    row.child(
                        div()
                            .text_size(px(META_SIZE))
                            .line_height(px(BODY_LINE_HEIGHT))
                            .text_color(app.hull_theme().text_muted)
                            .child(help),
                    )
                });
            if is_advanced {
                advanced = advanced.child(row);
            } else {
                body = body.child(row);
            }
        } else {
            if applicable {
                let row = render_field(
                    (field, label, value, optional),
                    busy,
                    (weak.clone(), context.clone(), editor.intent.clone()),
                    app,
                );
                if is_advanced {
                    advanced = advanced.child(row);
                } else {
                    body = body.child(row);
                }
            } else {
                has_incompatible = true;
                incompatible = incompatible.child(render_incompatible_field(
                    (field, label, value),
                    busy,
                    (weak.clone(), context.clone(), editor.intent.clone()),
                ));
            }
        }
        if is_advanced && value.mode == FieldMode::Replace {
            let input = value.input.read(app);
            let text = input.value();
            let (id, message, invalid) = if matches!(field, Field::Args) {
                (
                    "mcp-args-json-error",
                    "Enter a JSON array of strings.",
                    serde_json::from_str::<Vec<String>>(&text).is_err(),
                )
            } else {
                (
                    if matches!(field, Field::Env) {
                        "mcp-env-json-error"
                    } else {
                        "mcp-headers-json-error"
                    },
                    "Enter a JSON object with string values.",
                    serde_json::from_str::<std::collections::BTreeMap<String, String>>(&text)
                        .is_err(),
                )
            };
            if !text.trim().is_empty() && !input.focus_handle(app).is_focused(window) && invalid {
                advanced_invalid = true;
                advanced = advanced.child(
                    div()
                        .id(id)
                        .role(gpui::Role::Status)
                        .aria_label(message)
                        .text_color(app.hull_theme().status_error)
                        .text_size(px(META_SIZE))
                        .child(message)
                        .test_support(),
                );
            }
        }
    }
    let expanded = editor.advanced_expanded;
    let intent = editor.intent.clone();
    let disclosure = action_button("mcp-advanced", ActionVariant::Ghost, ActionSize::Default)
        .label(if advanced_invalid {
            "Advanced · Check fields"
        } else if advanced_configured {
            "Advanced · Configured"
        } else {
            "Advanced"
        })
        .icon(if expanded {
            gpui_component::IconName::ChevronDown
        } else {
            gpui_component::IconName::ChevronRight
        })
        .accessibility_label(match (expanded, advanced_invalid, advanced_configured) {
            (true, true, _) => "Collapse Advanced, check fields",
            (false, true, _) => "Expand Advanced, check fields",
            (true, false, true) => "Collapse Advanced, configured",
            (false, false, true) => "Expand Advanced, configured",
            (true, false, false) => "Collapse Advanced",
            (false, false, false) => "Expand Advanced",
        })
        .disabled(busy)
        .on_click(move |_, _, app| {
            if !context.is_cancelled() {
                drop(weak.update(app, |view, cx| {
                    if !view.busy
                        && let Some(editor) = &mut view.editor
                        && std::rc::Rc::ptr_eq(&editor.intent, &intent)
                        && editor.advanced_expanded == expanded
                    {
                        editor.advanced_expanded = !expanded;
                        cx.notify();
                    }
                }));
            }
        });
    body = body.child(disclosure);
    if expanded {
        body = body.child(advanced);
    }
    if has_incompatible {
        body = body.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .id("mcp-incompatible-fields")
                        .role(gpui::Role::Heading)
                        .aria_label("Clear before changing transport")
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("Clear before changing transport")
                        .test_support(),
                )
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(app.hull_theme().text_muted)
                        .child("Clear marks the field for removal when you save."),
                )
                .child(incompatible),
        );
    }
    body.into_any_element()
}

fn render_stale(
    editor: &McpEditor,
    busy: bool,
    weak: WeakEntity<McpSettingsView>,
    context: tokio_util::sync::CancellationToken,
) -> AnyElement {
    let mut body = div().flex().flex_col().gap(px(spacing::XS));
    if editor.original.is_none() {
        return body
            .child("This name is already in use. Choose a different name; your draft is unchanged.")
            .into_any_element();
    }
    if let Some(latest) = &editor.latest {
        let summary = latest.clone();
        let transport = match latest.transport {
            HostMcpTransport::Stdio => "stdio",
            HostMcpTransport::Http => "Streamable HTTP",
            HostMcpTransport::Unknown => "Unknown transport",
        };
        body = body
            .child(format!(
                "Current: {} · {transport} · {}. Kept fields will use the current values.",
                super::safe_server_name(Some(&latest.name)),
                if latest.enabled {
                    "Enabled"
                } else {
                    "Disabled"
                }
            ))
            .child(
                action_button(
                    "mcp-editor-use-current",
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label("Use current version")
                .disabled(busy)
                .on_click(move |_, _, app| {
                    if !context.is_cancelled() {
                        drop(weak.update(app, |view, cx| {
                            if let Some(editor) = &mut view.editor
                                && editor.latest.as_ref().is_some_and(|latest| {
                                    latest.name == summary.name
                                        && latest.revision == summary.revision
                                })
                            {
                                editor.use_current(&summary);
                                view.error = None;
                                cx.notify();
                            }
                        }));
                    }
                }),
            );
    } else if editor.reviewed {
        body = body.child("The original server is gone. Start as new to keep your draft; previously kept values must be entered again.")
            .child(action_button("mcp-editor-start-new", ActionVariant::Outline, ActionSize::Small)
                .label("Start as new").disabled(busy)
                .on_click(move |_, _, app| {
                    if !context.is_cancelled() { drop(weak.update(app, |view, cx| {
                        if let Some(editor) = &mut view.editor && editor.stale && editor.reviewed && editor.latest.is_none() { editor.start_as_new(); view.error = None; cx.notify(); }
                    })); }
                }));
    } else {
        body = body
            .child("The server changed. Review its current settings; your draft is unchanged.")
            .child(
                action_button(
                    "mcp-editor-review",
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label("Review current server")
                .disabled(busy)
                .on_click(move |_, _, app| {
                    if !context.is_cancelled() {
                        drop(weak.update(app, |view, cx| view.review_editor(cx)));
                    }
                }),
            );
    }
    body.into_any_element()
}

fn field_status(label: &'static str, status: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .items_baseline()
        .min_w_0()
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .line_height(px(RELAXED_LINE_HEIGHT))
                .child(format!("{label} · ")),
        )
        .child(
            div()
                .text_size(px(META_SIZE))
                .line_height(px(BODY_LINE_HEIGHT))
                .child(status),
        )
}

fn render_incompatible_field(
    (field, label, value): (Field, &'static str, &SecretField),
    busy: bool,
    (weak, context, intent): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
        std::rc::Rc<()>,
    ),
) -> AnyElement {
    let cleared = value.mode == FieldMode::Clear;
    let status = if cleared {
        "Marked for removal"
    } else if value.mode == FieldMode::Replace {
        "Edited"
    } else {
        "Configured"
    };
    let action = if cleared { "Undo clear" } else { "Clear" };
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .child(field_status(label, status).flex_1())
        .child(
            action_button(
                format!("mcp-{label}-{action}"),
                ActionVariant::Outline,
                ActionSize::Small,
            )
            .flex_shrink_0()
            .label(action)
            .accessibility_label(format!("{action} {label}"))
            .disabled(busy)
            .on_click(move |_, _, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        if view.busy {
                            return;
                        }
                        if let Some(editor) = &mut view.editor {
                            if !std::rc::Rc::ptr_eq(&editor.intent, &intent) {
                                return;
                            }
                            editor.intent = std::rc::Rc::new(());
                            let value = editor.field_mut(field);
                            if cleared {
                                value.mode = value
                                    .mode_before_clear
                                    .take()
                                    .unwrap_or(FieldMode::Preserve);
                            } else {
                                value.mode_before_clear = Some(value.mode);
                                value.mode = FieldMode::Clear;
                            }
                            view.error = None;
                            cx.notify();
                        }
                    }));
                }
            }),
        )
        .into_any_element()
}

fn render_field(
    (field, label, value, optional): (Field, &'static str, &SecretField, bool),
    busy: bool,
    (weak, context, intent): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
        std::rc::Rc<()>,
    ),
    app: &App,
) -> AnyElement {
    let status = if value.mode == FieldMode::Clear {
        "Marked for removal"
    } else if value.mode == FieldMode::Replace {
        "Edited"
    } else {
        "Configured"
    };
    let mut row = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(field_status(label, status));
    let mut controls = div().flex().gap(px(spacing::XS));
    for (text, mode) in [
        ("Keep", FieldMode::Preserve),
        ("Replace", FieldMode::Replace),
        ("Clear", FieldMode::Clear),
    ] {
        if value.mode == mode
            || (mode == FieldMode::Clear
                && (!optional || (!value.configured && value.mode != FieldMode::Replace)))
        {
            continue;
        }
        let action_label = match (mode, value.mode) {
            (FieldMode::Preserve, FieldMode::Clear) => "Undo clear",
            (FieldMode::Preserve, FieldMode::Replace) => "Cancel replace",
            _ => text,
        };
        let button_label = if mode == FieldMode::Replace && value.mode == FieldMode::Preserve {
            match field {
                Field::Command => "Replace command…",
                Field::Cwd => "Replace directory…",
                Field::Endpoint => "Replace endpoint…",
                Field::Headers => "Replace headers…",
                _ => "Replace",
            }
        } else {
            action_label
        };
        let weak = weak.clone();
        let context = context.clone();
        let intent = intent.clone();
        controls = controls.child(
            action_button(
                format!("mcp-{label}-{text}"),
                ActionVariant::Outline,
                ActionSize::Small,
            )
            .label(button_label)
            .accessibility_label(format!("{action_label} {label}"))
            .disabled(busy)
            .on_click(move |_, _, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        if view.busy {
                            return;
                        }
                        if let Some(editor) = &mut view.editor {
                            if !std::rc::Rc::ptr_eq(&editor.intent, &intent) {
                                return;
                            }
                            editor.intent = std::rc::Rc::new(());
                            let value = editor.field_mut(field);
                            if mode == FieldMode::Preserve && value.mode == FieldMode::Clear {
                                value.mode = value
                                    .mode_before_clear
                                    .take()
                                    .unwrap_or(FieldMode::Preserve);
                            } else if value.mode != mode {
                                value.mode_before_clear =
                                    (mode == FieldMode::Clear).then_some(value.mode);
                                value.mode = mode;
                            }
                            view.error = None;
                            cx.notify();
                        }
                    }));
                }
            }),
        );
    }
    row = row.child(controls);
    if value.mode == FieldMode::Replace {
        row = row.child(crate::components::text_input_state(
            Input::new(&value.input)
                .aria_label(label)
                .content_type(InputContentType::Password),
            busy,
            false,
            app,
        ));
        if matches!(field, Field::Cwd) {
            row = row.child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(BODY_LINE_HEIGHT))
                    .text_color(app.hull_theme().text_muted)
                    .child(CWD_HELP),
            );
        }
    }
    row.into_any_element()
}
