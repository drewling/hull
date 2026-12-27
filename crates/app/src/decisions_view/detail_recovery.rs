use gpui::Context;
use hull_core::{DecisionId, ProjectId};

use super::DecisionsView;
use crate::toast_stack::{Failure, Notice, Retry, defer_toast, sync_error_toast};

type DetailReadTarget = (
    Option<ProjectId>,
    Option<DecisionId>,
    Option<(Option<ProjectId>, DecisionId)>,
);

impl DecisionsView {
    pub(super) fn set_detail_read_error(&mut self, cx: &mut Context<Self>) {
        self.detail_read_error = Some(Failure::default());
        self.schedule_detail_toast(cx);
    }

    pub(super) fn clear_detail_read_error(&mut self, cx: &mut Context<Self>) {
        if self.detail_read_error.take().is_some() {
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
        defer_toast(self.window_handle, cx, |view, window, cx| {
            let failure = view.detail_read_error.clone().filter(|_| {
                view.detail_active
                    && view.detail_visible
                    && !view.state.can_retry_answer()
                    && !view.state.answer_in_flight
            });
            let target = (
                view.project_scope,
                view.state.selected,
                view.direct_decision_target,
            );
            let rendered = failure.clone();
            sync_error_toast(
                window,
                cx,
                Notice::error()
                    .id1::<Self>(("detail-read", cx.entity_id()))
                    .message("Couldn’t load Inbox details.")
                    .with_dismiss("inbox-detail-dismiss"),
                failure,
                |view, _| view.detail_read_error.clone(),
                rendered.map(|rendered| {
                    Retry::new(
                        || crate::components::toast_retry("inbox-detail-retry"),
                        move |view: &mut Self, _, _, cx| {
                            view.retry_detail_read(target, &rendered, cx)
                        },
                    )
                }),
            );
        });
    }

    pub(super) fn retry_detail_read(
        &mut self,
        target: DetailReadTarget,
        failure: &Failure,
        cx: &mut Context<Self>,
    ) {
        if !self.detail_active
            || !self.detail_visible
            || self.state.answer_in_flight
            || self.state.can_retry_answer()
            || (
                self.project_scope,
                self.state.selected,
                self.direct_decision_target,
            ) != target
            || self.detail_read_error.as_ref() != Some(failure)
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
