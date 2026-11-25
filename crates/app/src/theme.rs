use gpui::{FocusHandle, Rgba, Styled, Window, WindowAppearance, div, prelude::*, px, rgb, rgba};

pub(crate) const ERROR_TOAST_HEIGHT: f32 = 48.0;
pub(crate) const SETTINGS_APPEARANCE_WIDTH: f32 = 320.0;
pub(crate) const PROJECT_RENAME_DIALOG_WIDTH: f32 = 504.0;
pub(crate) const PROJECT_RENAME_RETRY_WIDTH: f32 = 144.0;

use crate::view_model::AppSeatStatus;

pub(crate) fn focus_ring(
    child: impl IntoElement,
    focus: &FocusHandle,
    window: &Window,
    cx: &gpui::App,
) -> gpui::Div {
    let theme = cx.hull_theme();
    div()
        .track_focus(&focus.clone().tab_stop(true))
        .tab_stop(true)
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if focus.is_focused(window) {
            theme.focus
        } else {
            rgba(0x0000_0000)
        })
        .child(child)
}

/// Inset keyboard-focus ring for sidebar rows that are buttons.
pub(crate) fn inset_focus_ring(
    cx: &gpui::App,
) -> impl FnOnce(gpui::StyleRefinement) -> gpui::StyleRefinement + 'static {
    let theme = cx.hull_theme();
    let color = theme.focus;
    move |style| {
        style.shadow(vec![
            gpui::BoxShadow::new(px(0.), px(0.), color.into())
                .spread_radius(px(1.))
                .inset(),
        ])
    }
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub increase_contrast: bool,
    pub bg: Rgba,
    pub surface: Rgba,
    pub raised: Rgba,
    pub hover: Rgba,
    pub selected: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub disabled_surface: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub disabled_text: Rgba,
    pub text_faint: Rgba,
    pub accent: Rgba,
    pub focus: Rgba,
    pub on_accent: Rgba,
    pub status_running: Rgba,
    pub status_waiting: Rgba,
    pub status_error: Rgba,
    pub overlay_scrim: Rgba,
    /// Five hues for seat symbols (FigCraft color/seat-symbol-blue, teal, violet, amber, rose).
    pub seat_tones: [Rgba; 5],
}

impl gpui::Global for Theme {}

/// Reads the active theme: set once at startup and replaced only by `set_active`.
pub trait ActiveHullTheme {
    fn hull_theme(&self) -> Theme;
}

impl ActiveHullTheme for gpui::App {
    fn hull_theme(&self) -> Theme {
        *self.global::<Theme>()
    }
}

impl Theme {
    /// Make `appearance` and contrast the active theme and push it into the kit.
    /// This is the only place the global changes.
    pub fn set_active(appearance: WindowAppearance, increase_contrast: bool, cx: &mut gpui::App) {
        let theme = Self::for_appearance(appearance, increase_contrast);
        cx.set_global(theme);
        theme.apply_to_kit(cx);
        cx.refresh_windows();
    }

    /// Apply the common interaction surface to a list row without changing its
    /// content layout or padding. Callers keep their row's existing geometry,
    /// while the square background and pressed state always cover the full
    /// available width. Pressing a row shows the selected tint before the click
    /// lands, so mouse and keyboard selection read the same.
    pub fn list_row<T>(self, row: T, selected: bool) -> T
    where
        T: gpui::StatefulInteractiveElement + gpui::Styled,
    {
        let row = row.w_full().rounded_none();
        let row = if selected { row.bg(self.selected) } else { row };

        row.hover(move |style| style.bg(if selected { self.selected } else { self.hover }))
            .active(move |style| style.bg(self.selected))
    }

    /// Fill for loading placeholder bars. Dark mode uses a distinct neutral
    /// shade, with the stronger border token for increased-contrast displays.
    pub fn skeleton_fill(self) -> Rgba {
        if !self.dark {
            self.hover
        } else if self.increase_contrast {
            self.border_strong
        } else {
            rgb(0x004c_4c52)
        }
    }

    pub fn for_appearance(appearance: WindowAppearance, increase_contrast: bool) -> Self {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );

