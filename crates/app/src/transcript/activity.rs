//! Run-scoped activity observation, shared by live subscriptions and capture-only fixtures.

use gpui::Context;
use hull_runtime::{ToolActivityPhase, ToolActivitySnapshot, ToolActivitySubscription};

use super::{RunId, SeatViewTarget, TranscriptView, apply_activity_attempt_change};

impl TranscriptView {
    pub(super) fn watch_tool_activity(
        &mut self,
        mut activity: ToolActivitySubscription,
        target: SeatViewTarget,
        run: RunId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        self.tool_activity_task = Some(cx.spawn(async move |this, cx| {
            loop {
                if activity.receiver_mut().changed().await.is_err() {
                    // The view or window may already be closed.
                    this.update(cx, |this, cx| {
                        this.clear_tool_activity(target, run, generation, cx);
                    })
                    .ok();
                    break;
                }
                let snapshot = activity.snapshot().clone();
                let terminal = snapshot.phase == ToolActivityPhase::Finished;
                let mismatched_run = snapshot.run != run;
                // The view or window may already be closed.
                this.update(cx, |this, cx| {
                    this.apply_tool_activity_snapshot(target, run, generation, snapshot, cx);
                })
                .ok();
                if terminal || mismatched_run {
                    break;
                }
            }
        }));
    }

    pub(super) fn clear_tool_activity(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        if self.target == target
            && self.run == Some(run)
            && self.tool_activity_generation == generation
        {
            self.tool_activity = None;
            self.active_run_waiting = false;
            cx.notify();
        }
    }

    pub(super) fn apply_tool_activity_snapshot(
        &mut self,
        target: SeatViewTarget,
        run: RunId,
        generation: u64,
        snapshot: ToolActivitySnapshot,
        cx: &mut Context<Self>,
    ) {
        if self.target != target
            || self.run != Some(run)
            || self.tool_activity_generation != generation
        {
            return;
        }
        if snapshot.run != run {
            self.clear_tool_activity(target, run, generation, cx);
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
            apply_activity_attempt_change(
                &mut self.provisional_text,
                &mut self.provisional_attempt,
                &mut self.provisional_sequence,
                snapshot.attempt,
            );
            self.remeasure_provisional_row();
        }
        self.active_run_waiting =
            snapshot.phase == ToolActivityPhase::Pending && self.provisional_text.is_empty();
        self.tool_activity = (snapshot.phase != ToolActivityPhase::Finished).then_some(snapshot);
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
