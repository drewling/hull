use super::{SeatTodoView, SeatViewTarget};
use crate::runtime_data::ProjectLoadError;
use gpui::{Context, Window};
use hull_core::{TODO_PLAN_PAGE_SIZE, TodoItem, TodoPlanCursor, TodoPlanPage};
use hull_runtime::RuntimeStoreErrorKind;

pub(super) enum TodoPlanLoadState {
    Loading,
    Ready(TodoPlanPages),
    Failed(ProjectLoadError),
    Changed,
}

pub(super) struct TodoPlanPages {
    pub(super) revision: u64,
    pub(super) items: Vec<TodoItem>,
    pub(super) total_items: u64,
    pub(super) next_cursor: Option<TodoPlanCursor>,
    pub(super) loading_more: bool,
    pub(super) continuation_error: bool,
}

impl SeatTodoView {
    pub(super) fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        drop(self.load_task.take());
        self.state = TodoPlanLoadState::Loading;
        let data = self.data.clone();
        let target = self.target;
        cx.notify();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data
                .load_seat_todo_plan_page(target.project, target.seat, None)
                .await;
            let expanded = this
                .update(cx, |this, cx| {
                    if this.target != target {
                        return false;
                    }
                    this.apply_first_page(result);
                    this.load_task.take();
                    cx.notify();
                    this.expanded
                        && matches!(&this.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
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

    pub(super) fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.load_task.is_some() {
            return;
        }
        let Some(cursor) = self.next_cursor() else {
            return;
        };
        let target = self.target;
        let valid_cursor = matches!(
            &self.state,
            TodoPlanLoadState::Ready(plan)
                if cursor_matches(&cursor, target, plan.revision, plan.items.len())
        );
        if !valid_cursor {
            self.state = TodoPlanLoadState::Changed;
            cx.notify();
            return;
        }
        if let TodoPlanLoadState::Ready(plan) = &mut self.state {
            plan.loading_more = true;
            plan.continuation_error = false;
        }
        let data = self.data.clone();
        cx.notify();
        self.load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = data
                .load_seat_todo_plan_page(target.project, target.seat, Some(cursor.clone()))
                .await;
            let expanded = this
                .update(cx, |this, cx| {
                    if this.target != target || !this.is_page_request_active(&cursor) {
                        return false;
                    }
                    this.apply_continuation_page(target, &cursor, result);
                    this.load_task.take();
                    cx.notify();
                    this.expanded
                        && matches!(&this.state, TodoPlanLoadState::Ready(plan) if !plan.items.is_empty())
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
            TodoPlanLoadState::Loading
            | TodoPlanLoadState::Failed(_)
            | TodoPlanLoadState::Changed => None,
        }
    }

    fn apply_first_page(&mut self, result: Result<TodoPlanPage, ProjectLoadError>) {
        self.state = match result {
            Ok(page) => match first_page(self.target, page) {
                Some(plan) => {
                    if !self.has_completed_initial_load {
                        self.expanded = self.initial_expansion_override.take().unwrap_or(false);
                        self.has_completed_initial_load = true;
                    }
                    TodoPlanLoadState::Ready(plan)
                }
                None => {
                    self.expanded = true;
                    self.has_completed_initial_load = true;
                    self.initial_expansion_override = None;
                    TodoPlanLoadState::Changed
                }
            },
            Err(error) => {
                self.expanded = true;
                self.has_completed_initial_load = true;
                self.initial_expansion_override = None;
                TodoPlanLoadState::Failed(error)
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

    fn apply_continuation_page(
        &mut self,
        target: SeatViewTarget,
        cursor: &TodoPlanCursor,
        result: Result<TodoPlanPage, ProjectLoadError>,
    ) {
        match result {
            Ok(page) => {
                let appended = match &mut self.state {
                    TodoPlanLoadState::Ready(plan) => append_page(plan, target, cursor, page),
                    TodoPlanLoadState::Loading
                    | TodoPlanLoadState::Failed(_)
                    | TodoPlanLoadState::Changed => false,
                };
                if !appended {
                    self.state = TodoPlanLoadState::Changed;
                }
            }
            Err(error) if is_stale_cursor_error(&error) => {
                self.state = TodoPlanLoadState::Changed;
            }
            Err(_) => {
                if let TodoPlanLoadState::Ready(plan) = &mut self.state {
                    plan.loading_more = false;
                    plan.continuation_error = true;
                }
            }
        }
    }
}

fn first_page(target: SeatViewTarget, page: TodoPlanPage) -> Option<TodoPlanPages> {
    let loaded = u64::try_from(page.items.len()).ok()?;
    let cursor_valid = match page.next_cursor.as_ref() {
        Some(cursor) => {
            page.items.len() == TODO_PLAN_PAGE_SIZE
                && loaded < page.total_items
                && cursor_matches(cursor, target, page.revision, page.items.len())
        }
        None => loaded == page.total_items,
    };
    if page.project != target.project
        || page.seat != target.seat
        || page.offset != 0
        || page.items.len() > TODO_PLAN_PAGE_SIZE
        || !cursor_valid
    {
        return None;
    }
    Some(TodoPlanPages {
        revision: page.revision,
        items: page.items,
        total_items: page.total_items,
        next_cursor: page.next_cursor,
        loading_more: false,
        continuation_error: false,
    })
}

fn append_page(
    loaded: &mut TodoPlanPages,
    target: SeatViewTarget,
    requested: &TodoPlanCursor,
    page: TodoPlanPage,
) -> bool {
    let Ok(offset) = u64::try_from(loaded.items.len()) else {
        return false;
    };
    let Ok(page_length) = u64::try_from(page.items.len()) else {
        return false;
    };
    let Some(end) = page.offset.checked_add(page_length) else {
        return false;
    };
    let cursor_valid = match page.next_cursor.as_ref() {
        Some(cursor) => {
            page.items.len() == TODO_PLAN_PAGE_SIZE
                && end < page.total_items
                && cursor.project == target.project
                && cursor.seat == target.seat
                && cursor.revision == loaded.revision
                && cursor.offset == end
        }
        None => end == page.total_items,
    };
    let valid = loaded.next_cursor.as_ref() == Some(requested)
        && cursor_matches(requested, target, loaded.revision, loaded.items.len())
        && page.project == target.project
        && page.seat == target.seat
        && page.revision == loaded.revision
        && page.offset == requested.offset
        && page.offset == offset
        && page.total_items == loaded.total_items
        && !page.items.is_empty()
        && page.items.len() <= TODO_PLAN_PAGE_SIZE
        && cursor_valid
        && page.next_cursor.as_ref() != Some(requested);
    if !valid {
        return false;
    }
    loaded.items.extend(page.items);
    loaded.next_cursor = page.next_cursor;
    loaded.loading_more = false;
    loaded.continuation_error = false;
    true
}

fn cursor_matches(
    cursor: &TodoPlanCursor,
    target: SeatViewTarget,
    revision: u64,
    item_count: usize,
) -> bool {
    let Ok(offset) = u64::try_from(item_count) else {
        return false;
    };
    cursor.project == target.project
        && cursor.seat == target.seat
        && cursor.revision == revision
        && cursor.offset == offset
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
