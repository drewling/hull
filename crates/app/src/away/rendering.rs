use super::*;
use crate::components::{ActionSize, ActionVariant, action_button};
use crate::{
    components::{
        CHAT_COLUMN_MAX_WIDTH, ListRow, empty_state, focus_reveal_region, loading_state,
        page_title, question_row, row_list,
    },
    theme::{ActiveHullTheme as _, BODY_SIZE, META_LINE_HEIGHT, META_SIZE, spacing},
    toast_stack::ToastWindowExt as _,
};
use gpui::{Entity, FontWeight, IntoElement, Render, StatefulInteractiveElement, Window, div, px};
use gpui_component::{Disableable, Icon, IconName, button::Button};
use hull_core::BriefingKind;

const BRIEFING_ROW_GAP: f32 = 5.0;
const BRIEFING_ACTION_WIDTH: f32 = 64.0;

impl Render for AwayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let narrow = window.bounds().size.width < px(crate::theme::NARROW_WINDOW_BREAKPOINT);
        let failure = self
            .briefing_failure
            .clone()
            .filter(|_| !window.has_toast::<Self>(cx));
        let content = self
            .render_header(window, cx)
            .when_some(failure, |content, failure| {
                content.child(
                    div().child(
                        action_button(
                            "away-briefing-content-retry",
                            ActionVariant::Default,
                            ActionSize::Small,
                        )
                        .label("Retry briefing")
                        .disabled(!self.can_retry_briefing())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.retry(&failure, cx);
                        })),
                    ),
                )
            });
        let content = if self.interval.is_some() {
            self.render_loaded(content, window, cx)
        } else {
            self.render_unloaded(content, cx)
        };
        div()
            .id("away-briefing-scroll")
            .track_scroll(&self.scroll)
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .bg(theme.bg)
            .child(
                div().w_full().flex().justify_center().child(
                    div()
                        .w_full()
                        .max_w(px(CHAT_COLUMN_MAX_WIDTH))
                        .when(narrow, |column| {
                            column.px(px(spacing::XXS)).pr(px(spacing::SM))
                        })
                        .when(!narrow, |column| column.px(px(spacing::LG)))
                        .py(px(spacing::XL + spacing::XS - spacing::XXXS))
                        .child(content),
                ),
            )
    }
}

