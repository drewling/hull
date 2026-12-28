use gpui::{Hsla, InteractiveElement as _, IntoElement, Styled as _, div, px};

/// A painted control surface for platforms without AppKit's native glass layer.
pub(crate) fn underlay(
    id: String,
    radius: f32,
    tint: Hsla,
    _control: bool,
    outline: f32,
) -> impl IntoElement {
    let surface = div()
        .id(id)
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .bg(tint);
    if outline <= 0. {
        surface.border_1().border_color(tint)
    } else {
        surface
    }
}

/// Windows paints the entry surface without an AppKit backdrop view.
pub(crate) fn entrance_blur(id: String, _amount: f32, _radius: f32) -> impl IntoElement {
    div().id(id).absolute().inset_0()
}
