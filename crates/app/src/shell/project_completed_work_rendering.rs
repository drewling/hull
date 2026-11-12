use super::project_home_rendering::{
    project_home_loading_section, project_home_raised_group, project_home_section,
};
use super::{AppShell, BODY_SIZE, META_SIZE, ProjectHomeModel, ProjectHomeSection, spacing};
use crate::components::section_heading;
use crate::theme::ActiveHullTheme as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{Disableable, Sizable, h_flex};
use gpui_kit::TestSupportExt;

pub(super) fn project_home_completed_work(
    model: &ProjectHomeModel,
    shell: &gpui::WeakEntity<AppShell>,
    focus: &gpui::FocusHandle,
    window: &gpui::Window,
    cx: &gpui::App,
) -> gpui::AnyElement {
    let items = match &model.completed_work {
        ProjectHomeSection::Loading => {
            let status = model
                .acceptance_notice
                .clone()
                .unwrap_or_else(|| "Loading results…".to_owned());
            return div()
                .child(project_home_loading_section("Completed results", 3, cx))
                .child(completed_work_status(status, focus, window, cx))
                .into_any_element();
        }
        ProjectHomeSection::Failed(_) => {
            let theme = cx.hull_theme();
            let weak = shell.clone();
            let offset = model.completed_work_offset;
            let status = model.acceptance_notice.as_ref().map_or_else(
                || "Couldn't load completed results".to_owned(),
                |notice| format!("{notice}. Couldn't load completed results"),
            );
            return project_home_section(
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
                                .child(completed_work_status(status, focus, window, cx)),
                        )
                        .child(
                            Button::new("retry-completed-results")
                                .debug_selector(|| "retry-completed-results".to_owned())
                                .label("Retry")
                                .small()
                                .ghost()
                                .on_click(move |_, window, cx| {
                                    // The view may have been closed before the click.
                                    weak.update(cx, |shell, cx| {
                                        shell.project_completed_work_focus.focus(window, cx);
                                        if let Some(home) = shell.project_home.as_mut() {
                                            home.acceptance_notice = None;
                                            home.acceptance_error = None;
                                        }
                                        shell.load_completed_work_page(offset, cx);
                                    })
                                    .ok();
                                }),
                        ),
                    cx,
                ),
                cx,
            )
            .into_any_element();
        }
        ProjectHomeSection::Ready(items) => items,
    };
    if items.is_empty() && model.completed_work_offset == 0 && !focus.is_focused(window) {
        return div().into_any_element();
    }
    let theme = cx.hull_theme();
    let mut rows = div().w_full().flex().flex_col();
    for (index, item) in items
        .iter()
        .take(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE)
        .enumerate()
    {
        let accepted = item.accepted_at.is_some();
        let pending = model.accepting_work == Some(item.task);
        let task = item.task;
        let weak = shell.clone();
        let result = item
            .completion
            .as_ref()
            .map(|completion| completion.result.as_str())
            .unwrap_or("Completed");
        rows = rows.child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(spacing::SM))
                .px(px(spacing::MD))
                .py(px(spacing::SM))
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXXS))
                        .child(
                            div()
                                .id(format!("completed-result-title-{task}"))
                                .role(gpui::Role::Label)
                                .aria_label(item.title.clone())
                                .truncate()
                                .text_size(px(BODY_SIZE))
                                .child(item.title.clone())
                                .test_support(),
                        )
                        .child(
                            div()
                                .id(format!("completed-result-summary-{task}"))
                                .role(gpui::Role::Label)
                                .aria_label(result.to_owned())
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child(result.to_owned())
                                .test_support(),
                        ),
                )
                .child(if accepted {
                    div()
                        .id(format!("project-home-accepted-{task}"))
                        .role(gpui::Role::Label)
                        .aria_label(format!("Accepted: {}", item.title))
                        .h_6()
                        .px_2()
                        .flex()
                        .items_center()
                        .text_sm()
                        .text_color(theme.text_muted)
                        .child("Accepted")
                        .test_support()
                        .into_any_element()
                } else {
                    Button::new(format!("project-home-accept-{task}"))
                        .debug_selector(|| "project-home-accept".to_owned())
                        .label(if pending { "Accepting…" } else { "Accept" })
                        .small()
                        .ghost()
                        .disabled(pending)
                        .accessibility_label(if pending {
                            format!("Accepting: {}", item.title)
                        } else {
                            format!("Accept completed result: {}", item.title)
                        })
                        .on_click(move |_, window, cx| {
                            weak.update(cx, |shell, cx| {
                                shell.project_completed_work_focus.focus(window, cx);
                                shell.accept_completed_work(task, cx)
                            })
                            .ok();
                        })
                        .into_any_element()
                }),
        );
    }
    let mut section = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(section_heading("Completed results", None, cx))
        .child(project_home_raised_group(rows, cx));
    let offset = model.completed_work_offset;
    let previous_shell = shell.clone();
    let next_shell = shell.clone();
    section = section.child(
        h_flex()
            .gap(px(spacing::SM))
            .child(
                Button::new("completed-results-previous")
                    .debug_selector(|| "completed-results-previous".to_owned())
                    .label("Previous results")
                    .small()
                    .ghost()
                    .disabled(offset == 0 || model.accepting_work.is_some())
                    .tab_stop(offset != 0 && model.accepting_work.is_none())
                    .on_click(move |_, window, cx| {
                        previous_shell
                            .update(cx, |shell, cx| {
                                shell.project_completed_work_focus.focus(window, cx);
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.acceptance_notice = None;
                                    home.acceptance_error = None;
                                }
                                shell.load_completed_work_page(
                                    offset.saturating_sub(
                                        hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE,
                                    ),
                                    cx,
                                )
                            })
                            .ok();
                    }),
            )
            .child(
                Button::new("completed-results-next")
                    .debug_selector(|| "completed-results-next".to_owned())
                    .label("More results")
                    .small()
                    .ghost()
                    .disabled(
                        items.len() <= hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE
                            || model.accepting_work.is_some(),
                    )
                    .tab_stop(
                        items.len() > hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE
                            && model.accepting_work.is_none(),
                    )
                    .on_click(move |_, window, cx| {
                        next_shell
                            .update(cx, |shell, cx| {
                                shell.project_completed_work_focus.focus(window, cx);
                                if let Some(home) = shell.project_home.as_mut() {
                                    home.acceptance_notice = None;
                                    home.acceptance_error = None;
                                }
                                shell.load_completed_work_page(
                                    offset.saturating_add(
                                        hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE,
                                    ),
                                    cx,
                                )
                            })
                            .ok();
                    }),
            ),
    );
    let status = model
        .acceptance_error
        .clone()
        .or_else(|| model.acceptance_notice.clone())
        .unwrap_or_else(|| {
            if model.accepting_work.is_some() {
                "Accepting result…".to_owned()
            } else if items.is_empty() {
                "No more results".to_owned()
            } else if items.len() == 1 {
                format!("Showing result {}", offset.saturating_add(1))
            } else {
                format!(
                    "Showing results {}–{}",
                    offset.saturating_add(1),
                    offset.saturating_add(
                        items
                            .len()
                            .min(hull_runtime::PROJECT_COMPLETED_WORK_PAGE_SIZE)
                    )
                )
            }
        });
    section = section.child(completed_work_status(status, focus, window, cx));
    section.into_any_element()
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
