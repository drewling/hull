use super::project_home_rendering::{project_home_raised_group, project_home_section};
use super::{
    BODY_SIZE, META_SIZE,
    completed_results::{CompletedResults, CompletedResultsPage},
    spacing,
};
#[cfg(test)]
use crate::components::plain_text;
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
        match &self.items {
            CompletedResultsPage::Loading => render_loading(self, window, cx),
            CompletedResultsPage::Failed(_) => {
                project_home_section("Delivered", div(), cx).into_any_element()
            }
            CompletedResultsPage::Ready(page) => render_ready(self, page, window, cx),
        }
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
            "Delivered",
            3,
            cx,
        ))
        .child(completed_work_status(status, &model.focus, window, cx))
        .into_any_element()
}

fn render_ready(
    model: &CompletedResults,
    page: &hull_runtime::ProjectCompletedWorkPage,
    window: &gpui::Window,
    cx: &mut gpui::Context<CompletedResults>,
) -> gpui::AnyElement {
    let items = &page.items;
    if items.is_empty()
        && model.cleared == Default::default()
        && model.undo.is_none()
        && model.error.is_none()
        && model.offset == 0
        && !model.focus.is_focused(window)
    {
        return div().into_any_element();
    }
    let shell = cx.weak_entity();
    let rows = render_rows(model, items, window, cx);
    let status = if items.is_empty() && model.error.is_none() && model.loading_offset.is_none() {
        String::new()
    } else {
        model.status(items)
    };
    let action = |label: &'static str, filter: hull_core::ClearedResults| {
        action_button(label, ActionVariant::Quiet, ActionSize::Small)
            .label(label)
            .disabled(model.task.is_some() || model.accepting.is_some())
            .on_click(cx.listener(move |view, _, _, cx| view.set_cleared(filter.clone(), cx)))
    };
    let toolbar = h_flex()
        .gap(px(spacing::XS))
        .child(div().flex_1().child(section_heading("Delivered", None, cx)))
        .when_some(model.undo.clone(), |row, filter| {
            row.child(action("Undo", filter))
        })
        .when(
            model.scope.mission().is_none()
                && model.cleared != Default::default()
                && model.undo.as_ref() != Some(&Default::default()),
            |row| row.child(action("Restore cleared", Default::default())),
        )
        .when_some(items.first(), |row, item| {
            let scoped = model.scope.mission().is_some();
            row.child(action(
                if scoped { "Clear shown" } else { "Clear all" },
                if scoped {
                    let mut filter = model.cleared.clone();
                    filter.tasks.extend(items.iter().map(|item| item.task));
                    filter
                } else {
                    hull_core::ClearedResults {
                        through: Some(item.latest_delivery),
                        tasks: vec![],
                    }
                },
            ))
        });
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(toolbar)
        .child(rows)
        .when(model.offset > 0 || page.next_offset.is_some(), |content| {
            content.child(render_paging_controls(model, page.next_offset, &shell))
        })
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
    let long = crate::components::needs_message_preview;
    let needs_toggle = item.title_truncated
        || long(&item.title)
        || item.result_preview_has_more
        || item.result_preview.as_deref().is_some_and(long);
    let expanded = model.expanded.contains(&task);
    let actions = h_flex()
        .when(needs_toggle, |row| {
            row.child(
                crate::components::message_disclosure(
                    format!("result-details-{task}"),
                    expanded,
                    "for this result",
                    cx,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    if !view.expanded.remove(&task) {
                        view.expanded.insert(task);
                    }
                    cx.notify();
                })),
            )
        })
        .gap(px(spacing::XS))
        .children(render_follow_up_action(model, item, &shell))
        .child(render_accept_action(model, item, &shell, cx))
        .child(
            crate::components::quiet_icon_action(
                format!("clear-result-{task}"),
                gpui_component::IconName::Close,
                ("Clear result", format!("Clear {}", item.title)),
                cx,
            )
            .disabled(model.task.is_some() || model.accepting.is_some())
            .on_click(cx.listener(move |view, _, _, cx| {
                let mut filter = view.cleared.clone();
                filter.tasks.push(task);
                view.set_cleared(filter, cx);
            })),
        );
    project_home_raised_group(
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .child(title)
            .child(result)
            .child(actions),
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
    } else {
        text.clone()
    };
    let title = div()
        .id(format!("completed-result-title-{}", item.task))
        .role(gpui::Role::Label)
        .aria_label(label)
        .when(
            !model.expanded.contains(&item.task)
                && (item.title_truncated || crate::components::needs_message_preview(&text)),
            |title| title.truncate(),
        )
        .text_size(px(BODY_SIZE))
        .child(
            if item.title_truncated && !detail.is_some_and(|detail| detail.loaded) {
                cut_text(&text)
            } else {
                text
            },
        )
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

