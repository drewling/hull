use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::{
    Disableable as _,
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use hull_runtime::HostMcpTransport;

use super::{McpSettingsView, editor::McpEditor};
use crate::theme::{
    ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, RELAXED_LINE_HEIGHT, spacing,
};

pub(super) fn open(window: &mut Window, app: &mut App, weak: WeakEntity<McpSettingsView>) {
    crate::dialogs::WindowDialogExt::open_owned_dialog(window, app, move |dialog, _, app| {
        let Some(entity) = weak.upgrade() else {
            return dialog;
        };
        let view = entity.read(app);
        let Some(editor) = view.editor.as_ref() else {
            return dialog;
        };
        let busy = view.busy;
        let context = view.dialog_context.clone();
        let intent = editor.intent.clone();
        let payload = editor.payload(app).ok();
        let valid = payload.is_some() && !busy && !view.restart_required;
        let close_weak = weak.clone();
        let close_context = context.clone();
        let save_weak = weak.clone();
        let save_context = context.clone();
        let save = crate::components::DefaultAction::new(valid, move |window, app| {
            if !save_context.is_cancelled() {
                drop(save_weak.update(app, |view, cx| {
                    let same = view.editor.as_ref().is_some_and(|editor| {
                        std::rc::Rc::ptr_eq(&editor.intent, &intent)
                            && editor.payload(cx).ok() == payload
                    });
                    if same && !view.restart_required {
                        view.save_editor(window, cx);
                    }
                }));
            }
        });
        let footer = crate::components::dialog_footer(app)
            .child(crate::components::dialog_close_action("Cancel", busy))
            .child(
                save.button("mcp-editor-save")
                    .label(if view.error.is_some() {
                        "Retry"
                    } else {
                        "Add server"
                    })
                    .accessibility_label("Confirm add server"),
            );
        dialog
            .title("Add MCP server")
            .overlay_closable(!busy)
            .keyboard(!busy)
            .close_button(!busy)
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .child(render(
                editor,
                busy,
                view.error.as_deref(),
                (weak.clone(), context),
                app,
            ))
            .footer(footer)
            .on_ok(save.confirm())
            .on_close(move |_, _, app| {
                if !close_context.is_cancelled() {
                    drop(close_weak.update(app, |view, cx| view.close_draft(cx)));
                }
            })
    });
}

fn render(
    editor: &McpEditor,
    busy: bool,
    error: Option<&str>,
    (weak, context): (
        WeakEntity<McpSettingsView>,
        tokio_util::sync::CancellationToken,
    ),
    app: &App,
) -> AnyElement {
    let theme = app.hull_theme();
    let selected = editor.transport;
    let intent = editor.intent.clone();
    let select = crate::components::select_trigger("mcp-transport", busy, app)
        .label(if selected == HostMcpTransport::Http {
            "URL"
        } else {
            "Command"
        })
        .accessibility_label("Server type")
        .w_full()
        .disabled(busy)
        .dropdown_menu(move |menu, _, _| {
            [
                ("Command", HostMcpTransport::Stdio),
                ("URL", HostMcpTransport::Http),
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
                                    if !view.busy
                                        && let Some(editor) = &mut view.editor
                                        && std::rc::Rc::ptr_eq(&editor.intent, &intent)
                                    {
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
    let label = if selected == HostMcpTransport::Http {
        "URL"
    } else {
        "Command"
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .text_size(px(BODY_SIZE))
        .line_height(px(RELAXED_LINE_HEIGHT))
        .gap(px(spacing::SM))
        .child(
            div()
                .text_size(px(BODY_SIZE))
                .line_height(px(BODY_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .child("Enabled servers may start for all seats."),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child("Name")
                .child(crate::components::text_input_state(
                    Input::new(&editor.name).aria_label("Server name"),
                    busy,
                    false,
                    app,
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child("Server type")
                .child(select),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::ICON_GAP))
                .child(label)
                .child(crate::components::text_input_state(
                    Input::new(&editor.address).aria_label(if selected == HostMcpTransport::Http {
                        "Server URL"
                    } else {
                        "Server command"
                    }),
                    busy,
                    false,
                    app,
                )),
        )
        .when(selected == HostMcpTransport::Http, |body| {
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::ICON_GAP))
                    .child("Client ID (optional)")
                    .child(crate::components::text_input_state(
                        Input::new(&editor.client_id).aria_label("OAuth client ID"),
                        busy,
                        false,
                        app,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::ICON_GAP))
                    .child("Client secret (optional)")
                    .child(crate::components::text_input_state(
                        Input::new(&editor.client_secret).aria_label("OAuth client secret"),
                        busy,
                        false,
                        app,
                    )),
            )
            .child(
                div()
                    .text_size(px(BODY_SIZE))
                    .line_height(px(BODY_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child("Only needed for servers with a pre-registered OAuth app, such as Google Drive. The secret is stored on this Mac and is never shown again."),
            )
        })
        .when_some(error, |body, error| {
            body.child(
                div()
                    .id("mcp-editor-error")
                    .role(gpui::Role::Status)
                    .aria_label(error.to_owned())
                    .child(error.to_owned()),
            )
        })
        .into_any_element()
}
