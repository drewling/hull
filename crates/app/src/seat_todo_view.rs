//! Compact presentation of the persisted plan shared by a seat and its project lead.

use gpui::{
    Context, MouseButton, Render, ScrollHandle, StatefulInteractiveElement, Task, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::scroll::ScrollableElement;
use gpui_component::{Icon, Sizable, h_flex};
use gpui_kit::assets::IconName;
use hull_core::{AttentionReason, SeatAttention, TodoItem, TodoPlan, TodoStatus};

use crate::{
    seat_view::SeatViewTarget,
    shell::runtime_data::{ProjectLoadError, RuntimeProjectData, TodoPlanLoadState},
    theme::{
        BODY_SIZE, CHAT_COLUMN_MAX_WIDTH, CONTROL_RADIUS, ICON_SIZE_SM, META_SIZE,
        TODO_PLAN_ITEM_ROW_HEIGHT, TODO_PLAN_SCROLL_MAX_HEIGHT, Theme, spacing,
    },
};

const SEAT_RECOVERY_STEP_TITLE: &str = "Resume work after seat recovery";
const SEAT_RECOVERY_SUMMARY: &str = "Waiting: this seat needs to be restarted";

pub(crate) struct SeatTodoView {
    data: RuntimeProjectData,
    target: SeatViewTarget,
    state: TodoPlanLoadState,
    expanded: bool,
    has_completed_initial_load: bool,
    initial_expansion_override: Option<bool>,
    plan_scroll: ScrollHandle,
    theme: Theme,
    load_task: Option<Task<()>>,
    load_generation: u64,
    cue_measure_scheduled: bool,
    attention: SeatAttention,
}

impl SeatTodoView {
    pub(crate) fn new(
        data: RuntimeProjectData,
        target: SeatViewTarget,
        attention: SeatAttention,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            data,
            target,
            state: TodoPlanLoadState::Loading,
            expanded: false,
            has_completed_initial_load: false,
            initial_expansion_override: None,
            plan_scroll: ScrollHandle::new(),
            theme: *theme,
            load_task: None,
            load_generation: 0,
            cue_measure_scheduled: false,
            attention,
        };
        view.load(cx);
        view
    }

    pub(crate) fn set_target(
        &mut self,
        data: RuntimeProjectData,
        target: SeatViewTarget,
        attention: SeatAttention,
        cx: &mut Context<Self>,
    ) {
        if self.target == target {
            if self.attention != attention {
                self.attention = attention;
                cx.notify();
            }
            return;
        }
        self.data = data;
        self.target = target;
        self.attention = attention;
        self.state = TodoPlanLoadState::Loading;
        self.expanded = false;
        self.has_completed_initial_load = false;
        self.initial_expansion_override = None;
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
                if !self.has_completed_initial_load {
                    self.expanded = self.initial_expansion_override.take().unwrap_or(false);
                    self.has_completed_initial_load = true;
                }
                TodoPlanLoadState::Ready(plan)
            }
            Err(error) => {
                self.expanded = true;
                self.has_completed_initial_load = true;
                self.initial_expansion_override = None;
                TodoPlanLoadState::Failed(error)
            }
        };
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (summary, error, waiting) = match &self.state {
            TodoPlanLoadState::Loading => ("Loading saved steps…".to_owned(), None, false),
            TodoPlanLoadState::Failed(error) => (String::new(), Some(error), false),
            TodoPlanLoadState::Ready(plan) => {
                let (summary, waiting) = plan_summary(plan, seat_needs_restart(self.attention));
                (summary, None, waiting)
            }
        };
        let summary_color = match error {
            Some(_) => self.theme.status_error,
            None if waiting => self.theme.status_waiting,
            None => self.theme.text_muted,
        };
        let refresh = matches!(&self.state, TodoPlanLoadState::Failed(_))
            .then(|| self.render_plan_refresh(cx));
        h_flex()
            .w_full()
            .pt(px(spacing::XS))
            .min_w_0()
            .items_center()
            .gap(px(spacing::SM))
            .child(self.render_plan_toggle(summary, summary_color, cx))
            .children(refresh)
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
                if !this.has_completed_initial_load {
                    this.initial_expansion_override = Some(this.expanded);
                }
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
                            .items_center()
                            .gap(px(spacing::XS))
                            .text_ellipsis()
                            .text_size(px(META_SIZE))
                            .text_color(summary_color)
                            .children(matches!(self.state, TodoPlanLoadState::Loading).then(|| {
                                crate::hull_spinner::hull_spinner(
                                    crate::theme::HULL_SPINNER_INLINE_SIZE,
                                    &theme,
                                    true,
                                )
                            }))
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
        let label = todo_plan_refresh_label(&self.state);
        Button::new("refresh-seat-todo-plan")
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(gpui::rgba(0x0000_0000))
            .focus_visible(|style| style.border_color(theme.focus))
            .icon(IconName::RefreshCw)
            .small()
            .ghost()
            .flex_shrink_0()
            .accessibility_label(label)
            .tooltip(label)
            .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
    }

    fn render_expanded_plan(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let max_scroll = self.plan_scroll.max_offset().y;
        let has_more_steps = should_show_more_steps(self.plan_scroll.offset().y, max_scroll);
        div()
            .w_full()
            .max_w(px(CHAT_COLUMN_MAX_WIDTH))
            .mx_auto()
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
                TodoPlanLoadState::Ready(plan) => div()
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
                    .child(render_plan(
                        plan,
                        &self.theme,
                        seat_needs_restart(self.attention),
                    ))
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

fn seat_needs_restart(attention: SeatAttention) -> bool {
    matches!(
        attention,
        SeatAttention::NeedsAttention {
            reason: AttentionReason::Stale
        }
    )
}

impl Render for SeatTodoView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(&self.state, TodoPlanLoadState::Ready(plan) if plan.items.is_empty()) {
            return div();
        }
        if self.expanded
            && matches!(&self.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
            && !self.cue_measure_scheduled
        {
            self.cue_measure_scheduled = true;
            cx.on_next_frame(window, |_, window, cx| {
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            });
        }
        let mut panel = div().w_full().flex().flex_col();
        panel = panel.child(self.render_header(cx));
        if self.expanded {
            panel = panel.child(self.render_expanded_plan(cx));
        }
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(div().w_full().max_w(px(CHAT_COLUMN_MAX_WIDTH)).child(panel))
    }
}

