use super::SeatTodoView;
use gpui::{Context, Window};
use hull_core::TodoPlanPage;
use std::rc::Rc;

pub(super) enum TodoPlanLoadState {
    Loading,
    Ready(TodoPlanPage),
    Failed(Rc<()>),
}

impl SeatTodoView {
    pub(super) fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        drop(self.load_task.take());
        self.clear_feedback(window, cx);
        self.state = TodoPlanLoadState::Loading;
        let data = self.data.clone();
        let target = self.target;
        cx.notify();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data.load_seat_todo_plan(target.project, target.seat).await;
            let expanded = cx
                .update(|window, cx| {
                    this.update(cx, |this, cx| {
                    if this.target != target {
                        return false;
                    }
                    this.expanded = true;
                    this.state = match result {
                        Ok(plan) => TodoPlanLoadState::Ready(plan),
                        Err(error) => {
                            tracing::warn!(%error, "failed to load work plan");
                            TodoPlanLoadState::Failed(Rc::new(()))
                        }
                    };
                    this.load_task.take();
                    this.sync_feedback(window, cx);
                    cx.notify();
                    matches!(&this.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
                }).unwrap_or(false)
                })
                .unwrap_or(false);
            if expanded {
                cx.on_next_frame(move |window, cx| {
                    // The view may have closed before the next frame.
                    this.update(cx, |this, cx| this.schedule_plan_measurement(window, cx))
                        .ok();
                });
            }
        }));
    }
}
