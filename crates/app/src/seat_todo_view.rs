//! Compact presentation of the persisted plan shared by a seat and its project lead.

use gpui::{Context, Render, Task, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Sizable, h_flex};
use hull_core::{TodoItem, TodoPlan, TodoStatus};

use crate::{
    seat_view::SeatViewTarget,
    shell::runtime_data::{ProjectLoadError, RuntimeProjectData, TodoPlanLoadState},
    theme::{
        BODY_SIZE, LABEL_SIZE, META_SIZE, SEAT_TODO_VIEW_MAX_HEIGHT, TODO_STATUS_COLUMN_WIDTH,
        Theme, spacing,
    },
};

pub(crate) struct SeatTodoView {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    theme: Theme,
    load_task: Option<Task<()>>,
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
            theme: *theme,
            load_task: None,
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
        self.load(cx);
    }

    pub(crate) fn set_theme(&mut self, theme: &Theme, cx: &mut Context<Self>) {
        self.theme = *theme;
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.state = TodoPlanLoadState::Loading;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = data.load_seat_todo_plan(target.seat).await;
            let _ = this.update(cx, |this, cx| {
                if this.target != target {
                    return;
                }
                this.state = match result {
                    Ok(plan) => TodoPlanLoadState::Ready(plan),
                    Err(error) => TodoPlanLoadState::Failed(error),
                };
                this.load_task.take();
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for SeatTodoView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .px(px(spacing::MD))
            .py(px(spacing::SM))
            .bg(self.theme.surface)
            .border_b_1()
            .border_color(self.theme.border)
            .max_h(px(SEAT_TODO_VIEW_MAX_HEIGHT))
            .overflow_y_scrollbar();
        match &self.state {
            TodoPlanLoadState::Loading => panel
                .child(todo_heading("Work plan", "Loading steps…", &self.theme))
                .child(
                    div()
                        .text_size(px(META_SIZE))
                        .text_color(self.theme.text_muted)
                        .child("Reading the saved plan"),
                )
                .into_any_element(),
            TodoPlanLoadState::Failed(error) => {
                let label = todo_load_error(error).to_owned();
                panel
                    .child(todo_heading("Work plan", "Unavailable", &self.theme))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(spacing::SM))
                            .child(
                                div()
                                    .text_size(px(META_SIZE))
                                    .text_color(self.theme.text_muted)
                                    .child(label),
                            )
                            .child(
                                Button::new("retry-seat-todo-plan")
                                    .label("Retry")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                            ),
                    )
                    .into_any_element()
            }
            TodoPlanLoadState::Ready(plan) => panel
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXXS))
                        .child(
                            h_flex().w_full().justify_end().child(
                                Button::new("refresh-seat-todo-plan")
                                    .label("Refresh plan")
                                    .small()
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                            ),
                        )
                        .child(render_plan(plan, None, &self.theme)),
                )
                .into_any_element(),
        }
    }
}

pub(crate) fn render_project_todo(
    seat_name: &str,
    plan: &Result<TodoPlan, ProjectLoadError>,
    theme: &Theme,
) -> gpui::AnyElement {
    match plan {
        Ok(plan) => render_plan(plan, Some(seat_name), theme).into_any_element(),
        Err(error) => div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XS))
            .child(todo_heading(seat_name, "Unavailable", theme))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child(todo_load_error(error)),
            )
            .into_any_element(),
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
                "No saved steps",
                theme,
            ))
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(theme.text_muted)
                    .child("This seat has not added a plan yet."),
            );
    }

    let completed = plan
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let summary = format!("{completed} of {} complete", plan.items.len());
    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(spacing::XS))
        .child(todo_heading(
            seat_name.unwrap_or("Work plan"),
            &summary,
            theme,
        ));
    for (index, item) in plan.items.iter().enumerate() {
        content = content.child(todo_item_row(index, item, theme));
    }
    content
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
    let (status, color) = match item.status {
        TodoStatus::Pending => ("Next", theme.text_muted),
        TodoStatus::InProgress => ("In progress", theme.status_running),
        TodoStatus::Completed => ("Done", theme.text_muted),
        TodoStatus::Cancelled => ("Cancelled", theme.text_faint),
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
            h_flex()
                .w_full()
                .items_start()
                .gap(px(spacing::SM))
                .child(
                    div()
                        .w(px(TODO_STATUS_COLUMN_WIDTH))
                        .flex_none()
                        .text_size(px(LABEL_SIZE))
                        .text_color(color)
                        .child(status),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text)
                        .child(item.title.clone()),
                ),
        );
    if let Some(reason) = &item.blocked_reason {
        row = row.child(
            div()
                .pl(px(TODO_STATUS_COLUMN_WIDTH + spacing::SM))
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
        ProjectLoadError::Runtime => "The saved plan could not be read.",
        ProjectLoadError::ExecutorStopped => "Runtime is stopping. Reopen the project to retry.",
    }
}