        if dark {
            Self {
                dark,
                increase_contrast,
                bg: rgb(0x000f_0f10),
                surface: rgb(0x0016_1618),
                raised: rgb(0x001c_1c1f),
                hover: rgb(0x0023_2327),
                selected: rgb(0x0033_333a),
                border: if increase_contrast {
                    rgb(0x0076_767f)
                } else {
                    rgb(0x002a_2a2e)
                },
                border_strong: rgb(0x0076_767f),
                disabled_surface: rgb(0x0023_2327),
                text: rgb(0x00ec_ecef),
                text_muted: rgb(0x00b0_b0b8),
                disabled_text: rgb(0x00a1_a1aa),
                text_faint: rgb(0x00a1_a1aa),
                accent: rgb(0x008a_a0ff),
                focus: rgb(0x007c_93ff),
                on_accent: rgb(0x000f_0f10),
                status_running: rgb(0x004a_de80),
                status_waiting: rgb(0x00fb_bf24),
                status_error: rgb(0x00f8_7171),
                overlay_scrim: rgba(0x0000_00a6),
                seat_tones: [
                    0x008a_a0ff,
                    0x0066_d5c6,
                    0x00c3_a5f0,
                    0x00f0_c06a,
                    0x00f1_9dbb,
                ]
                .map(rgb),
            }
        } else {
            Self {
                dark,
                increase_contrast,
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
                disabled_surface: rgb(0x00e4_e4e7),
                text: rgb(0x0018_181b),
                text_muted: rgb(0x0052_525b),
                disabled_text: rgb(0x0052_525b),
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
                overlay_scrim: rgba(0x0000_008c),
                seat_tones: [
                    0x0036_51d4,
                    0x0012_736e,
                    0x0070_44a5,
                    0x008a_5500,
                    0x00a7_3560,
                ]
                .map(rgb),
            }
        }
    }

    /// Push Hull's tokens into the global gpui-component theme so kit widgets
    /// (list items, tooltips) draw in Hull colours and on the macOS type scale.
    /// `Theme::update` keeps colors, tokens and the Base projection in step.
    fn apply_to_kit(self, cx: &mut gpui::App) {
        use gpui_component::{Theme as KitTheme, ThemeMode};
        let mode = if self.dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        // Switching mode reloads the registered palette, so it goes first and
        // the colour edit lands in a second update.
        if KitTheme::global(cx).mode != mode {
            KitTheme::change(mode, None, cx);
        }
        KitTheme::update(cx, |kit| {
            let mut selection = self.focus;
            selection.a = 0.3;
            let colors = &mut kit.colors;
            colors.background = self.bg.into();
            colors.foreground = self.text.into();
            colors.muted = self.hover.into();
            colors.muted_foreground = self.text_muted.into();
            colors.border = self.border.into();
            colors.popover = self.raised.into();
            colors.popover_foreground = self.text.into();
            colors.sidebar = self.surface.into();
            colors.sidebar_foreground = self.text.into();
            colors.sidebar_border = self.border.into();
            colors.sidebar_accent = self.selected.into();
            colors.sidebar_accent_foreground = self.text.into();
            colors.list = self.surface.into();
            colors.list_hover = self.hover.into();
            colors.list_active = self.selected.into();
            colors.list_active_border = self.focus.into();
            colors.accent = self.selected.into();
            colors.accent_foreground = self.text.into();
            colors.primary = self.accent.into();
            colors.primary_foreground = self.on_accent.into();
            colors.ring = self.focus.into();
            colors.selection = selection.into();
            colors.skeleton = self.hover.into();
            colors.success = self.status_running.into();
            colors.warning = self.status_waiting.into();
            colors.danger = self.status_error.into();
            kit.font_size = gpui::px(BODY_SIZE);
            kit.radius = gpui::px(CONTROL_RADIUS);
            kit.radius_lg = gpui::px(SURFACE_RADIUS);
            kit.list.active_highlight = true;
            kit.notification.width = px(320.);
            kit.notification.placement = gpui::Anchor::BottomRight;
            kit.notification.margins.bottom = px(spacing::LG);
        });
    }

    pub fn status_mark_color(self, status: AppSeatStatus, increase_contrast: bool) -> Rgba {
        match status {
            AppSeatStatus::Running if !increase_contrast => {
                let mut color = self.status_running;
                color.a *= 0.7;
                color
            }
            AppSeatStatus::Running => self.status_running,
            AppSeatStatus::Waiting | AppSeatStatus::Stale => self.status_waiting,
            AppSeatStatus::Idle | AppSeatStatus::Unknown => self.text_faint,
            AppSeatStatus::Failed => self.status_error,
        }
    }

    /// A quiet fill for every search result and a stronger accent fill for the
    /// currently selected result.
    pub fn chat_find_highlight(self, active: bool) -> Rgba {
        let mut color = if active { self.accent } else { self.selected };
        color.a = if active { 0.42 } else { 0.20 };
        color
    }
}

