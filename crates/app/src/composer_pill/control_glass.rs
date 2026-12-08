use std::ffi::c_void;
use std::ptr::NonNull;

use gpui::{Window, canvas, prelude::*};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

unsafe extern "C" {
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
    fn hull_control_glass_create(view: *mut c_void, radius: f32) -> *mut c_void;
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
    fn hull_control_glass_tint(
        glass: *mut c_void,
        red: f32,
        green: f32,
        blue: f32,
        alpha: f32,
        dark: bool,
    );
    fn hull_control_glass_destroy(glass: *mut c_void);
    fn hull_control_glass_glow_create(view: *mut c_void) -> *mut c_void;
    fn hull_control_glass_glow_frame(
        glow: *mut c_void,
        view: *mut c_void,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        opacity: f32,
        rgb: *const f32,
        middle: f32,
    );
    fn hull_blur_create(view: *mut c_void) -> *mut c_void;
    fn hull_blur_frame(
        blur: *mut c_void,
        view: *mut c_void,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        corner: f32,
    );
    fn hull_blur_destroy(blur: *mut c_void);
}

struct Blur(Option<NonNull<c_void>>);

impl Drop for Blur {
    fn drop(&mut self) {
        if let Some(blur) = self.0 {
            // SAFETY: Frame state is dropped on the UI thread; the shim owns a retained view.
            unsafe { hull_blur_destroy(blur.as_ptr()) };
        }
    }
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

/// A three-stop gradient drawn natively under the glass in the parent's bounds, so the glass
/// frosts it: blue at the top right, `colors[1]` at `middle`, amber at the bottom left.
pub(crate) fn glow(
    id: String,
    radius: f32,
    colors: [gpui::Rgba; 3],
    middle: f32,
    opacity: f32,
) -> impl IntoElement {
    let rgb = colors.map(|color| [color.r, color.g, color.b]).concat();
    canvas(
        move |bounds, window, cx| {
            let Some(view) = native_view(window) else {
                return;
            };
            let glow = window.use_keyed_state(id, cx, |_, _| {
                // SAFETY: The NSView is live on the UI thread; the shim returns an owned view.
                Glass(NonNull::new(unsafe {
                    hull_control_glass_glow_create(view.as_ptr())
                }))
            });
            if let Some(glow) = glow.read(cx).0 {
                // SAFETY: Both NSViews are live on the UI thread and `rgb` holds nine floats.
                unsafe {
                    hull_control_glass_glow_frame(
                        glow.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        radius,
                        opacity,
                        rgb.as_ptr(),
                        middle,
                    );
                }
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

pub(crate) fn underlay(
    id: String,
    radius: f32,
    tint: gpui::Hsla,
    opacity: f32,
) -> impl IntoElement {
    let tint: gpui::Rgba = tint.into();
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
                    hull_control_glass_create(view.as_ptr(), radius)
                }))
            });
            if let Some(glass) = glass.read(cx).0 {
                // The glass rim draws a couple of points outside the control, so the
                // overlay mask is outset or it cuts the circle's left and right edges.
                let dark = crate::theme::ActiveHullTheme::hull_theme(&*cx).dark;
                let clip = bounds.intersect(&window.content_mask().bounds);
                let visible = opacity > 0.
                    && clip.size.width > gpui::px(0.)
                    && clip.size.height > gpui::px(0.);
                let clip = clip.dilate(gpui::px(2.));
                // SAFETY: Both pointers refer to live AppKit views on the UI thread.
                unsafe {
                    hull_control_glass_tint(
                        glass.as_ptr(),
                        tint.r,
                        tint.g,
                        tint.b,
                        tint.a * 0.65,
                        dark,
                    );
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
            if visible {
                window.paint_glass_cutout(bounds, gpui::px(radius));
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Blur in points at the start of a dialog's entrance.
const ENTRANCE_BLUR_RADIUS: f32 = 28.;

/// Blurs what the window shows under the parent's bounds by `amount` (1 is fully out of focus,
/// 0 is sharp). Dialogs use it to enter out of focus and settle.
///
/// The blur sees the page under the dialog as well as the dialog, so at full strength while the
/// dialog is still transparent it shows as a frosted patch of the page. The strength therefore
/// ramps up over the first 30% of the entrance and settles from there.
pub(crate) fn entrance_blur(id: String, amount: f32) -> impl IntoElement {
    let amount = amount * ((1. - amount) / 0.3).clamp(0., 1.);
    canvas(
        move |bounds, window, cx| {
            let Some(view) = native_view(window) else {
                return;
            };
            let blur = window.use_keyed_state(id, cx, |_, _| {
                // SAFETY: The NSView handle is live; the shim returns an owned reference.
                Blur(NonNull::new(unsafe { hull_blur_create(view.as_ptr()) }))
            });
            if let Some(blur) = blur.read(cx).0 {
                // The blur spreads past the surface, so its frame extends by the radius on
                // every side; otherwise it stops at a hard edge.
                let outset = gpui::px(ENTRANCE_BLUR_RADIUS);
                let bounds = bounds.dilate(outset);
                let corner = gpui_component::ActiveTheme::theme(&*cx).radius_lg + outset;
                // SAFETY: Both pointers refer to live AppKit views on the UI thread.
                unsafe {
                    hull_blur_frame(
                        blur.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        ENTRANCE_BLUR_RADIUS * amount.clamp(0., 1.),
                        corner.into(),
                    );
                }
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
