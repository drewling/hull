use super::project_home_rendering::{
    project_home_loading_section, project_home_raised_group, project_home_section,
};
use super::{
    BODY_SIZE, META_SIZE, ProjectHomeSection, completed_results::CompletedResults, spacing,
};
use crate::components::section_heading;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex};
use gpui_kit::TestSupportExt;

use super::completed_results::{
    ContinuationError, OutcomeContentState, OutcomeContinuation, TitleContinuation,
};

impl gpui::Render for CompletedResults {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        project_home_completed_work(self, window, cx)
    }
}

fn project_home_completed_work(
    model: &CompletedResults,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    match &model.items {
        ProjectHomeSection::Loading => render_loading(model, window, cx),
        ProjectHomeSection::Failed(_) => render_failed(model, window, cx),
        ProjectHomeSection::Ready(items) => render_ready(model, items, window, cx),
    }
}

fn render_loading(
    model: &CompletedResults,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let status = model
        .notice
        .clone()
        .unwrap_or_else(|| "Loading results…".to_owned());
    div()
        .child(project_home_loading_section("Completed results", 3, cx))
        .child(completed_work_status(status, &model.focus, window, cx))
        .into_any_element()
}

fn render_failed(
    model: &CompletedResults,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let weak = cx.weak_entity();
    let offset = model.offset;
    let status = model.notice.as_ref().map_or_else(
        || "Couldn't load completed results".to_owned(),
        |notice| format!("{notice}. Couldn't load completed results"),
    );
    project_home_section(
        "Completed results",
        project_home_raised_group(
            h_flex()
                .items_center()
                .gap(px(spacing::SM))
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .child(
                    div()
                        .text_color(theme.status_error)
                        .child(completed_work_status(status, &model.focus, window, cx)),
                )
                .child(
                    Button::new("retry-completed-results")
                        .debug_selector(|| "retry-completed-results".to_owned())
                        .label("Retry")
                        .small()
                        .ghost()
                        .on_click(move |_, window, cx| {
                            weak.update(cx, |results, cx| {
                                results.focus.focus(window, cx);
                                results.notice = None;
                                results.error = None;
                                results.load_page(offset, cx);
                            })
                            .ok();
                        }),
                ),
            cx,
        ),
        cx,
    )
    .into_any_element()
}

fn render_ready(
    model: &CompletedResults,
    items: &[hull_core::ProjectCompletedWorkItem],
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    if items.is_empty() && model.offset == 0 && !model.focus.is_focused(window) {
        return div().into_any_element();
    }
    let shell = cx.weak_entity();
    let rows = render_rows(model, items, &shell, cx);
    let status = model.status(items);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(section_heading("Completed results", None, cx))
        .child(project_home_raised_group(rows, cx))
        .child(render_paging_controls(model, items, &shell))
        .child(completed_work_status(status, &model.focus, window, cx))
        .into_any_element()
}

fn render_rows(
    model: &CompletedResults,
    items: &[hull_core::ProjectCompletedWorkItem],
    shell: &gpui::WeakEntity<CompletedResults>,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::Div {
    div().w_full().flex().flex_col().children(
        items
            .iter()
            .take(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE)
            .enumerate()
            .map(|(index, item)| render_result_row(model, item, index > 0, shell, cx)),
    )
}

fn render_result_row(
    model: &CompletedResults,
    item: &hull_core::ProjectCompletedWorkItem,
    has_top_border: bool,
    shell: &gpui::WeakEntity<CompletedResults>,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let task = item.task;
    let detail = model.details.get(&task);
    let title = render_title(
        item,
        detail.and_then(|detail| detail.title.as_ref()),
        model,
        shell,
    );
    let result = render_result(
        item,
        detail.and_then(|detail| detail.outcome.as_ref()),
        model,
        shell,
        cx,
    );
    let content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(title)
        .child(result);
    let actions = render_accept_action(model, item, shell, cx);
    let theme = cx.hull_theme();
    h_flex()
        .w_full()
        .items_start()
        .gap(px(spacing::SM))
        .px(px(spacing::MD))
        .py(px(spacing::SM))
        .when(has_top_border, |row| {
            row.border_t_1().border_color(theme.border)
        })
        .child(content)
        .child(actions)
        .into_any_element()
}

fn render_title(
    item: &hull_core::ProjectCompletedWorkItem,
    detail: Option<&TitleContinuation>,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    let text = detail
        .filter(|detail| detail.loaded)
        .map_or_else(|| item.title.clone(), |detail| detail.text.clone());
    let label = if item.title_truncated && !detail.is_some_and(|detail| detail.loaded) {
        format!("Title preview: {text}")
    } else if detail.is_some_and(|detail| detail.next.is_some()) {
        format!("Loaded title text, more is available: {text}")
    } else {
        text.clone()
    };
    let title = div()
        .id(format!("completed-result-title-{}", item.task))
        .role(gpui::Role::Label)
        .aria_label(label)
        .whitespace_normal()
        .text_size(px(BODY_SIZE))
        .child(text)
        .test_support();
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(title);
    if item.title_truncated {
        content = content.child(render_title_action(item, detail, model, shell));
    }
    content.into_any_element()
}

fn render_title_action(
    item: &hull_core::ProjectCompletedWorkItem,
    detail: Option<&TitleContinuation>,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    let Some(label) = title_action_label(detail) else {
        return div().into_any_element();
    };
    let task_item = item.clone();
    let refresh = detail.is_some_and(|detail| detail.error == Some(ContinuationError::Changed));
    let weak = shell.clone();
    Button::new(format!("completed-result-title-more-{}", item.task))
        .debug_selector(|| "completed-result-title-more".to_owned())
        .label(label)
        .small()
        .ghost()
        .disabled(
            model.task.is_some() || model.accepting.is_some() || detail.is_some_and(|s| s.loading),
        )
        .on_click(move |_, window, cx| {
            let task_item = task_item.clone();
            weak.update(cx, move |results, cx| {
                results.focus.focus(window, cx);
                if refresh {
                    results.refresh(cx);
                } else {
                    results.load_full_title(&task_item, cx);
                }
            })
            .ok();
        })
        .into_any_element()
}

fn title_action_label(detail: Option<&TitleContinuation>) -> Option<&'static str> {
    match detail {
        None => Some("Load full title"),
        Some(detail) if detail.loading => Some("Loading title…"),
        Some(detail) if detail.error == Some(ContinuationError::Changed) => {
            Some("Refresh completed results")
        }
        Some(detail) if detail.error == Some(ContinuationError::Request) => {
            Some("Retry title page")
        }
        Some(detail) if detail.next.is_some() => Some("Load more title"),
        Some(detail) if detail.loaded => None,
        Some(_) => Some("Load full title"),
    }
}