// Mapping onto gpui-component / gpui-kit tokens.
//
//   kit background          <- bg              kit foreground        <- text
//   kit surface / sidebar   <- surface         kit muted_foreground  <- text_muted
//   kit popover             <- raised          kit border            <- border
//   kit sidebar_accent      <- selected        kit list_hover        <- hover
//   kit primary / ring      <- accent / focus  kit primary_foreground <- on_accent
//   kit success / warning / danger <- status_running / status_waiting / status_error
//
// The kit type defaults (14/16 px) are web sized. Keep Hull on the macOS scale
// below, which sits between Zed's Small (12) and Default (14) like Finder and Mail.
pub(crate) mod tools_settings {
    pub const HEADING_SIZE: f32 = 16.0;
    pub const LINE_HEIGHT: f32 = 20.0;
    pub const COLUMN_WIDTH: f32 = 248.0;
    pub const PAGE_SHIFT_X: f32 = -14.0;
    pub const PAGE_SHIFT_Y: f32 = -5.0;
    pub const CONTENT_SHIFT_Y: f32 = -6.0;
}

pub const BODY_SIZE: f32 = 13.0;
pub const META_SIZE: f32 = 12.0;
pub const LABEL_SIZE: f32 = 11.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const PAGE_TITLE_SIZE: f32 = 22.0;
/// The "Settings" heading above the Settings page list.
pub const SETTINGS_NAV_TITLE_SIZE: f32 = 18.0;
pub const PAGE_TITLE_LINE: f32 = 28.0;
pub const CONTROL_RADIUS: f32 = 6.0;
/// P3-20 shortcut field geometry from the live FigCraft values sheet.
pub const SHORTCUT_FIELD_RADIUS: f32 = 5.0;
pub const SHORTCUT_FIELD_LINE_HEIGHT: f32 = 16.0;
pub const SHORTCUT_KEY_MIN_WIDTH: f32 = 34.0;
pub const SHORTCUT_RECORDING_FIELD_WIDTH: f32 = 98.0;
pub const SURFACE_RADIUS: f32 = 8.0;
pub(crate) const COMMAND_MENU_WIDTH: f32 = 360.0;
pub(crate) const COMMAND_MENU_MAX_HEIGHT: f32 = 253.0;
pub(crate) const COMMAND_MENU_NAME_WIDTH: f32 = 96.0;
pub(crate) const SETTINGS_DEFAULT_MODEL_WIDTH: f32 = 320.0;
pub(crate) const SETTINGS_DEFAULT_MENU_WIDTH: f32 = 280.0;
pub(crate) const SETTINGS_DEFAULT_MENU_HEIGHT: f32 = 314.0;
pub(crate) const SETTINGS_DEFAULT_RETRY_WIDTH: f32 = 96.0;
/// The composer card is the largest surface in a chat, so it rounds one step more than menus.
pub const COMPOSER_RADIUS: f32 = 12.0;
/// FigCraft color/composer-gradient-blue, -pink, -amber; the doc uses the same values in light and dark.
pub const COMPOSER_GRADIENT: [u32; 3] = [0x0036_51d4, 0x00d4_36c4, 0x00d4_8a36];
/// Where the pink stop sits along the outline gradient (FigCraft stop 0.4239).
pub const COMPOSER_GRADIENT_PINK_STOP: f32 = 0.4239;
/// CSS angle that reproduces the FigCraft handle line (top right to bottom left of the 720x122 card)
/// in gpui's aspect-corrected gradient convention.
pub const COMPOSER_GRADIENT_ANGLE: f32 = 226.95;
/// Hull chat glow blur radius and opacity (FigCraft Hull chat rest and focused frames): soft at rest, strong
/// while the composer has focus from typing or a click.
pub const COMPOSER_GLOW: (f32, f32) = (40.0, 0.12);
pub const COMPOSER_GLOW_FOCUSED: (f32, f32) = (100.0, 0.30);

