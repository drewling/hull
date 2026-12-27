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

/// The bounds in the points AppKit sees: GPUI lays out in pixels that the window zoom enlarges.
fn native(bounds: gpui::Bounds<gpui::Pixels>, window: &gpui::Window) -> gpui::Bounds<gpui::Pixels> {
    let zoom = window.zoom();
    gpui::Bounds {
        origin: bounds.origin * zoom,
        size: gpui::size(bounds.size.width * zoom, bounds.size.height * zoom),
    }
}

pub(crate) fn backdrop(color: gpui::Rgba) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let bounds = native(bounds, window);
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

/// Distance the glass's own shadow reaches past the surface.
const GLASS_SHADOW_REACH: f32 = 24.;

/// Mask for the native glass host. Every edge gets the rim's 2pt, and an edge the content mask does
/// not cut also gets room for the glass shadow, so it fades out under rounded corners instead of
/// stopping at the host's rectangle.
fn glass_clip(
    bounds: gpui::Bounds<gpui::Pixels>,
    clip: gpui::Bounds<gpui::Pixels>,
    mask: gpui::Bounds<gpui::Pixels>,
) -> gpui::Bounds<gpui::Pixels> {
    let reach = |cut: bool| gpui::px(if cut { 2. } else { GLASS_SHADOW_REACH });
    let left = reach(mask.left() > bounds.left());
    let top = reach(mask.top() > bounds.top());
    let right = reach(mask.right() < bounds.right());
    let bottom = reach(mask.bottom() < bounds.bottom());
    gpui::Bounds::from_corners(
        gpui::point(clip.left() - left, clip.top() - top),
        gpui::point(clip.right() + right, clip.bottom() + bottom),
    )
}

/// Light glass is nearly white over any page, so an enabled control rests on this much of the text
/// colour to show its shape on white and on grey cards alike.
const LIGHT_CONTROL_WASH: f32 = 0.08;

/// The one glass surface, under its parent's bounds. Where native glass shows, it supplies the edge
/// and the caller draws no border. Where it does not (Reduce transparency, Increase contrast, a
/// disabled or fading `control`), the same shape is painted solid with a 1px border.
///
/// `outline` is the width of an opaque outline the caller paints around these bounds. The glass
/// extends under it, so the outline covers the rim and is the only edge, solid fill included.
pub(crate) fn underlay(
    id: String,
    radius: f32,
    tint: gpui::Hsla,
    control: bool,
    outline: f32,
) -> impl IntoElement {
    let tint: gpui::Rgba = tint.into();
    canvas(
        move |bounds, window, cx| {
            let theme = crate::theme::ActiveHullTheme::hull_theme(&*cx);
            let diameter: f32 = bounds.size.width.min(bounds.size.height).into();
            let radius = radius.min(diameter / 2.);
            // The cutout ignores element opacity, which a disabled or fading control needs.
            let solid = theme.reduce_transparency
                || theme.increase_contrast
                || (control && window.element_opacity() < 1.);
            // A glass view kept from before is dropped by not asking for it again.
            let Some(view) = (!solid).then(|| native_view(window)).flatten() else {
                return (false, radius, Some(theme), None);
            };
            let zoom = window.zoom();
            let glass = window.use_keyed_state(id, cx, |_, _| {
                // SAFETY: The NSView handle is live; the shim returns an owned reference.
                Glass(NonNull::new(unsafe {
                    hull_control_glass_create(view.as_ptr(), radius * zoom)
                }))
            });
            let Some(glass) = glass.read(cx).0 else {
                return (false, radius, Some(theme), None);
            };
            // The glass rim draws a couple of points outside the control, so the
            // overlay mask is outset or it cuts the circle's left and right edges.
            let dark = theme.dark;
            let mask = native(window.content_mask().bounds, window);
            let bounds = native(bounds.dilate(gpui::px(outline)), window);
            let clip = bounds.intersect(&mask);
            let visible = clip.size.width > gpui::px(0.) && clip.size.height > gpui::px(0.);
            let clip = glass_clip(bounds, clip, mask);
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
                    1.,
                    (radius + outline) * zoom,
                );
            }
            let wash = (control && !dark).then(|| theme.text.opacity(LIGHT_CONTROL_WASH));
            (visible, radius, None, wash)
        },
        move |bounds, (visible, radius, solid, wash), window, _| {
            if visible {
                // A cutout takes the draw order of whatever it overlaps, so text behind a menu
                // would draw over it. This all but invisible quad, which the cutout erases,
                // puts the surface above that content first.
                window.paint_quad(
                    gpui::fill(bounds, gpui::black().opacity(0.001)).corner_radii(gpui::px(radius)),
                );
                window.paint_glass_cutout(bounds, gpui::px(radius));
                if let Some(wash) = wash {
                    window.paint_quad(gpui::fill(bounds, wash).corner_radii(gpui::px(radius)));
                }
            }
            if let Some(theme) = solid {
                let corners = gpui::Corners::all(gpui::px(radius));
                let fill = |color| gpui::fill(bounds, color).corner_radii(corners);
                window.paint_quad(fill(theme.raised));
                let border = if outline > 0. { 0. } else { 1. };
                window.paint_quad(
                    fill(tint)
                        .border_widths(gpui::px(border))
                        .border_color(theme.border),
                );
            }
        },
    )
    .absolute()
    .inset_0()
}