fn render_plan(plan: &TodoPlan, theme: &Theme, needs_restart: bool) -> impl IntoElement {
    let mut content = div().w_full().flex().flex_col().gap(px(spacing::XXS));
    for item in &plan.items {
        content = content.child(todo_item_row(item, theme, needs_restart));
    }
    content
}

fn is_seat_recovery_wait(item: &TodoItem, needs_restart: bool) -> bool {
    let title = item
        .title
        .strip_prefix("Blocked: ")
        .unwrap_or(item.title.as_str());
    let restart_reason = item
        .blocked_reason
        .as_deref()
        .is_some_and(|reason| reason.eq_ignore_ascii_case("The seat has not checked in"));
    item.blocked_reason.is_some()
        && title == SEAT_RECOVERY_STEP_TITLE
        && (needs_restart || !restart_reason)
}

fn plan_item_copy(item: &TodoItem, needs_restart: bool) -> (&str, Option<&str>) {
    if is_seat_recovery_wait(item, needs_restart) {
        (SEAT_RECOVERY_SUMMARY, None)
    } else {
        (&item.title, item.blocked_reason.as_deref())
    }
}

pub(crate) fn plan_summary(plan: &TodoPlan, needs_restart: bool) -> (String, bool) {
    let completed = plan
        .items
        .iter()
        .filter(|item| item.status == TodoStatus::Completed)
        .count();
    let mut summary = format!("{completed} of {} done", plan.items.len());
    let current_step = selected_plan_step(plan);
    let Some(item) = current_step else {
        return (summary, false);
    };
    if is_seat_recovery_wait(item, needs_restart) || restart_block_is_selected(item, needs_restart)
    {
        summary.push_str(" · ");
        summary.push_str(SEAT_RECOVERY_SUMMARY);
        return (summary, true);
    }
    if item.blocked_reason.as_deref().is_some_and(|reason| {
        reason.eq_ignore_ascii_case("The seat has not checked in")
            && item.title == SEAT_RECOVERY_STEP_TITLE
    }) {
        summary.push_str(" · Blocked: ");
    } else {
        summary.push_str(" · ");
    }
    summary.push_str(&item.title);
    (summary, false)
}

