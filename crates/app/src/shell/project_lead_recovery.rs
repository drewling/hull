use super::*;
use crate::project_home::ProjectHomeSection;
use crate::theme::ActiveHullTheme as _;
use gpui_kit::TestSupportExt;
use hull_core::ProjectLeadState;

#[expect(
    clippy::too_many_lines,
    reason = "The revoked and unavailable states share one exhaustive recovery mapping."
)]
pub(super) fn project_lead_recovery(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    match &model.lead_designation {
        ProjectHomeSection::Ready(designation)
            if designation.state == ProjectLeadState::Revoked =>
        {
            let theme = cx.hull_theme();
            Some(
                div()
                    .id("project-lead-revoked-status")
                    .role(gpui::Role::Status)
                    .aria_label("This project has no lead.")
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("This project has no lead.")
                    .test_support()
                    .into_any_element(),
            )
        }
        ProjectHomeSection::Failed(_) => {
            let weak = shell.clone();
            let retry = Button::new("retry-project-lead-status")
                .label("Retry")
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, AppShell::request_project_home_load).ok();
                })
                .into_any_element();
            let theme = cx.hull_theme();
            Some(
                div()
                    .w_full()
                    .rounded(px(SURFACE_RADIUS))
                    .border_1()
                    .border_color(theme.border)
                    .p(px(spacing::MD))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(spacing::SM))
                            .child(
                                div()
                                    .id("project-lead-status-unavailable")
                                    .role(gpui::Role::Status)
                                    .aria_label("Default lead status unavailable")
                                    .text_size(px(BODY_SIZE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Default lead status unavailable")
                                    .test_support(),
                            )
                            .child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .text_color(theme.text_muted)
                                    .child("Hull couldn’t confirm whether this project’s default lead is active."),
                            )
                            .child(retry),
                    )
                    .into_any_element(),
            )
        }
        ProjectHomeSection::Ready(_) | ProjectHomeSection::Loading => None,
    }
}
