use gpui::{FocusHandle, Rgba, Styled, Window, WindowAppearance, div, prelude::*, px, rgb, rgba};

use crate::fixtures::AppSeatStatus;

pub(crate) fn focus_ring(
    child: impl IntoElement,
    focus: &FocusHandle,
    window: &Window,
    theme: &Theme,
) -> impl IntoElement {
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
    pub disabled_border: Rgba,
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
    pub status_human: Rgba,
    pub overlay_scrim: Rgba,
    pub sidebar_flyout_scrim: Rgba,
}

impl Theme {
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
                disabled_border: rgb(0x003f_3f46),
                text: rgb(0x00ec_ecef),
                text_muted: rgb(0x00a1_a1aa),
                disabled_text: rgb(0x00a1_a1aa),
                text_faint: rgb(0x00a1_a1aa),
                accent: rgb(0x008a_a0ff),
                focus: rgb(0x007c_93ff),
                on_accent: rgb(0x000f_0f10),
                status_running: rgb(0x004a_de80),
                status_waiting: rgb(0x00fb_bf24),
                status_error: rgb(0x00f8_7171),
                status_human: rgb(0x00c4_a5ff),
                overlay_scrim: rgba(0x0000_0066),
                sidebar_flyout_scrim: rgba(0x0000_0029),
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
                disabled_border: rgb(0x00c4_c4cc),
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
                status_human: rgb(0x007a_3fd1),
                overlay_scrim: rgba(0x0000_0033),
                sidebar_flyout_scrim: rgba(0x0000_0029),
            }
        }
    }

    /// Push Hull's tokens into the global gpui-component theme so kit widgets
    /// (list items, tooltips) draw in Hull colours and on the macOS type scale.
    /// Learned from gpui-component `src/theme/mod.rs` (`Theme::update` keeps
    /// colors, tokens and the Base projection in step).
    pub fn apply_to_kit(self, cx: &mut gpui::App) {
        use gpui_component::{Theme as KitTheme, ThemeMode};
        // `Theme::update` refreshes every window, so only push on a change or
        // the shell would re-render forever.
        let key = AppliedKitTheme {
            dark: self.dark,
            increase_contrast: self.increase_contrast,
        };
        if cx.try_global::<AppliedKitTheme>() == Some(&key) {
            return;
        }
        cx.set_global(key);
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
            AppSeatStatus::Human => self.status_human,
        }
    }
}

// Mapping onto gpui-component / gpui-kit tokens. Learned from
// gpui-component `crates/base/src/theme_tokens.rs` and Zed `crates/ui/src/styles`
// (read only, nothing copied):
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
pub const SIDEBAR_WIDTH: f32 = crate::sidebar::WIDTH;
pub const SIDEBAR_RAIL_WIDTH: f32 = crate::sidebar::RAIL_WIDTH;
pub const SEAT_ROW_HEIGHT: f32 = crate::sidebar::ROW_HEIGHT;
pub const PROJECT_LIST_ROW_HEIGHT: f32 = 28.0;
pub const SIDEBAR_TREE_VIEWPORT_TOP_INSET: f32 = 8.0;
pub const SIDEBAR_TREE_LABEL_INSET: f32 = 36.0;
pub const SIDEBAR_TREE_VIEWPORT_BOTTOM_INSET: f32 = 44.0;
pub const SIDEBAR_NAV_ICON_SIZE: f32 = 14.0;
pub const SIDEBAR_HEADER_HEIGHT: f32 = 28.0;
pub const SIDEBAR_HEADER_INSET_X: f32 = 12.0;
// The button's text side bearing contributes 1 px to the measured visual gap.
pub const SIDEBAR_HEADER_GAP: f32 = 7.0;
pub const SIDEBAR_MARK_BOX_SIZE: f32 = 20.0;
pub const SIDEBAR_MARK_GLYPH_SIZE: f32 = 12.0;
pub const SIDEBAR_WORDMARK_SIZE: f32 = 13.0;
pub const BODY_SIZE: f32 = 13.0;
pub const META_SIZE: f32 = 12.0;
pub const LABEL_SIZE: f32 = 11.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const PAGE_TITLE_SIZE: f32 = 22.0;
pub const PAGE_TITLE_LINE: f32 = 28.0;
pub const COMPOSER_ACTION_SIZE: f32 = 28.0;
pub const CONTROL_RADIUS: f32 = 6.0;
pub const SURFACE_RADIUS: f32 = 8.0;
pub const PROJECT_HOME_MAX_WIDTH: f32 = 880.0;
pub const PROJECT_HOME_SECTION_GAP: f32 = 32.0;
pub const PROJECT_HOME_ROW_HEIGHT: f32 = 36.0;
pub const PROJECT_HOME_DECISION_ROW_HEIGHT: f32 = 52.0;
pub const INBOX_DECISION_ROW_HEIGHT: f32 = 68.0;
pub const INBOX_DETAIL_BREAKPOINT: f32 = 1100.0;
pub const INBOX_LIST_WIDTH: f32 = 350.0;
pub const INBOX_LIST_MIN_WIDTH: f32 = 280.0;
pub const INBOX_SKELETON_ROW_HEIGHT: f32 = 45.0;
pub const INBOX_SKELETON_LINE_HEIGHT: f32 = 10.0;
pub const INBOX_ANSWER_INPUT_HEIGHT: f32 = 76.0;
pub const SHORTCUT_ROW_HEIGHT: f32 = 56.0;
pub const TODO_PLAN_SCROLL_MAX_HEIGHT: f32 = 300.0;
pub const ROUTINE_SEAT_MAX_WIDTH: f32 = 120.0;
pub const ROUTINE_NEXT_RUN_WIDTH: f32 = 156.0;

