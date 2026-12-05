use crate::components::{ActionSize, ActionVariant, action_button};
use crate::components::{empty_state_note, error_state_with_button, loading_status};
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, px,
};

use super::super::{
    DeclaredResultAction, DeclaredResultDetail, DeclaredResultLoad, DeclaredResultPageError,
    DeclaredResultPages, DeclaredResultValue, RoutinesView,
};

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
        DeclaredResultLoad::Loaded(Err(failure)) => {
            let failure = failure.clone();
            let retry_id = gpui::ElementId::from(format!("routine-result-retry-{routine}"));
            error_state_with_button(
                retry_id.clone(),
                "Couldn't load result.",
                action_button(retry_id, ActionVariant::Quiet, ActionSize::Small)
                    .label("Retry")
                    .accessibility_label("Retry declared result")
                    .on_click(cx.listener(move |this, event, window, cx| {
                        let keyboard_owned = matches!(event, gpui::ClickEvent::Keyboard(_))
                            && this.declared_result_focus.contains_focused(window, cx);
                        if this.activate_declared_result_action(
                            routine,
                            last_run,
                            (&DeclaredResultAction::RetryFirstPage, Some(&failure)),
                            cx,
                        ) && keyboard_owned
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
        DeclaredResultLoad::Loaded(Ok(pages)) => {
            render_declared_result_pages(routine, last_run, pages, cx)
        }
    }
}

fn render_declared_result_pages(
    routine: hull_core::RoutineId,
    last_run: hull_core::RoutineLastRun,
    pages: &DeclaredResultPages,
    cx: &mut Context<RoutinesView>,
) -> gpui::AnyElement {
    let mut content = render_declared_result_value(routine, &pages.value, cx);
    if pages.loading_more {
        content = content.child(result_status("Loading next result page…", false, cx));
    } else if let Some(error) = pages.error.as_deref() {
        let message = match error {
            DeclaredResultPageError::Request => {
                "Couldn't load the next page. Loaded result content is preserved."
            }
            DeclaredResultPageError::Changed => {
                "This result changed. Reload to view the current result."
            }
        };
        content = content.child(result_status(message, true, cx));
    } else if pages.next_cursor.is_some() {
        content = content.child(result_status("More result pages are available.", false, cx));
    }
    if u64::try_from(pages.evidence.len()).is_ok_and(|count| count < pages.total_evidence) {
        content = content.child(result_status(
            &format!(
                "Evidence references loaded: {} of {}.",
                pages.evidence.len(),
                pages.total_evidence
            ),
            false,
            cx,
        ));
    }
    if let Some(action) = pages.action() {
        let failure = pages.error.clone();
        content = content.child(
            action_button(
                format!("routine-result-page-{routine}"),
                ActionVariant::Quiet,
                ActionSize::Small,
            )
            .label(action.label())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.activate_declared_result_action(
                    routine,
                    last_run,
                    (&action, failure.as_ref()),
                    cx,
                );
            })),
        );
    }
    content.into_any_element()
}

fn render_declared_result_value(
    routine: hull_core::RoutineId,
    value: &DeclaredResultValue,
    cx: &mut Context<RoutinesView>,
) -> gpui::Div {
    let theme = cx.hull_theme();
    let mut content = div().w_full().flex().flex_col().gap(px(spacing::XS));
    match value {
        DeclaredResultValue::Text(text) if !text.is_empty() => {
            content = content.child(
                div()
                    .id(format!("routine-result-text-{routine}"))
                    .role(gpui::Role::Label)
                    .aria_label(text.clone())
                    .text_size(px(crate::theme::BODY_SIZE))
                    .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                    .text_color(theme.text)
                    .child(text.clone()),
            );
        }
        DeclaredResultValue::Text(_) => {
            content = content.child(empty_state_note("No result text is available.", cx));
        }
        DeclaredResultValue::NoDeclaration => {
            content = content.child(empty_state_note("No declared result for this run.", cx));
        }
        DeclaredResultValue::DifferentSource | DeclaredResultValue::BindingMismatch => {
            content = content.child(empty_state_note("No result is linked to this run.", cx));
        }
    }
    content
}

impl DeclaredResultAction {
    fn label(&self) -> &'static str {
        match self {
            Self::LoadNext(_) => "Load next result page",
            Self::RetryNext(_) => "Retry next page",
            Self::Reload => "Reload result",
            Self::RetryFirstPage => "Retry",
        }
    }
}

fn result_status(message: &str, error: bool, cx: &mut Context<RoutinesView>) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    div()
        .id(format!("routine-result-status-{message}"))
        .role(gpui::Role::Status)
        .text_size(px(META_SIZE))
        .text_color(if error {
            theme.status_error
        } else {
            theme.text_muted
        })
        .child(message.to_owned())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_result_continuation_offers_reload_not_cursor_retry() {
        let pages = DeclaredResultPages {
            value: DeclaredResultValue::Text(String::new()),
            outcome_revision: None,
            total_text_bytes: 0,
            next_cursor: None,
            evidence: Vec::new(),
            total_evidence: 0,
            loading_more: false,
            error: Some(std::rc::Rc::new(DeclaredResultPageError::Changed)),
        };
        let action = pages.action().unwrap();
        assert_eq!(action, DeclaredResultAction::Reload);
        assert_eq!(action.label(), "Reload result");
    }
}
