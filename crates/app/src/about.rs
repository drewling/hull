use crate::theme::ActiveHullTheme as _;
use std::sync::Arc;

use crate::theme::{META_SIZE, TITLE_SIZE};
use gpui::{Context, FontWeight, Image, ImageFormat, Render, Window, div, img, prelude::*, px};

pub(crate) struct AboutWindow {
    icon: Arc<Image>,
}

impl AboutWindow {
    pub(crate) fn new() -> Self {
        Self {
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../../assets/icon/about.png").to_vec(),
            )),
        }
    }
}

impl Render for AboutWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(cx.hull_theme().bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(img(self.icon.clone()).w(px(88.)).h(px(88.)))
            .child(
                div()
                    .text_size(px(TITLE_SIZE + 7.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.hull_theme().text)
                    .child("Hull"),
            )
            .child(
                div()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_muted)
                    .child("Coordinate AI agent teams in one native workspace."),
            )
            .child(
                div()
                    .mt_2()
                    .text_size(px(META_SIZE))
                    .text_color(cx.hull_theme().text_faint)
                    .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
            )
    }
}
