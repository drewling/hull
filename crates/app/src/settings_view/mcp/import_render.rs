use gpui::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, WeakEntity, Window, div, px,
};
use gpui_component::{Disableable as _, Selectable as _, dialog::DialogFooter, input::Input};
use gpui_kit::base::CheckboxState;
use hull_runtime::{
    HostMcpImportAction, HostMcpImportClassification, HostMcpImportEntry, HostMcpTransport,
};
use tokio_util::sync::CancellationToken;

use super::{
    McpSettingsView,
    import::{ImportChoice, ImportDraft, ImportRetry},
};
use crate::{
    components::{ActionSize, ActionVariant, action_button},
    theme::{
        ActiveHullTheme as _, BODY_LINE_HEIGHT, BODY_SIZE, META_SIZE, RELAXED_LINE_HEIGHT, spacing,
    },
};

type Owner = (WeakEntity<McpSettingsView>, CancellationToken);

pub(super) fn open(window: &mut Window, app: &mut App, weak: WeakEntity<McpSettingsView>) {
    gpui_component::WindowExt::open_dialog(window, app, move |dialog, _, app| {
        let Some(entity) = weak.upgrade() else {
            return dialog;
        };
        let view = entity.read(app);
        let Some(draft) = view.import_draft.as_ref() else {
            return dialog;
        };
        let busy = view.busy;
        let context = view.dialog_context.clone();
        let owner = (weak.clone(), context.clone());
        let body = render(
            draft,
            busy,
            (
                view.error.as_deref(),
                view.restart_required,
                view.error_id.clone(),
            ),
            owner.clone(),
            app,
        );
        let footer = render_footer(draft, (busy, view.restart_required), owner, app);
        let close = weak.clone();
        dialog
            .title(if draft.preview.is_some() {
                "Review MCP import"
            } else {
                "Import MCP servers"
            })
            .overlay_closable(!busy)
            .keyboard(!busy)
            .close_button(!busy)
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .child(body)
            .footer(footer)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, app| {
                if !context.is_cancelled() {
                    drop(close.update(app, |view, cx| view.close_draft(cx)));
                }
            })
    });
}

fn render_footer(
    draft: &ImportDraft,
    (busy, restart_required): (bool, bool),
    (weak, context): Owner,
    app: &App,
) -> DialogFooter {
    let mut footer =
        DialogFooter::new().child(crate::components::dialog_close_action("Cancel", busy));
    if let Some(preview) = &draft.preview {
        let token = preview.token.clone();
        let rendered_decisions = draft.decisions(app);
        let rendered_phase = draft.confirm_replace;
        let valid = rendered_decisions.as_ref().is_some_and(|decisions| {
            decisions
                .iter()
                .any(|decision| !matches!(decision.action, HostMcpImportAction::Skip))
        }) && !busy
            && !restart_required
            && !draft.preview_expired;
        footer = footer.child(
            action_button(
                "mcp-import-confirm",
                ActionVariant::Primary,
                ActionSize::Default,
            )
            .label(if draft.confirm_replace {
                "Confirm replacement"
            } else {
                "Import selected"
            })
            .disabled(!valid)
            .on_click(move |_, window, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        let current = view.import_draft.as_ref().is_some_and(|draft| {
                            !draft.preview_expired
                                && draft.confirm_replace == rendered_phase
                                && draft
                                    .preview
                                    .as_ref()
                                    .is_some_and(|preview| preview.token == token)
                                && draft.decisions(cx) == rendered_decisions
                        });
                        if current {
                            view.confirm_import(window, cx);
                        }
                    }));
                }
            }),
        );
    }
    footer
}

