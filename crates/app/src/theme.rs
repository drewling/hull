use gpui::{FocusHandle, Rgba, Styled, Window, WindowAppearance, div, prelude::*, px, rgb, rgba};

pub(crate) const SIDEBAR_MATERIAL_OPACITY: f32 = 0.92;

pub(crate) const HUMAN_MESSAGE_MAX_WIDTH: f32 = 560.0;
pub(crate) const WIDE_RETRY_WIDTH: f32 = 144.0;

use crate::view_model::AppSeatStatus;

/// Every keyboard-focus ring is the focus colour at this strength: one soft ring, no halo.
const FOCUS_RING_ALPHA: f32 = 0.5;

pub(crate) fn focus_outline(radius: f32, inset: f32, color: Rgba) -> gpui::Div {
    div()
        .flex_none()
        .absolute()
        .top(px(inset))
        .left(px(inset))
        .right(px(inset))
        .bottom(px(inset))
        .border(px(2.))
        .border_color(color.opacity(FOCUS_RING_ALPHA))
        .rounded(px(radius))
}

pub(crate) fn focus_ring(
    child: impl IntoElement,
    focus: &FocusHandle,
    window: &Window,
    cx: &gpui::App,
) -> gpui::Div {
    focus_ring_on(div(), focus, window, cx).child(child)
}

pub(crate) fn focus_ring_on<T: gpui::InteractiveElement + Styled>(
    element: T,
    focus: &FocusHandle,
    window: &Window,
    cx: &gpui::App,
) -> T {
    let theme = cx.hull_theme();
    element
        .track_focus(&focus.clone().tab_stop(true))
        .tab_stop(true)
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        // Keyboard focus only: a click or a focus restored after one shows no ring.
        .border_color(
            if focus.is_focused(window) && window.last_input_was_keyboard() {
                theme.focus.opacity(FOCUS_RING_ALPHA)
            } else {
                rgba(0x0000_0000)
            },
        )
}

/// Inset keyboard-focus ring for circular composer controls.
pub(crate) fn round_focus_ring(
    child: impl IntoElement,
    focus: &FocusHandle,
    window: &Window,
    cx: &gpui::App,
    (control_size, ring_size): (f32, f32),
) -> gpui::Div {
    let inset = (control_size - ring_size) / 2.0;
    focus_ring(child, focus, window, cx)
        .size(px(control_size))
        .rounded_full()
        .border_0()
        .relative()
        .when(
            focus.is_focused(window) && window.last_input_was_keyboard(),
            |ring| ring.child(focus_outline(ring_size / 2.0, inset, cx.hull_theme().focus)),
        )
}

pub(crate) fn outer_focus_shadow(focus: Rgba) -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(0.), px(0.), focus.opacity(FOCUS_RING_ALPHA).into())
        .spread_radius(px(3.))
}

/// Inset keyboard-focus ring for sidebar rows that are buttons.
pub(crate) fn inset_focus_ring(
    cx: &gpui::App,
) -> impl FnOnce(gpui::StyleRefinement) -> gpui::StyleRefinement + 'static {
    let ring = inset_focus_shadow(cx, px(1.));
    move |style| style.shadow(vec![ring])
}