fn selected_plan_step(plan: &TodoPlan) -> Option<&TodoItem> {
    plan.items
        .iter()
        .find(|item| item.blocked_reason.is_some())
        .or_else(|| {
            plan.items
                .iter()
                .find(|item| item.status == TodoStatus::InProgress)
        })
        .or_else(|| {
            plan.items
                .iter()
                .find(|item| item.status == TodoStatus::Pending)
        })
}

fn restart_block_is_selected(item: &TodoItem, needs_restart: bool) -> bool {
    let Some(reason) = item.blocked_reason.as_deref() else {
        return false;
    };
    needs_restart
        && (reason.eq_ignore_ascii_case("The seat has not checked in")
            || reason.eq_ignore_ascii_case("Waiting for the seat to become available"))
}

fn todo_item_row(item: &TodoItem, theme: &Theme, needs_restart: bool) -> impl IntoElement {
    let recovery_wait = is_seat_recovery_wait(item, needs_restart);
    let (title, reason) = plan_item_copy(item, needs_restart);
    let (icon, color) = if item.blocked_reason.is_some() {
        (IconName::TriangleAlert, theme.status_waiting)
    } else {
        match item.status {
            TodoStatus::Pending => (IconName::Circle, theme.text_muted),
            TodoStatus::InProgress => (IconName::LoaderCircle, theme.accent),
            TodoStatus::Completed => (IconName::CircleCheck, theme.text_muted),
            TodoStatus::Cancelled => (IconName::CircleX, theme.text_faint),
        }
    };
    let title_color = if recovery_wait {
        theme.status_waiting
    } else if item.status == TodoStatus::Completed {
        theme.text_muted
    } else {
        theme.text
    };
    let mut details = div().flex_1().min_w_0().flex().flex_col().child(
        div()
            .w_full()
            .h(px(TODO_PLAN_ITEM_ROW_HEIGHT))
            .flex()
            .items_center()
            .text_size(px(BODY_SIZE))
            .text_color(title_color)
            .truncate()
            .child(title.to_owned()),
    );
    if let Some(reason) = reason {
        details = details.child(
            div()
                .w_full()
                .text_size(px(META_SIZE))
                .text_color(theme.status_waiting)
                .whitespace_normal()
                .child(reason.to_owned()),
        );
    }
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(spacing::XS))
        .child(
            Icon::new(icon)
                .size(px(ICON_SIZE_SM))
                .flex_none()
                .text_color(color),
        )
        .child(details)
}

fn todo_load_error(error: &ProjectLoadError) -> &'static str {
    match error {
        ProjectLoadError::Busy => "Hull is busy. Try again shortly.",
        ProjectLoadError::Runtime(_) | ProjectLoadError::TaskFailed(_) => {
            "The saved plan could not be read."
        }
        ProjectLoadError::ExecutorStopped => "Hull is stopping. Reopen the project to retry.",
    }
}

fn todo_plan_refresh_label(state: &TodoPlanLoadState) -> &'static str {
    if matches!(state, TodoPlanLoadState::Failed(_)) {
        "Retry loading saved steps"
    } else {
        "Refresh"
    }
}