fn render(
    draft: &ImportDraft,
    busy: bool,
    (error, restart_required, error_id): (Option<&str>, bool, std::rc::Rc<()>),
    owner: Owner,
    app: &App,
) -> AnyElement {
    let mut body = div().w_full().flex().flex_col().gap(px(spacing::SM));
    if restart_required && error.is_none() {
        body = body.child(
            div()
                .id("mcp-import-restart")
                .role(gpui::Role::Status)
                .aria_label("Restart Hull before importing.")
                .child("Restart Hull before importing. A fresh preview is required afterward."),
        );
    }
    if busy {
        body = body.child(crate::components::loading_status(
            "mcp-import-loading",
            "Reading import information…",
            app,
        ));
    }
    body = if draft.preview.is_some() {
        body.child(render_preview(draft, busy, owner.clone(), app))
    } else {
        body.child(render_sources(draft, busy, error.is_some(), owner.clone()))
    };
    if let Some(error) = error {
        body = body.child(
            div()
                .id("mcp-import-error")
                .role(gpui::Role::Status)
                .aria_label(error.to_owned())
                .child(error.to_owned()),
        );
        if matches!(
            draft.retry,
            Some(ImportRetry::Projects | ImportRetry::Preview(_))
        ) {
            let (weak, context) = owner;
            let retry = draft.retry;
            let token = draft.preview.as_ref().map(|preview| preview.token.clone());
            let failure = error.to_owned();
            body = body.child(
                action_button(
                    "mcp-import-retry",
                    ActionVariant::Outline,
                    ActionSize::Small,
                )
                .label("Retry")
                .disabled(busy)
                .on_click(move |_, window, app| {
                    if !context.is_cancelled() {
                        drop(weak.update(app, |view, cx| {
                            let current = std::rc::Rc::ptr_eq(&view.error_id, &error_id)
                                && view.error.as_ref() == Some(&failure)
                                && view.import_draft.as_ref().is_some_and(|draft| {
                                    draft.retry == retry
                                        && draft
                                            .preview
                                            .as_ref()
                                            .map(|preview| preview.token.clone())
                                            == token
                                });
                            if current {
                                view.retry_import(window, cx);
                            }
                        }));
                    }
                }),
            );
        }
    }
    body.into_any_element()
}

fn render_sources(draft: &ImportDraft, busy: bool, failed: bool, owner: Owner) -> AnyElement {
    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child("Choose a registered project to preview its MCP servers.");
    if !busy && draft.projects.is_empty() && !failed {
        body = body.child("No registered projects are available to import.");
    }
    for project in &draft.projects {
        let (weak, context) = owner.clone();
        let id = project.id;
        body = body.child(
            action_button(
                format!("mcp-import-source-{id}"),
                ActionVariant::Outline,
                ActionSize::Default,
            )
            .label(super::safe_server_name(Some(&project.name)))
            .disabled(busy)
            .on_click(move |_, window, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| view.preview_import(id, window, cx)));
                }
            }),
        );
    }
    if draft.next_offset.is_some() {
        let (weak, context) = owner;
        body = body.child(
            action_button(
                "mcp-import-more-projects",
                ActionVariant::Outline,
                ActionSize::Small,
            )
            .label("Load more")
            .disabled(busy)
            .on_click(move |_, _, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| view.load_import_projects(cx)));
                }
            }),
        );
    }
    body.into_any_element()
}

fn render_preview(draft: &ImportDraft, busy: bool, owner: Owner, app: &App) -> AnyElement {
    let Some(preview) = &draft.preview else {
        return div().into_any_element();
    };
    let source = draft
        .source_name
        .as_deref()
        .map(|name| super::safe_server_name(Some(name)))
        .unwrap_or_else(|| "Selected project".into());
    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::SM))
        .child(format!("From {source} · .mcp.json"));
    for (index, (entry, choice)) in preview.entries.iter().zip(&draft.choices).enumerate() {
        body = body.child(render_entry(
            index,
            (entry, choice),
            (busy, preview.token.clone()),
            owner.clone(),
            app,
        ));
    }
    body = body.child(
        div()
            .text_size(px(META_SIZE))
            .line_height(px(BODY_LINE_HEIGHT))
            .text_color(app.hull_theme().text_muted)
            .child("Conflicts are skipped unless you choose otherwise. Servers do not start during preview. The project file stays unchanged; importing enabled servers may start them for all seats."),
    );
    if draft.confirm_replace {
        let names = preview
            .entries
            .iter()
            .zip(&draft.choices)
            .filter(|(_, choice)| matches!(choice.action, HostMcpImportAction::Replace))
            .map(|(entry, _)| super::safe_server_name(Some(&entry.name)))
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!("Replace existing servers: {names}?");
        body = body.child(
            div()
                .id("mcp-import-replace-confirmation")
                .debug_selector(|| "mcp-import-replace-confirmation".into())
                .role(gpui::Role::Status)
                .aria_label(message.clone())
                .child(message),
        );
    }
    body.into_any_element()
}

