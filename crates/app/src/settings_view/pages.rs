//! Settings pages and the sidebar navigation that picks one.

use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName};

use super::{SettingsEvent, SettingsView};
use crate::hull_row::HullRow;
use crate::sidebar::{
    SIDEBAR_NAV_ROW_HEIGHT, SIDEBAR_ROW_INSET, SIDEBAR_ROW_PAD_X, SIDEBAR_STATUS_GAP,
};
use crate::theme::{ActiveHullTheme as _, BODY_SIZE, CONTROL_RADIUS, INLINE_ICON_SIZE, spacing};

/// The "Settings" heading above the Settings page list.
const SETTINGS_NAV_TITLE_SIZE: f32 = 18.0;
const BACK_BUTTON_TOP_SHIFT: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Ord, PartialOrd)]
pub(crate) enum SettingsPage {
    Providers,
    Appearance,
    Learned,
    Instructions,
    Skills,
    Shortcuts,
    Voice,
    Mcp,
    Hooks,
    Tools,
}

impl SettingsPage {
    pub(super) const ALL: [Self; 10] = [
        Self::Providers,
        Self::Learned,
        Self::Instructions,
        Self::Shortcuts,
        Self::Voice,
        Self::Skills,
        Self::Mcp,
        Self::Hooks,
        Self::Tools,
        Self::Appearance,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Providers => "Providers",
            Self::Appearance => "Appearance",
            Self::Learned => "Learned",
            Self::Instructions => "Instructions",
            Self::Skills => "Skills",
            Self::Shortcuts => "Shortcuts",
            Self::Voice => "Input",
            Self::Mcp => "MCP",
            Self::Hooks => "Hooks",
            Self::Tools => "Tools",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Providers => Icon::new(gpui_kit::assets::IconName::Plug),
            Self::Appearance => Icon::new(gpui_kit::assets::IconName::Moon),
            Self::Learned => Icon::new(gpui_kit::assets::IconName::Brain),
            Self::Instructions => Icon::new(gpui_kit::assets::IconName::ScrollText),
            Self::Skills => Icon::new(gpui_kit::assets::IconName::Sparkles),
            Self::Shortcuts => Icon::new(gpui_kit::assets::IconName::Keyboard),
            Self::Voice => Icon::new(IconName::Mic),
            Self::Mcp => Icon::new(gpui_kit::assets::IconName::Server),
            Self::Hooks => Icon::new(gpui_kit::assets::IconName::Webhook),
            Self::Tools => Icon::new(gpui_kit::assets::IconName::Hammer),
        }
    }
}

