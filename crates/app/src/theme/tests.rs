use super::Theme;
use gpui::WindowAppearance;

#[gpui::test]
fn primary_hover_and_press_stay_distinct_and_readable(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        for increased_contrast in [false, true] {
            let theme = Theme::for_appearance(appearance, increased_contrast);
            cx.update(|cx| {
                theme.apply_to_kit(cx);
                let colors = &gpui_component::Theme::global(cx).colors;
                assert_ne!(colors.button_primary_hover, colors.button_primary_active);
                for fill in [colors.button_primary_hover, colors.button_primary_active] {
                    assert_ne!(fill, colors.button_primary);
                    let fill: gpui::Rgba = fill.into();
                    assert_eq!(fill.a, 1.0, "fill must not inherit its host surface");
                    assert!(contrast_ratio(colors.button_primary_foreground.into(), fill) >= 4.5);
                }
            });
        }
    }
}

#[test]
fn seat_tones_stay_readable_on_every_row_state() {
    for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
        let theme = Theme::for_appearance(appearance, false);
        for tone in theme.seat_tones {
            for fill in [theme.bg, theme.surface, theme.hover, theme.selected] {
                assert!(
                    contrast_ratio(tone, fill) >= 4.5,
                    "{tone:?} on {fill:?} ({appearance:?})"
                );
            }
        }
    }
}

#[test]
fn sidebar_tints_keep_text_readable_over_any_desktop() {
    for (appearance, desktop) in [
        (WindowAppearance::Light, gpui::rgb(0x0000_0000)),
        (WindowAppearance::Dark, gpui::rgb(0x00ff_ffff)),
    ] {
        let theme = Theme::for_appearance(appearance, false);
        // The sidebar surface over the desktop that fights its text, then the tint over that.
        let surface = desktop.blend(theme.surface.opacity(super::SIDEBAR_MATERIAL_OPACITY));
        let (hover, selected) = theme.sidebar_tints();
        for tint in [hover, selected] {
            assert!(tint.a < 0.15, "{tint:?} hides the blur");
            for text in [theme.text, theme.text_muted] {
                assert!(
                    contrast_ratio(text, surface.blend(tint)) >= 4.5,
                    "{text:?} on {tint:?} ({appearance:?})"
                );
            }
        }
    }
}

fn contrast_ratio(foreground: gpui::Rgba, background: gpui::Rgba) -> f32 {
    let foreground = relative_luminance(foreground);
    let background = relative_luminance(background);
    let (lighter, darker) = if foreground > background {
        (foreground, background)
    } else {
        (background, foreground)
    };
    (lighter + 0.05) / (darker + 0.05)
}

fn relative_luminance(color: gpui::Rgba) -> f32 {
    fn linearize(channel: f32) -> f32 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }

    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}
