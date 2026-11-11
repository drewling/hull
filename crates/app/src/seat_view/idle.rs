use gpui::Context;
use hull_core::ViewAvailability;
use std::time::Duration;

use super::SeatView;

impl SeatView {
    pub(super) fn schedule_idle_release(&mut self, cx: &mut Context<Self>) {
        if self.active
            || self.idle_released
            || self.stream_run.is_some()
            || self.composer_sending
            || !matches!(self.current_run, ViewAvailability::Available(None))
        {
            self.idle_task = None;
            return;
        }
        if self.idle_task.is_some() {
            return;
        }
        let after = cx
            .try_global::<crate::idle_preferences::IdlePreferences>()
            .map_or(Duration::from_secs(300), |preferences| preferences.after);
        self.idle_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            if let Err(error) = this.update(cx, |view, cx| {
                if !view.active
                    && !view.composer_sending
                    && view.stream_run.is_none()
                    && matches!(view.current_run, ViewAvailability::Available(None))
                {
                    view.transcript.update(cx, |transcript, cx| {
                        transcript.release_idle(cx);
                    });
                    view.idle_released = true;
                }
                view.idle_task = None;
            }) {
                tracing::debug!(%error, "idle chat view was released before its deadline");
            }
        }));
    }

    pub(super) fn wake_idle(&mut self, cx: &mut Context<Self>) {
        self.idle_task = None;
        if std::mem::take(&mut self.idle_released) {
            self.refresh_transcript_for(self.target, cx);
        }
    }
}