impl SettingsView {
    #[cfg(feature = "offscreen-capture")]
    pub(super) fn capture_siwc_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.captured_siwc_models
            && self.visible
            && self.page == SettingsPage::Providers
            && std::env::var("HULL_OFFSCREEN_SCENARIO").is_ok()
            && std::env::var("HULL_CAPTURE_SIWC_SETTINGS").as_deref() == Ok("1")
            && self.runtime_data.as_ref().is_some_and(|data| {
                data.data_dir()
                    .is_some_and(crate::offscreen_capture::is_marked_scratch)
                    && data.current_route_settings().is_ok_and(|settings| {
                        settings.route_summaries.iter().any(|route| {
                            route.id.as_str() == "capture-siwc"
                                && route.provider_id == "capture-siwc"
                                && route.oauth_provider
                                    == Some(hull_runtime::auth::AuthProvider::OpenAi)
                        })
                    })
            })
        {
            self.captured_siwc_models = true;
            cx.on_next_frame(window, |view, _, cx| {
                if view.visible && view.page == SettingsPage::Providers {
                    view.provider_profiles
                        .open_models(hull_runtime::RouteId::from("capture-siwc"), cx);
                }
            });
        }
    }

    /// Settings is no longer shown: whatever was pending for the page on screen is dropped, so it
    /// cannot act the next time Settings opens.
    pub(crate) fn leave(&mut self, cx: &mut Context<Self>) {
        self.visible = false;
        self.sync_learned_active(cx);
        self.clear_page_state(cx);
    }

    pub(crate) fn enter(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        if self.notice.is_none()
            && let Some(error) = cx
                .try_global::<crate::voice_preferences::VoicePreferences>()
                .and_then(|preferences| preferences.load_error.clone())
        {
            self.notice = Some((None, error));
        }
        self.sync_learned_active(cx);
    }

    fn clear_page_state(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.filter_focus_request.take() {
            request.cancel();
        }
        self.stop_recording(cx);
        self.provider_profiles.clear_add_retry(cx);
        #[cfg(feature = "voice")]
        if let Some(card) = &self.voice_install {
            card.update(cx, |card, _| card.restore_focus = false);
        }
        cx.notify();
    }

    pub(crate) fn select_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            // A shortcut recording or its message belongs to the page that started it.
            // A recording, its message and a pending focus restore belong to the page that started them.
            self.clear_page_state(cx);
            self.notice = None;
            self.scroll.set_offset(gpui::Point::default());
            self.sync_learned_active(cx);
            self.reload_hooks(cx);
            self.load_active_page_data(cx);
            cx.notify();
        }
    }

    pub(super) fn sync_learned_active(&self, cx: &mut Context<Self>) {
        super::providers::schedule_feedback_toasts(cx);
        Self::schedule_tools_toast(cx);
        Self::schedule_keymap_error_toast(cx);
        self.mcp.update(cx, |view, cx| {
            view.set_active(self.visible && self.page == SettingsPage::Mcp, cx);
        });
        if let Some(view) = &self.skills {
            view.update(cx, |view, cx| {
                view.set_active(self.visible && self.page == SettingsPage::Skills, cx)
            });
        }
        #[cfg(feature = "voice")]
        if let Some(card) = &self.voice_install {
            card.update(cx, |card, cx| {
                card.set_active(self.visible && self.page == SettingsPage::Voice, cx);
            });
        }
        if let Some(view) = &self.learned {
            let active = self.visible && self.page == SettingsPage::Learned;
            view.update(cx, |view, cx| view.set_active(active, cx));
        }
    }

    fn settings_back_button(&self, compact: bool, cx: &mut Context<Self>) -> HullRow {
        let theme = cx.hull_theme();
        HullRow::new("settings-back")
            .track_focus(&self.back_focus)
            .focusable()
            .items_center()
            .gap(px(SIDEBAR_STATUS_GAP))
            .h(px(SIDEBAR_NAV_ROW_HEIGHT))
            .px(px(SIDEBAR_ROW_PAD_X))
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(BODY_SIZE))
            .font_weight(gpui::FontWeight::NORMAL)
            .text_color(theme.text_faint)
            .when(!compact, |row| {
                row.relative().top(px(BACK_BUTTON_TOP_SHIFT))
            })
            .accessibility_label("Back to Hull")
            .child(
                Icon::new(IconName::ArrowLeft)
                    .size(px(INLINE_ICON_SIZE))
                    .text_color(theme.text_faint),
            )
            .child("Back to Hull")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::ReturnToContext)))
    }

    pub(crate) fn render_sidebar(
        &mut self,
        width: f32,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let surface = crate::sidebar::sidebar_surface(compact, cx);
        let back = self.settings_back_button(compact, cx);
        // Compact keeps its own rhythm; the wide sidebar follows FigCraft: back, heading and nav rows 20 pt apart.
        let (top, gap, heading_top, heading_bottom, nav_top) = if compact {
            (
                spacing::SM + spacing::XS,
                spacing::XS,
                spacing::XS,
                spacing::XS,
                spacing::XXS + 3.0,
            )
        } else {
            (spacing::SM, 0.0, 25.0, 0.0, 16.0)
        };
        let items = SettingsPage::ALL
            .into_iter()
            .zip(self.nav_focus.clone())
            .map(|(page, focus)| self.nav_row(page, &focus, cx));
        div()
            .debug_selector(|| "settings-sidebar".to_owned())
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(gap))
            .pt(px(top))
            .bg(surface)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .debug_selector(|| "settings-back".to_owned())
                    .w_full()
                    .px(px(SIDEBAR_ROW_INSET))
                    .child(back),
            )
            .child(
                div()
                    .px(px(SIDEBAR_ROW_PAD_X))
                    .pt(px(heading_top))
                    .pb(px(heading_bottom))
                    .text_size(px(SETTINGS_NAV_TITLE_SIZE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child("Settings"),
            )
            .child(
                div()
                    .id("settings-sidebar-pages")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.nav_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XXS))
                    .pt(px(nav_top))
                    .children(items),
            )
            .child(self.render_setup_actions(cx))
            .into_any_element()
    }

    fn nav_row(
        &self,
        page: SettingsPage,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.hull_theme();
        let row = HullRow::new(format!("settings-nav-{}", page.label()))
            .selected(self.page == page)
            .track_focus(focus)
            .focusable()
            .items_center()
            .gap(px(SIDEBAR_STATUS_GAP))
            .h(px(SIDEBAR_NAV_ROW_HEIGHT))
            .px(px(SIDEBAR_ROW_PAD_X))
            .rounded(px(CONTROL_RADIUS))
            .text_size(px(BODY_SIZE))
            .text_color(theme.text)
            .accessibility_label(if self.page == page {
                // Native accessibility adapters do not expose "selected" on a button, so say it.
                format!("{}, current page", page.label())
            } else {
                page.label().to_owned()
            })
            .when(page == SettingsPage::Tools, |row| {
                row.child(
                    gpui::svg()
                        .path("seat/hammer.svg")
                        .size(px(INLINE_ICON_SIZE))
                        .text_color(theme.text_faint),
                )
            })
            .when(page != SettingsPage::Tools, |row| {
                row.child(
                    page.icon()
                        .size(px(INLINE_ICON_SIZE))
                        .text_color(theme.text_faint),
                )
            })
            .child(page.label())
            .on_click(cx.listener(move |this, _, window, cx| {
                if page == SettingsPage::Learned {
                    this.show_learned(window, cx);
                } else {
                    this.select_page(page, cx);
                }
                cx.emit(SettingsEvent::PageSelected);
            }));
        div()
            .debug_selector(|| format!("settings-nav-{}", page.label()))
            .w_full()
            .px(px(SIDEBAR_ROW_INSET))
            .child(row)
            .into_any_element()
    }

    /// Up/Down (and Left/Right in the row layout) move between the page entries while one has focus.
    pub(crate) fn handle_nav_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let forward = match event.keystroke.key.as_str() {
            "down" | "right" => true,
            "up" | "left" => false,
            _ => return false,
        };
        if !self
            .nav_focus
            .iter()
            .any(|handle| handle.is_focused(window))
        {
            return false;
        }
        self.focus_nav_neighbour(forward, window, cx);
        true
    }

    fn focus_nav_neighbour(&self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let handles: Vec<&FocusHandle> = self.nav_focus.iter().collect();
        let Some(current) = handles.iter().position(|handle| handle.is_focused(window)) else {
            return;
        };
        let next = if forward {
            (current + 1).min(handles.len() - 1)
        } else {
            current.saturating_sub(1)
        };
        if let Some(handle) = handles.get(next) {
            window.focus(handle, cx);
        }
    }
}
