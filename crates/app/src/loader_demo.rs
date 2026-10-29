//! Scratch-only comparison of the two supplied CSS loader references.
//!
//! Start with `hull --demo-loader-2 --data-dir <existing-scratch-directory>`.
//! This standalone view deliberately bypasses `AppShell` and Runtime Store setup.

use std::time::Instant;

use crate::{loader_motion, loader_one, loader_two};
use gpui::{Bounds, Context, Hsla, IntoElement, Render, Window, canvas, div, prelude::*, px, rgb};

const CANVAS_SIZE: f32 = 196.0;
const TWO_SECONDS: f32 = 2.0;
const FOUR_SECONDS: f32 = 4.0;

pub struct LoaderDemo {
    started_at: Instant,
}

impl LoaderDemo {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
        }
    }
}

impl Render for LoaderDemo {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.started_at.elapsed().as_secs_f32();
        window.request_animation_frame();

        let background = if matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ) {
            rgb(0x0010_1114)
        } else {
            rgb(0x00f4_f4f5)
        };
        let ink: Hsla = rgb(0x00ff_ffff).into();
        let loader_one_frame = loader_one::frame_at(elapsed);
        let loader_two_trail =
            loader_motion::trail_at(elapsed.rem_euclid(FOUR_SECONDS) / FOUR_SECONDS);
        let loader_two_mover =
            loader_motion::mover_at(elapsed.rem_euclid(TWO_SECONDS) / TWO_SECONDS);

        let loader_one_canvas = canvas(
            move |_, _, _| loader_one_frame,
            move |bounds: Bounds<gpui::Pixels>, frame, window, _| {
                loader_one::paint(bounds, frame, window, ink);
            },
        )
        .size(px(CANVAS_SIZE));

        let loader_two_canvas = canvas(
            move |_, _, _| (loader_two_trail, loader_two_mover),
            move |bounds: Bounds<gpui::Pixels>, (trail, mover), window, _| {
                loader_two::paint(bounds, trail, mover, window, ink);
            },
        )
        .size(px(CANVAS_SIZE));

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(20.0))
            .bg(background)
            .font_family(".AppleSystemUIFont")
            .child(study_card(
                "Loader 1",
                "1 s fold · linear keyframes",
                loader_one_canvas,
                ink,
            ))
            .child(study_card(
                "Loader 2",
                "2 s orbit · 4 s light trail",
                loader_two_canvas,
                ink,
            ))
    }
}

fn study_card(
    title: &'static str,
    caption: &'static str,
    loader: impl IntoElement,
    ink: Hsla,
) -> impl IntoElement {
    div()
        .w(px(360.0))
        .h(px(348.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .rounded(px(20.0))
        .bg(rgb(0x0017_191e))
        .text_color(ink)
        .child(
            div()
                .text_size(px(18.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(title),
        )
        .child(loader)
        .child(
            div()
                .mt(px(8.0))
                .text_size(px(12.0))
                .text_color(rgb(0x00a9_adb7))
                .child(caption),
        )
}
