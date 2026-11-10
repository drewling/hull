use super::*;
use crate::{
    components::{empty_state, empty_state_note, error_state, loading_state, page_title},
    theme::{
        ActiveHullTheme as _, BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, INBOX_DECISION_ROW_HEIGHT,
        META_SIZE, spacing,
    },
};
use gpui::{Entity, FontWeight, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::{
    IconName, Sizable,
    button::{Button, ButtonVariants},
};
use hull_core::BriefingKind;

impl Render for AwayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        self.focus_done_when_pending(window, cx);
        let content = self.render_header(cx);
        let content = if self.interval.is_some() {
            self.render_loaded(content, cx)
        } else {
            self.render_unloaded(content, cx)
        };
        div()
            .id("away-briefing-scroll")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .px(px(spacing::LG))
                        .py(px(spacing::XL))
                        .child(content),
                ),
            )
    }
}

impl AwayView {
    fn focus_done_when_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus_done_pending {
            self.focus_done_pending = false;
            let done_focus = window
                .with_id("away-briefing-scroll", |window| {
                    window.with_id(std::any::type_name::<Button>(), |window| {
                        window
                            .use_keyed_state("away-briefing-dismiss", cx, |_, cx| cx.focus_handle())
                    })
                })
                .read(cx)
                .clone();
            cx.on_next_frame(window, move |_, window, cx| done_focus.focus(window, cx));
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let mut content = div().flex().flex_col().w_full().gap(px(spacing::MD)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(page_title("While you were away"))
                .child(
                    Button::new("away-briefing-dismiss")
                        .label("Done")
                        .small()
                        .ghost()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AwayEvent::Dismissed))),
                ),
        );
        if let Some(interval) = &self.interval {
            let away_since = crate::format::local_month_day_time(interval.started_at);
            let label = match interval.ended {
                Some(end) => format!(
                    "Away since {away_since} · Returned {}",
                    crate::format::local_month_day_time(end.returned_at)
                ),
                None => format!("Away since {away_since}"),
            };
            content = content.child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        if let Some(error) = &self.status_error {
            content = content.child(div().text_color(theme.status_waiting).child(error.clone()));
        }
        content.child(
            div()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child("Only recorded activity is shown."),
        )
    }

    fn render_loaded(&self, mut content: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        #[cfg(feature = "offscreen-capture")]
        let long_reference = self.capture_long_reference();
        #[cfg(not(feature = "offscreen-capture"))]
        let long_reference = false;
        let view = cx.entity();
        for item in &self.items {
            let project = project_named(item.project, &self.projects);
            content = content.child(briefing_item(item, &view, long_reference, project, cx));
        }
        if self.briefing_failed {
            let message = if self.items.is_empty() {
                BRIEFING_LOAD_ERROR
            } else {
                "Some items could not be loaded."
            };
            content = content.child(self.render_retry(message, cx));
        } else if self.briefing_loading {
            content = content.child(loading_state(
                "Loading what happened while you were away…",
                cx,
            ));
        } else if self.items.is_empty() && self.context.is_some() {
            content = content.child(empty_state(
                IconName::Inbox,
                "Nothing to show from your time away.",
                "Hull lists what happened here after you step away and come back.",
                cx,
            ));
        }
        content
    }

    fn render_unloaded(&self, content: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        if self.briefing_failed {
            return content.child(self.render_retry(BRIEFING_LOAD_ERROR, cx));
        }
        match self.returned {
            Returned::Checked => content.child(empty_state(
                IconName::Calendar,
                "No time away recorded yet.",
                "Turn on Away when you leave and Hull will brief you here.",
                cx,
            )),
            Returned::Loading => content.child(loading_state(
                "Loading what happened while you were away…",
                cx,
            )),
            Returned::Unchecked => content,
        }
    }

    fn render_retry(&self, message: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        if self.data.is_some() || cfg!(feature = "offscreen-capture") {
            error_state(
                "away-briefing-retry",
                message,
                self.briefing_loading,
                cx.listener(|view, _, _, cx| view.retry(cx)),
                cx,
            )
            .into_any_element()
        } else {
            div()
                .text_color(theme.status_error)
                .child(message)
                .into_any_element()
        }
    }
}

