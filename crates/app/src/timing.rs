//! Finder launches discard stderr. Retain only timing events in the macOS system log.
use std::ffi::{CString, c_char};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

unsafe extern "C" {
    fn hull_log_timing(stage: *const c_char, turn: u64, milliseconds: u64);
}

pub(super) struct Timings;

struct Milliseconds {
    ms: u64,
    /// A fixed reason name, such as why a provider connection failed.
    reason: Option<String>,
}

impl Visit for Milliseconds {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "reason" {
            self.reason = Some(value.to_owned());
        }
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        if matches!(field.name(), "elapsed_ms" | "delay_ms") {
            self.ms = u64::try_from(value).unwrap_or(u64::MAX);
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Timings {
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let Some(name) = event.metadata().name().strip_prefix("hull.timing.") else {
            return;
        };
        // The ephemeral tracing span number groups concurrent turns without logging any IDs
        // from Hull's store, span fields, messages or provider data.
        let turn = ctx
            .event_scope(event)
            .and_then(|mut scope| scope.find(|span| span.name() == "runtime.run"))
            .map_or(0, |span| span.id().into_u64());
        let mut timing = Milliseconds {
            ms: 0,
            reason: None,
        };
        event.record(&mut timing);
        let stage = match &timing.reason {
            Some(reason) => format!("{name}.{reason}"),
            None => name.to_owned(),
        };
        let Ok(stage) = CString::new(stage) else {
            return;
        };
        // SAFETY: the event name is NUL-terminated and copied during this call.
        unsafe { hull_log_timing(stage.as_ptr(), turn, timing.ms) };
    }
}