/// Text typed into the composer. One step above `BODY_SIZE` so drafts read as input.
pub const COMPOSER_INPUT_SIZE: f32 = 14.0;
/// The single-file chip shown in a composer draft.
pub const COMPOSER_ATTACHMENT_CHIP_WIDTH: f32 = 184.0;
/// Every button and input. Matches gpui-component `Size::Medium`.
pub const BRIEFING_ACTION_WIDTH: f32 = 64.0;
pub const BRIEFING_RETRY_WIDTH: f32 = 144.0;
pub const CONTROL_HEIGHT: f32 = 28.0;
/// Compact chips and pickers inside a toolbar or row.
pub const CONTROL_HEIGHT_SM: f32 = 24.0;
/// FigCraft Inbox answer error action width; height and radius use the shared control tokens.
pub const INBOX_RETRY_BUTTON_WIDTH: f32 = 100.0;
/// FigCraft Inbox retained-refresh Retry width.
pub const INBOX_REFRESH_RETRY_BUTTON_WIDTH: f32 = 64.0;
/// FigCraft Inbox initial-load Retry width.
pub const INBOX_LOAD_RETRY_BUTTON_WIDTH: f32 = 144.0;
pub const INBOX_RETRY_STATUS_GAP: f32 = 6.0;
pub const INBOX_ANSWER_INPUT_SIZE: f32 = 13.0;
pub const INBOX_PENDING_CHOICE_OPACITY: f32 = 0.65;
pub const INBOX_PENDING_VOICE_OPACITY: f32 = 0.45;
pub const SKILL_FOLDER_BUTTON_WIDTH: f32 = 160.0;
/// Single-line list rows (palette, menus, compact lists).
pub const LIST_ROW_HEIGHT: f32 = 32.0;
pub(crate) const STARTUP_DETAILS_ROW_WIDTH: f32 = 320.0;
pub(crate) const STARTUP_DETAILS_WIDTH: f32 = 480.0;
/// FigCraft bounds for a collapsed-success transcript tool row.
pub(crate) const COLLAPSED_TOOL_ROW_MAX_WIDTH: f32 = 672.0;
pub(crate) const NARROW_TOOL_ROW_MAX_WIDTH: f32 = 464.0;
pub(crate) const TOOL_ROW_NARROW_BREAKPOINT: f32 = 960.0;
pub(crate) const COLLAPSED_TOOL_ROW_HEIGHT: f32 = 32.0;
/// Minimum height of an expanded tool-result panel in the live component frames.
pub(crate) const TOOL_RESULT_PANEL_HEIGHT: f32 = 36.0;
/// Approved Follow latest shadow, shared by its light and dark variants.
/// The cleaned picker's drop shadow: black at 7.84%, 2px down, 6px blur.
pub(crate) fn menu_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(0.0), px(2.0), rgba(0x0000_0014).into()).blur_radius(px(6.0))
}

pub(crate) fn sidebar_overlay_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(4.0), px(0.0), rgba(0x0000_002e).into()).blur_radius(px(12.0))
}

pub(crate) fn follow_latest_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(0.0), px(3.0), rgba(0x0000_001f).into()).blur_radius(px(10.0))
}
pub const ICON_SIZE: f32 = 16.0;
pub const INLINE_ICON_SIZE: f32 = 14.0;
pub const ICON_SIZE_SM: f32 = 12.0;
/// The coloured status dot in chips and rows.
pub const STATUS_DOT_SIZE: f32 = 6.0;

#[derive(Default, Clone, Copy)]
pub(crate) struct AppearanceOverrides {
    pub appearance: Option<WindowAppearance>,
    pub increase_contrast: Option<bool>,
}

