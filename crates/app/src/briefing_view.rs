//! Runtime-backed away activity, presented as a durable page rather than a toast.

use gpui::{AnyElement, FontWeight, IntoElement, div, prelude::*, px};
use gpui_component::{Disableable, Sizable, button::Button, scroll::ScrollableElement};
use hull_core::{AwayPolicy, BriefingItem, BriefingKind, BriefingPage, PresenceMode};

use super::runtime_data::BriefingLoadError;
use crate::theme::Theme;

#[derive(Default)]
pub(crate) struct AwayBriefingState {
    pub loading: bool,
    pub loading_more: bool,
    pub policy: Option<AwayPolicy>,
    pub page: Option<BriefingPage>,
    pub error: Option<BriefingLoadError>,
}

pub(crate) fn render(
    state: &AwayBriefingState,
    theme: &Theme,
    retry: AnyElement,
    more: AnyElement,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .overflow_y_scrollbar()
        .bg(theme.bg)
        .text_color(theme.text)
        .child(
            div()
                .w_full()
                .max_w(px(760.))
                .px(px(36.))
                .pt(px(38.))
                .pb(px(48.))
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Away briefing"),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme.text_muted)
                                .child("A factual activity summary from the Runtime journal."),
                        ),
                )
                .child(render_body(state, theme, retry, more)),
        )
        .into_any_element()
}

fn render_body(
    state: &AwayBriefingState,
    theme: &Theme,
    retry: AnyElement,
    more: AnyElement,
) -> impl IntoElement {
    if state.loading {
        return div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().text_size(px(13.)).child("Loading activity…"))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child("Reading a bounded page from the local Runtime."),
            )
            .into_any_element();
    }
    if let Some(error) = state.error {
        let message = match error {
            BriefingLoadError::Busy => "Another Runtime read is in progress.",
            BriefingLoadError::Runtime => "The briefing could not be loaded.",
            BriefingLoadError::ExecutorStopped => "Runtime is disconnected.",
        };
        return div()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(
                div()
                    .w_full()
                    .px(px(14.))
                    .py(px(12.))
                    .border_l_2()
                    .border_color(theme.status_error)
                    .bg(theme.surface)
                    .text_size(px(13.))
                    .text_color(theme.status_error)
                    .child(message),
            )
            .child(retry)
            .into_any_element();
    }
    let Some(policy) = state.policy.as_ref() else {
        return div()
            .text_size(px(13.))
            .text_color(theme.text_muted)
            .child("Briefing is ready to load.")
            .into_any_element();
    };
    if policy.mode != PresenceMode::Away || policy.active_interval.is_none() {
        return div()
            .w_full()
            .px(px(16.))
            .py(px(16.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("No active away period"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child("The Runtime has no open away interval to summarize."),
            )
            .into_any_element();
    }
    let Some(page) = state.page.as_ref() else {
        return div()
            .text_size(px(13.))
            .text_color(theme.text_muted)
            .child("No activity page is available yet.")
            .into_any_element();
    };
    if page.items.is_empty() {
        return div()
            .w_full()
            .px(px(16.))
            .py(px(16.))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child("No activity recorded yet"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child("Updates will appear here as the Runtime records work."),
            )
            .into_any_element();
    }

    let mut list = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(1.))
        .bg(theme.border)
        .border_1()
        .border_color(theme.border);
    for item in &page.items {
        list = list.child(activity_row(item, theme));
    }
    let mut body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text_muted)
                        .child(format!("{} activity items", page.items.len())),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_faint)
                        .child(format!("Through event {}", page.high_water.get())),
                ),
        )
        .child(list);
    if page.next.is_some() {
        body = body.child(more);
    }
    body.into_any_element()
}

fn activity_row(item: &BriefingItem, theme: &Theme) -> impl IntoElement {
    let (label, color) = match item.kind {
        BriefingKind::WorkCompleted => ("Work completed", theme.status_running),
        BriefingKind::DecisionAnswered => ("Decision answered", theme.accent),
        BriefingKind::Failure => ("Failure", theme.status_error),
        BriefingKind::Waiting => ("Waiting", theme.status_waiting),
        BriefingKind::Uncertain => ("Needs review", theme.status_waiting),
    };
    let mut references = Vec::new();
    if let Some(task) = item.task {
        references.push(format!("Task {task}"));
    }
    if let Some(decision) = item.decision {
        references.push(format!("Decision {decision}"));
    }
    if let Some(run) = item.run {
        references.push(format!("Run {run}"));
    }
    if !item.evidence.is_empty() {
        references.push(format!("{} evidence references", item.evidence.len()));
    }
    let row = div()
        .w_full()
        .px(px(14.))
        .py(px(12.))
        .bg(theme.surface)
        .flex()
        .items_start()
        .gap(px(12.))
        .child(
            div()
                .mt(px(4.))
                .size(px(8.))
                .rounded_full()
                .bg(color)
                .flex_shrink_0(),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(div().text_size(px(11.)).text_color(theme.text_muted).child(
                    if references.is_empty() {
                        format!("Event {}", item.event)
                    } else {
                        references.join(" · ")
                    },
                )),
        );
    row
}

pub(crate) fn retry_button(
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    Button::new("briefing-retry")
        .label("Retry")
        .small()
        .on_click(on_click)
        .into_any_element()
}

pub(crate) fn more_button(
    loading: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    Button::new("briefing-more")
        .label(if loading {
            "Loading…"
        } else {
            "Load more activity"
        })
        .small()
        .disabled(loading)
        .on_click(on_click)
        .into_any_element()
}