fn should_show_more_steps(offset: gpui::Pixels, max_offset: gpui::Pixels) -> bool {
    max_offset > px(0.) && offset > -max_offset
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyDownEvent, KeyUpEvent, Keystroke, VisualTestContext};

    fn assert_focused_button(window: &mut VisualTestContext, label: &str) {
        window.update(|window, _| {
            let control = gpui_kit::base::test_support::snapshots(window)
                .into_iter()
                .find(|snapshot| snapshot.label() == Some(label))
                .unwrap_or_else(|| panic!("missing accessible button {label:?}"));
            assert_eq!(control.role(), Some(gpui::Role::Button));
            assert_eq!(control.label(), Some(label));
            assert_eq!(control.focused(), Some(true));
        });
    }

    fn activate_button_key(window: &mut VisualTestContext, key: &str) {
        let keystroke = Keystroke::parse(key).expect("valid keyboard activation key");
        window.simulate_event(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        window.simulate_event(KeyUpEvent { keystroke });
    }

    fn assert_plan_expansion_keyboard_behavior(
        window: &mut VisualTestContext,
        view: &gpui::Entity<SeatTodoView>,
    ) {
        window.update(|window, cx| window.draw(cx).clear(cx));
        window.update(gpui::Window::focus_next);
        assert_focused_button(window, "Expand work plan");
        window.update(|window, _| {
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .all(|snapshot| snapshot.label() != Some("Refresh")),
                "a successfully loaded plan has no refresh action"
            );
        });

        window.simulate_keystrokes("cmd-enter");
        window.update(|_, cx| {
            assert!(
                !view.read(cx).expanded,
                "modified Enter does not toggle the plan"
            );
        });

        activate_button_key(window, "space");
        window.update(|_, cx| {
            assert!(view.read(cx).expanded, "Space expands the plan");
        });
        assert_focused_button(window, "Collapse work plan");
        activate_button_key(window, "enter");
        window.update(|_, cx| {
            assert!(!view.read(cx).expanded, "Enter collapses the plan");
        });
        assert_focused_button(window, "Expand work plan");
    }

    fn assert_plan_retry_keyboard_behavior(
        window: &mut VisualTestContext,
        view: &gpui::Entity<SeatTodoView>,
    ) {
        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.state = TodoPlanLoadState::Failed(ProjectLoadError::from(
                    hull_runtime::RuntimeError::ShuttingDown,
                ));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert_focused_button(window, "Collapse work plan");
        window.simulate_keystrokes("tab");
        assert_focused_button(window, "Retry loading saved steps");
        window.simulate_keystrokes("shift-tab");
        assert_focused_button(window, "Collapse work plan");
        window.simulate_keystrokes("tab");
        assert_focused_button(window, "Retry loading saved steps");
        let generation_before_retry = window.update(|_, cx| view.read(cx).load_generation);
        activate_button_key(window, "enter");
        window.update(|_, cx| {
            assert!(
                view.read(cx).load_generation > generation_before_retry,
                "Enter on Retry starts a new plan load"
            );
        });
    }

    #[gpui::test]
    fn old_seat_plan_projection_is_ignored_after_target_switch(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor starts");
        let project = hull_core::ProjectId::new();
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test Store opens"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test Runtime starts");
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Plan target test",
        );
        let old_target = SeatViewTarget {
            project,
            seat: hull_core::SeatId::new(),
            epoch: 1,
        };
        let current_target = SeatViewTarget {
            project,
            seat: hull_core::SeatId::new(),
            epoch: 2,
        };
        let theme = crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (view, window) = test_cx.add_window_view(|_, cx| {
            SeatTodoView::new(data.clone(), old_target, SeatAttention::None, &theme, cx)
        });

        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.set_target(data.clone(), current_target, SeatAttention::None, cx);
                view.apply_projection(
                    old_target,
                    Ok(TodoPlan {
                        project,
                        seat: old_target.seat,
                        revision: 99,
                        items: Vec::new(),
                    }),
                    cx,
                );
                assert!(matches!(view.state, TodoPlanLoadState::Loading));

                let mut plan = TodoPlan {
                    project,
                    seat: current_target.seat,
                    revision: 1,
                    items: vec![TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: "Step".into(),
                        status: TodoStatus::Pending,
                        blocked_reason: None,
                    }],
                };
                view.apply_projection(current_target, Ok(plan.clone()), cx);
                assert!(!view.expanded, "the first unblocked plan stays collapsed");

                plan.revision += 1;
                plan.items[0].title = "Updated step".into();
                view.apply_projection(current_target, Ok(plan), cx);
                assert!(
                    !view.expanded,
                    "a changed plan keeps the user's expansion state"
                );

                let blocked_target = SeatViewTarget {
                    project,
                    seat: hull_core::SeatId::new(),
                    epoch: 3,
                };
                view.set_target(data.clone(), blocked_target, SeatAttention::None, cx);
                let blocked_plan = TodoPlan {
                    project,
                    seat: blocked_target.seat,
                    revision: 1,
                    items: vec![TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: "Blocked step".into(),
                        status: TodoStatus::InProgress,
                        blocked_reason: Some("Needs input".into()),
                    }],
                };
                view.apply_projection(blocked_target, Ok(blocked_plan.clone()), cx);
                assert!(
                    !view.expanded,
                    "a blocked plan stays collapsed on its seat's first load"
                );
                assert_eq!(
                    plan_summary(&blocked_plan, false),
                    ("0 of 1 done · Blocked step".to_owned(), false)
                );
            });
        });

        drop(view);
        drop(runtime);
        drop(executor);
    }

    #[gpui::test]
    fn ready_empty_seat_plan_renders_nothing(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor starts");
        let project = hull_core::ProjectId::new();
        let target = SeatViewTarget {
            project,
            seat: hull_core::SeatId::new(),
            epoch: 1,
        };
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test Store opens"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test Runtime starts");
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Empty seat plan test",
        );
        let theme = crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let (view, window) = test_cx.add_window_view(|_, cx| {
            SeatTodoView::new(data.clone(), target, SeatAttention::None, &theme, cx)
        });

        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.apply_projection(
                    target,
                    Ok(TodoPlan {
                        project,
                        seat: target.seat,
                        revision: 1,
                        items: Vec::new(),
                    }),
                    cx,
                );
            });
        });
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                gpui_kit::base::test_support::snapshots(window).is_empty(),
                "a ready empty plan has no visible or accessible controls"
            );
        });

        drop(view);
        drop(runtime);
        drop(executor);
    }

    #[gpui::test]
    fn seat_plan_controls_follow_tab_order_and_activate_with_enter_or_space(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(gpui_kit::init);
        let root = tempfile::tempdir().expect("test data directory");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test executor starts");
        let project = hull_core::ProjectId::new();
        let target = SeatViewTarget {
            project,
            seat: hull_core::SeatId::new(),
            epoch: 1,
        };
        let runtime = hull_runtime::Runtime::new(
            hull_runtime::Store::open(root.path().join("hull.sqlite")).expect("test Store opens"),
            root.path().join("artifacts"),
            vec![],
            vec![],
        )
        .expect("test Runtime starts");
        let data = RuntimeProjectData::for_test(
            runtime.clone(),
            executor.handle().clone(),
            project,
            "Seat plan keyboard test",
        );
        let theme = crate::theme::Theme::for_appearance(gpui::WindowAppearance::Light, false);
        let view_slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let view_slot_for_window = view_slot.clone();
        let (_root, window) = test_cx.add_window_view(move |window, cx| {
            let view = cx
                .new(|cx| SeatTodoView::new(data.clone(), target, SeatAttention::None, &theme, cx));
            *view_slot_for_window.borrow_mut() = Some(view.clone());
            gpui_kit::base::Root::new(view, window, cx)
        });
        let view = view_slot
            .borrow()
            .clone()
            .expect("seat todo view was created beneath the app root");

        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.load_task.take();
                view.load_generation = view.load_generation.wrapping_add(1);
                view.apply_result(Ok(TodoPlan {
                    project,
                    seat: target.seat,
                    revision: 1,
                    items: vec![TodoItem {
                        id: hull_core::TodoItemId::new(),
                        title: "Step".into(),
                        status: TodoStatus::Pending,
                        blocked_reason: None,
                    }],
                }));
                assert!(!view.expanded, "an unblocked plan stays collapsed");
                cx.notify();
            });
        });

        assert_plan_expansion_keyboard_behavior(window, &view);

        window.update(|_, cx| {
            view.update(cx, |view, cx| {
                assert_refresh_preserves_collapse(view, project, target.seat);
                view.apply_result(Err(ProjectLoadError::from(
                    hull_runtime::RuntimeError::ShuttingDown,
                )));
                cx.notify();
            });
        });

        assert_plan_retry_keyboard_behavior(window, &view);

        drop(view);
        drop(runtime);
        drop(executor);
    }

    fn assert_refresh_preserves_collapse(
        view: &mut SeatTodoView,
        project: hull_core::ProjectId,
        seat: hull_core::SeatId,
    ) {
        view.state = TodoPlanLoadState::Loading;
        view.apply_result(Ok(TodoPlan {
            project,
            seat,
            revision: 2,
            items: vec![TodoItem {
                id: hull_core::TodoItemId::new(),
                title: "New blocked step".into(),
                status: TodoStatus::InProgress,
                blocked_reason: Some("Needs input".into()),
            }],
        }));
        assert!(
            !view.expanded,
            "a refresh that adds a blocked step preserves the user's collapse"
        );
    }

    #[test]
    fn plan_summary_keeps_progress_label_compact() {
        let plan = TodoPlan {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            revision: 1,
            items: vec![
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Finished step".into(),
                    status: TodoStatus::Completed,
                    blocked_reason: None,
                },
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Next step".into(),
                    status: TodoStatus::Pending,
                    blocked_reason: None,
                },
            ],
        };

        assert_eq!(
            plan_summary(&plan, false),
            ("1 of 2 done · Next step".to_owned(), false)
        );

        let mut blocked_plan = plan;
        blocked_plan.items[1].status = TodoStatus::InProgress;
        blocked_plan.items[1].blocked_reason = Some("Needs input".into());
        assert_eq!(
            plan_summary(&blocked_plan, false),
            ("1 of 2 done · Next step".to_owned(), false)
        );
    }

    #[test]
    fn scroll_cue_hides_at_bottom_and_requires_overflow() {
        assert!(should_show_more_steps(px(-90.), px(100.)));
        assert!(!should_show_more_steps(px(-100.), px(100.)));
        assert!(!should_show_more_steps(px(0.), px(0.)));
    }

    #[test]
    fn failed_plan_read_offers_retry_instead_of_refresh() {
        assert_eq!(
            todo_plan_refresh_label(&TodoPlanLoadState::Failed(ProjectLoadError::from(
                hull_runtime::RuntimeError::ShuttingDown,
            ))),
            "Retry loading saved steps"
        );
        assert_eq!(
            todo_plan_refresh_label(&TodoPlanLoadState::Loading),
            "Refresh"
        );
    }

    #[test]
    fn plan_summary_chooses_one_actionable_step_without_repeating_status() {
        let plan = TodoPlan {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            revision: 1,
            items: vec![
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Prepare request".into(),
                    status: TodoStatus::Completed,
                    blocked_reason: None,
                },
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Wait for approval".into(),
                    status: TodoStatus::InProgress,
                    blocked_reason: Some("Needs lead confirmation".into()),
                },
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Continue work".into(),
                    status: TodoStatus::Pending,
                    blocked_reason: None,
                },
            ],
        };

        assert_eq!(
            plan_summary(&plan, false),
            ("1 of 3 done · Wait for approval".to_owned(), false)
        );
        let mut blocked_before_active = plan;
        blocked_before_active.items[1].status = TodoStatus::Pending;
        blocked_before_active.items[2].status = TodoStatus::InProgress;
        assert_eq!(
            plan_summary(&blocked_before_active, false),
            ("1 of 3 done · Wait for approval".to_owned(), false)
        );
    }

    #[test]
    fn stale_seat_plan_summary_only_marks_the_selected_restart_block_as_waiting() {
        let mut plan = TodoPlan {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            revision: 1,
            items: vec![TodoItem {
                id: hull_core::TodoItemId::new(),
                title: "Resume work after seat recovery".into(),
                status: TodoStatus::InProgress,
                blocked_reason: Some("Waiting for the seat to become available".into()),
            }],
        };

        assert_eq!(
            plan_summary(
                &plan,
                seat_needs_restart(SeatAttention::NeedsAttention {
                    reason: AttentionReason::Stale,
                }),
            ),
            (
                "0 of 1 done · Waiting: this seat needs to be restarted".to_owned(),
                true
            )
        );
        assert_eq!(
            plan_item_copy(&plan.items[0], true),
            (SEAT_RECOVERY_SUMMARY, None)
        );
        plan.items[0].blocked_reason = Some("The seat has not checked in".into());
        assert_eq!(
            plan_summary(&plan, true),
            (
                "0 of 1 done · Waiting: this seat needs to be restarted".to_owned(),
                true
            )
        );
        assert_eq!(
            plan_item_copy(&plan.items[0], true),
            (SEAT_RECOVERY_SUMMARY, None)
        );
        assert_eq!(
            plan_summary(
                &plan,
                seat_needs_restart(SeatAttention::NeedsAttention {
                    reason: AttentionReason::Waiting,
                }),
            ),
            (
                "0 of 1 done · Blocked: Resume work after seat recovery".to_owned(),
                false
            )
        );

        plan.items[0].title = "Wait for approval".into();
        plan.items[0].blocked_reason = Some("Needs lead confirmation".into());
        assert_eq!(
            plan_summary(
                &plan,
                seat_needs_restart(SeatAttention::NeedsAttention {
                    reason: AttentionReason::Stale,
                }),
            ),
            ("0 of 1 done · Wait for approval".to_owned(), false)
        );

        plan.items.push(TodoItem {
            id: hull_core::TodoItemId::new(),
            title: "Review approval outcome".into(),
            status: TodoStatus::Pending,
            blocked_reason: Some("Needs lead confirmation".into()),
        });
        plan.items[0].title = "Continue current work".into();
        plan.items[0].blocked_reason = None;
        assert_eq!(
            plan_summary(
                &plan,
                seat_needs_restart(SeatAttention::NeedsAttention {
                    reason: AttentionReason::Stale,
                }),
            ),
            ("0 of 2 done · Review approval outcome".to_owned(), false)
        );
    }

    #[test]
    fn seat_recovery_plan_summary_uses_person_facing_waiting_language() {
        let plan = TodoPlan {
            project: hull_core::ProjectId::new(),
            seat: hull_core::SeatId::new(),
            revision: 1,
            items: vec![
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Finished step".into(),
                    status: TodoStatus::Completed,
                    blocked_reason: None,
                },
                TodoItem {
                    id: hull_core::TodoItemId::new(),
                    title: "Blocked: Resume work after seat recovery".into(),
                    status: TodoStatus::InProgress,
                    blocked_reason: Some("Waiting for the seat to become available".into()),
                },
            ],
        };

        assert_eq!(
            plan_summary(&plan, false),
            (format!("1 of 2 done · {SEAT_RECOVERY_SUMMARY}"), true)
        );
        assert_eq!(
            plan_item_copy(&plan.items[1], false),
            (SEAT_RECOVERY_SUMMARY, None)
        );
    }
}