fn render_entry(
    index: usize,
    (entry, choice): (&HostMcpImportEntry, &ImportChoice),
    (busy, token): (bool, String),
    owner: Owner,
    app: &App,
) -> AnyElement {
    let theme = app.hull_theme();
    let status = match entry.classification {
        HostMcpImportClassification::New => "New",
        HostMcpImportClassification::Identical => "Identical · Skipped",
        HostMcpImportClassification::Conflict => match choice.action {
            HostMcpImportAction::Rename(_) => "Already exists · Rename",
            HostMcpImportAction::Replace => "Already exists · Replace",
            _ => "Already exists · Skipped",
        },
        HostMcpImportClassification::Invalid => "Invalid · Skipped",
    };
    let transport = match entry.transport {
        HostMcpTransport::Stdio => "stdio",
        HostMcpTransport::Http => "Streamable HTTP",
        HostMcpTransport::Unknown => "Unknown transport",
    };
    let name = super::safe_server_name(Some(&entry.name));
    let mut row = div().w_full().flex().flex_col().gap(px(spacing::XS));
    let mut header = div().w_full().flex().items_center().gap(px(spacing::XS));
    if entry.classification == HostMcpImportClassification::New {
        let (weak, context) = owner.clone();
        let current_token = token.clone();
        header = header.child(
            crate::components::checkbox(
                format!("mcp-import-new-{index}"),
                if matches!(choice.action, HostMcpImportAction::Import) {
                    CheckboxState::Checked
                } else {
                    CheckboxState::Unchecked
                },
                busy,
                app,
            )
            .accessibility_label(format!("Import {name}"))
            .on_change(move |state, _, _, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        let action = if state == CheckboxState::Checked {
                            HostMcpImportAction::Import
                        } else {
                            HostMcpImportAction::Skip
                        };
                        view.set_import_action(index, &current_token, action, cx);
                    }));
                }
            }),
        );
    }
    header = header.child(div().flex_1().min_w_0().child(format!("{name} · {status}")));
    row = row.child(
        div()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child(transport),
    );
    if entry.cwd_display.is_some() {
        row = row.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Uses the source project folder."),
        );
    }
    if entry.classification == HostMcpImportClassification::Conflict {
        let expanded = choice.resolve_expanded;
        let selected = match choice.action {
            HostMcpImportAction::Rename(_) => "Import under new name",
            HostMcpImportAction::Replace => "Replace existing",
            _ => "Skip",
        };
        let (weak, context) = owner.clone();
        let current_token = token.clone();
        header = header.child(
            action_button(
                format!("mcp-import-resolve-{index}"),
                ActionVariant::Ghost,
                ActionSize::Small,
            )
            .label("Resolve")
            .icon(if expanded {
                gpui_component::IconName::ChevronDown
            } else {
                gpui_component::IconName::ChevronRight
            })
            .accessibility_label(format!(
                "{} conflict for {name}: {selected}",
                if expanded { "Collapse" } else { "Resolve" }
            ))
            .disabled(busy)
            .on_click(move |_, _, app| {
                if !context.is_cancelled() {
                    drop(weak.update(app, |view, cx| {
                        if !view.busy
                            && let Some(draft) = &mut view.import_draft
                            && draft
                                .preview
                                .as_ref()
                                .is_some_and(|preview| preview.token == current_token)
                            && let Some(choice) = draft.choices.get_mut(index)
                            && choice.resolve_expanded == expanded
                        {
                            choice.resolve_expanded = !expanded;
                            cx.notify();
                        }
                    }));
                }
            }),
        );
    }
    row = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(header)
        .child(row);
    if entry.classification == HostMcpImportClassification::Conflict && choice.resolve_expanded {
        let mut options = div()
            .w_full()
            .flex()
            .flex_col()
            .p(px(spacing::XXS))
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border);
        for (label, action) in [
            ("Skip", HostMcpImportAction::Skip),
            (
                "Import under new name",
                HostMcpImportAction::Rename(String::new()),
            ),
            ("Replace existing", HostMcpImportAction::Replace),
        ] {
            let selected =
                std::mem::discriminant(&choice.action) == std::mem::discriminant(&action);
            options = options.child(render_choice(
                index,
                label,
                action,
                (busy, selected, token.clone()),
                owner.clone(),
            ));
        }
        row = row.child(options);
    }
    if matches!(choice.action, HostMcpImportAction::Rename(_)) {
        row = row.child(
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .line_height(px(RELAXED_LINE_HEIGHT))
                        .child("New server name"),
                )
                .child(crate::components::text_input_state(
                    Input::new(&choice.rename).aria_label("New server name"),
                    busy,
                    false,
                    app,
                )),
        );
    }
    row.into_any_element()
}

fn render_choice(
    index: usize,
    label: &'static str,
    action: HostMcpImportAction,
    (busy, selected, token): (bool, bool, String),
    (weak, context): Owner,
) -> AnyElement {
    action_button(
        format!("mcp-import-{index}-{label}"),
        ActionVariant::Ghost,
        ActionSize::Default,
    )
    .w_full()
    .justify_start()
    .label(label)
    .selected(selected)
    .disabled(busy)
    .on_click(move |_, _, app| {
        if context.is_cancelled() {
            return;
        }
        drop(weak.update(app, |view, cx| {
            view.set_import_action(index, &token, action.clone(), cx);
        }));
    })
    .into_any_element()
}
