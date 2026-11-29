use super::*;
use crate::theme::ActiveHullTheme as _;
use gpui::px;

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
                .w(px(crate::components::STANDARD_DIALOG_WIDTH))
                .flex()
                .flex_col()
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(theme.border)
                .bg(theme.raised)
                .text_color(theme.text)
                .child(
                    div()
                        .px(px(spacing::LG))
                        .pt(px(spacing::LG))
                        .pb(px(spacing::MD + spacing::XXS))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(TITLE_SIZE))
                                .line_height(px(18.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .mb(px(spacing::SM + spacing::XXXS))
                                .child("Rename project"),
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
                                    .mt(px(spacing::XS))
                                    .text_size(px(META_SIZE))
                                    .line_height(px(16.0))
                                    .text_color(theme.status_error)
                                    .child(message.to_owned()),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .border_t_1()
                        .border_color(theme.border)
                        .px(px(spacing::LG))
                        .py(px(spacing::LG))
                        .justify_end()
                        .gap(px(spacing::XS))
                        .child(
                            crate::components::action_button(
                                "cancel-project-rename",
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
                                        shell.rename_project = None;
                                        shell.project_notice = None;
                                        cx.notify();
                                    })
                                    .ok();
                            }),
                        )
                        .child(
                            crate::components::action_button(
                                "save-project-rename",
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
                                weak.update(cx, AppShell::commit_project_rename).ok();
                            }),
                        ),
                ),
        )
}
