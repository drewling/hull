use gpui::{Rgba, WindowAppearance, rgb};

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Rgba,
    pub surface: Rgba,
    pub raised: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub accent: Rgba,
    pub focus: Rgba,
    pub on_accent: Rgba,
    pub status_running: Rgba,
    pub status_waiting: Rgba,
    pub status_error: Rgba,
    pub status_human: Rgba,
}

impl Theme {
    pub fn for_appearance(appearance: WindowAppearance, increase_contrast: bool) -> Self {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );

        if dark {
            Self {
                bg: rgb(0x000f_0f10),
                surface: rgb(0x0016_1618),
                raised: rgb(0x001c_1c1f),
                hover: rgb(0x0023_2327),
                selected: rgb(0x002a_2a30),
                border: if increase_contrast {
                    rgb(0x0076_767f)
                } else {
                    rgb(0x002a_2a2e)
                },
                border_strong: rgb(0x0076_767f),
                text: rgb(0x00ec_ecef),
                text_muted: rgb(0x00a1_a1aa),
                text_faint: if increase_contrast {
                    rgb(0x00a1_a1aa)
                } else {
                    rgb(0x009a_9aa3)
                },
                accent: rgb(0x007c_93ff),
                focus: rgb(0x007c_93ff),
                on_accent: rgb(0x000f_0f10),
                status_running: rgb(0x004a_de80),
                status_waiting: rgb(0x00fb_bf24),
                status_error: rgb(0x00f8_7171),
                status_human: rgb(0x00c4_a5ff),
            }
        } else {
            Self {
                bg: rgb(0x00ff_ffff),
                surface: rgb(0x00f4_f4f5),
                raised: rgb(0x00ff_ffff),
                hover: rgb(0x00eb_ebed),
                selected: rgb(0x00e2_e2e6),
                border: if increase_contrast {
                    rgb(0x007a_7a83)
                } else {
                    rgb(0x00e4_e4e7)
                },
                border_strong: rgb(0x007a_7a83),
                text: rgb(0x0018_181b),
                text_muted: rgb(0x0052_525b),
                text_faint: if increase_contrast {
                    rgb(0x0052_525b)
                } else {
                    rgb(0x005f_5f68)
                },
                accent: rgb(0x0036_51d4),
                focus: rgb(0x0036_51d4),
                on_accent: rgb(0x00ff_ffff),
                status_running: rgb(0x0011_6932),
                status_waiting: rgb(0x008a_4d00),
                status_error: rgb(0x00b4_2318),
                status_human: rgb(0x007a_3fd1),
            }
        }
    }
}

pub const SIDEBAR_WIDTH: f32 = 248.0;
pub const SIDEBAR_RAIL_WIDTH: f32 = 48.0;
pub const SEAT_ROW_HEIGHT: f32 = 28.0;
pub const GROUP_LABEL_HEIGHT: f32 = 28.0;
pub const BODY_SIZE: f32 = 13.0;
pub const META_SIZE: f32 = 12.0;
pub const LABEL_SIZE: f32 = 11.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const CONTROL_RADIUS: f32 = 6.0;
pub const TITLEBAR_HEIGHT: f32 = 38.0;
pub const TITLEBAR_TOP_PAD: f32 = 4.0;
pub const TITLEBAR_LIGHT_POSITION: f32 = 14.0;
pub const TITLEBAR_WINDOWED_LEADING_INSET: f32 = 88.0;
pub const TITLEBAR_FULLSCREEN_LEADING_INSET: f32 = 12.0;
pub const TITLEBAR_CONTENT_LEADING_INSET: f32 = 16.0;

#[cfg(test)]
mod tests {
    use super::Theme;
    use gpui::WindowAppearance;

    #[test]
    fn increase_contrast_uses_stronger_borders_and_muted_faint_text() {
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            let standard = Theme::for_appearance(appearance, false);
            let increased = Theme::for_appearance(appearance, true);
            assert_eq!(increased.border, increased.border_strong);
            assert_eq!(increased.text_faint, increased.text_muted);
            assert_ne!(standard.border, increased.border);
            assert_ne!(standard.text_faint, increased.text_faint);
        }
    }

    #[test]
    fn dark_titlebar_text_token_has_readable_contrast_on_both_surfaces() {
        let dark = Theme::for_appearance(WindowAppearance::Dark, false);

        assert!(contrast_ratio(dark.text, dark.bg) >= 4.5);
        assert!(contrast_ratio(dark.text, dark.surface) >= 4.5);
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
}