pub(crate) fn inset_focus_shadow(cx: &gpui::App, width: gpui::Pixels) -> gpui::BoxShadow {
    gpui::BoxShadow::new(
        px(0.),
        px(0.),
        cx.hull_theme().focus.opacity(FOCUS_RING_ALPHA).into(),
    )
    .spread_radius(width)
    .inset()
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub increase_contrast: bool,
    /// The sidebar and buttons are solid.
    pub reduce_transparency: bool,
    sidebar_material: bool,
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
    pub transcript_agent: Rgba,
    pub transcript_user: Rgba,
    pub accent: Rgba,
    pub focus: Rgba,
    pub on_accent: Rgba,
    pub status_running: Rgba,
    pub status_waiting: Rgba,
    pub status_error: Rgba,
    /// Five hues for seat symbols (FigCraft color/seat-symbol-blue, teal, violet, orange, rose).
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
    /// Make `appearance`, contrast and transparency the active theme and push it into the kit.
    /// This is the only place the global changes.
    pub fn set_active(
        appearance: WindowAppearance,
        increase_contrast: bool,
        reduce_transparency: bool,
        cx: &mut gpui::App,
    ) {
        let mut theme = Self::for_appearance(appearance, increase_contrast);
        theme.reduce_transparency = reduce_transparency;
        theme.sidebar_material = cfg!(target_os = "macos") && !reduce_transparency;
        #[cfg(feature = "offscreen-capture")]
        if cx
            .try_global::<crate::offscreen_capture::CaptureScenario>()
            .is_some()
        {
            theme.sidebar_material = false;
        }
        cx.set_global(theme);
        theme.apply_to_kit(cx);
        cx.refresh_windows();
    }

    /// Hover fill and border for accent cards; dark uses the neutral treatment.
    pub(crate) fn accent_hover(self) -> (Rgba, Rgba) {
        if self.dark {
            (self.hover, self.border)
        } else {
            (rgb(0x00f6_f7fe), rgb(0x00ae_b9ec))
        }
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

    /// Hover and selected tints for rows on the see-through sidebar, so the blur shows through
    /// them. Over the solid surface they land on the solid hover and selected colours.
    pub(crate) fn sidebar_tints(self) -> (Rgba, Rgba) {
        if self.dark {
            (rgba(0xffff_ff0e), rgba(0xffff_ff20))
        } else {
            (rgba(0x0000_000a), rgba(0x0000_0013))
        }
    }

    /// The theme for rows in a sidebar: tinted fills, or the solid ones under Increase contrast and
    /// Reduce transparency.
    pub(crate) fn on_sidebar(mut self) -> Self {
        if !self.increase_contrast && self.sidebar_material() {
            (self.hover, self.selected) = self.sidebar_tints();
        }
        self
    }

    /// Whether the sidebar shows the native window material. Offscreen captures cannot render it;
    /// they show the solid surface FigCraft draws.
    pub(crate) fn sidebar_material(self) -> bool {
        self.sidebar_material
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
                reduce_transparency: false,
                sidebar_material: cfg!(target_os = "macos"),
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
                transcript_agent: rgb(0x00c8_b5e2),
                transcript_user: rgb(0x008b_c6c9),
                accent: rgb(0x008a_a0ff),
                focus: rgb(0x007c_93ff),
                on_accent: rgb(0x000f_0f10),
                status_running: rgb(0x004a_de80),
                status_waiting: rgb(0x00fb_bf24),
                status_error: rgb(0x00f8_7171),
                seat_tones: [
                    0x006e_a8ff,
                    0x002d_d4bf,
                    0x00b7_94f6,
                    0x00fb_923c,
                    0x00f4_72b6,
                ]
                .map(rgb),
            }
        } else {
            Self {
                dark,
                increase_contrast,
                reduce_transparency: false,
                sidebar_material: cfg!(target_os = "macos"),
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
                transcript_agent: rgb(0x0069_5484),
                transcript_user: rgb(0x0028_616a),
                accent: rgb(0x0036_51d4),
                focus: rgb(0x0036_51d4),
                on_accent: rgb(0x00ff_ffff),
                status_running: rgb(0x0011_6932),
                status_waiting: rgb(0x008a_4d00),
                status_error: rgb(0x00b4_2318),
                seat_tones: [
                    0x001d_4ed8,
                    0x000a_6f5c,
                    0x007e_22ce,
                    0x00a8_4300,
                    0x00bc_1268,
                ]
                .map(rgb),
            }
        }
    }

    /// Push Hull's tokens into the global gpui-component theme so kit widgets
    /// (list items, tooltips) draw in Hull colours and on the macOS type scale.
    /// `Theme::update` keeps colors, tokens and the Base projection in step.
    fn apply_to_kit(self, cx: &mut gpui::App) {
        use gpui_component::{Colorize as _, Theme as KitTheme, ThemeMode};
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
            colors.secondary_foreground = self.text.into();
            colors.table_head_foreground = self.text.into();
            colors.muted = self.hover.into();
            colors.muted_foreground = self.text_muted.into();
            colors.border = self.border.into();
            // Borders inputs and Default buttons; the kit also derives the dark input fill from it.
            colors.input = self.border.into();
            colors.button = self.raised.into();
            colors.button_foreground = self.text.into();
            colors.button_hover = self.hover.into();
            colors.button_active = self.selected.into();
            colors.popover = self.raised.into();
            colors.popover_foreground = self.text.into();
            colors.overlay = gpui::hsla(0., 0., 0., if self.dark { 0.65 } else { 0.55 });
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
            let accent: gpui::Hsla = self.accent.into();
            colors.primary = accent;
            colors.primary_foreground = self.on_accent.into();
            colors.button_primary = accent;
            colors.button_primary_foreground = self.on_accent.into();
            colors.button_primary_hover =
                rgb(if self.dark { 0x93_a2_e4 } else { 0x4e_66_d9 }).into();
            colors.button_primary_active =
                rgb(if self.dark { 0x75_88_d9 } else { 0x2e_45_b4 }).into();
            colors.link = accent;
            colors.link_hover = colors.button_primary_hover;
            colors.link_active = colors.button_primary_active;
            colors.ring = self.focus.into();
            colors.selection = selection.into();
            colors.skeleton = self.hover.into();
            colors.success = self.status_running.into();
            colors.warning = self.status_waiting.into();
            let danger: gpui::Hsla = self.status_error.into();
            colors.danger = danger;
            colors.button_danger = danger.opacity(0.85);
            colors.button_danger_foreground = self.on_accent.into();
            colors.button_danger_hover =
                danger.mix_oklab(self.text.into(), BUTTON_HOVER_BASE_WEIGHT);
            colors.button_danger_active =
                danger.mix_oklab(self.text.into(), BUTTON_ACTIVE_BASE_WEIGHT);
            let gutter = Some(self.surface.into());
            if kit.highlight_theme.style.editor_gutter_background != gutter {
                std::sync::Arc::make_mut(&mut kit.highlight_theme)
                    .style
                    .editor_gutter_background = gutter;
            }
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
            AppSeatStatus::Failed | AppSeatStatus::ModelUnavailable => self.status_error,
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
//   kit background          <- bg              kit foregrounds       <- text
//   kit surface / sidebar   <- surface         kit muted_foreground  <- text_muted
//   kit popover             <- raised          kit border            <- border
//   kit sidebar_accent      <- selected        kit list_hover        <- hover
//   kit primary / ring      <- accent / focus  kit primary_foreground <- on_accent
//   kit success / warning / danger <- status_running / status_waiting / status_error
//
// The kit type defaults (14/16 px) are web sized. Keep Hull on the macOS scale
// below, which sits between Zed's Small (12) and Default (14) like Finder and Mail.

/// White at 85% behind the window controls where they sit on artwork, in both themes.
#[cfg(target_os = "macos")]
pub(crate) const WINDOW_CONTROLS_PILL: u32 = 0xffff_ffd9;
pub const BODY_SIZE: f32 = 13.0;
pub const META_SIZE: f32 = 12.0;
pub(crate) const BUTTON_HOVER_BASE_WEIGHT: f32 = 0.92;
pub(crate) const BUTTON_ACTIVE_BASE_WEIGHT: f32 = 0.84;
pub(crate) const META_LINE_HEIGHT: f32 = 14.0;
pub(crate) const SETTINGS_ROW_META_LINE_HEIGHT: f32 = 15.0;
pub(crate) const SETTINGS_ROW_TEXT_GAP: f32 = 5.0;
pub(crate) const SETTINGS_ROW_MIN_HEIGHT: f32 = 40.0;
pub(crate) const SETTINGS_GROUP_RADIUS: f32 = 10.0;
pub const LABEL_SIZE: f32 = 11.0;
pub(crate) const LARGE_BODY_SIZE: f32 = 14.0;
pub(crate) const LABEL_LINE_HEIGHT: f32 = 13.0;
pub(crate) const BODY_LINE_HEIGHT: f32 = 16.0;
pub(crate) const RELAXED_LINE_HEIGHT: f32 = 18.0;
pub const TITLE_SIZE: f32 = 15.0;
pub const PAGE_TITLE_SIZE: f32 = 22.0;
pub const PAGE_TITLE_LINE: f32 = 28.0;

pub const CONTROL_RADIUS: f32 = 6.0;
pub const SURFACE_RADIUS: f32 = 8.0;
pub(crate) const MENU_RADIUS: f32 = gpui_component::MENU_RADIUS;
pub const COMPOSER_RADIUS: f32 = 12.0;

pub const WELCOME_CARD_HEIGHT: f32 = 59.0;
pub const WELCOME_CARD_PADDING: f32 = 14.0;
/// The composer's context usage popup, as FigCraft draws it.
pub const CONTEXT_USAGE_POPUP_WIDTH: f32 = 284.0;

pub const FILE_DIVIDER_HIT_WIDTH: f32 = 8.0;

/// The Terminal panel: header bar, one grid row, the caret inside it, and dim (faint) text.
pub(crate) const TERMINAL_HEADER_HEIGHT: f32 = 36.0;
pub(crate) const TERMINAL_LINE_HEIGHT: f32 = 20.0;
pub(crate) const TERMINAL_CARET_HEIGHT: f32 = 15.0;
pub(crate) const TERMINAL_DIM_OPACITY: f32 = 0.6;
/// Messages a pending rewind would take out of the conversation.
pub(crate) const REWOUND_ROW_OPACITY: f32 = 0.45;

/// Standard button and input height.
pub const CONTROL_HEIGHT: f32 = 28.0;
/// Compact chips and pickers inside a toolbar or row.
pub const CONTROL_HEIGHT_SM: f32 = 24.0;

/// Single-line list rows (palette, menus, compact lists).
pub const LIST_ROW_HEIGHT: f32 = 32.0;

/// Menu drop shadow: black at 7.84%, 2 px down, 6 px blur.
pub(crate) fn menu_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(0.0), px(2.0), rgba(0x0000_0014).into()).blur_radius(px(6.0))
}

