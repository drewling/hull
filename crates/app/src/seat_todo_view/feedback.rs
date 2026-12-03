use super::{SeatTodoView, TodoPlanLoadState};
use crate::toast_stack::{Notice, ToastScope, ToastWindowExt as _};
use gpui::{Context, Window};
use hull_core::TodoPlanCursor;
use std::rc::Rc;

impl SeatTodoView {
    pub(crate) fn set_popup_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popup_open = open;
        if open {
            self.sync_feedback(window, cx);
        } else {
            self.clear_feedback(window, cx);
            if matches!(&self.state, TodoPlanLoadState::Ready(plan) if plan.continuation_error.is_some())
            {
                self.announced_failure = None;
            }
        }
    }

    pub(super) fn clear_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_toast1::<Self>(("work-plan", cx.entity_id()), cx);
        self.feedback_visible = false;
        self.feedback_owner = Rc::new(());
        self.toast_scope = ToastScope::new(cx);
    }

    fn failure(&self) -> Option<(Rc<()>, Option<TodoPlanCursor>)> {
        match &self.state {
            TodoPlanLoadState::Failed(failure) => Some((failure.clone(), None)),
            TodoPlanLoadState::Ready(plan) => Some((
                plan.continuation_error.clone()?,
                Some(plan.next_cursor.clone()?),
            )),
            TodoPlanLoadState::Loading => None,
        }
    }

    pub(super) fn sync_feedback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((failure, cursor)) = self.failure().filter(|_| self.popup_open) else {
            return;
        };
        if self
            .announced_failure
            .as_ref()
            .is_some_and(|seen| Rc::ptr_eq(seen, &failure))
        {
            return;
        }
        self.announced_failure = Some(failure.clone());
        let target = self.target;
        let dismiss_failure = failure.clone();
        let dismiss_cursor = cursor.clone();
        let dismiss_view = cx.weak_entity();
        let retry_view = cx.weak_entity();
        let scope = self.toast_scope.clone();
        let dismiss_scope = scope.clone();
        let owner = self.feedback_owner.clone();
        let dismiss_owner = owner.clone();
        window.push_toast(
            Notice::error()
                .id1::<Self>(("work-plan", cx.entity_id()))
                .message(if cursor.is_some() {
                    "Couldn’t load more plan steps."
                } else {
                    "Couldn’t load the work plan."
                })
                .scoped(scope.clone())
                .persistent()
                .with_dismiss("work-plan-toast-dismiss")
                .on_dismiss(move |window, cx| {
                    let focused = dismiss_scope.focus().contains_focused(window, cx);
                    dismiss_view
                        .update(cx, |view, cx| {
                            if view.target != target
                                || !view.popup_open
                                || !view.feedback_visible
                                || !Rc::ptr_eq(&view.feedback_owner, &dismiss_owner)
                                || !view.matches_failure(&dismiss_failure, &dismiss_cursor)
                            {
                                return;
                            }
                            view.feedback_visible = false;
                            if dismiss_cursor.is_some() {
                                view.announced_failure = None;
                            }
                            if focused && dismiss_cursor.is_some() {
                                view.plan_scroll_focus.focus(window, cx);
                            } else if focused {
                                let focus = view.retry_focus.clone();
                                let anchor = view.close_focus.clone();
                                anchor.focus(window, cx);
                                let failure = dismiss_failure.clone();
                                let cursor = dismiss_cursor.clone();
                                // Frame callbacks precede drawing the newly revealed Retry scope.
                                cx.on_next_frame(window, move |_, window, cx| {
                                    cx.on_next_frame(window, move |view, window, cx| {
                                        if view.popup_open
                                            && view.target == target
                                            && view.matches_failure(&failure, &cursor)
                                            && anchor.is_focused(window)
                                        {
                                            focus.focus(window, cx);
                                            window.focus_next(cx);
                                        }
                                    });
                                });
                            }
                            cx.notify();
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let view = retry_view.clone();
                    let failure = failure.clone();
                    let cursor = cursor.clone();
                    let scope = scope.clone();
                    let owner = owner.clone();
                    crate::theme::toast_retry("work-plan-toast-retry").on_click(
                        move |_, window, cx| {
                            view.update(cx, |view, cx| {
                                if view.target != target
                                    || !view.popup_open
                                    || !view.feedback_visible
                                    || !Rc::ptr_eq(&view.feedback_owner, &owner)
                                    || !view.matches_failure(&failure, &cursor)
                                    || view.load_task.is_some()
                                {
                                    return;
                                }
                                let focused = scope.focus().contains_focused(window, cx);
                                if cursor.is_some() {
                                    if focused {
                                        view.plan_scroll_focus.focus(window, cx);
                                    }
                                    view.load_more(window, cx);
                                } else {
                                    if focused {
                                        view.close_focus.focus(window, cx);
                                        window.focus_next(cx);
                                    }
                                    view.load(window, cx);
                                }
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
        self.feedback_visible = window.has_toast1::<Self>(("work-plan", cx.entity_id()), cx);
        cx.notify();
    }

    fn matches_failure(&self, failure: &Rc<()>, cursor: &Option<TodoPlanCursor>) -> bool {
        self.failure()
            .is_some_and(|(live, live_cursor)| Rc::ptr_eq(&live, failure) && &live_cursor == cursor)
    }
}
