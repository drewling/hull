use super::project_home_rendering::{project_home_raised_group, project_home_section};
use super::{
    BODY_SIZE, META_SIZE,
    completed_results::{CompletedResults, CompletedResultsPage},
    spacing,
};
use crate::components::{ActionSize, ActionVariant, action_button, section_heading};
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Disableable, h_flex};
use gpui_kit::TestSupportExt;
use std::rc::Rc;

use super::completed_results::{
    ContinuationError, OutcomeContentState, OutcomeContinuation, TitleContinuation,
    evidence::render_outcome_status,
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
        CompletedResultsPage::Loading => render_loading(model, window, cx),
        CompletedResultsPage::Failed(failure) => render_failed(model, failure.clone(), window, cx),
        CompletedResultsPage::Ready(page) => render_ready(model, page, window, cx),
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
        .child(super::widgets::loading_section_placeholder(
            "Completed results",
            3,
            cx,
        ))
        .child(completed_work_status(status, &model.focus, window, cx))
        .into_any_element()
}

fn render_failed(
    model: &CompletedResults,
    failure: std::rc::Rc<()>,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let theme = cx.hull_theme();
    let weak = cx.weak_entity();
    let action_context = model.action_context.clone();
    let offset = model.offset;
    let status = model.notice.as_ref().map_or_else(
        || "Couldn't load completed results".to_owned(),
        |notice| format!("{notice}. Couldn't load completed results"),
    );
    project_home_section(
        "Completed results",
        project_home_raised_group(
            crate::components::error_row(
                div()
                    .text_color(theme.status_error)
                    .child(completed_work_status(status, &model.focus, window, cx)),
                action_button(
                    "retry-completed-results",
                    ActionVariant::Ghost,
                    ActionSize::Small,
                )
                .debug_selector(|| "retry-completed-results".to_owned())
                .label("Retry")
                .on_click(move |_, window, cx| {
                    weak.update(cx, |results, cx| {
                        if action_context.is_cancelled()
                            || results.offset != offset
                            || !matches!(&results.items, CompletedResultsPage::Failed(current)
                                if std::rc::Rc::ptr_eq(current, &failure))
                            || results.loading_offset.is_some()
                            || results.accepting.is_some()
                        {
                            return;
                        }
                        results.focus.focus(window, cx);
                        results.notice = None;
                        results.load_page(offset, cx);
                    })
                    .ok();
                }),
            )
            .px(px(spacing::MD))
            .py(px(spacing::SM)),
            cx,
        ),
        cx,
    )
    .into_any_element()
}

fn render_ready(
    model: &CompletedResults,
    page: &hull_runtime::ProjectCompletedWorkPage,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let items = &page.items;
    if items.is_empty() && model.offset == 0 && !model.focus.is_focused(window) {
        return div().into_any_element();
    }
    let shell = cx.weak_entity();
    let rows = render_rows(model, items, window, cx);
    let status = model.status(items);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(section_heading("Completed results", None, cx))
        .child(rows)
        .child(render_paging_controls(model, page.next_offset, &shell))
        .child(completed_work_status(status, &model.focus, window, cx))
        .into_any_element()
}

fn render_rows(
    model: &CompletedResults,
    items: &[hull_core::ProjectCompletedWorkItem],
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .children(
            items
                .iter()
                .map(|item| render_result_row(model, item, window, cx)),
        )
}

