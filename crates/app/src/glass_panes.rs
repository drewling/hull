use std::{cell::RefCell, collections::HashMap, ffi::c_void, ptr::NonNull};

use gpui::{Bounds, Pixels, Window, WindowId, canvas, prelude::*};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

unsafe extern "C" {
    fn hull_glass_panes_create(view: *mut c_void) -> *mut c_void;
    fn hull_glass_panes_update(
        host: *mut c_void,
        view: *mut c_void,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        visible: bool,
        red: f32,
        green: f32,
        blue: f32,
    );
    fn hull_glass_panes_destroy(host: *mut c_void);
}

struct Host(Option<NonNull<c_void>>);

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(host) = self.0 {
            // SAFETY: GPUI drops window state on the UI thread; the shim owns this view.
            unsafe { hull_glass_panes_destroy(host.as_ptr()) };
        }
    }
}

thread_local! {
    static SIDEBARS: RefCell<HashMap<WindowId, Bounds<Pixels>>> = RefCell::new(HashMap::new());
}

pub(crate) fn sidebar() -> impl IntoElement {
    canvas(
        |bounds, window, _| {
            let bounds = bounds.intersect(&window.content_mask().bounds);
            SIDEBARS.with_borrow_mut(|sidebars| {
                sidebars.insert(Window::window_handle(window).window_id(), bounds);
            });
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(crate) fn commit(color: gpui::Rgba) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            let bounds = SIDEBARS.with_borrow_mut(|sidebars| {
                sidebars.remove(&Window::window_handle(window).window_id())
            });
            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                return;
            };
            let view = handle.ns_view;
            let host = window.use_keyed_state("glass-pane-host", cx, |_, _| Host(None));
            let host = host.update(cx, |host, _| {
                if host.0.is_none() {
                    // SAFETY: the AppKit view is live for the lifetime of this window state.
                    host.0 = NonNull::new(unsafe { hull_glass_panes_create(view.as_ptr()) });
                }
                host.0
            });
            if let Some(host) = host {
                let bounds = bounds.unwrap_or_default();
                // SAFETY: the host and AppKit view are live on the UI thread.
                unsafe {
                    hull_glass_panes_update(
                        host.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        !bounds.is_empty(),
                        color.r,
                        color.g,
                        color.b,
                    );
                }
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}