/// The spacing scale. Any raw padding, margin or gap snaps to one of these
/// (see `docs/design/ia.md`, Shared patterns).
pub mod spacing {
    pub const XXXS: f32 = 2.0;
    pub const XXS: f32 = 4.0;
    /// Between an icon and its label, and the inner padding of compact chips.
    pub const ICON_GAP: f32 = 6.0;
    pub const XS: f32 = 8.0;
    pub const SM: f32 = 12.0;
    pub const MD: f32 = 16.0;
    pub const LG: f32 = 24.0;
    pub const XL: f32 = 32.0;
    /// Spacious page inset for broad desktop content.
    pub const XXXL: f32 = 64.0;
}

/// Geometry measured from the approved Learned Settings frame (64424513795).
pub(crate) const NARROW_WINDOW_BREAKPOINT: f32 = 960.0;
pub(crate) const SETTINGS_FONT_FAMILY: &str = "Inter";

pub(crate) mod settings_layout {
    pub const BACK_BUTTON_TOP_SHIFT: f32 = 11.0;
    pub const NAV_ROWS_EXTRA_TOP_INSET: f32 = 5.0;
}

pub(crate) const SETTINGS_PROVIDER_COLUMN_SHIFT: f32 = 14.0;

pub(crate) mod learned_layout {
    pub const COLUMN_SHIFT: f32 = 13.0;
    pub const NARROW_SETTINGS_SIDEBAR_MIN_WIDTH: f32 = 760.0;
    pub const NARROW_SETTINGS_SIDEBAR_WIDTH: f32 = 200.0;
    pub const HEADER_TITLE_TOP_SHIFT: f32 = -1.0;
    pub const HEADER_TITLE_LEFT_SHIFT: f32 = 1.0;
    pub const HEADER_SUBTITLE_TOP_SHIFT: f32 = 4.0;
    pub const EMPTY_ICON_TOP_INSET: f32 = 70.0;
    pub const EMPTY_ICON_TITLE_GAP: f32 = 20.0;
    pub const EMPTY_TITLE_LEFT_SHIFT: f32 = 1.0;
    pub const EMPTY_COPY_TEXT_TOP_SHIFT: f32 = 1.0;
    pub const EMPTY_COPY_LINE_HEIGHT: f32 = 21.0;
    pub const LEARNING_HELPER_TOP_SHIFT: f32 = 1.0;
    pub const LEARNING_SWITCH_TOP_SHIFT: f32 = -5.0;
    pub const LEARNING_SWITCH_LEFT_SHIFT: f32 = 1.0;
    pub const FOOTER_COPY_TOP_SHIFT: f32 = 2.0;
    pub const BODY_TOP_SHIFT: f32 = 19.0;
    pub const EVIDENCE_ROW_HEIGHT: f32 = 60.0;
    pub const EVIDENCE_TEXT_INSET: f32 = 20.0;
    pub const FORGET_BUTTON_WIDTH: f32 = 70.0;
    pub const FORGET_BUTTON_HEIGHT: f32 = 24.0;
    pub const RESET_BUTTON_WIDTH: f32 = 100.0;
    pub const RESET_BUTTON_HEIGHT: f32 = 24.0;
    pub const RESET_BUTTON_Y_SHIFT: f32 = 6.0;
    pub const FOOTER_BOTTOM_INSET: f32 = 43.0;
    pub const FOOTER_ROW_SHIFT: f32 = 8.0;
}

impl gpui::Global for AppearanceOverrides {}

/// The appearance every view renders with, so release grades can cover dark mode.
pub fn effective_appearance(system: WindowAppearance, cx: &gpui::App) -> WindowAppearance {
    cx.try_global::<AppearanceOverrides>()
        .and_then(|overrides| overrides.appearance)
        .unwrap_or(system)
}

#[cfg(test)]
pub(crate) fn init_test_app(cx: &mut gpui::App) {
    gpui_kit::init(cx);
    cx.bind_keys(crate::decisions_view::tab_bindings());
    Theme::set_active(WindowAppearance::Light, false, cx);
}

#[cfg(test)]
pub(crate) fn prepare_test_app_context(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init_test_app);
}

