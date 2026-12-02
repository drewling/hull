use super::SeatTodoView;
use crate::runtime_data::ProjectLoadError;
use gpui::{Context, Window};
use hull_core::{TodoItem, TodoPlanCursor, TodoPlanPage};
use hull_runtime::RuntimeStoreErrorKind;
use std::rc::Rc;

pub(super) enum TodoPlanLoadState {
    Loading,
    Ready(TodoPlanPages),
    Failed(Rc<()>),
}

pub(super) struct TodoPlanPages {
    pub(super) items: Vec<TodoItem>,
    pub(super) total_items: u64,
    pub(super) next_cursor: Option<TodoPlanCursor>,
    pub(super) loading_more: bool,
    pub(super) continuation_error: Option<Rc<()>>,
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
            let result = data
                .load_seat_todo_plan_page(target.project, target.seat, None)
                .await;
            let expanded = cx
                .update(|window, cx| this.update(cx, |this, cx| {
                    if this.target != target {
                        return false;
                    }
                    this.apply_first_page(result);
                    this.load_task.take();
                    this.sync_feedback(window, cx);
                    cx.notify();
                    this.expanded
                        && matches!(&this.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
                }).unwrap_or(false))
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

    pub(super) fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.load_task.is_some() {
            return;
        }
        let Some(cursor) = self.next_cursor() else {
            return;
        };
        let target = self.target;
        self.clear_feedback(window, cx);
        if let TodoPlanLoadState::Ready(plan) = &mut self.state {
            plan.loading_more = true;
            plan.continuation_error = None;
        }
        let data = self.data.clone();
        cx.notify();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data
                .load_seat_todo_plan_page(target.project, target.seat, Some(cursor.clone()))
                .await;
            let expanded = cx
                .update(|window, cx| {
                    this.update(cx, |this, cx| {
                        if this.target != target || !this.is_page_request_active(&cursor) {
                            return false;
                        }
                        let more_remains = result.as_ref().ok().map(|page| page.next_cursor.is_some());
                        this.apply_continuation_page(result);
                        if this.continuation_focus.contains_focused(window, cx) {
                            match more_remains {
                                Some(true) => this.plan_scroll.scroll_to_bottom(),
                                Some(false) => this.plan_scroll_focus.focus(window, cx),
                                None if matches!(this.state, TodoPlanLoadState::Failed(_)) => {
                                    this.close_focus.focus(window, cx);
                                    window.focus_next(cx);
                                }
                                None => {}
                            }
                        }
                        this.load_task.take();
                        this.sync_feedback(window, cx);
                        cx.notify();
                        this.expanded
                            && matches!(&this.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
                    })
                    .unwrap_or(false)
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

    fn next_cursor(&self) -> Option<TodoPlanCursor> {
        match &self.state {
            TodoPlanLoadState::Ready(plan) => plan.next_cursor.clone(),
            TodoPlanLoadState::Loading | TodoPlanLoadState::Failed(_) => None,
        }
    }

    fn apply_first_page(&mut self, result: Result<TodoPlanPage, ProjectLoadError>) {
        self.state = match result {
            Ok(page) => {
                self.expanded = true;
                TodoPlanLoadState::Ready(TodoPlanPages {
                    items: page.items,
                    total_items: page.total_items,
                    next_cursor: page.next_cursor,
                    loading_more: false,
                    continuation_error: None,
                })
            }
            Err(error) => {
                self.expanded = true;
                tracing::warn!(%error, "failed to load work plan");
                TodoPlanLoadState::Failed(Rc::new(()))
            }
        };
    }

    fn is_page_request_active(&self, cursor: &TodoPlanCursor) -> bool {
        matches!(
            &self.state,
            TodoPlanLoadState::Ready(plan)
                if plan.loading_more && plan.next_cursor.as_ref() == Some(cursor)
        )
    }

    fn apply_continuation_page(&mut self, result: Result<TodoPlanPage, ProjectLoadError>) {
        match result {
            Ok(page) => {
                if let TodoPlanLoadState::Ready(plan) = &mut self.state {
                    plan.items.extend(page.items);
                    plan.next_cursor = page.next_cursor;
                    plan.loading_more = false;
                    plan.continuation_error = None;
                }
            }
            Err(error) if is_stale_cursor_error(&error) => {
                tracing::warn!(%error, "work plan changed during loading");
                self.state = TodoPlanLoadState::Failed(Rc::new(()));
            }
            Err(_) => {
                if let TodoPlanLoadState::Ready(plan) = &mut self.state {
                    plan.loading_more = false;
                    plan.continuation_error = Some(Rc::new(()));
                }
            }
        }
    }
}

fn is_stale_cursor_error(error: &ProjectLoadError) -> bool {
    matches!(
        error,
        ProjectLoadError::Runtime(error)
            if matches!(
                error.store_error_kind(),
                Some(
                    RuntimeStoreErrorKind::InvalidContinuationCursor
                        | RuntimeStoreErrorKind::RevisionConflict
                )
            )
    )
}
