use gpui::{Hsla, InteractiveElement as _, IntoElement, Styled as _, div, px};

/// Uses the design tint as a solid surface on platforms without the AppKit glass layer.
pub(crate) fn underlay(id: String, radius: f32, tint: Hsla, opacity: f32) -> impl IntoElement {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .rounded(px(radius))
        .bg(tint)
        .opacity(opacity)
}