fn render_result_row(
    model: &CompletedResults,
    item: &hull_core::ProjectCompletedWorkItem,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let shell = cx.weak_entity();
    let task = item.task;
    let detail = model.details.get(&task);
    let title = render_title(
        item,
        detail.and_then(|detail| detail.title.as_ref()),
        model,
        &shell,
    );
    let result = render_result(
        item,
        detail.and_then(|detail| detail.outcome.as_ref()),
        model,
        window,
        cx,
    );
    let actions = render_accept_action(model, item, &shell, cx);
    project_home_raised_group(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .child(
                h_flex()
                    .items_start()
                    .gap(px(spacing::SM))
                    .child(div().flex_1().min_w_0().child(title))
                    .child(div().flex_shrink_0().child(actions)),
            )
            .child(result),
        cx,
    )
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

fn continuation_button(
    selector: &'static str,
    task: hull_core::TaskId,
    label: &'static str,
    model: &CompletedResults,
    loading: bool,
) -> gpui_component::button::Button {
    action_button(
        format!("{selector}-{task}"),
        ActionVariant::Ghost,
        ActionSize::Small,
    )
    .debug_selector(move || selector.to_owned())
    .label(label)
    .when(loading, |action| action.role(gpui::Role::Status))
    .disabled(model.task.is_some() || model.accepting.is_some() || loading)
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
    let selection = model.selection;
    let action_context = model.action_context.clone();
    let cursor = detail.and_then(|detail| detail.next.clone());
    let failure = detail.and_then(|detail| detail.error.clone());
    let refresh = failure.as_deref() == Some(&ContinuationError::Changed);
    let weak = shell.clone();
    let loading = detail.is_some_and(|detail| detail.loading);
    continuation_button(
        "completed-result-title-more",
        item.task,
        label,
        model,
        loading,
    )
    .on_click(move |_, window, cx| {
        weak.update(cx, |results, cx| {
            if action_context.is_cancelled()
                || loading
                || !results.can_continue_item(selection, &task_item)
            {
                return;
            }
            let current = results
                .details
                .get(&task_item.task)
                .and_then(|detail| detail.title.as_ref());
            if title_action_label(current) != Some(label)
                || current.and_then(|detail| detail.next.as_ref()) != cursor.as_ref()
                || !same_continuation_failure(
                    current.and_then(|detail| detail.error.as_ref()),
                    failure.as_ref(),
                )
            {
                return;
            }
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

fn same_continuation_failure(
    current: Option<&Rc<ContinuationError>>,
    displayed: Option<&Rc<ContinuationError>>,
) -> bool {
    current.map(Rc::as_ptr) == displayed.map(Rc::as_ptr)
}

fn title_action_label(detail: Option<&TitleContinuation>) -> Option<&'static str> {
    match detail {
        None => Some("Load full title"),
        Some(detail) if detail.loading => Some("Loading title…"),
        Some(detail) if detail.error.as_deref() == Some(&ContinuationError::Changed) => {
            Some("Refresh completed results")
        }
        Some(detail) if detail.error.as_deref() == Some(&ContinuationError::Request) => {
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
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let shell = &cx.weak_entity();
    let preview = item
        .result_preview
        .as_deref()
        .unwrap_or("No result preview is available.");
    let loaded = detail.filter(|detail| detail.content == OutcomeContentState::Loaded);
    let result_text = loaded.map_or_else(|| preview.to_owned(), |detail| detail.text.clone());
    let incomplete = detail.is_some_and(|detail| detail.next.is_some())
        || (loaded.is_none() && item.result_preview_has_more);
    let accessible = if incomplete {
        format!("Result preview: {result_text}")
    } else {
        result_text.clone()
    };
    let theme = cx.hull_theme();
    let markdown = gpui_kit::base::text::TextView::markdown(
        format!("completed-result-markdown-{}", item.task),
        result_text,
    )
    .image_source(crate::transcript::links::suppress_image)
    .on_link_click(move |url, _, window, cx| {
        if !incomplete
            && let Some(destination) = crate::transcript::links::review_web_destination(url)
        {
            crate::transcript::links::confirm_browser_open(destination, window, cx);
        }
    })
    .selectable(true)
    .text_size(px(if loaded.is_some() {
        BODY_SIZE
    } else {
        META_SIZE
    }))
    .text_color(if loaded.is_some() {
        theme.text
    } else {
        theme.text_muted
    });
    let summary = div()
        .id(format!("completed-result-summary-{}", item.task))
        .role(gpui::Role::Label)
        .aria_label(accessible)
        .text_size(px(META_SIZE))
        .text_color(theme.text_muted)
        .child(markdown)
        .test_support();
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .child(summary)
        .when(incomplete, |content| {
            content.child(
                div()
                    .id(format!("completed-result-link-guidance-{}", item.task))
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .role(gpui::Role::Label)
                    .aria_label("Links open after the full outcome loads.")
                    .child("Links open after the full outcome loads.")
                    .test_support(),
            )
        });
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
        content = content.child(render_outcome_status(item, detail, model, window, cx));
    }
    if item.outcome_revision.is_some() {
        content = content.child(render_outcome_action(item, detail, model, shell));
    }
    content.into_any_element()
}

fn render_outcome_action(
    item: &hull_core::ProjectCompletedWorkItem,
    detail: Option<&OutcomeContinuation>,
    model: &CompletedResults,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    let Some(action) = outcome_action(detail) else {
        return div().into_any_element();
    };
    let task_item = item.clone();
    let selection = model.selection;
    let action_context = model.action_context.clone();
    let weak = shell.clone();
    let loading = action == OutcomeAction::Loading;
    let failure = detail.and_then(|detail| detail.error.clone());
    continuation_button(
        "completed-result-outcome-more",
        item.task,
        action.label(),
        model,
        loading,
    )
    .on_click(move |_, window, cx| {
        weak.update(cx, |results, cx| {
            if action_context.is_cancelled()
                || loading
                || !results.can_continue_item(selection, &task_item)
            {
                return;
            }
            let current = results
                .details
                .get(&task_item.task)
                .and_then(|detail| detail.outcome.as_ref());
            if outcome_action(current).as_ref() != Some(&action)
                || !same_continuation_failure(
                    current.and_then(|detail| detail.error.as_ref()),
                    failure.as_ref(),
                )
            {
                return;
            }
            results.focus.focus(window, cx);
            if action == OutcomeAction::Refresh {
                results.refresh(cx);
            } else {
                results.load_full_outcome(&task_item, cx);
            }
        })
        .ok();
    })
    .into_any_element()
}

#[derive(PartialEq, Eq)]
enum OutcomeAction {
    Load,
    Loading,
    Next(hull_core::WorkOutcomeCursor),
    Retry(Option<hull_core::WorkOutcomeCursor>),
    Refresh,
}

impl OutcomeAction {
    fn label(&self) -> &'static str {
        match self {
            Self::Load => "Load full outcome",
            Self::Loading => "Loading outcome…",
            Self::Next(_) => "Load next outcome page",
            Self::Retry(_) => "Retry outcome page",
            Self::Refresh => "Refresh completed results",
        }
    }
}

fn outcome_action(detail: Option<&OutcomeContinuation>) -> Option<OutcomeAction> {
    let Some(detail) = detail else {
        return Some(OutcomeAction::Load);
    };
    if detail.loading {
        return Some(OutcomeAction::Loading);
    }
    match detail.error.as_deref() {
        Some(ContinuationError::Changed) => Some(OutcomeAction::Refresh),
        Some(ContinuationError::Request) => Some(OutcomeAction::Retry(detail.next.clone())),
        None => detail.next.clone().map(OutcomeAction::Next).or_else(|| {
            (detail.content == OutcomeContentState::NotLoaded).then_some(OutcomeAction::Load)
        }),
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
    let rendered = item.clone();
    let selection = model.selection;
    let action_context = model.action_context.clone();
    let weak = shell.clone();
    action_button(
        format!("project-home-accept-{task}"),
        ActionVariant::Outline,
        ActionSize::Default,
    )
    .debug_selector(|| "project-home-accept".to_owned())
    .label(if pending { "Accepting…" } else { "Accept" })
    .disabled(pending || model.task.is_some())
    .accessibility_label(if pending {
        format!("Accepting result: {title}")
    } else {
        format!("Accept completed result: {title}")
    })
    .on_click(move |_, window, cx| {
        if action_context.is_cancelled() {
            return;
        }
        weak.update(cx, |results, cx| {
            results.accept(&rendered, selection, window, cx);
        })
        .ok();
    })
    .into_any_element()
}

fn render_paging_controls(
    model: &CompletedResults,
    next_offset: Option<usize>,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> gpui::AnyElement {
    let offset = model.offset;
    let busy = model.task.is_some() || model.accepting.is_some();
    let page_button = |id: &'static str, label: &'static str, next: bool, target: Option<usize>| {
        let enabled = target.is_some() && !busy;
        let context = model.action_context.clone();
        let weak = shell.clone();
        action_button(id, ActionVariant::Ghost, ActionSize::Small)
            .debug_selector(move || id.to_owned())
            .label(label)
            .disabled(!enabled)
            .tab_stop(enabled)
            .on_click(move |_, window, cx| {
                let Some(target) = target else { return };
                if !enabled || context.is_cancelled() {
                    return;
                }
                weak.update(cx, |results, cx| {
                    let CompletedResultsPage::Ready(page) = &results.items else {
                        return;
                    };
                    if results.offset != offset
                        || results.task.is_some()
                        || results.accepting.is_some()
                        || (next && page.next_offset != Some(target))
                    {
                        return;
                    }
                    results.focus.focus(window, cx);
                    results.notice = None;
                    results.load_page(target, cx);
                })
                .ok();
            })
    };
    h_flex()
        .gap(px(spacing::SM))
        .child(page_button(
            "completed-results-previous",
            "Previous results",
            false,
            (offset != 0)
                .then(|| offset.saturating_sub(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE)),
        ))
        .child(page_button(
            "completed-results-next",
            "More results",
            true,
            next_offset,
        ))
        .into_any_element()
}

fn completed_work_status(
    status: String,
    focus: &gpui::FocusHandle,
    window: &gpui::Window,
    cx: &gpui::App,
) -> impl IntoElement {
    h_flex().child(
        crate::theme::focus_ring_on(
            div()
                .id("completed-results-status")
                .role(gpui::Role::Status)
                .aria_label(status.clone())
                .test_support(),
            focus,
            window,
            cx,
        )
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
        title.error = Some(Rc::new(ContinuationError::Changed));
        let mut outcome = OutcomeContinuation::default();
        outcome.error = Some(Rc::new(ContinuationError::Changed));
        assert_eq!(
            title_action_label(Some(&title)),
            Some("Refresh completed results")
        );
        assert_eq!(
            outcome_action(Some(&outcome))
                .as_ref()
                .map(OutcomeAction::label),
            Some("Refresh completed results")
        );
    }
}