fn render_result(
    item: &hull_core::ProjectCompletedWorkItem,
    detail: Option<&OutcomeContinuation>,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let preview = item
        .result_preview
        .as_deref()
        .unwrap_or("No result preview is available.");
    let result_text = detail
        .filter(|detail| detail.content == OutcomeContentState::Loaded)
        .map_or_else(|| preview.to_owned(), |detail| detail.text.clone());
    let accessible = if detail.is_some_and(|detail| detail.next.is_some())
        || (detail.is_none() && item.result_preview_has_more)
    {
        format!("Result preview: {result_text}")
    } else {
        result_text.clone()
    };
    let theme = cx.hull_theme();
    let summary = div()
        .id(format!("completed-result-summary-{}", item.task))
        .role(gpui::Role::Label)
        .aria_label(accessible)
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(result_text)
        .test_support();
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(summary);
    if detail.is_some_and(|detail| detail.content == OutcomeContentState::Missing) {
        content = content.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("No outcome is available."),
        );
    }
    if let Some(detail) = detail
        .filter(|detail| detail.error.is_some() || detail.content == OutcomeContentState::Loaded)
    {
        content = content.child(render_outcome_status(detail, cx));
    }
    if item.outcome_revision.is_some() {
        content = content.child(render_outcome_action(item, detail, model, shell));
    }
    content.into_any_element()
}

fn render_outcome_status(detail: &OutcomeContinuation, cx: &gpui::App) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let message = match detail.error {
        Some(ContinuationError::Changed) => Some("This result changed. Refresh completed results."),
        Some(ContinuationError::Request) => {
            Some("Couldn't load the next outcome page. Loaded text is preserved.")
        }
        None if detail.next.is_some() => Some("More outcome pages are available."),
        None if detail.content == OutcomeContentState::Loaded => {
            Some("Outcome pages are fully loaded.")
        }
        None => None,
    };
    let mut status = div().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(message) = message {
        status = status.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(if detail.error.is_some() {
                    theme.status_error
                } else {
                    theme.text_muted
                })
                .child(message),
        );
    }
    if let Some(total) = detail.total_evidence {
        status = status.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(format!(
                    "Evidence references loaded: {} of {total}.",
                    detail.evidence.len()
                )),
        );
    }
    status.into_any_element()
}

fn render_outcome_action(
    item: &hull_core::ProjectCompletedWorkItem,
    detail: Option<&OutcomeContinuation>,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    let Some(label) = outcome_action_label(detail) else {
        return div().into_any_element();
    };
    let task_item = item.clone();
    let refresh = detail.is_some_and(|detail| detail.error == Some(ContinuationError::Changed));
    let weak = shell.clone();
    Button::new(format!("completed-result-outcome-more-{}", item.task))
        .debug_selector(|| "completed-result-outcome-more".to_owned())
        .label(label)
        .small()
        .ghost()
        .disabled(
            model.task.is_some() || model.accepting.is_some() || detail.is_some_and(|s| s.loading),
        )
        .on_click(move |_, window, cx| {
            let task_item = task_item.clone();
            weak.update(cx, move |results, cx| {
                results.focus.focus(window, cx);
                if refresh {
                    results.refresh(cx);
                } else {
                    results.load_full_outcome(&task_item, cx);
                }
            })
            .ok();
        })
        .into_any_element()
}

