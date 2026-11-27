use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui::px;

const PROJECT_RENAME_DIALOG_WIDTH: f32 = 504.0;

pub(super) fn project_rename_overlay(
    input: &Entity<InputState>,
    shell: gpui::WeakEntity<AppShell>,
    error: Option<&str>,
    saving: bool,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let empty = input.read(cx).value().trim().is_empty();
    let error = if empty {
        Some("Project name can’t be empty.")
    } else {
        error
    };
    let theme = cx.hull_theme();
    let weak = shell.clone();
    let cancel_shell = shell;
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.overlay_scrim)
        .child(
            div()
                .w(px(PROJECT_RENAME_DIALOG_WIDTH))
                .p(px(spacing::LG))
                .flex()
                .flex_col()
                .gap(px(spacing::SM))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .text_color(theme.text)
                .child(div().text_size(px(TITLE_SIZE)).child("Rename project"))
                .child(crate::components::text_input_state(
                    Input::new(input).w_full(),
                    saving,
                    empty,
                    cx,
                ))
                .when_some(error, |dialog, message| {
                    dialog.child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.status_error)
                            .child(message.to_owned()),
                    )
                })
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(spacing::XS))
                        .child(
                            Button::new("cancel-project-rename")
                                .label("Cancel")
                                .ghost()
                                .disabled(saving)
                                .on_click(move |_, _, cx| {
                                    // The view or window may already be closed.
                                    cancel_shell
                                        .update(cx, |shell, cx| {
                                            shell.rename_project = None;
                                            shell.project_notice = None;
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            Button::new("save-project-rename")
                                .label(if error == Some(PROJECT_RENAME_SAVE_ERROR) {
                                    "Retry"
                                } else {
                                    "Save"
                                })
                                .primary()
                                .when(error == Some(PROJECT_RENAME_SAVE_ERROR), |button| {
                                    button.w(px(crate::theme::WIDE_RETRY_WIDTH))
                                })
                                .disabled(saving || empty)
                                .on_click(move |_, _, cx| {
                                    // The view or window may already be closed.
                                    weak.update(cx, AppShell::commit_project_rename).ok();
                                }),
                        ),
                ),
        )
}
