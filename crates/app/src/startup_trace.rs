use std::time::Instant;
use tracing::Span;

pub(crate) struct StartupTrace {
    started_at: Instant,
    span: Option<Span>,
}

impl gpui::Global for StartupTrace {}

impl StartupTrace {
    pub(crate) fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            span: Some(tracing::info_span!(
                target: "hull_startup",
                "cold_launch_to_first_usable_frame",
                first_usable_frame_ms = tracing::field::Empty,
                runtime_result = tracing::field::Empty,
            )),
        }
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.span.is_some()
    }

    pub(crate) fn take(&mut self) -> Option<(Instant, Span)> {
        self.span.take().map(|span| (self.started_at, span))
    }
}

pub(crate) fn record_first_usable_frame(
    started_at: &Instant,
    span: &Span,
    runtime_error: bool,
    window_bounds: gpui::Bounds<gpui::Pixels>,
    window_active: bool,
) {
    let elapsed_ms = started_at.elapsed().as_secs_f64() * 1_000.0;
    let runtime_result = if runtime_error {
        "retryable_error"
    } else {
        "ready"
    };
    span.record("first_usable_frame_ms", elapsed_ms);
    span.record("runtime_result", runtime_result);
    tracing::info!(
        name: "hull.timing.first_usable_frame",
        target: "hull_startup",
        parent: span,
        elapsed_ms = started_at.elapsed().as_millis(),
        first_usable_frame_ms = elapsed_ms,
        runtime_result,
        window_bounds = ?window_bounds,
        window_active = ?window_active,
        "first usable shell frame"
    );
}