fn briefing_item(
    item: &BriefingItem,
    view: &Entity<AwayView>,
    long_reference: bool,
    project: Option<&ProjectListItem>,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let kind = match item.kind {
        BriefingKind::WorkCompleted => "Work completed",
        BriefingKind::DecisionAnswered => "Decision answered",
        BriefingKind::Failure => "A failure was recorded",
        BriefingKind::Blocked => "Work is blocked",
        BriefingKind::Waiting => "Waiting for a response",
        BriefingKind::Interrupted => "Interrupted by a restart",
    };
    let project_reference = project.map_or_else(
        || "Project activity".to_owned(),
        |project| format!("Project: {}", project.name),
    );
    let marker_color = match item.kind {
        BriefingKind::Failure => theme.status_error,
        BriefingKind::Blocked | BriefingKind::Interrupted => theme.status_waiting,
        BriefingKind::WorkCompleted | BriefingKind::DecisionAnswered | BriefingKind::Waiting => {
            theme.text_faint
        }
    };
    let mut reference_labels = vec![project_reference];
    if item.task.is_some() {
        reference_labels.push("Task activity".to_owned());
    }
    if item.decision.is_some() {
        reference_labels.push("Decision activity".to_owned());
    }
    if item.run.is_some() {
        reference_labels.push("Run activity".to_owned());
    }
    let references = if long_reference {
        "A very long recorded reference path showing how lengthy activity details wrap and truncate in the Away briefing at a compact window width".to_owned()
    } else {
        reference_labels.join(" · ")
    };
    let evidence_count = (!item.evidence.is_empty()).then(|| {
        let count = item.evidence.len();
        let label = if count == 1 { "item" } else { "items" };
        format!("{count} evidence {label}")
    });
    let mut heading = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(BODY_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .child(
                    div()
                        .size(px(spacing::SM))
                        .rounded_full()
                        .bg(marker_color)
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().flex_1().truncate().child(kind)),
        );
    if let Some(actions) = briefing_item_actions(item, view, project) {
        heading = heading.child(actions);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .w_full()
        .min_h(px(INBOX_DECISION_ROW_HEIGHT))
        .border_b_1()
        .border_color(theme.border)
        .py(px(spacing::MD))
        .child(heading)
        .child(briefing_facts(item, cx))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(div().min_w_0().flex_1().truncate().child(references))
                .when_some(evidence_count, |line, count| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_faint)
                            .child(count),
                    )
                }),
        )
}

fn briefing_item_actions(
    item: &BriefingItem,
    view: &Entity<AwayView>,
    project: Option<&ProjectListItem>,
) -> Option<gpui::AnyElement> {
    let mut actions = div()
        .flex()
        .items_center()
        .gap(px(spacing::XS))
        .flex_shrink_0();
    let mut has_action = false;
    if let Some(decision) = item.decision {
        let view = view.clone();
        let project = item.project;
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-decision-{cursor}"))
                .label("Open decision")
                .small()
                .secondary()
                .on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| {
                        cx.emit(AwayEvent::OpenDecision { project, decision });
                    });
                }),
        );
        has_action = true;
    }
    if let Some(project) = project {
        let view = view.clone();
        let project_id = project.id;
        let project_name = project.name.clone();
        let project_context = format!("Open project {project_name}");
        let cursor = item.cursor.get();
        actions = actions.child(
            Button::new(format!("away-open-project-{cursor}"))
                .label("Open project")
                .small()
                .ghost()
                .accessibility_label(project_context.clone())
                .tooltip(project_context)
                .on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| {
                        cx.emit(AwayEvent::OpenProject {
                            id: project_id,
                            name: project_name.clone(),
                        });
                    });
                }),
        );
        has_action = true;
    }
    has_action.then(|| actions.into_any_element())
}

pub(super) fn project_named(
    project: ProjectId,
    projects: &[ProjectListItem],
) -> Option<&ProjectListItem> {
    projects.iter().find(|candidate| candidate.id == project)
}

fn briefing_facts(item: &BriefingItem, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let mut facts = div().w_full().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(summary) = &item.summary {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_size(px(BODY_SIZE))
                .child(summary.clone()),
        );
    }
    if let Some(reason) = &item.reason {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.text_faint)
                        .child("Why"),
                )
                .child(div().min_w_0().line_clamp(2).child(reason.clone())),
        );
    }
    if let Some(detail) = &item.detail {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .line_clamp(2)
                .child(detail.clone()),
        );
    }
    if item.summary.is_none() && item.detail.is_none() && item.reason.is_none() {
        facts = facts.child(
            empty_state_note("No details recorded.", cx)
                .w_full()
                .min_w_0(),
        );
    }
    facts
}