/// Text typed into the composer. One step above `BODY_SIZE` so drafts read as input.
pub const COMPOSER_INPUT_SIZE: f32 = 14.0;
pub const RECOVERY_NOTICE_MIN_MESSAGE_WIDTH: f32 = 240.0;
/// Every button and input. Matches gpui-component `Size::Medium`.
pub const CONTROL_HEIGHT: f32 = 28.0;
/// Compact chips and pickers inside a toolbar or row.
pub const CONTROL_HEIGHT_SM: f32 = 24.0;
/// Status chip pills.
pub const CHIP_HEIGHT: f32 = 20.0;
/// Single-line list rows (palette, menus, compact lists).
pub const LIST_ROW_HEIGHT: f32 = 32.0;
pub const ICON_SIZE: f32 = 16.0;
pub const ICON_SIZE_SM: f32 = 12.0;
pub const RAIL_ICON_SIZE: f32 = 18.0;
pub const PROJECT_COUNT_BADGE_HEIGHT: f32 = 12.0;
pub const PROJECT_COUNT_BADGE_MIN_WIDTH: f32 = 12.0;
pub const PROJECT_COUNT_BADGE_PAD_X: f32 = 3.0;
pub const PROJECT_COUNT_BADGE_TEXT_SIZE: f32 = 9.0;
pub const PROJECT_COUNT_BADGE_DOT_SIZE: f32 = 6.0;
pub const PROJECT_COUNT_BADGE_RAIL_OFFSET: f32 = 6.0;
pub const PROJECT_COUNT_BADGE_RING_WIDTH: f32 = 2.0;
/// The coloured status dot in chips and rows.
pub const STATUS_DOT_SIZE: f32 = 6.0;
/// Loader 2 slots preserve the same footprint across active waiting states.
pub const WAITING_MARK_INLINE_SIZE: f32 = 16.0;
pub const TRANSCRIPT_STATUS_ROW_HEIGHT: f32 = 36.0;
pub const WAITING_MARK_HERO_SIZE: f32 = 48.0;
/// The seat chat column (seat-view spec: centred, max 720).
pub const CHAT_COLUMN_MAX_WIDTH: f32 = 720.0;
/// Multiline host-chat input line height, paired with `COMPOSER_INPUT_SIZE`.
pub const HULL_CHAT_COMPOSER_LINE_HEIGHT: f32 = 20.0;
/// The composer pill.
pub const COMPOSER_MAX_WIDTH: f32 = 640.0;
pub const MODEL_MENU_MAX_WIDTH: f32 = 360.0;
/// The command palette search field.
pub const PALETTE_SEARCH_HEIGHT: f32 = 44.0;
/// Room for the wrapped incomplete-discovery notice above the palette legend.
pub const PALETTE_NOTICE_RESERVE_HEIGHT: f32 = 64.0;
/// Confirm and small form dialogs.
pub const DIALOG_WIDTH: f32 = 420.0;
pub const CONTEXT_PREVIEW_MAX_HEIGHT: f32 = 480.0;

/// The spacing scale. Any raw padding, margin or gap snaps to one of these
/// (see `docs/design/patterns.md`, Token scale).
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

static CAPTURE_MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Marks this process as a capture run (`--capture-fixture` or a scratch `--data-dir`).
/// Call once at launch.
pub fn set_capture_mode(enabled: bool) {
    let _ = CAPTURE_MODE.set(enabled);
}

/// Whether `HULL_APPEARANCE` and `HULL_INCREASE_CONTRAST` apply: debug builds and
/// capture runs only. A normal release launch always follows the system.
pub fn overrides_enabled() -> bool {
    overrides_apply(
        cfg!(debug_assertions),
        CAPTURE_MODE.get().copied().unwrap_or(false),
    )
}

fn overrides_apply(debug_build: bool, capture_mode: bool) -> bool {
    debug_build || capture_mode
}

/// The appearance every view renders with, so release grades can cover dark mode.
pub fn effective_appearance(system: WindowAppearance) -> WindowAppearance {
    if !overrides_enabled() {
        return system;
    }
    appearance_override(std::env::var("HULL_APPEARANCE").ok().as_deref(), system)
}