impl AwayView {
    pub(super) fn focus_done_when_pending(
        &mut self,
        region: &gpui::FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            let request = tokio_util::sync::CancellationToken::new();
            if let Some(previous) = self.done_focus_request.replace(request.clone()) {
                previous.cancel();
            }
            let region = region.clone();
            let starting_focus = window.focused(cx);
            cx.on_next_frame(window, move |view, window, cx| {
                if request.is_cancelled() {
                    return;
                }
                view.done_focus_request = None;
                if !view.focus_done_pending
                    && window.focused(cx) == starting_focus
                    && region.contains(&done_focus, window)
                {
                    done_focus.focus(window, cx);
                }
            });
        }
    }

    fn render_header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.hull_theme();
        let focus = window.use_keyed_state("away-done-reveal", cx, |_, cx| {
            (
                cx.focus_handle(),
                std::rc::Rc::<std::cell::Cell<bool>>::default(),
            )
        });
        let (focus, was_focused) = focus.read(cx).clone();
        self.focus_done_when_pending(&focus, window, cx);
        let mut header = div().flex().flex_col().w_full().gap(px(spacing::MD)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(page_title("While you were away"))
                .child(
                    focus_reveal_region(self.scroll.clone(), &focus, &was_focused).child(
                        action_button(
                            "away-briefing-dismiss",
                            ActionVariant::Default,
                            ActionSize::Default,
                        )
                        .label("Done")
                        .w(px(BRIEFING_ACTION_WIDTH))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(AwayEvent::Dismissed))),
                    ),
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
            header = header.child(
                div()
                    .text_size(px(META_SIZE))
                    .line_height(px(META_LINE_HEIGHT))
                    .text_color(theme.text_muted)
                    .child(label),
            );
        }
        if let Some(error) = &self.status_error {
            let status = div()
                .id("away-policy-status")
                .when(self.policy.is_some() || self.data.is_none(), |status| {
                    status.role(gpui::Role::Status).aria_label(error.clone())
                });
            header = header.child(if self.policy.is_none() && self.data.is_some() {
                status.child(crate::components::error_state(
                    "away-policy-content-retry",
                    error.clone(),
                    !self.can_retry_policy(),
                    cx.listener(|view, _, _, cx| view.retry_policy(cx)),
                    cx,
                ))
            } else {
                status.text_color(theme.status_waiting).child(error.clone())
            });
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(spacing::MD + spacing::XXS))
            .child(header)
    }

    fn render_loaded(
        &mut self,
        mut content: gpui::Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let view = cx.entity();
        let mut sections = div()
            .flex()
            .flex_col()
            .gap(px(spacing::LG))
            .pt(px(spacing::XXS));
        for (title, waiting) in [("Waiting", true), ("Updates", false)] {
            let items = self
                .items
                .iter()
                .filter(|item| is_question(item) == waiting)
                .collect::<Vec<_>>();
            if items.is_empty() {
                continue;
            }
            let mut cards = div().flex().flex_col().gap(px(spacing::SM));
            let mut questions = Vec::new();
            for item in items {
                let project = item
                    .project
                    .and_then(|id| project_named(id, &self.projects));
                let focus = window.with_id(item.id.clone(), |window| {
                    window.use_keyed_state("away-action-focus", cx, |_, cx| {
                        (
                            cx.focus_handle(),
                            std::rc::Rc::<std::cell::Cell<bool>>::default(),
                        )
                    })
                });
                let row_focus = focus.read(cx).0.clone();
                if let Some(decision) = item.decision.filter(|_| waiting) {
                    questions.push(briefing_question(
                        item, decision, &view, project, &row_focus, cx,
                    ));
                }
                if self.page_first_new.as_deref() == Some(item.id.as_str())
                    && let Some(previous) = self.page_focus.take()
                    && previous.is_focused(window)
                {
                    self.page_first_new = None;
                    let request = tokio_util::sync::CancellationToken::new();
                    if let Some(old) = self.page_focus_request.replace(request.clone()) {
                        old.cancel();
                    }
                    let identity = self.page_identity.clone();
                    cx.on_next_frame(window, move |view, window, cx| {
                        if request.is_cancelled() {
                            return;
                        }
                        view.page_focus_request = None;
                        if Rc::ptr_eq(&identity, &view.page_identity) && previous.is_focused(window)
                        {
                            row_focus.focus(window, cx);
                        }
                    });
                }
                if !waiting {
                    cards = cards.child(briefing_item(
                        item,
                        &view,
                        project,
                        (&self.scroll, focus.read(cx)),
                        cx,
                    ));
                }
            }
            if waiting {
                cards = cards.child(row_list(questions, Some(&self.scroll), window, cx));
            }
            sections = sections.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .id(if waiting {
                                "away-waiting-heading"
                            } else {
                                "away-updates-heading"
                            })
                            .role(gpui::Role::Heading)
                            .aria_label(title)
                            .text_size(px(BODY_SIZE))
                            .line_height(px(spacing::MD))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title)
                            .test_support(),
                    )
                    .child(cards),
            );
        }
        if !self.items.is_empty() {
            content = content.child(sections);
        }
        if let Some(page) = self.render_page_control(window, cx) {
            content = content.child(page);
        }
        if self.briefing_loading {
            content = content.child(briefing_loading(cx));
        } else if self.items.is_empty()
            && self.next_cursor.is_none()
            && self.briefing_loaded
            && self.briefing_failure.is_none()
        {
            content = content.child(briefing_empty(cx));
        }
        content
    }

    fn render_unloaded(&self, content: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        if self.briefing_failure.is_some() {
            return content;
        }
        match self.returned {
            Returned::Checked => content.child(briefing_empty(cx)),
            Returned::Loading => content.child(briefing_loading(cx)),
            Returned::Unchecked => content,
        }
    }
}

fn briefing_empty(cx: &gpui::App) -> gpui::Div {
    div().child(empty_state(
        IconName::Inbox,
        "Nothing to show",
        "No recorded updates or waiting items for this time away.",
        cx,
    ))
}

/// A question still waiting on the user; blocked work without one is an update.
fn is_question(item: &BriefingItem) -> bool {
    item.kind == BriefingKind::Waiting && item.decision.is_some()
}

/// The shared question row; the whole row opens the question.
fn briefing_question(
    item: &BriefingItem,
    decision: DecisionId,
    view: &Entity<AwayView>,
    project: Option<&ProjectListItem>,
    focus: &gpui::FocusHandle,
    cx: &gpui::App,
) -> ListRow {
    let project_name = briefing_project_name(item, project);
    let source = item.seat.as_ref().map_or_else(
        || project_name.clone(),
        |seat| format!("{} · {project_name}", seat.name),
    );
    let view = view.clone();
    let project = item.project;
    let row = question_row(
        format!("away-question-{}", item.id),
        item.summary.as_deref().unwrap_or("Question"),
        Some(source),
        item.occurred_at,
    )
    .focus(focus)
    .on_click(move |_, cx| {
        view.update(cx, |_, cx| {
            cx.emit(AwayEvent::OpenDecision { project, decision });
        });
    });
    match &item.seat {
        Some(seat) => row.icon(crate::seat_symbol::seat_glyph(
            seat.id,
            seat.icon.as_deref(),
            &cx.hull_theme(),
        )),
        None => row,
    }
}

fn briefing_project_name(item: &BriefingItem, project: Option<&ProjectListItem>) -> String {
    project.map_or_else(
        || {
            if item.project.is_none() {
                "Hull".to_owned()
            } else {
                "Project".to_owned()
            }
        },
        |project| project.name.clone(),
    )
}

fn briefing_loading(cx: &gpui::App) -> impl IntoElement {
    let label = "Loading your briefing…";
    div()
        .id("away-briefing-loading")
        .role(gpui::Role::Status)
        .aria_label(label)
        .child(loading_state(label, cx))
}

