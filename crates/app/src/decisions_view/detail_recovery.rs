use std::rc::Rc;

use gpui::{Context, Window};
use hull_core::{DecisionId, ProjectId};

use super::DecisionsView;
use crate::toast_stack::ToastWindowExt as _;

type DetailReadTarget = (
    Option<ProjectId>,
    Option<DecisionId>,
    Option<(Option<ProjectId>, DecisionId)>,
);

impl DecisionsView {
    pub(super) fn set_detail_read_error(
        &mut self,
        error: impl Into<Rc<str>>,
        cx: &mut Context<Self>,
    ) {
        self.detail_read_error = Some(error.into());
        self.detail_read_dismissed = false;
        self.schedule_detail_toast(cx);
    }

    pub(super) fn clear_detail_read_error(&mut self, cx: &mut Context<Self>) {
        if self.detail_read_error.take().is_some() {
            self.detail_read_dismissed = false;
            self.schedule_detail_toast(cx);
        }
    }

    pub(crate) fn set_detail_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.detail_active != active {
            self.detail_active = active;
            self.file_preview
                .update(cx, |preview, _| preview.set_active(active));
            self.schedule_detail_toast(cx);
            if active && std::mem::take(&mut self.reload_pending) {
                self.reload(false, cx);
            }
        }
    }

    pub(super) fn schedule_detail_toast(&self, cx: &mut Context<Self>) {
        let handle = self.window_handle;
        let view = cx.weak_entity();
        cx.defer(move |cx| {
            // The window or view may close before the deferred update.
            handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| view.show_detail_toast(window, cx))
                        .ok();
                })
                .ok();
        });
    }

    fn show_detail_toast(&self, window: &mut Window, cx: &mut Context<Self>) {
        let key = ("detail-read", cx.entity_id());
        window.remove_toast1::<Self>(key, cx);
        let Some(error) = self.detail_read_error.clone().filter(|_| {
            self.detail_active
                && self.detail_visible
                && !self.detail_read_dismissed
                && !self.state.can_retry_answer()
                && !self.state.answer_in_flight
        }) else {
            return;
        };
        let target = (
            self.project_scope,
            self.state.selected,
            self.direct_decision_target,
        );
        let weak = cx.weak_entity();
        let dismissed_view = weak.clone();
        let dismissed_error = error.clone();
        let retry_error = error.clone();
        window.push_toast(
            crate::toast_stack::Notice::error()
                .id1::<Self>(key)
                .message("Couldn’t load Inbox details.")
                .with_dismiss("inbox-detail-dismiss")
                .on_dismiss(move |_, cx| {
                    dismissed_view
                        .update(cx, |view, cx| {
                            if view.detail_active
                                && view.detail_visible
                                && view
                                    .detail_read_error
                                    .as_ref()
                                    .is_some_and(|live| Rc::ptr_eq(live, &dismissed_error))
                            {
                                view.detail_read_dismissed = true;
                                cx.notify();
                            }
                        })
                        .ok();
                })
                .action(move |_, _| {
                    let weak = weak.clone();
                    let error = retry_error.clone();
                    crate::components::toast_retry("inbox-detail-retry").on_click(
                        move |_, _, cx| {
                            weak.update(cx, |view, cx| {
                                view.retry_detail_read(target, &error, false, cx)
                            })
                            .ok();
                        },
                    )
                }),
            cx,
        );
    }

    pub(super) fn retry_detail_read(
        &mut self,
        target: DetailReadTarget,
        error: &Rc<str>,
        dismissed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.detail_active
            || !self.detail_visible
            || self.detail_read_dismissed != dismissed
            || self.state.answer_in_flight
            || self.state.can_retry_answer()
            || (
                self.project_scope,
                self.state.selected,
                self.direct_decision_target,
            ) != target
            || !self
                .detail_read_error
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, error))
        {
            return;
        }
        self.clear_detail_read_error(cx);
        if let Some((project, decision)) = self.direct_decision_target {
            if self.state.selected == Some(decision) {
                self.load_direct_decision(project, decision, cx);
            }
        } else {
            self.refresh_history(cx);
        }
        cx.notify();
    }
}
