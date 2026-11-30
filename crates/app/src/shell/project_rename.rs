use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui::px;

pub(super) fn project_rename_overlay(
    input: &Entity<InputState>,
    shell: gpui::WeakEntity<AppShell>,
    error: Option<&str>,
    (project, saving): (ProjectId, bool),
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let empty = input.read(cx).value().trim().is_empty();
    let error = if empty {
        Some("Project name can’t be empty.")
    } else {
        error
    };
    let theme = cx.hull_theme();
    let title = "Rename project";
    let weak = shell.clone();
    let cancel_shell = shell;
    let owns_rename = move |shell: &AppShell| {
        !saving && shell.rename_project == Some(project) && shell.project_command_task.is_none()
    };
    crate::components::view_dialog_scrim(theme).child(
        crate::components::raised_surface(theme)
            .id("project-rename-dialog")
            .role(gpui::Role::Dialog)
            .aria_label(title)
            .w(px(crate::components::STANDARD_DIALOG_WIDTH))
            .flex()
            .flex_col()
            .text_color(theme.text)
            .child(
                div()
                    .px(px(spacing::LG))
                    .pt(px(spacing::LG))
                    .pb(px(spacing::MD + spacing::XXS))
                    .flex()
                    .flex_col()
                    .child(
                        gpui_component::dialog::DialogTitle::new()
                            .text_size(px(TITLE_SIZE))
                            .line_height(px(18.0))
                            .mb(px(spacing::SM + spacing::XXXS))
                            .child(title),
                    )
                    .child(crate::components::text_input_state(
                        gpui::Styled::h(
                            Input::new(input).w_full(),
                            px(crate::theme::CONTROL_HEIGHT),
                        ),
                        saving,
                        empty,
                        cx,
                    ))
                    .when_some(error, |content, message| {
                        content.child(
                            div()
                                .id("project-rename-error")
                                .role(gpui::Role::Status)
                                .aria_label(message.to_owned())
                                .mt(px(spacing::XS))
                                .text_size(px(META_SIZE))
                                .line_height(px(16.0))
                                .text_color(theme.status_error)
                                .child(message.to_owned()),
                        )
                    }),
            )
            .child(
                crate::components::view_dialog_footer(theme)
                    .gap(px(spacing::XS))
                    .child(
                        crate::components::action_button(
                            format!("cancel-project-rename-{project}"),
                            crate::components::ActionVariant::Outline,
                            crate::components::ActionSize::Default,
                        )
                        .label("Cancel")
                        .w(px(68.0))
                        .disabled(saving)
                        .on_click(move |_, _, cx| {
                            // The view or window may already be closed.
                            cancel_shell
                                .update(cx, |shell, cx| {
                                    if owns_rename(shell) {
                                        shell.rename_project = None;
                                        shell.project_notice = None;
                                        cx.notify();
                                    }
                                })
                                .ok();
                        }),
                    )
                    .child(
                        crate::components::action_button(
                            format!("save-project-rename-{project}"),
                            crate::components::ActionVariant::Primary,
                            crate::components::ActionSize::Default,
                        )
                        .label(if error == Some(PROJECT_RENAME_SAVE_ERROR) {
                            "Retry"
                        } else {
                            "Save"
                        })
                        .w(px(crate::theme::WIDE_RETRY_WIDTH))
                        .disabled(saving || empty)
                        .on_click(move |_, _, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, |shell, cx| {
                                if !empty && owns_rename(shell) {
                                    shell.commit_project_rename(cx);
                                }
                            })
                            .ok();
                        }),
                    ),
            ),
    )
}