/// Blur in points at the start of a dialog's entrance.
pub(crate) const ENTRANCE_BLUR_RADIUS: f32 = 28.;

/// Blurs what the window shows under the parent's bounds by `amount` (1 is fully out of focus,
/// 0 is sharp, `radius` points at full strength). Dialogs and the Briefing row use it to enter out
/// of focus and settle.
///
/// The blur sees the page under the dialog as well as the dialog, so at full strength while the
/// dialog is still transparent it shows as a frosted patch of the page. The strength therefore
/// ramps up over the first 30% of the entrance and settles from there.
pub(crate) fn entrance_blur(id: String, amount: f32, radius: f32) -> impl IntoElement {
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
                // every side; otherwise it stops at a hard edge. A native view ignores the
                // element clip, so the frame is cut to the content mask: a clipped row such as
                // Briefing must not blur the rows beside it.
                let zoom = window.zoom();
                let outset = gpui::px(radius);
                let mask = window.content_mask().bounds;
                let bounds = native(bounds.dilate(outset).intersect(&mask), window);
                let corner = (gpui_component::ActiveTheme::theme(&*cx).radius_lg + outset) * zoom;
                // SAFETY: Both pointers refer to live AppKit views on the UI thread.
                unsafe {
                    hull_blur_frame(
                        blur.as_ptr(),
                        view.as_ptr(),
                        bounds.origin.x.into(),
                        bounds.origin.y.into(),
                        bounds.size.width.into(),
                        bounds.size.height.into(),
                        radius * zoom * amount.clamp(0., 1.),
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Bounds, point, px, size};

    #[test]
    fn glass_clip_leaves_room_for_the_shadow_except_where_the_content_mask_cuts() {
        let bounds = Bounds::new(point(px(100.), px(100.)), size(px(200.), px(100.)));
        let open = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(1000.)));
        let clip = glass_clip(bounds, bounds, open);
        assert_eq!(clip.left(), px(100. - GLASS_SHADOW_REACH));
        assert_eq!(clip.bottom(), px(200. + GLASS_SHADOW_REACH));

        let cut_bottom = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(150.)));
        let clip = glass_clip(bounds, bounds.intersect(&cut_bottom), cut_bottom);
        assert_eq!(clip.bottom(), px(152.));
        assert_eq!(clip.top(), px(100. - GLASS_SHADOW_REACH));
    }
}
