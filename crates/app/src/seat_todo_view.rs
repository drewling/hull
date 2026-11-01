//! Compact presentation of the persisted plan shared by a seat and its project lead.

use gpui::{
    Context, MouseButton, Render, ScrollHandle, StatefulInteractiveElement, Task, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Icon, IconName, Sizable, h_flex};
use hull_core::{TodoItem, TodoPlan, TodoStatus};

use crate::{
    seat_view::SeatViewTarget,
    shell::runtime_data::{ProjectLoadError, RuntimeProjectData, TodoPlanLoadState},
    theme::{BODY_SIZE, CONTROL_RADIUS, META_SIZE, TODO_PLAN_SCROLL_MAX_HEIGHT, Theme, spacing},
};

pub(crate) struct SeatTodoView {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    expanded: bool,
    plan_scroll: ScrollHandle,
    theme: Theme,
    load_task: Option<Task<()>>,
    load_generation: u64,
    cue_measure_scheduled: bool,
}

impl SeatTodoView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data,
            target,
            state: TodoPlanLoadState::Loading,
            expanded: false,
            plan_scroll: ScrollHandle::new(),
            theme: *theme,
            load_task: None,
            load_generation: 0,
            cue_measure_scheduled: false,
        };
        view.load(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        target: SeatViewTarget,
        cx: &mut Context<Self>,
    ) {
        if self.target == target {
            return;
        }
        self.data = data;
        self.target = target;
        self.state = TodoPlanLoadState::Loading;
        self.expanded = false;
        self.plan_scroll = ScrollHandle::new();
        self.cue_measure_scheduled = false;
        self.load(cx);
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        cx.notify();
    }

    pub(crate) fn apply_projection(
        &mut self,
        target: SeatViewTarget,
        result: Result<TodoPlan, ProjectLoadError>,
        cx: &mut Context<Self>,
    ) {
        if self.target != target {
            return;
        }
        self.load_generation = self.load_generation.wrapping_add(1);
        self.load_task.take();
        let preserve_expansion = !matches!(self.state, TodoPlanLoadState::Loading);
        let expanded = self.expanded;
        self.apply_result(result);
        if preserve_expansion {
            self.expanded = expanded;
        }
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.state = TodoPlanLoadState::Loading;
        self.cue_measure_scheduled = false;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_seat_todo_plan(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target || this.load_generation != generation {
                    return;
                }
                this.apply_result(result);
                this.load_task.take();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_result(&mut self, result: Result<TodoPlan, ProjectLoadError>) {
        self.state = match result {
            Ok(plan) => {
                self.expanded = !plan.items.is_empty();
                TodoPlanLoadState::Ready(plan)
            }
            Err(error) => {
                self.expanded = true;
                TodoPlanLoadState::Failed(error)
            }
        };
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (summary, error) = match &self.state {
            TodoPlanLoadState::Loading => ("Loading saved steps…".to_owned(), None),
            TodoPlanLoadState::Failed(error) => (String::new(), Some(error)),
            TodoPlanLoadState::Ready(plan) => (plan_summary(plan), None),
        };
        let summary_color = error.map_or(self.theme.text_muted, |_| self.theme.status_error);
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(spacing::SM))
            .child(self.render_plan_toggle(summary, summary_color, cx))
            .child(self.render_plan_refresh(cx))
    }

    fn render_plan_toggle(
        &mut self,
        summary: String,
        summary_color: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> Button {
        let expanded = self.expanded;
        let theme = self.theme;
        Button::new("toggle-seat-todo-plan")
            .flex_1()
            .min_w_0()
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(gpui::rgba(0x0000_0000))
            .focus_visible(|style| style.border_color(theme.focus))
            .secondary()
            .small()
            .w_full()
            .accessibility_label(if expanded {
                "Collapse work plan"
            } else {
                "Expand work plan"
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.expanded = !this.expanded;
                cx.notify();
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .justify_between()
                    .gap(px(spacing::SM))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child("Work plan"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .text_size(px(META_SIZE))
                            .text_color(summary_color)
                            .child(summary),
                    )
                    .child(
                        Icon::new(if expanded {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall()
                        .flex_none()
                        .text_color(theme.text_muted),
                    ),
            )
    }

    fn render_plan_refresh(&mut self, cx: &mut Context<Self>) -> Button {
        let theme = self.theme;
        Button::new("refresh-seat-todo-plan")
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(gpui::rgba(0x0000_0000))
            .focus_visible(|style| style.border_color(theme.focus))
            .label(todo_plan_refresh_label(&self.state))
            .small()
            .outline()
            .flex_shrink_0()
            .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
    }

    fn render_expanded_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let max_scroll = self.plan_scroll.max_offset().y;
        let has_more_steps = should_show_more_steps(self.plan_scroll.offset().y, max_scroll);
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(match &self.state {
                TodoPlanLoadState::Loading => div()
                    .py(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Reading the saved plan")
                    .into_any_element(),
                TodoPlanLoadState::Failed(error) => div()
                    .w_full()
                    .rounded(px(crate::theme::CONTROL_RADIUS))
                    .bg(self.theme.raised)
                    .px(px(spacing::SM))
                    .py(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.status_error)
                    .child(todo_load_error(error))
                    .into_any_element(),
                TodoPlanLoadState::Ready(plan) if !plan.items.is_empty() => div()
                    .id("seat-todo-plan-scroll")
                    .max_h(px(TODO_PLAN_SCROLL_MAX_HEIGHT))
                    .track_scroll(&self.plan_scroll)
                    .focusable()
                    .tab_stop(true)
                    .overflow_y_scrollbar()
                    .on_scroll_wheel(cx.listener(|_this, _, window, cx| {
                        cx.on_next_frame(window, |_, _, cx| cx.notify());
                    }))
                    .on_key_down(
                        cx.listener(|_this, event: &gpui::KeyDownEvent, window, cx| {
                            if matches!(
                                event.keystroke.key.as_str(),
                                "up" | "down" | "pageup" | "pagedown" | "home" | "end" | "space"
                            ) {
                                cx.on_next_frame(window, |_, _, cx| cx.notify());
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(
                        |_this, event: &gpui::MouseMoveEvent, window, cx| {
                            if event.dragging() {
                                cx.on_next_frame(window, |_, _, cx| cx.notify());
                            }
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|_this, _, window, cx| {
                            cx.on_next_frame(window, |_, _, cx| cx.notify());
                        }),
                    )
                    .child(render_plan(plan, None, &self.theme))
                    .into_any_element(),
                TodoPlanLoadState::Ready(_) => div()
                    .py(px(spacing::XS))
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("No saved steps yet")
                    .into_any_element(),
            })
            .when(has_more_steps, |content| {
                content.child(
                    div()
                        .pt(px(spacing::XS))
                        .text_size(px(META_SIZE))
                        .text_color(self.theme.text_muted)
                        .child("More steps below"),
                )
            })
    }
}

impl Render for SeatTodoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.expanded
            && matches!(&self.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
            && !self.cue_measure_scheduled
        {
            self.cue_measure_scheduled = true;
            cx.on_next_frame(window, |_, window, cx| {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            });
        }
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .px(px(spacing::MD))
            .py(px(spacing::XS))
            .bg(self.theme.surface)
            .border_b_1()
            .border_color(self.theme.border);
        panel = panel.child(self.render_header(cx));
        if self.expanded {
            panel = panel.child(self.render_expanded_plan(cx));
        }
        panel
    }
}

fn render_plan(plan: &TodoPlan, seat_name: Option<&str>, theme: &Theme) -> impl IntoElement {
    if plan.items.is_empty() {
        return div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(todo_heading(
                seat_name.unwrap_or("Work plan"),
                "No saved steps yet",
                theme,
            ));
    }
    let mut content = div().w_full().flex().flex_col().gap(px(spacing::XXXS));
    if let Some(seat_name) = seat_name {
        content = content.child(todo_heading(seat_name, &plan_summary(plan), theme));
    }
    for (index, item) in plan.items.iter().enumerate() {
        content = content.child(todo_item_row(index, item, theme));
    }
    content
}

pub(crate) fn plan_summary(plan: &TodoPlan) -> String {
    if plan.items.is_empty() {
        return "No saved steps".to_owned();
    }
    let completed = plan
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let blocked = plan.items.iter().any(|item| item.blocked_reason.is_some());
    let mut summary = format!("{completed} of {} done", plan.items.len());
    if blocked {
        summary.push_str(" · Blocked");
    }
    summary
}

fn todo_heading(title: &str, summary: &str, theme: &Theme) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(spacing::SM))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(BODY_SIZE))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title.to_owned()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(META_SIZE))
                .text_color(theme.text_muted)
                .child(summary.to_owned()),
        )
}

fn todo_item_row(index: usize, item: &TodoItem, theme: &Theme) -> impl IntoElement {
    let (status, color) = if item.blocked_reason.is_some() {
        ("Blocked", theme.status_waiting)
    } else {
        match item.status {
            TodoStatus::Pending => ("Next", theme.text_muted),
            TodoStatus::InProgress => ("In progress", theme.status_running),
            TodoStatus::Completed => ("Done", theme.text_muted),
            TodoStatus::Cancelled => ("Cancelled", theme.text_faint),
        }
    };
    let title_color = if item.status == TodoStatus::Completed {
        theme.text_muted
    } else {
        theme.text
    };
    let mut row = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XXXS))
        .when(index > 0, |this| {
            this.border_t_1().border_color(theme.border)
        })
        .pt(px(spacing::XXXS))
        .child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(color)
                .child(status),
        )
        .child(
            div()
                .w_full()
                .text_size(px(BODY_SIZE))
                .text_color(title_color)
                .whitespace_normal()
                .child(item.title.clone()),
        );
    if let Some(reason) = &item.blocked_reason {
        row = row.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(theme.status_waiting)
                .child(format!("Blocked: {reason}")),
        );
    }
    row
}

fn todo_load_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Runtime is busy. Try again shortly.",
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "The saved plan could not be read."
        }
        ProjectLoadError::ExecutorStopped => "Runtime is stopping. Reopen the project to retry.",
    }
}

fn todo_plan_refresh_label(state: &TodoPlanLoadState) -> &'static str {
    if matches!(state, TodoPlanLoadState::Failed(_)) {
        "Retry"
    } else {
        "Refresh"
    }
}

fn should_show_more_steps(offset: gpui::Pixels, max_offset: gpui::Pixels) -> bool {
    max_offset > px(0.) && offset > -max_offset
}

#[cfg(test)]
mod tests {
    
    














}
