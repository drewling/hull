//! Spinner for real, labeled in-flight work states.

use gpui::{IntoElement, px};
use gpui_component::{Sizable, Size, spinner::Spinner};

use crate::theme::{Theme, WAITING_MARK_INLINE_SIZE};

pub(crate) fn waiting_mark(size: f32, theme: &Theme, muted: bool) -> impl IntoElement {
    let ink = if muted && !theme.increase_contrast {
        theme.text_muted
    } else {
        theme.text
    };
    let size = if size <= 0.0 {
        WAITING_MARK_INLINE_SIZE
    } else {
        size
    };
    Spinner::new()
        .with_size(Size::Size(px(size)))
        .color(ink.into())
}
