//! Work-plan loading waits for shared read capacity without treating contention as failure.

use super::SeatTodoView;
use crate::shell::runtime_data::{ProjectLoadError, TodoPlanLoadState};
use gpui::{Context, prelude::*};
use hull_core::TodoPlan;

impl SeatTodoView {
    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let target = self.target;
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.state = TodoPlanLoadState::Loading;
        self.cue_measure_scheduled = false;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = loop {
                match data.load_seat_todo_plan(target.seat).await {
                    Err(ProjectLoadError::Busy) => {
                        if !data.wait_for_read_capacity().await {
                            break Err(ProjectLoadError::ExecutorStopped);
                        }
                    }
                    result => break result,
                }
            };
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

    pub(super) fn apply_result(&mut self, result: Result<TodoPlan, ProjectLoadError>) {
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
}
