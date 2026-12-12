//! Run-scoped activity observation, shared by live subscriptions and capture-only fixtures.

use gpui::Context;
use hull_runtime::{ToolActivityPhase, ToolActivitySnapshot, ToolActivitySubscription};
use std::{cell::RefCell, rc::Rc};

use super::{RunId, SeatViewTarget, TranscriptView, apply_activity_attempt_change};

impl TranscriptView {
    pub(super) fn watch_tool_activity(
        &mut self,
        mut activity: ToolActivitySubscription,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        self.skill_install_presenter = Some(activity.skill_install_presenter());
        if let Some(mut presentations) = activity.take_skill_install_presentations() {
            self.skill_install_presentation_task = Some(cx.spawn(async move |this, cx| {
                while let Some(presentation) = presentations.recv().await {
                    if this
                        .update(cx, |view, cx| {
                            let window = view.window;
                            let weak = cx.weak_entity();
                            cx.defer(move |cx| {
                                // A closed window drops the pending presentation without acknowledgement.
                                window
                                    .update(cx, |_, window, cx| {
                                        use crate::toast_stack::ToastWindowExt as _;
                                        let message = format!(
                                            "Installing skill to {}",
                                            presentation.destination()
                                        );
                                        let presentation =
                                            Rc::new(RefCell::new(Some(presentation)));
                                        window.push_toast(
                                            crate::toast_stack::Notice::default()
                                                .message(message)
                                                .on_full_message(move |window, _| {
                                                    let pending = presentation.clone();
                                                    let weak = weak.clone();
                                                    window.on_next_frame(move |window, cx| {
                                                        weak.update(cx, |view, _| {
                                                            if view.active
                                                                && window.is_visible()
                                                                && window.is_window_active()
                                                                && let Some(presentation) =
                                                                    pending.borrow_mut().take()
                                                            {
                                                                presentation.acknowledge();
                                                            }
                                                        })
                                                        .ok();
                                                    });
                                                }),
                                            cx,
                                        );
                                    })
                                    .ok();
                            });
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        let window = self.window;
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    weak.update(cx, |view, _| view.sync_skill_install_presenter(window))
                        .ok();
                })
                .ok();
        });
        self.tool_activity_task = Some(cx.spawn(async move |this, cx| {
            loop {
                if activity.receiver_mut().changed().await.is_err() {
                    // The view or window may already be closed.
                    this.update(cx, |this, cx| {
                        this.clear_tool_activity(target, run, cx);
                    })
                    .ok();
                    break;
                }
                let snapshot = activity.snapshot();
                let terminal = snapshot.phase == ToolActivityPhase::Finished;
                let mismatched_run = snapshot.run != run;
                // The view or window may already be closed.
                this.update(cx, |this, cx| {
                    this.apply_tool_activity_snapshot(target, run, snapshot, cx);
                })
                .ok();
                if terminal || mismatched_run {
                    break;
                }
            }
        }));
    }

    pub(super) fn sync_skill_install_presenter(&self, window: &gpui::Window) {
        if let Some(presenter) = &self.skill_install_presenter {
            presenter
                .set_available(self.active && window.is_visible() && window.is_window_active());
        }
    }

    pub(super) fn clear_tool_activity(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        cx: &mut Context<Self>,
    ) {
        if self.target == target && self.run == Some(run) {
            self.tool_activity = None;
            self.active_run_waiting = false;
            self.remeasure_provisional_row();
            cx.notify();
        }
    }

    pub(super) fn apply_tool_activity_snapshot(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        snapshot: ToolActivitySnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.target != target || self.run != Some(run) {
            return;
        }
        if snapshot.run != run {
            self.clear_tool_activity(target, run, cx);
            return;
        }
        if self
            .tool_activity
            .as_ref()
            .is_some_and(|current| snapshot.sequence <= current.sequence)
        {
            return;
        }
        if self
            .tool_activity
            .as_ref()
            .is_some_and(|current| current.attempt != snapshot.attempt)
        {
            if self.provisional_attempt != Some(snapshot.attempt) {
                self.provisional_reasoning = Rc::default();
            }
            apply_activity_attempt_change(
                &mut self.provisional_text,
                &mut self.provisional_attempt,
                snapshot.attempt,
            );
            self.remeasure_provisional_row();
        }
        self.active_run_waiting =
            snapshot.phase == ToolActivityPhase::Pending && self.provisional_text.is_empty();
        self.tool_activity = (snapshot.phase != ToolActivityPhase::Finished).then_some(snapshot);
        self.remeasure_provisional_row();
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
