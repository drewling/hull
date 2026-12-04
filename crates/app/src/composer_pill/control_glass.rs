use std::ffi::c_void;
use std::ptr::NonNull;

use gpui::{Window, canvas, prelude::*};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

unsafe extern "C" {
    fn hull_control_glass_available(view: *mut c_void) -> bool;
    fn hull_control_glass_backdrop_create(view: *mut c_void) -> *mut c_void;
    fn hull_control_glass_backdrop_frame(
        backdrop: *mut c_void,
        view: *mut c_void,
        x: f32,
        width: f32,
        red: f32,
        green: f32,
        blue: f32,
    );
    fn hull_control_glass_create(view: *mut c_void, radius: f32, below: bool) -> *mut c_void;
    fn hull_control_glass_frame(
        glass: *mut c_void,
        view: *mut c_void,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        clip_x: f32,
        clip_y: f32,
        clip_width: f32,
        clip_height: f32,
        visible: bool,
        opacity: f32,
        radius: f32,
    );
    fn hull_control_glass_tint(glass: *mut c_void, red: f32, green: f32, blue: f32, alpha: f32);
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
    #[cfg(feature = "offscreen-capture")]
    if std::env::var_os("HULL_OFFSCREEN_SCENARIO").is_some() {
        return false;
    }
    !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast()
        && native_view(window).is_some_and(|view| {
            // SAFETY: GPUI exposes its live NSView during rendering on the UI thread.
            unsafe { hull_control_glass_available(view.as_ptr()) }
        })
}

pub(crate) fn backdrop(color: gpui::Rgba) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let Some(view) = native_view(window) else {
                return;
            };
            let backdrop = window.use_keyed_state("control-glass-backdrop", cx, |_, _| {
                // SAFETY: The NSView is live on the UI thread; the shim returns an owned view.
                Glass(NonNull::new(unsafe {
                    hull_control_glass_backdrop_create(view.as_ptr())
                }))
            });
            if let Some(backdrop) = backdrop.read(cx).0 {
                // SAFETY: Both NSViews are live on the UI thread.
                unsafe {
                    hull_control_glass_backdrop_frame(
                        backdrop.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.size.width.into(),
                        color.r,
                        color.g,
                        color.b,
                    );
                }
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(crate) fn backplate(id: String, radius: f32) -> impl IntoElement {
    backplate_with_opacity(id, radius, 1.)
}

pub(crate) fn backplate_with_opacity(id: String, radius: f32, opacity: f32) -> impl IntoElement {
    surface(id, radius, opacity, None)
}

pub(crate) fn underlay(
    id: String,
    radius: f32,
    tint: gpui::Hsla,
    opacity: f32,
) -> impl IntoElement {
    surface(id, radius, opacity, Some(tint.into()))
}

fn surface(id: String, radius: f32, opacity: f32, tint: Option<gpui::Rgba>) -> impl IntoElement {
    let below = tint.is_some();
    canvas(
        move |bounds, window, cx| {
            let diameter: f32 = bounds.size.width.min(bounds.size.height).into();
            let radius = radius.min(diameter / 2.);
            let Some(view) = native_view(window) else {
                return (false, radius);
            };
            let glass = window.use_keyed_state(id, cx, |_, _| {
                // SAFETY: The NSView handle is live; the shim returns an owned reference.
                Glass(NonNull::new(unsafe {
                    hull_control_glass_create(view.as_ptr(), radius, below)
                }))
            });
            if let Some(glass) = glass.read(cx).0 {
                let clip = bounds.intersect(&window.content_mask().bounds);
                let visible = opacity > 0.
                    && clip.size.width > gpui::px(0.)
                    && clip.size.height > gpui::px(0.);
                // SAFETY: Both pointers refer to live AppKit views on the UI thread.
                unsafe {
                    if let Some(tint) = tint {
                        hull_control_glass_tint(
                            glass.as_ptr(),
                            tint.r,
                            tint.g,
                            tint.b,
                            tint.a * 0.65,
                        );
                    }
                    hull_control_glass_frame(
                        glass.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        clip.origin.x.into(),
                        clip.origin.y.into(),
                        clip.size.width.into(),
                        clip.size.height.into(),
                        visible,
                        opacity,
                        radius,
                    );
                }
                (visible, radius)
            } else {
                (false, radius)
            }
        },
        move |bounds, (visible, radius), window, _| {
            if below && visible {
                window.paint_glass_cutout(bounds, gpui::px(radius));
            }
        },
    )
    .absolute()
    .inset_0()
}
