use super::*;
use crate::components::CHAT_COLUMN_MAX_WIDTH;
use crate::decisions_view::INBOX_DECISION_ROW_HEIGHT;
use crate::{
    components::{empty_state, empty_state_note, loading_state, page_title},
    theme::{ActiveHullTheme as _, BODY_SIZE, META_SIZE, spacing},
};
use gpui::{Entity, FontWeight, IntoElement, Render, Window, div, prelude::*, px};
use gpui_component::{
    Disableable, Icon, IconName, Sizable,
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
                        .w(px(crate::theme::BRIEFING_ACTION_WIDTH))
                        .small()
                        .outline()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AwayEvent::Dismissed))),
                ),
        );
        if let Some(interval) = &self.interval
            && (!self.items.is_empty() || self.briefing_loading || self.briefing_failed)
        {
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
        content
    }

    fn render_loaded(&self, mut content: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let view = cx.entity();
        let mut rows = div()
            .flex()
            .flex_col()
            .gap(px(spacing::MD))
            .pt(px(spacing::LG));
        for item in &self.items {
            let project = item
                .project
                .and_then(|id| project_named(id, &self.projects));
            rows = rows.child(briefing_item(item, &view, project, cx));
        }
        if !self.items.is_empty() {
            content = content.child(rows);
        }
        if self.briefing_failed {
            let message = if self.items.is_empty() {
                BRIEFING_LOAD_ERROR
            } else {
                "Some items could not be loaded."
            };
            content = content.child(self.render_retry(message, cx));
        } else if self.briefing_loading {
            content = content.child(loading_state("Loading…", cx));
        } else if self.items.is_empty() && self.context.is_some() {
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(spacing::LG))
                    .child(Icon::new(IconName::Inbox))
                    .child("Nothing recorded while you were away."),
            );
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
            Returned::Loading => content.child(loading_state("Loading…", cx)),
            Returned::Unchecked => content,
        }
    }

    fn render_retry(&self, message: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.hull_theme();
        if self.data.is_some() {
            let retry = Button::new("away-briefing-retry")
                .debug_selector(|| "away-briefing-retry".to_owned())
                .label("Retry")
                .small()
                .disabled(self.briefing_loading)
                .on_click(cx.listener(|view, _, _, cx| view.retry(cx)));
            let retry = if self.items.is_empty() {
                retry
                    .w(px(crate::theme::BRIEFING_RETRY_WIDTH))
                    .primary()
                    .bg(theme.accent)
                    .text_color(theme.on_accent)
            } else {
                retry.ghost()
            };
            div()
                .flex()
                .when(self.items.is_empty(), |row| row.flex_col().items_start())
                .when(!self.items.is_empty(), |row| row.items_center())
                .gap(px(spacing::SM))
                .child(div().text_color(theme.status_error).child(message))
                .child(retry)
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
        || {
            if item.project.is_none() {
                "Hull activity".to_owned()
            } else {
                "Project activity".to_owned()
            }
        },
        |project| format!("Project: {}", project.name),
    );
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
    let references = reference_labels.join(" · ");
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
                .text_size(px(crate::theme::INLINE_ICON_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(item.summary.clone().unwrap_or_else(|| kind.to_owned())),
                ),
        );
    if let Some(actions) = briefing_item_actions(item, view, project) {
        heading = heading.child(actions);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::XXS))
        .w_full()
        .min_h(px(INBOX_DECISION_ROW_HEIGHT))
        .border_b_1()
        .border_color(theme.border)
        .pb(px(spacing::XXS))
        .child(heading)
        .when(item.summary.is_some(), |row| {
            row.child(div().text_size(px(BODY_SIZE)).child(kind))
        })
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
        let item_id = &item.id;
        actions = actions.child(
            Button::new(format!("away-open-decision-{item_id}"))
                .label("Open")
                .accessibility_label("Open decision")
                .w(px(crate::theme::BRIEFING_ACTION_WIDTH))
                .small()
                .outline()
                .on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| {
                        cx.emit(AwayEvent::OpenDecision { project, decision });
                    });
                }),
        );
        has_action = true;
    }
    if item.decision.is_none()
        && let Some(project) = project
    {
        let view = view.clone();
        let project_id = project.id;
        let project_name = project.name.clone();
        let project_context = format!("Open project {project_name}");
        let item_id = &item.id;
        actions = actions.child(
            Button::new(format!("away-open-project-{item_id}"))
                .label("Open")
                .w(px(crate::theme::BRIEFING_ACTION_WIDTH))
                .small()
                .outline()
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
