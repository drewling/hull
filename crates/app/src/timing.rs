//! Finder launches discard stderr. Retain only timing events in the macOS system log.
#[cfg(target_os = "macos")]
use std::ffi::{CString, c_char};
#[cfg(target_os = "macos")]
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::Layer;
#[cfg(target_os = "macos")]
use tracing_subscriber::{layer::Context, registry::LookupSpan};
#[cfg(target_os = "macos")]
use {
    core_foundation::{
        base::kCFAllocatorDefault,
        runloop::{
            CFRunLoopActivity, CFRunLoopAddObserver, CFRunLoopGetMain, CFRunLoopObserverCreate,
            CFRunLoopObserverRef, kCFRunLoopAfterWaiting, kCFRunLoopBeforeWaiting,
            kCFRunLoopCommonModes,
        },
    },
    gpui_platform_apple::metal_renderer::last_drawable_ms,
    objc2::MainThreadMarker,
    objc2_app_kit::{NSApplication, NSApplicationOcclusionState},
    std::{
        cell::Cell,
        time::{Duration, Instant},
    },
};

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn hull_log_timing(stage: *const c_char, turn: u64, milliseconds: u64);
}

pub(super) struct Timings;

/// Logs how long a view took to show what it loads, so a report of slowness has evidence.
pub(crate) fn view_loaded(view: &'static str, started: std::time::Instant) {
    tracing::info!(name: "hull.timing.view_loaded",
        reason = view,
        elapsed_ms = started.elapsed().as_millis(),
        "view loaded"
    );
}

#[cfg(target_os = "macos")]
struct Milliseconds {
    ms: u64,
    /// A fixed reason name, such as why a provider connection failed.
    reason: Option<String>,
    /// The other fields the log keeps, as ` name=value`.
    details: String,
}

#[cfg(target_os = "macos")]
impl Visit for Milliseconds {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "reason" => self.reason = Some(value.to_owned()),
            name @ ("protocol" | "request_id" | "tool") => {
                self.details.push_str(&format!(" {name}={value}"));
            }
            _ => {}
        }
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        if field.name() == "link_paused" {
            self.details.push_str(&format!(" link_paused={value}"));
        }
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        if let name @ ("next_drawable_ms" | "upload_bytes") = field.name() {
            self.details.push_str(&format!(" {name}={value}"));
        }
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        if matches!(field.name(), "elapsed_ms" | "delay_ms") {
            self.ms = u64::try_from(value).unwrap_or(u64::MAX);
        }
    }

    fn record_debug(&mut self, _: &Field, _: &dyn std::fmt::Debug) {}
}

#[cfg(target_os = "macos")]
impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Timings {
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let Some(name) = event.metadata().name().strip_prefix("hull.timing.") else {
            return;
        };
        // The ephemeral tracing span number groups concurrent turns without logging any IDs
        // from Hull's store, span fields or messages. The provider's request ID, checked by the
        // adapter, is the one value of theirs that is kept.
        let turn = ctx
            .event_scope(event)
            .and_then(|mut scope| scope.find(|span| span.name() == "runtime.run"))
            .map_or(0, |span| span.id().into_u64());
        let mut timing = Milliseconds {
            ms: 0,
            reason: None,
            details: String::new(),
        };
        event.record(&mut timing);
        let mut stage = match &timing.reason {
            Some(reason) => format!("{name}.{reason}"),
            None => name.to_owned(),
        };
        stage.push_str(&timing.details);
        let Ok(stage) = CString::new(stage) else {
            return;
        };
        // SAFETY: the event name is NUL-terminated and copied during this call.
        unsafe { hull_log_timing(stage.as_ptr(), turn, timing.ms) };
    }
}

#[cfg(windows)]
impl<S: tracing::Subscriber> Layer<S> for Timings {}

/// Logs a late frame or a stalled main thread, so a frozen window can be told apart afterwards.
/// Call once, on the main thread. Nothing here restarts drawing.
#[cfg(target_os = "macos")]
pub(super) fn watch_frames() {
    gpui_platform_apple::display_link::report_late_frames(|waited, link_paused| {
        // A hidden window is not expected to draw.
        let visible = MainThreadMarker::new().is_some_and(|main| {
            NSApplication::sharedApplication(main)
                .occlusionState()
                .contains(NSApplicationOcclusionState::Visible)
        });
        if visible {
            tracing::warn!(name: "hull.timing.frame_late",
                elapsed_ms = waited.as_millis(),
                link_paused,
                next_drawable_ms = last_drawable_ms(),
                "a requested frame was late"
            );
        }
    });
    // SAFETY: the callback ignores its null context, and the observer is never removed. The run
    // loop retains it.
    unsafe {
        let observer = CFRunLoopObserverCreate(
            kCFAllocatorDefault,
            kCFRunLoopAfterWaiting | kCFRunLoopBeforeWaiting,
            1,
            0,
            main_thread_turned,
            std::ptr::null_mut(),
        );
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, kCFRunLoopCommonModes);
    }
}

/// Times the main run loop from waking to sleeping again, which includes handling events.
#[cfg(target_os = "macos")]
extern "C" fn main_thread_turned(
    _: CFRunLoopObserverRef,
    activity: CFRunLoopActivity,
    _: *mut std::ffi::c_void,
) {
    thread_local!(static WOKE: Cell<Option<Instant>> = const { Cell::new(None) });
    if activity == kCFRunLoopAfterWaiting {
        WOKE.set(Some(Instant::now()));
    } else if let Some(busy) = WOKE.take().map(|woke| woke.elapsed())
        && busy >= Duration::from_secs(1)
    {
        tracing::warn!(name: "hull.timing.main_thread_stalled",
            elapsed_ms = busy.as_millis(),
            next_drawable_ms = last_drawable_ms(),
            "the main thread stalled"
        );
    }
}