/// Text cut by the store: back to the last whole word, then an ellipsis.
fn cut_text(text: &str) -> String {
    let text = text.trim_end();
    let whole = text
        .rsplit_once(char::is_whitespace)
        .map_or(text, |(head, _)| head);
    format!("{}…", whole.trim_end())
}

fn result_preview_text(markdown: &str) -> String {
    match gpui_kit::base::text::editor_host::parse_markdown(markdown, Default::default()) {
        Ok(blocks) => blocks.iter().map(|block| block.text()).collect::<String>(),
        Err(_) => {
            tracing::warn!("could not parse delivered result preview");
            "Result preview is unavailable.".into()
        }
    }
}

fn continuation_button(
    selector: &'static str,
    task: hull_core::TaskId,
    label: &'static str,
    model: &CompletedResults,
) -> gpui_component::button::Button {
    action_button(
        format!("{selector}-{task}"),
        ActionVariant::Quiet,
        ActionSize::Small,
    )
    .debug_selector(move || selector.to_owned())
    .label(label)
    .disabled(model.task.is_some() || model.accepting.is_some())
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
    let failure = detail.and_then(|detail| detail.error.clone());
    let weak = shell.clone();
    continuation_button("completed-result-title-more", item.task, label, model)
        .on_click(move |_, window, cx| {
            weak.update(cx, |results, cx| {
                if action_context.is_cancelled()
                    || !results.can_continue_item(selection, &task_item)
                {
                    return;
                }
                let current = results
                    .details
                    .get(&task_item.task)
                    .and_then(|detail| detail.title.as_ref());
                if title_action_label(current) != Some(label)
                    || !same_continuation_failure(
                        current.and_then(|detail| detail.error.as_ref()),
                        failure.as_ref(),
                    )
                {
                    return;
                }
                results.focus.focus(window, cx);
                results.load_full_title(&task_item, cx);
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
    detail
        .filter(|detail| detail.error.is_some() && !detail.loading)
        .map(|_| "Retry loading title")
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
    let collapsed = !model.expanded.contains(&item.task)
        && (item.result_preview_has_more || crate::components::needs_message_preview(&result_text));
    let incomplete = detail.is_some_and(|detail| detail.next.is_some())
        || (loaded.is_none() && item.result_preview_has_more);
    let preview_text = collapsed.then(|| {
        let text = result_preview_text(preview);
        if item.result_preview_has_more {
            cut_text(&text)
        } else {
            text
        }
    });
    let accessible = if let Some(text) = &preview_text {
        format!("Result preview: {text}")
    } else if incomplete {
        format!("Result preview: {result_text}")
    } else {
        result_text.clone()
    };
    let theme = cx.hull_theme();
    let results = shell.clone();
    let path_context = item.path_context.clone();
    let markdown = gpui_kit::base::text::TextView::markdown(
        format!("completed-result-markdown-{}", item.task),
        // A cut-off preview may end inside a path, so only a complete one is linked.
        if incomplete {
            result_text
        } else {
            crate::transcript::links::linkify_paths(&result_text).into_owned()
        },
    )
    .image_source(crate::transcript::links::suppress_image)
    .link(move |link, _| (!incomplete).then(|| link.clone()))
    .on_link_click(move |url, _, window, cx| {
        if incomplete {
            return;
        }
        match crate::transcript::links::resolve_link(url, None) {
            Some(crate::transcript::links::OpenLink::Web(destination)) => {
                crate::transcript::links::open_browser(destination, cx);
            }
            Some(crate::transcript::links::OpenLink::File(path, _)) => {
                results
                    .update(cx, |results, cx| {
                        results.open_result_file(path_context.as_ref(), path, window, cx);
                    })
                    .ok();
            }
            None => {}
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
        .map(|summary| {
            if collapsed {
                summary
                    .line_clamp(3)
                    .text_ellipsis()
                    .child(preview_text.unwrap_or_default())
            } else {
                summary.child(markdown)
            }
        })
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
    let failure = detail.and_then(|detail| detail.error.clone());
    continuation_button(
        "completed-result-outcome-more",
        item.task,
        action.label(),
        model,
    )
    .on_click(move |_, window, cx| {
        weak.update(cx, |results, cx| {
            if action_context.is_cancelled() || !results.can_continue_item(selection, &task_item) {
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
    Retry(Option<hull_core::WorkOutcomeCursor>),
    Refresh,
}

impl OutcomeAction {
    fn label(&self) -> &'static str {
        match self {
            Self::Retry(_) => "Retry outcome page",
            Self::Refresh => "Refresh results",
        }
    }
}

/// The outcome loads on its own; a button appears only when that failed.
fn outcome_action(detail: Option<&OutcomeContinuation>) -> Option<OutcomeAction> {
    let detail = detail.filter(|detail| !detail.loading)?;
    match detail.error.as_deref()? {
        ContinuationError::Changed => Some(OutcomeAction::Refresh),
        ContinuationError::Request => Some(OutcomeAction::Retry(detail.next.clone())),
    }
}

/// Opens the delivering seat at this result; acceptance stays as it is.
fn render_follow_up_action(
    model: &CompletedResults,
    item: &hull_core::ProjectCompletedWorkItem,
    shell: &gpui::WeakEntity<CompletedResults>,
) -> Option<gpui::AnyElement> {
    item.delivered_by?;
    let title = if item.title_truncated {
        "result".to_owned()
    } else {
        item.title.clone()
    };
    let rendered = item.clone();
    let action_context = model.action_context.clone();
    let weak = shell.clone();
    Some(
        action_button(
            format!("project-home-follow-up-{}", item.task),
            ActionVariant::Quiet,
            ActionSize::Default,
        )
        .debug_selector(|| "project-home-follow-up".to_owned())
        .label("Follow up")
        .accessibility_label(format!("Follow up on {title}"))
        .on_click(move |_, _, cx| {
            if action_context.is_cancelled() {
                return;
            }
            weak.update(cx, |results, cx| results.follow_up(&rendered, cx))
                .ok();
        })
        .into_any_element(),
    )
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
        ActionVariant::Default,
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
        action_button(id, ActionVariant::Default, ActionSize::Default)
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
mod preview_tests {
    use super::*;

    #[test]
    fn previews_are_plain_text_and_cut_text_ends_on_a_word_with_an_ellipsis() {
        assert_eq!(
            result_preview_text(
                "Saved [plan](beds/plan.md).\n\n| Plant | Count |\n| --- | --- |\n| Mint | 2 | "
            )
            .trim(),
            "Saved plan.\nPlant Count\nMint 2"
        );
        assert_eq!(
            cut_text(&plain_text(
                "**Yes**\n```rust\nlet x = `1`;\n```\nand the rest of th"
            )),
            "Yes\nlet x = `1`;\nand the rest of…"
        );
        assert_eq!(
            plain_text("## **Yes**, `*.rs`\n#12 is 2 * 3"),
            "Yes, *.rs\n#12 is 2 * 3"
        );
        // What the user approves is what the seat asked, character for character.
        for (asked, shown) in [
            (
                "Delete build/**/*.json and **/tmp/**?",
                "Delete build/**/*.json and **/tmp/**?",
            ),
            (
                "Run ```rm a``` or ``echo `b` `` (**now**)?",
                "Run rm a or echo `b`  (now)?",
            ),
            ("```\n# **all**\n```", "# **all**"),
            (
                "**Run `rm -rf build/** dist/**`?**",
                "Run rm -rf build/** dist/**?",
            ),
            (
                "**Check ``a`b``** then run `rm build/** dist/**`",
                "Check a`b then run rm build/** dist/**",
            ),
            (
                "Use \\` to quote `**bold** text`.",
                "Use ` to quote **bold** text.",
            ),
            ("**Delete build/** now?**", "Delete build/** now?"),
            ("**Keep `a/**/b` only.** 2**3", "Keep a/**/b only. 2**3"),
        ] {
            assert_eq!(plain_text(asked), shown);
        }
        assert_eq!(cut_text("a long ti"), "a long…");
    }
}
