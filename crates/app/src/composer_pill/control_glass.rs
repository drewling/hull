use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::OnceLock;

use gpui::{Window, canvas, prelude::*};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

unsafe extern "C" {
    fn hull_control_glass_available(view: *mut c_void) -> bool;
    fn hull_control_glass_create(view: *mut c_void, radius: f32) -> *mut c_void;
    fn hull_control_glass_frame(
        glass: *mut c_void,
        view: *mut c_void,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        visible: bool,
        opacity: f32,
    );
    fn hull_control_glass_destroy(glass: *mut c_void);
}

struct Glass(Option<NonNull<c_void>>);

impl Drop for Glass {
    fn drop(&mut self) {
        if let Some(glass) = self.0 {
            // SAFETY: Frame state is dropped on the UI thread; the shim owns a retained view.
            unsafe { hull_control_glass_destroy(glass.as_ptr()) };
        }
    }
}

fn native_view(window: &Window) -> Option<NonNull<c_void>> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view),
        _ => None,
    }
}

pub(crate) fn enabled(window: &Window) -> bool {
    static OPT_IN: OnceLock<bool> = OnceLock::new();
    *OPT_IN.get_or_init(|| std::env::var_os("HULL_EXPERIMENTAL_SEND_GLASS").is_some())
        && native_view(window).is_some_and(|view| {
            // SAFETY: GPUI exposes its live NSView during rendering on the UI thread.
            unsafe { hull_control_glass_available(view.as_ptr()) }
        })
}

pub(crate) fn backplate(id: String, radius: f32) -> impl IntoElement {
    backplate_with_opacity(id, radius, 1.)
}

pub(crate) fn backplate_with_opacity(id: String, radius: f32, opacity: f32) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let Some(view) = native_view(window) else {
                return;
            };
            let glass = window.use_keyed_state(id, cx, |_, _| {
                // SAFETY: The NSView handle is live; the shim returns an owned reference.
                Glass(NonNull::new(unsafe {
                    hull_control_glass_create(view.as_ptr(), radius)
                }))
            });
            if let Some(glass) = glass.read(cx).0 {
                let visible = bounds.intersect(&window.content_mask().bounds) == bounds;
                // SAFETY: Both pointers refer to live AppKit views on the UI thread.
                unsafe {
                    hull_control_glass_frame(
                        glass.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        visible,
                        opacity,
                    );
                }
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}
