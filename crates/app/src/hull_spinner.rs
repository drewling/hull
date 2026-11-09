//! Keep the old static loading mark for Increase Contrast and use the shared Spinner otherwise.

use gpui::{AnyElement, Bounds, Hsla, IntoElement, PathBuilder, Styled, Window, canvas, point, px};
use gpui_component::{Sizable, spinner::Spinner};

use crate::theme::{HULL_SPINNER_INLINE_SIZE, Theme};

const ROTATION: f32 = std::f32::consts::FRAC_PI_4;

pub(crate) fn hull_spinner(size: f32, theme: &Theme, muted: bool) -> AnyElement {
    let ink = if muted && !theme.increase_contrast {
        theme.text_muted
    } else {
        theme.text
    };
    hull_spinner_inked(size, theme, ink, theme.text)
}

pub(crate) fn hull_spinner_inked(
    size: f32,
    theme: &Theme,
    ink: gpui::Rgba,
    static_ink: gpui::Rgba,
) -> AnyElement {
    let size = if size <= 0.0 {
        HULL_SPINNER_INLINE_SIZE
    } else {
        size
    };

    if theme.increase_contrast {
        high_contrast_spinner(size, static_ink)
    } else {
        Spinner::new()
            .with_size(px(size))
            .color(ink.into())
            .into_any_element()
    }
}

fn high_contrast_spinner(size: f32, color: gpui::Rgba) -> AnyElement {
    let cell_size = (size / (2.0 * std::f32::consts::SQRT_2) * 2.0).floor() / 2.0;
    let color: Hsla = color.into();

    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            paint_static_spinner(bounds, cell_size, window, color);
        },
    )
    .size(px(size))
    .into_any_element()
}

fn paint_static_spinner(
    bounds: Bounds<gpui::Pixels>,
    cell_size: f32,
    window: &mut Window,
    color: Hsla,
) {
    let center = bounds.center();
    let cells = [
        (-cell_size, -cell_size),
        (0.0, -cell_size),
        (0.0, 0.0),
        (-cell_size, 0.0),
    ];

    for (left, top) in cells {
        let corners = [
            (left, top),
            (left + cell_size, top),
            (left + cell_size, top + cell_size),
            (left, top + cell_size),
        ]
        .map(|(x, y)| {
            let rotated_x = x * ROTATION.cos() - y * ROTATION.sin();
            let rotated_y = x * ROTATION.sin() + y * ROTATION.cos();
            point(center.x + px(rotated_x), center.y + px(rotated_y))
        });

        let mut path = PathBuilder::fill();
        path.move_to(corners[0]);
        for corner in corners.into_iter().skip(1) {
            path.line_to(corner);
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window, px, size};

    struct SpinnerHost(Theme);

    impl Render for SpinnerHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            hull_spinner(HULL_SPINNER_INLINE_SIZE, &self.0, true)
        }
    }

    #[gpui::test]
    fn increased_contrast_spinner_does_not_schedule_animation(cx: &mut TestAppContext) {
        let theme = Theme::for_appearance(gpui::WindowAppearance::Light, true);
        let window = cx.open_window(size(px(100.0), px(100.0)), |_, _| SpinnerHost(theme));
        cx.run_until_parked();

        assert_eq!(
            window
                .update(cx, |_, window, cx| window.simulate_next_frame(cx))
                .unwrap(),
            0
        );
    }
}
