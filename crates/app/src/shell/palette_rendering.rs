use super::palette_rows::{palette_results_rows, palette_search_header};
#[allow(clippy::wildcard_imports)]
use super::*;
use crate::theme::ActiveHullTheme as _;

pub(super) fn app_shell_palette_overlay(
    palette: &PaletteState,
    notice: Option<&str>,
    window: &Window,
    shell: gpui::WeakEntity<AppShell>,
    scroll_handle: &ScrollHandle,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    command_palette_overlay(
        palette,
        notice,
        (
            window.bounds().size.width / px(1.0),
            window.bounds().size.height / px(1.0),
        ),
        matches!(
            crate::theme::effective_appearance(window.appearance()),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
        shell,
        scroll_handle,
        cx,
    )
}

fn command_palette_overlay(
    palette: &PaletteState,
    notice: Option<&str>,
    window_size: (f32, f32),
    dark_appearance: bool,
    shell: gpui::WeakEntity<AppShell>,
    scroll_handle: &ScrollHandle,
    cx: &gpui::App,
) -> impl IntoElement + use<> {
    let theme = cx.hull_theme();
    let (window_width, window_height) = window_size;
    let width = 560.0_f32.min((window_width - 32.0).max(0.0));
    let top = window_height * 0.18;
    let max_height = 420.0_f32.min((window_height - top - 16.0).max(0.0));
    let left = (window_width - width) / 2.0;
    // The diagnostic gets its own wrapping row, so reserve enough of the
    // palette's height for it while leaving results scrollable in short windows.
    let notice_height = if notice.is_some() {
        PALETTE_NOTICE_RESERVE_HEIGHT
    } else {
        0.0
    };
    let rows = palette_results_rows(
        palette,
        &shell,
        max_height - notice_height,
        scroll_handle,
        cx,
    );
    let mut palette_panel = div()
        .absolute()
        .top(px(top))
        .left(px(left))
        .w(px(width))
        .max_h(px(max_height))
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(SURFACE_RADIUS))
        .border_1()
        .border_color(theme.border)
        .bg(theme.raised)
        .child(palette_search_header(palette, cx))
        .child(rows);
    if let Some(notice) = notice {
        palette_panel = palette_panel.child(palette_notice(notice, cx));
    }
    palette_panel = palette_panel.child(palette_footer(palette, cx));
    if dark_appearance {
        palette_panel = palette_panel.shadow_lg();
    }
    let outside_shell = shell;
    div()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .size_full()
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let _ = outside_shell.update(cx, |shell, cx| {
                shell.close_palette(window, cx);
                shell.palette_notice = None;
                cx.notify();
            });
            cx.stop_propagation();
        })
        .child(palette_panel.on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        }))
}