pub fn appearance_override(value: Option<&str>, fallback: WindowAppearance) -> WindowAppearance {
    match value {
        Some("dark") => WindowAppearance::Dark,
        Some("light") => WindowAppearance::Light,
        _ => fallback,
    }
}

/// The Hull palette last pushed into the kit theme.
#[derive(Clone, Copy, PartialEq, Eq)]
struct AppliedKitTheme {
    dark: bool,
    increase_contrast: bool,
}

impl gpui::Global for AppliedKitTheme {}

/// Tokens staged for the T2 kit wiring. Promote each one when a view uses it.
#[allow(dead_code)]
pub mod staged {
    pub const BODY_LINE: f32 = 18.0;
    pub const META_LINE: f32 = 16.0;
    pub const LABEL_LINE: f32 = 14.0;
    pub const TITLE_LINE: f32 = 20.0;
}
pub const TITLEBAR_HEIGHT: f32 = 38.0;
pub const TITLEBAR_TOP_PAD: f32 = 4.0;
pub const TITLEBAR_LIGHT_POSITION: f32 = 14.0;
pub const TITLEBAR_WINDOWED_LEADING_INSET: f32 = 88.0;
pub const TITLEBAR_FULLSCREEN_LEADING_INSET: f32 = 12.0;
pub const TITLEBAR_CONTENT_LEADING_INSET: f32 = 16.0;

#[cfg(test)]
mod tests {
    use super::Theme;
    use crate::fixtures::AppSeatStatus;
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
    fn overrides_apply_in_debug_or_capture_runs_never_in_a_plain_release_launch() {
        assert!(super::overrides_apply(true, false));
        assert!(super::overrides_apply(false, true));
        assert!(!super::overrides_apply(false, false));
    }

    #[test]
    fn increase_contrast_uses_stronger_borders_and_muted_faint_text() {
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            let standard = Theme::for_appearance(appearance, false);
            let increased = Theme::for_appearance(appearance, true);
            assert_eq!(increased.border, increased.border_strong);
            assert_eq!(increased.text_faint, increased.text_muted);
            assert_ne!(standard.border, increased.border);
            if !standard.dark {
                assert_ne!(standard.text_faint, increased.text_faint);
            }
        }
    }

    #[test]
    fn dark_titlebar_text_token_has_readable_contrast_on_both_surfaces() {
        let dark = Theme::for_appearance(WindowAppearance::Dark, false);

        assert!(contrast_ratio(dark.text, dark.bg) >= 4.5);
        assert!(contrast_ratio(dark.text, dark.surface) >= 4.5);
    }

    #[test]
    fn dark_faint_and_accent_text_meet_minimum_contrast_on_all_surfaces() {
        let dark = Theme::for_appearance(WindowAppearance::Dark, false);
        let text_tokens = [("faint text", dark.text_faint), ("accent", dark.accent)];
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
    fn dark_selected_row_is_visibly_distinct_from_hover() {
        let dark = Theme::for_appearance(WindowAppearance::Dark, false);
        let difference = (dark.selected.r - dark.hover.r).abs()
            + (dark.selected.g - dark.hover.g).abs()
            + (dark.selected.b - dark.hover.b).abs();

        assert!(difference >= 0.18, "selected/hover delta was {difference}");
    }

    #[test]
    fn status_mark_colors_hold_back_running_and_keep_attention_states_full_strength() {
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            let theme = Theme::for_appearance(appearance, false);
            let running = theme.status_mark_color(AppSeatStatus::Running, false);
            assert_eq!(running.r, theme.status_running.r);
            assert_eq!(running.g, theme.status_running.g);
            assert_eq!(running.b, theme.status_running.b);
            assert!((running.a - 0.7).abs() < f32::EPSILON);

            let increased = Theme::for_appearance(appearance, true);
            for (status, expected) in [
                (AppSeatStatus::Running, increased.status_running),
                (AppSeatStatus::Waiting, increased.status_waiting),
                (AppSeatStatus::Stale, increased.status_waiting),
                (AppSeatStatus::Failed, increased.status_error),
                (AppSeatStatus::Human, increased.status_human),
                (AppSeatStatus::Idle, increased.text_faint),
                (AppSeatStatus::Unknown, increased.text_faint),
            ] {
                assert_eq!(increased.status_mark_color(status, true), expected);
            }
            assert_eq!(
                theme.status_mark_color(AppSeatStatus::Waiting, false),
                theme.status_waiting
            );
            assert_eq!(
                theme.status_mark_color(AppSeatStatus::Stale, false),
                theme.status_waiting
            );
            assert_eq!(
                theme.status_mark_color(AppSeatStatus::Failed, false),
                theme.status_error
            );
            assert_eq!(
                theme.status_mark_color(AppSeatStatus::Human, false),
                theme.status_human
            );
            assert_eq!(
                theme.status_mark_color(AppSeatStatus::Idle, false),
                theme.text_faint
            );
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
                    AppSeatStatus::Human,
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
