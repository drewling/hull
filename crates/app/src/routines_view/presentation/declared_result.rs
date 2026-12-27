use crate::components::{ActionSize, ActionVariant, action_button};
use crate::components::{error_state_with_button, loading_status, muted_note};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

use super::super::{DeclaredResultDetail, DeclaredResultLoad, RoutinesView};
use crate::runtime_data::ReportError;

pub(super) fn render_declared_result_detail(
    routine: hull_core::RoutineId,
    detail: &DeclaredResultDetail,
    focus: &FocusHandle,
    cx: &mut Context<RoutinesView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let body = render_declared_result_body(routine, detail, cx);
    div()
        .id(format!("routine-result-detail-{routine}"))
        .track_focus(focus)
        .tab_stop(false)
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .border_t_1()
        .border_color(theme.border)
        .rounded_b(px(crate::theme::SURFACE_RADIUS))
        .bg(theme.surface)
        .child(
            div()
                .text_size(px(META_SIZE))
                .line_height(px(15.0))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_muted)
                .child("Result"),
        )
        .child(body)
}

fn render_declared_result_body(
    routine: hull_core::RoutineId,
    detail: &DeclaredResultDetail,
    cx: &mut Context<RoutinesView>,
) -> gpui::AnyElement {
    let last_run = detail.last_run;
    match &detail.load {
        DeclaredResultLoad::Loading => {
            loading_status("routine-result-loading", "Loading result…", cx).into_any_element()
        }
        DeclaredResultLoad::Loaded(Err(failure)) if **failure == ReportError::Request => {
            let failure = failure.clone();
            let retry_id = gpui::ElementId::from(format!("routine-result-retry-{routine}"));
            error_state_with_button(
                retry_id.clone(),
                "Couldn't load result.",
                action_button(retry_id, ActionVariant::Default, ActionSize::Small)
                    .label("Retry")
                    .accessibility_label("Retry declared result")
                    .on_click(cx.listener(move |this, event, window, cx| {
                        let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_))
                            && this.declared_result_focus.contains_focused(window, cx);
                        if this.reload_declared_result(routine, last_run, &failure, cx)
                            && keyboard_owned
                            && this.declared_result.as_ref().is_some_and(|detail| {
                                detail.routine == routine
                                    && detail.last_run == last_run
                                    && matches!(detail.load, DeclaredResultLoad::Loading)
                            })
                        {
                            this.declared_result_focus.focus(window, cx);
                        }
                    })),
                cx,
            )
            .text_size(px(META_SIZE))
            .into_any_element()
        }
        DeclaredResultLoad::Loaded(Err(failure)) if **failure == ReportError::Changed => {
            let failure = failure.clone();
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(result_status(
                    "This result changed. Reload to view the current result.",
                    cx,
                ))
                .child(
                    action_button(
                        format!("routine-result-page-{routine}"),
                        ActionVariant::Default,
                        ActionSize::Small,
                    )
                    .label("Reload result")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reload_declared_result(routine, last_run, &failure, cx);
                    })),
                )
                .into_any_element()
        }
        DeclaredResultLoad::Loaded(Err(_)) => {
            muted_note("No result is linked to this run.", cx).into_any_element()
        }
        DeclaredResultLoad::Loaded(Ok(Some(text))) if !text.is_empty() => div()
            .id(format!("routine-result-text-{routine}"))
            .role(gpui::Role::Label)
            .aria_label(text.clone())
            .text_size(px(crate::theme::BODY_SIZE))
            .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
            .text_color(cx.hull_theme().text)
            .child(text.clone())
            .into_any_element(),
        DeclaredResultLoad::Loaded(Ok(Some(_))) => {
            muted_note("No result text is available.", cx).into_any_element()
        }
        DeclaredResultLoad::Loaded(Ok(None)) => {
            muted_note("No declared result for this run.", cx).into_any_element()
        }
    }
}

fn result_status(message: &'static str, cx: &mut Context<RoutinesView>) -> gpui::AnyElement {
    div()
        .id("routine-result-status")
        .role(gpui::Role::Status)
        .text_size(px(META_SIZE))
        .text_color(cx.hull_theme().status_error)
        .child(message)
        .into_any_element()
}