#[cfg(test)]
mod tests {
    use super::Theme;
    use crate::view_model::AppSeatStatus;
    use gpui::{
        IntoElement, Modifiers, Render, WindowAppearance, div, point, prelude::*, px, size,
    };
    use std::{cell::RefCell, rc::Rc};

    struct ListRowHoverHarness {
        transitions: Rc<RefCell<Vec<bool>>>,
    }

    impl Render for ListRowHoverHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let transitions = self.transitions.clone();
            let theme = Theme::for_appearance(WindowAppearance::Light, false);
            div().size_full().child(
                theme
                    .list_row(div().id("list-row").h(px(40.)), false)
                    .on_hover(move |hovered, _, _| {
                        transitions.borrow_mut().push(*hovered);
                    }),
            )
        }
    }

    #[gpui::test]
    fn list_row_hover_covers_its_full_width_without_a_real_pointer(cx: &mut gpui::TestAppContext) {
        let transitions = Rc::new(RefCell::new(Vec::new()));
        let (view, cx) = cx.add_window_view(|_, _| ListRowHoverHarness {
            transitions: transitions.clone(),
        });
        cx.simulate_resize(size(px(320.), px(120.)));
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(1.), px(1.)), None, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(400.), px(80.)), None, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(319.), px(1.)), None, Modifiers::default());
        cx.run_until_parked();

        assert_eq!(&*transitions.borrow(), &[true, false, true]);
        drop(view);
    }

    #[test]
    fn dark_text_tokens_meet_minimum_contrast_on_all_surfaces() {
        let dark = Theme::for_appearance(WindowAppearance::Dark, false);
        let text_tokens = [
            ("text", dark.text),
            ("faint text", dark.text_faint),
            ("accent", dark.accent),
        ];
        let surfaces = [
            ("background", dark.bg),
            ("surface", dark.surface),
            ("raised", dark.raised),
            ("hover", dark.hover),
            ("selected", dark.selected),
        ];

        for (token_name, token) in text_tokens {
            for (surface_name, surface) in surfaces {
                let ratio = contrast_ratio(token, surface);
                assert!(
                    ratio >= 4.5,
                    "{token_name} on {surface_name} has contrast {ratio:.2}:1"
                );
            }
        }
    }

    #[test]
    fn dark_skeleton_fill_remains_visible_on_loading_surfaces() {
        for appearance in [WindowAppearance::Dark, WindowAppearance::VibrantDark] {
            for increase_contrast in [false, true] {
                let theme = Theme::for_appearance(appearance, increase_contrast);
                let minimum = if increase_contrast { 3.0 } else { 2.0 };

                for (surface_name, surface) in
                    [("background", theme.bg), ("surface", theme.surface)]
                {
                    let ratio = contrast_ratio(theme.skeleton_fill(), surface);
                    assert!(
                        ratio >= minimum,
                        "skeleton on {surface_name} has contrast {ratio:.2}:1 in {appearance:?}, increased={increase_contrast}"
                    );
                }
            }
        }
    }

    #[test]
    fn status_marks_keep_three_to_one_contrast_on_roster_surfaces() {
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            for increase_contrast in [false, true] {
                let theme = Theme::for_appearance(appearance, increase_contrast);
                for status in [
                    AppSeatStatus::Running,
                    AppSeatStatus::Waiting,
                    AppSeatStatus::Idle,
                    AppSeatStatus::Unknown,
                    AppSeatStatus::Failed,
                    AppSeatStatus::Stale,
                ] {
                    let color = theme.status_mark_color(status, increase_contrast);
                    for background in [theme.surface, theme.hover, theme.selected] {
                        assert!(
                            contrast_ratio(composite(color, background), background) >= 3.0,
                            "{status:?} on {background:?} in {appearance:?}, increased={increase_contrast}"
                        );
                    }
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

    fn composite(foreground: gpui::Rgba, background: gpui::Rgba) -> gpui::Rgba {
        let alpha = foreground.a;
        gpui::Rgba {
            r: foreground.r * alpha + background.r * (1.0 - alpha),
            g: foreground.g * alpha + background.g * (1.0 - alpha),
            b: foreground.b * alpha + background.b * (1.0 - alpha),
            a: 1.0,
        }
    }
}
