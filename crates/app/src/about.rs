use gpui::{Context, FontWeight, Render, Window, WindowAppearance, div, prelude::*, px};

use crate::theme::{META_SIZE, TITLE_SIZE, Theme};

pub(crate) struct AboutWindow {
    theme: Theme,
}

impl AboutWindow {
    pub(crate) fn new(appearance: WindowAppearance) -> Self {
        Self {
            theme: Theme::for_appearance(appearance, false),
        }
    }
}

impl Render for AboutWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(self.theme.bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(TITLE_SIZE + 7.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(self.theme.text)
                    .child("Hull"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_muted)
                    .child("Coordinate AI agent teams in one native workspace."),
            )
            .child(
                div()
                    .mt_2()
                    .text_size(px(META_SIZE))
                    .text_color(self.theme.text_faint)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
    }
}