fn briefing_item(
    item: &BriefingItem,
    view: &Entity<AwayView>,
    project: Option<&ProjectListItem>,
    (scroll, focus): (
        &gpui::ScrollHandle,
        &(gpui::FocusHandle, std::rc::Rc<std::cell::Cell<bool>>),
    ),
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let kind = match item.kind {
        BriefingKind::WorkCompleted => "Work completed",
        BriefingKind::DecisionAnswered => "Decision answered",
        BriefingKind::Failure => "A failure was recorded",
        BriefingKind::Blocked | BriefingKind::Waiting => "Work is blocked",
        BriefingKind::Interrupted => "Interrupted by a restart",
    };
    let project_reference = briefing_project_name(item, project);
    let references = item
        .seat
        .as_ref()
        .map_or(project_reference.clone(), |seat| {
            if seat.assigned {
                format!("{project_reference} · Assigned to {}", seat.name)
            } else {
                format!("{project_reference} · {}", seat.name)
            }
        });
    let evidence_count = (!item.evidence.is_empty()).then(|| {
        let count = item.evidence.len();
        let label = if count == 1 { "item" } else { "items" };
        format!("{count} evidence {label}")
    });
    let can_open = item.decision.is_some() || project.is_some();
    let mut heading = div()
        .w_full()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(spacing::XS))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .line_height(px(crate::theme::META_LINE_HEIGHT))
                        .text_color(theme.text_muted)
                        .child(kind),
                )
                .when_some(item.summary.clone(), |column, summary| {
                    column.child(
                        div()
                            .text_size(px(crate::theme::TITLE_SIZE))
                            .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(can_open, |text| text.line_clamp(2))
                            .child(summary),
                    )
                }),
        );
    if let Some(actions) = briefing_item_actions(item, view, project, cx) {
        heading = heading.child(actions);
    }
    let row = focus_reveal_region(scroll.clone(), &focus.0, &focus.1);
    let row = crate::components::outlined_surface(row, theme)
        .focus_visible(crate::theme::inset_focus_ring(cx))
        .flex()
        .flex_col()
        .gap(px(BRIEFING_ROW_GAP))
        .w_full()
        .p(px(spacing::SM))
        .child(heading)
        .child(briefing_facts(item, can_open, cx))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(spacing::XS))
                .text_size(px(META_SIZE))
                .line_height(px(crate::theme::META_LINE_HEIGHT))
                .text_color(theme.text_muted)
                .when_some(item.seat.as_ref(), |line, seat| {
                    let (path, tone) = crate::seat_symbol::seat_icon(seat.id, seat.icon.as_deref());
                    line.child(
                        gpui::svg()
                            .path(path)
                            .size(px(crate::theme::ICON_SIZE))
                            .text_color(crate::seat_symbol::seat_tone(&theme, tone)),
                    )
                })
                .when(item.seat.is_none() && item.project.is_some(), |line| {
                    line.child(Icon::new(IconName::Folder))
                })
                .when(item.seat.is_none() && item.project.is_none(), |line| {
                    line.child(div().font_weight(FontWeight::SEMIBOLD).child("H"))
                })
                .child(div().min_w_0().flex_1().truncate().child(references))
                .when_some(evidence_count, |line, count| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme.text_faint)
                            .child(count),
                    )
                }),
        );
    div()
        .id(format!("away-briefing-item-{}", item.id))
        .role(gpui::Role::Group)
        .aria_label(item.summary.clone().unwrap_or_else(|| kind.to_owned()))
        .test_support()
        .child(row)
}

fn briefing_item_actions(
    item: &BriefingItem,
    view: &Entity<AwayView>,
    project: Option<&ProjectListItem>,
    cx: &gpui::App,
) -> Option<gpui::AnyElement> {
    let theme = cx.hull_theme();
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
            action_button(
                format!("away-open-decision-{item_id}"),
                ActionVariant::Default,
                ActionSize::Default,
            )
            .label("Open")
            .accessibility_label("Open decision")
            .w(px(BRIEFING_ACTION_WIDTH))
            .bg(theme.bg)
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
            action_button(
                format!("away-open-project-{item_id}"),
                ActionVariant::Default,
                ActionSize::Default,
            )
            .label("Open")
            .w(px(BRIEFING_ACTION_WIDTH))
            .bg(theme.bg)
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

fn briefing_facts(item: &BriefingItem, can_open: bool, cx: &gpui::App) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let mut facts = div().w_full().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(reason) = &item.reason
        && Some(reason) != item.summary.as_ref()
        && Some(reason) != item.detail.as_ref()
    {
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
                .child(
                    div()
                        .min_w_0()
                        .when(can_open, |text| text.line_clamp(2))
                        .child(reason.clone()),
                ),
        );
    }
    if let Some(detail) = &item.detail
        && Some(detail) != item.summary.as_ref()
    {
        facts = facts.child(
            div()
                .w_full()
                .min_w_0()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(detail.clone()),
        );
    }
    facts
}