fn outcome_action_label(detail: Option<&OutcomeContinuation>) -> Option<&'static str> {
    match detail {
        None => Some("Load full outcome"),
        Some(detail) if detail.loading => Some("Loading outcome…"),
        Some(detail) if detail.error == Some(ContinuationError::Changed) => {
            Some("Refresh completed results")
        }
        Some(detail) if detail.error == Some(ContinuationError::Request) => {
            Some("Retry outcome page")
        }
        Some(detail) if detail.next.is_some() => Some("Load next outcome page"),
        Some(detail) if detail.content != OutcomeContentState::NotLoaded => None,
        Some(_) => Some("Load full outcome"),
    }
}

fn render_accept_action(
    model: &CompletedResults,
    item: &hull_core::ProjectCompletedWorkItem,
    shell: &gpui::WeakEntity<CompletedResults>,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    if item.accepted_at.is_some() {
        let theme = cx.hull_theme();
        return div()
            .id(format!("project-home-accepted-{}", item.task))
            .role(gpui::Role::Label)
            .aria_label(if item.title_truncated {
                "Accepted result".to_owned()
            } else {
                format!("Accepted: {}", item.title)
            })
            .h_6()
            .px_2()
            .flex()
            .items_center()
            .text_sm()
            .text_color(theme.text_muted)
            .child("Accepted")
            .test_support()
            .into_any_element();
    }
    let task = item.task;
    let title = if item.title_truncated {
        "result".to_owned()
    } else {
        item.title.clone()
    };
    let pending = model.accepting == Some(task);
    let weak = shell.clone();
    Button::new(format!("project-home-accept-{task}"))
        .debug_selector(|| "project-home-accept".to_owned())
        .label(if pending { "Accepting…" } else { "Accept" })
        .small()
        .ghost()
        .disabled(pending || model.task.is_some())
        .accessibility_label(if pending {
            format!("Accepting result: {title}")
        } else {
            format!("Accept completed result: {title}")
        })
        .on_click(move |_, window, cx| {
            weak.update(cx, |results, cx| {
                results.focus.focus(window, cx);
                results.accept(task, cx);
            })
            .ok();
        })
        .into_any_element()
}

fn render_paging_controls(
    model: &CompletedResults,
    items: &[hull_core::ProjectCompletedWorkItem],
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    h_flex()
        .gap(px(spacing::SM))
        .child(render_previous_page_button(
            model.offset,
            model.task.is_some() || model.accepting.is_some(),
            shell.clone(),
        ))
        .child(render_next_page_button(
            model.offset,
            items.len() > hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE
                && model.task.is_none()
                && model.accepting.is_none(),
            shell.clone(),
        ))
        .into_any_element()
}

fn render_previous_page_button(
    offset: usize,
    busy: bool,
    weak: gpui::WeakEntity<CompletedResults>,
) -> Button {
    Button::new("completed-results-previous")
        .debug_selector(|| "completed-results-previous".to_owned())
        .label("Previous results")
        .small()
        .ghost()
        .disabled(offset == 0 || busy)
        .tab_stop(offset != 0 && !busy)
        .on_click(move |_, window, cx| {
            weak.update(cx, |results, cx| {
                results.focus.focus(window, cx);
                results.notice = None;
                results.error = None;
                results.load_page(
                    offset.saturating_sub(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE),
                    cx,
                );
            })
            .ok();
        })
}

fn render_next_page_button(
    offset: usize,
    can_load_more: bool,
    weak: gpui::WeakEntity<CompletedResults>,
) -> Button {
    Button::new("completed-results-next")
        .debug_selector(|| "completed-results-next".to_owned())
        .label("More results")
        .small()
        .ghost()
        .disabled(!can_load_more)
        .tab_stop(can_load_more)
        .on_click(move |_, window, cx| {
            weak.update(cx, |results, cx| {
                results.focus.focus(window, cx);
                results.notice = None;
                results.error = None;
                results.load_page(
                    offset.saturating_add(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE),
                    cx,
                );
            })
            .ok();
        })
}

fn completed_work_status(
    status: String,
    focus: &gpui::FocusHandle,
    window: &gpui::Window,
    cx: &gpui::App,
) -> impl IntoElement {
    let theme = cx.hull_theme();
    h_flex().child(
        div()
            .id("completed-results-status")
            .role(gpui::Role::Status)
            .aria_label(status.clone())
            .test_support()
            .track_focus(&focus.clone().tab_stop(true))
            .tab_stop(true)
            .rounded(px(crate::theme::CONTROL_RADIUS))
            .border_1()
            .border_color(if focus.is_focused(window) {
                theme.focus
            } else {
                theme.border.opacity(0.)
            })
            .text_size(px(META_SIZE))
            .child(status),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_title_and_outcome_pages_offer_explicit_refresh() {
        let mut title = TitleContinuation::default();
        title.error = Some(ContinuationError::Changed);
        let mut outcome = OutcomeContinuation::default();
        outcome.error = Some(ContinuationError::Changed);
        assert_eq!(
            title_action_label(Some(&title)),
            Some("Refresh completed results")
        );
        assert_eq!(
            outcome_action_label(Some(&outcome)),
            Some("Refresh completed results")
        );
    }
}