pub(crate) fn sidebar_overlay_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(4.0), px(0.0), rgba(0x0000_002e).into()).blur_radius(px(12.0))
}

/// Follow latest shadow shared by light and dark appearances.
pub(crate) fn follow_latest_shadow() -> gpui::BoxShadow {
    gpui::BoxShadow::new(px(0.0), px(3.0), rgba(0x0000_001f).into()).blur_radius(px(10.0))
}

/// Every icon that leads a row or is a control. `Icon` and the kit's buttons, menus and inputs draw
/// at this size by themselves; name it only to lay out around one or to size a plain `svg()`.
pub const ICON_SIZE: f32 = gpui_component::ICON_SIZE;
/// A mark that annotates smaller text: a disclosure chevron or status mark beside meta or label text.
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
    pub const COMPACT: f32 = 10.0;
    pub const SM: f32 = 12.0;
    pub const MD: f32 = 16.0;
    pub const LG: f32 = 24.0;
    pub const XL: f32 = 32.0;
}

/// Window threshold shared by the shell and Settings.
pub(crate) const NARROW_WINDOW_BREAKPOINT: f32 = 960.0;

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
    crate::toast_stack::ToastLayer::register(cx);
    cx.bind_keys(crate::decisions_view::tab_bindings());
    cx.bind_keys(crate::settings_view::tab_bindings());
    cx.bind_keys(crate::seat_view::command_footer_bindings());
    cx.bind_keys(crate::components::horizontal_divider_bindings());
    cx.bind_keys(crate::seat_view::team_tile_bindings());
    cx.bind_keys(crate::seat_view::terminal_bindings());
    cx.bind_keys(crate::seat_view::file_preview::file_tree_bindings());
    cx.bind_keys(crate::seat_view::file_preview::pdf_viewer_bindings());
    cx.bind_keys(crate::components::error_row_bindings());
    Theme::set_active(WindowAppearance::Light, false, false, cx);
}

#[cfg(test)]
pub(crate) fn prepare_test_app_context(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(init_test_app);
}

#[cfg(test)]
mod tests;
