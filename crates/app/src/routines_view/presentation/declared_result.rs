use crate::components::empty_state_note;
use crate::theme::{ActiveHullTheme as _, META_SIZE, spacing};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable};

use super::super::{
    DeclaredResultDetail, DeclaredResultLoad, DeclaredResultPageError, DeclaredResultPages,
    DeclaredResultValue, RoutinesView,
};

pub(super) fn render_declared_result_detail(
    routine: hull_core::RoutineId,
    detail: &DeclaredResultDetail,
    cx: &mut Context<RoutinesView>,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    let body = render_declared_result_body(routine, detail, cx);
    div()
        .id(format!("routine-result-detail-{routine}"))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .bg(theme.surface)
        .child(
            div()
                .text_size(px(META_SIZE))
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
    let theme = cx.hull_theme();
    let last_run = detail.last_run;
    match &detail.load {
        DeclaredResultLoad::Loading => div()
            .text_size(px(META_SIZE))
            .text_color(theme.text_muted)
            .child("Loading result…")
            .into_any_element(),
        DeclaredResultLoad::Loaded(Err(_)) => div()
            .flex()
            .items_center()
            .gap(px(spacing::XS))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("Couldn't load result."),
            )
            .child(
                Button::new(format!("routine-result-retry-{routine}"))
                    .label("Retry")
                    .small()
                    .ghost()
                    .accessibility_label("Retry declared result")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.retry_declared_result(routine, last_run, cx);
                    })),
            )
            .into_any_element(),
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
    } else if let Some(error) = pages.error {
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
    } else if matches!(pages.value, DeclaredResultValue::Text(_)) {
        content = content.child(result_status("Result pages are fully loaded.", false, cx));
    }
    if pages.total_evidence > 0 {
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
    let action = declared_result_action(pages);
    if let Some((label, retry)) = action {
        content = content.child(
            Button::new(format!("routine-result-page-{routine}"))
                .label(label)
                .small()
                .ghost()
                .disabled(pages.loading_more)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if retry {
                        this.retry_declared_result(routine, last_run, cx);
                    } else {
                        this.load_more_declared_result(routine, last_run, cx);
                    }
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
                    .text_size(px(META_SIZE))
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

fn declared_result_action(pages: &DeclaredResultPages) -> Option<(&'static str, bool)> {
    if pages.loading_more {
        None
    } else {
        match pages.error {
            Some(DeclaredResultPageError::Request) => Some(("Retry next page", true)),
            Some(DeclaredResultPageError::Changed) => Some(("Reload result", true)),
            None if pages.next_cursor.is_some() => Some(("Load next result page", false)),
            None => None,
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
            error: Some(DeclaredResultPageError::Changed),
        };
        assert_eq!(
            declared_result_action(&pages),
            Some(("Reload result", true))
        );
    }
}
