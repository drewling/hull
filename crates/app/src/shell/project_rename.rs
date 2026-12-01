use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui::{Focusable as _, px};
use gpui_component::{WindowExt as _, dialog::DialogFooter};

impl AppShell {
    pub(super) fn retry_project_rename(
        &mut self,
        (project, intent, failure, draft): (ProjectId, &Rc<()>, &Rc<()>, &str),
        cx: &mut Context<Self>,
    ) -> bool {
        if self.project_command_task.is_some()
            || self.rename_project != Some(project)
            || !self
                .rename_dialog
                .as_ref()
                .is_some_and(|(_, live)| Rc::ptr_eq(live, intent))
            || !self
                .rename_failure
                .as_ref()
                .is_some_and(|(live, _)| Rc::ptr_eq(live, failure))
            || self.rename_input.read(cx).value().as_ref() != draft
        {
            return false;
        }
        self.save_project_rename(project, intent, cx);
        true
    }

    pub(super) fn show_project_rename_failure(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some((_, intent))) = (self.rename_project, &self.rename_dialog) else {
            return;
        };
        let intent = intent.clone();
        let draft = self.rename_input.read(cx).value();
        let failure = Rc::new(());
        let retry_failure = failure.clone();
        let dismiss_failure = failure.clone();
        let retry_shell = cx.weak_entity();
        let dismiss_shell = retry_shell.clone();
        let notice = cx.new(|_| {
            crate::toast_stack::Notice::error()
                .message(PROJECT_RENAME_SAVE_ERROR)
                .standalone()
                .with_dismiss("dismiss-project-rename-error")
                .on_dismiss(move |window, cx| {
                    drop(dismiss_shell.update(cx, |shell, cx| {
                        if shell
                            .rename_failure
                            .as_ref()
                            .is_some_and(|(live, _)| Rc::ptr_eq(live, &dismiss_failure))
                        {
                            shell.rename_failure = None;
                            shell
                                .rename_input
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                            cx.notify();
                        }
                    }));
                })
                .action(move |_, _| {
                    let retry_shell = retry_shell.clone();
                    let intent = intent.clone();
                    let failure = retry_failure.clone();
                    let draft = draft.clone();
                    crate::theme::toast_retry("retry-project-rename-error").on_click(
                        move |_, window, cx| {
                            drop(retry_shell.update(cx, |shell, cx| {
                                if shell.retry_project_rename(
                                    (project, &intent, &failure, draft.as_ref()),
                                    cx,
                                ) && let Some((owner, _)) = &shell.rename_dialog
                                {
                                    owner.focus(window, cx);
                                }
                            }));
                        },
                    )
                })
        });
        self.rename_failure = Some((failure, notice));
        self.project_notice = None;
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
        );
        dialog
            .title(
                div()
                    .text_size(px(15.0))
                    .line_height(px(18.0))
                    .child("Rename project"),
            )
            .px(px(24.0))
            .pt(px(23.0))
            .gap(px(20.0))
            .width(px(crate::components::STANDARD_DIALOG_WIDTH))
            .keyboard(false)
            .overlay_closable(false)
            .close_button(false)
            .on_ok(|_, _, _| false)
            .child(content)
            .footer(footer)
            .when_some(view.rename_failure.as_ref(), |dialog, (_, notice)| {
                dialog.below_surface(notice.clone())
            })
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
        .pt(px(6.0))
        .child(crate::components::text_input_state(
            gpui::Styled::h(Input::new(input).w_full(), px(crate::theme::CONTROL_HEIGHT)),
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
) -> DialogFooter {
    let cancel = shell.clone();
    let cancel_intent = intent.clone();
    DialogFooter::new()
        .child(
            crate::components::action_button(
                format!("cancel-project-rename-{project}"),
                crate::components::ActionVariant::Outline,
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
