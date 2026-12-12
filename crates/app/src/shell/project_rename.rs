use super::*;
use crate::dialogs::WindowDialogExt as _;
use crate::theme::ActiveHullTheme as _;
use crate::toast_stack::ToastWindowExt as _;
use gpui::{Focusable as _, px};
use gpui_component::dialog::DialogFooter;

pub(super) struct ProjectRenameToast;

impl AppShell {
    /// Shows a failed save as the shared top toast. The dialog keeps the draft, so Save retries.
    pub(super) fn show_project_rename_failure(&mut self, cx: &mut Context<Self>) {
        let window = self.window_handle;
        let shell = cx.weak_entity();
        cx.defer(move |cx| {
            drop(window.update(cx, |_, window, cx| {
                window.push_toast(
                    crate::toast_stack::Notice::error()
                        .id::<ProjectRenameToast>()
                        .message(PROJECT_RENAME_SAVE_ERROR)
                        .with_dismiss("dismiss-project-rename-error")
                        .on_dismiss(move |window, cx| {
                            drop(shell.update(cx, |shell, cx| {
                                if shell.rename_dialog.is_some() {
                                    shell
                                        .rename_input
                                        .read(cx)
                                        .focus_handle(cx)
                                        .focus(window, cx);
                                }
                            }));
                        }),
                    cx,
                );
            }));
        });
    }

    pub(super) fn clear_project_rename_failure(&self, cx: &mut Context<Self>) {
        let window = self.window_handle;
        cx.defer(move |cx| {
            drop(window.update(cx, |_, window, cx| {
                window.remove_toast::<ProjectRenameToast>(cx);
            }));
        });
    }
}

pub(super) fn open_project_rename(
    shell: gpui::WeakEntity<AppShell>,
    project: ProjectId,
    intent: Rc<()>,
    window: &mut Window,
    cx: &mut gpui::App,
) -> gpui::FocusHandle {
    window.open_owned_dialog(cx, move |dialog, _, app| {
        let Some(entity) = shell.upgrade() else {
            return dialog;
        };
        let view = entity.read(app);
        let saving = view.project_command_task.is_some();
        let current = view.rename_project == Some(project)
            && view
                .rename_dialog
                .as_ref()
                .is_some_and(|(_, live)| Rc::ptr_eq(live, &intent));
        let empty = view.rename_input.read(app).value().trim().is_empty();
        let error = if empty {
            Some("Project name can’t be empty.")
        } else {
            view.project_notice.as_deref()
        };
        let content = rename_content(&view.rename_input, (saving, empty), error, app);
        let footer = rename_footer(
            (project, intent.clone()),
            shell.clone(),
            (saving || !current, empty),
            app,
        );
        let cancel_shell = shell.clone();
        let cancel_intent = intent.clone();
        dialog
            .title("Rename project")
            .gap(px(crate::components::DIALOG_CONTENT_GAP))
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .overlay_closable(false)
            .close_button(false)
            .on_ok(|_, _, _| false)
            // Escape runs the same cleanup as Cancel and stays shut while saving.
            .on_cancel(move |_, _, app| {
                cancel_shell
                    .update(app, |view, cx| {
                        view.cancel_project_rename(project, &cancel_intent, cx)
                    })
                    .ok()
                    .flatten()
                    .is_some()
            })
            .child(content)
            .footer(footer)
    })
}

fn rename_content(
    input: &Entity<InputState>,
    (saving, empty): (bool, bool),
    error: Option<&str>,
    app: &gpui::App,
) -> gpui::Div {
    let theme = app.hull_theme();
    div()
        .child(crate::components::text_input_state(
            Input::new(input).w_full(),
            saving,
            empty,
            app,
        ))
        .when_some(error, |content, error| {
            content.child(
                div()
                    .id("project-rename-error")
                    .role(gpui::Role::Status)
                    .aria_label(error.to_owned())
                    .mt(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .line_height(px(16.0))
                    .text_color(theme.status_error)
                    .child(error.to_owned()),
            )
        })
}

fn rename_footer(
    (project, intent): (ProjectId, Rc<()>),
    shell: gpui::WeakEntity<AppShell>,
    (disabled, empty): (bool, bool),
    cx: &gpui::App,
) -> DialogFooter {
    let cancel = shell.clone();
    let cancel_intent = intent.clone();
    crate::components::dialog_footer(cx)
        .child(
            crate::components::action_button(
                format!("cancel-project-rename-{project}"),
                crate::components::ActionVariant::Default,
                crate::components::ActionSize::Default,
            )
            .label("Cancel")
            .w(px(68.0))
            .disabled(disabled)
            .on_click(move |_, window, app| {
                let owner = cancel
                    .update(app, |view, cx| {
                        view.cancel_project_rename(project, &cancel_intent, cx)
                    })
                    .ok()
                    .flatten();
                if let Some(owner) = owner {
                    window.close_owned_dialog(&owner, app);
                }
            }),
        )
        .child(
            crate::components::action_button(
                format!("save-project-rename-{project}"),
                crate::components::ActionVariant::Primary,
                crate::components::ActionSize::Default,
            )
            .label("Save")
            .w(px(crate::theme::WIDE_RETRY_WIDTH))
            .disabled(disabled || empty)
            .on_click(move |_, _, app| {
                drop(shell.update(app, |view, cx| {
                    view.save_project_rename(project, &intent, cx)
                }));
            }),
        )
}
