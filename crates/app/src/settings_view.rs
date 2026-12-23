use gpui::{
    Context, FocusHandle, InteractiveElement, Render, Subscription, Window, actions, div,
    prelude::*, px,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_kit::TestSupportExt as _;

use crate::components::settings_section;
use crate::theme::ActiveHullTheme as _;
use crate::{
    keymap::{self, ActionId},
    theme::{BODY_SIZE, META_SIZE, spacing},
};
use std::collections::HashMap;

const FOOTER_BOTTOM_INSET: f32 = 43.0;

actions!(
    hull_settings,
    [FocusNextSettingsControl, FocusPreviousSettingsControl]
);

pub(crate) fn tab_bindings() -> [gpui::KeyBinding; 8] {
    [
        gpui::KeyBinding::new("tab", FocusNextSettingsControl, Some("Settings")),
        gpui::KeyBinding::new("shift-tab", FocusPreviousSettingsControl, Some("Settings")),
        gpui::KeyBinding::new("tab", FocusNextSettingsControl, Some("Settings > Input")),
        gpui::KeyBinding::new(
            "shift-tab",
            FocusPreviousSettingsControl,
            Some("Settings > Input"),
        ),
        gpui::KeyBinding::new("tab", FocusNextSettingsControl, Some("Learned")),
        gpui::KeyBinding::new("shift-tab", FocusPreviousSettingsControl, Some("Learned")),
        gpui::KeyBinding::new("tab", FocusNextSettingsControl, Some("Learned > Input")),
        gpui::KeyBinding::new(
            "shift-tab",
            FocusPreviousSettingsControl,
            Some("Learned > Input"),
        ),
    ]
}

pub(crate) const SHORTCUT_ROW_HEIGHT: f32 = 44.0;

mod appearance;
mod hooks;
mod instructions;
mod mcp;
mod navigation;
mod pages;
mod providers;
mod setup_transfer;
mod shortcuts_input;
mod shortcuts_render;
mod skills;
mod tools;
#[cfg(feature = "voice")]
mod voice_install;

pub(crate) use pages::SettingsPage;

pub(super) fn safe_path_text(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .chars()
        .filter(|character| is_safe_display_character(*character))
        .collect()
}

fn is_safe_display_character(character: char) -> bool {
    !crate::format::is_control_or_bidi(character)
        && !matches!(
            character as u32,
            0x200b..=0x200d | 0x2060..=0x2065 | 0xfeff
        )
}

/// Width of the Settings page column in the approved frames (FigCraft page 03).
const SETTINGS_COLUMN_WIDTH: f32 = 700.0;
const SETTINGS_COLUMN_FRAME_WIDTH: f32 = 728.0;
/// Space from the titlebar to the page title in the approved frames (title top at y 84 under a 38px bar).
const SETTINGS_PAGE_TOP: f32 = 46.0;

pub(crate) enum SettingsEvent {
    RetryRuntime,
    ProviderChanged,
    ProviderCredentialsChanged,
    ReturnToContext,
    PageSelected,
    AppearanceChanged(Option<gpui::WindowAppearance>),
    ContrastChanged(bool),
}

impl gpui::EventEmitter<SettingsEvent> for SettingsView {}

pub(crate) struct SettingsView {
    filter: gpui::Entity<InputState>,
    filter_focus_request: Option<tokio_util::sync::CancellationToken>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    chip_focus: HashMap<ActionId, FocusHandle>,
    chip_was_focused: HashMap<ActionId, std::rc::Rc<std::cell::Cell<bool>>>,
    _focus_out: Subscription,
    recording: Option<ActionId>,
    selected: Option<ActionId>,
    /// A message and the shortcut row it is about; `None` means it concerns the page, not a row.
    notice: Option<(Option<ActionId>, String)>,
    shortcut_save_failure: Option<std::rc::Rc<shortcuts_input::ShortcutSaveFailure>>,
    keymap_error_shown: bool,
    provider_profiles: providers::ProviderProfiles,
    window_handle: gpui::AnyWindowHandle,
    runtime_starting: bool,
    runtime_data: Option<crate::runtime_data::RuntimeHostData>,
    #[cfg(feature = "offscreen-capture")]
    captured_siwc_models: bool,
    learned: Option<gpui::Entity<crate::user_model_view::UserModelView>>,
    instructions: gpui::Entity<instructions::InstructionsView>,
    skills: Option<gpui::Entity<skills::SkillsView>>,
    mcp: gpui::Entity<mcp::McpSettingsView>,
    selected_project: Option<hull_core::ProjectId>,
    selected_project_name: Option<String>,
    hooks: Option<Result<hull_runtime::ProjectHooks, String>>,
    hooks_task: Option<gpui::Task<()>>,
    /// An export or import in progress; the sidebar's setup actions wait for it.
    setup_task: Option<gpui::Task<()>>,
    setup_review: Option<setup_transfer::SetupReview>,
    builtin_tools: Option<Vec<hull_runtime::BuiltinTool>>,
    builtin_tools_failed: Option<std::rc::Rc<std::cell::Cell<bool>>>,
    builtin_tools_task: Option<gpui::Task<()>>,
    web_search_keys: Vec<tools::WebSearchRow>,
    web_search_task: Option<gpui::Task<()>>,
    web_search_loaded: bool,
    #[cfg(feature = "voice")]
    voice_install: Option<gpui::Entity<voice_install::VoiceInstall>>,
    scroll: gpui::ScrollHandle,
    page: SettingsPage,
    visible: bool,
    appearance: Option<gpui::WindowAppearance>,
    appearance_failure: Option<std::rc::Rc<std::cell::Cell<bool>>>,
    /// The app icon choices are one Tab stop; arrows move within them.
    app_icon_focus: FocusHandle,
    nav_focus: Vec<FocusHandle>,
    back_focus: FocusHandle,
    nav_scroll: gpui::ScrollHandle,
}

impl SettingsView {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_handle = window.window_handle();
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter by action or key"));
        cx.subscribe(&filter, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
                cx.notify();
            }
        })
        .detach();
        let code_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Paste the code or address from the browser")
        });
        cx.subscribe_in(&code_input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some(index) = this.provider_profiles.waiting_claude_row()
            {
                this.provider_profiles
                    .submit_sign_in_code(index, window, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        let chip_focus = keymap::ACTION_BINDINGS
            .iter()
            .map(|binding| (binding.id, cx.focus_handle()))
            .collect();
        let focus_out = cx.on_focus_out(&focus, window, |this, _, _, cx| {
            if this.recording.take().is_some() {
                cx.notify();
            }
        });
        let scroll = gpui::ScrollHandle::new();
        let mut provider_profiles = providers::ProviderProfiles::default();
        provider_profiles.scroll = scroll.clone();
        provider_profiles.code_input = Some(code_input);
        let nav_focus = SettingsPage::ALL
            .iter()
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        Self {
            filter,
            filter_focus_request: None,
            focus,
            list_focus: cx.focus_handle().tab_stop(true),
            chip_focus,
            chip_was_focused: keymap::ACTION_BINDINGS
                .iter()
                .map(|binding| (binding.id, std::rc::Rc::default()))
                .collect(),
            _focus_out: focus_out,
            recording: None,
            selected: None,
            notice: None,
            shortcut_save_failure: None,
            keymap_error_shown: false,
            provider_profiles,
            window_handle,
            runtime_starting: false,
            runtime_data: None,
            #[cfg(feature = "offscreen-capture")]
            captured_siwc_models: false,
            learned: None,
            instructions: cx.new(|cx| instructions::InstructionsView::new(window, cx)),
            skills: Some(cx.new(|cx| {
                let mut view = skills::SkillsView::new(None, None, window, cx);
                view.scroll = scroll.clone();
                view
            })),
            mcp: cx.new(|cx| mcp::McpSettingsView::new(None, false, window, cx)),
            selected_project: None,
            selected_project_name: None,
            hooks: None,
            hooks_task: None,
            setup_task: None,
            setup_review: None,
            builtin_tools: None,
            builtin_tools_failed: None,
            builtin_tools_task: None,
            web_search_keys: tools::web_search_rows(window, cx),
            web_search_task: None,
            web_search_loaded: false,
            #[cfg(feature = "voice")]
            voice_install: None,
            scroll,
            page: SettingsPage::Providers,
            visible: false,
            appearance: None,
            appearance_failure: None,
            app_icon_focus: cx.focus_handle().tab_stop(true),
            nav_focus,
            back_focus: cx.focus_handle().tab_stop(true),
            nav_scroll: gpui::ScrollHandle::new(),
        }
    }

    pub(crate) fn add_mcp_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mcp.update(cx, |mcp, cx| mcp.open_editor(window, cx));
    }

    pub(crate) fn set_appearance(
        &mut self,
        appearance: Option<gpui::WindowAppearance>,
        cx: &mut Context<Self>,
    ) {
        self.appearance = appearance;
        cx.notify();
    }

    pub(crate) fn set_runtime_state(
        &mut self,
        data: Option<crate::runtime_data::RuntimeHostData>,
        runtime_starting: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime_starting = runtime_starting;
        let same_host = self
            .runtime_data
            .as_ref()
            .zip(data.as_ref())
            .is_some_and(|(current, next)| current.same_host(next));
        if !same_host {
            self.builtin_tools_task.take();
            self.builtin_tools = None;
            self.builtin_tools_failed = None;
            self.web_search_task.take();
            self.web_search_loaded = false;
        }
        self.runtime_data = data.clone();
        let mcp_data = data.clone();
        self.mcp.update(cx, |view, cx| {
            view.set_context(mcp_data, runtime_starting, cx)
        });
        #[cfg(feature = "voice")]
        if self.voice_install.is_none()
            && let Some(data) = &data
            && let Some(dir) = data.data_dir()
        {
            let (root, executor) = (dir.join("artifacts"), data.executor());
            let window = self.window_handle;
            let active = self.visible && self.page == SettingsPage::Voice;
            self.voice_install = Some(cx.new(|cx| {
                let mut card = voice_install::VoiceInstall::new(root, executor, window, cx);
                card.set_active(active, cx);
                card
            }));
        }
        if let Some(data) = data.clone() {
            if let Some(view) = &self.skills {
                view.update(cx, |view, cx| {
                    view.set_context(Some(data.clone()), self.selected_project, cx)
                });
            }
        } else {
            if let Some(view) = &self.skills {
                view.update(cx, |view, cx| {
                    view.set_context(None, self.selected_project, cx)
                });
            }
        }
        match (data, &self.learned) {
            (Some(data), Some(view)) => view.update(cx, |view, cx| view.set_data(data, cx)),
            (Some(data), None) => {
                let scroll = self.scroll.clone();
                self.learned = Some(cx.new(|cx| {
                    let mut view =
                        crate::user_model_view::UserModelView::new(data, self.window_handle, cx);
                    view.scroll = scroll;
                    view
                }));
                self.sync_learned_active(cx);
            }
            (None, _) => self.learned = None,
        }
        self.reload_hooks(cx);
        self.load_active_page_data(cx);
        cx.notify();
    }

    pub(super) fn load_active_page_data(&mut self, cx: &mut Context<Self>) {
        match self.page {
            SettingsPage::Tools => {
                self.refresh_web_search_status(cx);
                if self.builtin_tools_failed.is_none() {
                    self.load_builtin_tools(cx);
                }
            }
            SettingsPage::Instructions => {
                let data = self.runtime_data.clone();
                self.instructions
                    .update(cx, |view, cx| view.set_data(data, cx));
            }
            SettingsPage::Providers => self
                .provider_profiles
                .set_data(self.runtime_data.clone(), cx),
            _ => {}
        }
    }

    /// Keyboard focus moves to the sidebar entry of the page being shown, so Up and Down work as soon
    /// as Settings opens. Synchronous: a deferred focus would wait for a frame the window may not run.
    pub(crate) fn focus_page_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = SettingsPage::ALL.iter().position(|page| *page == self.page);
        if let Some(handle) = index.and_then(|index| self.nav_focus.get(index)) {
            handle.focus(window, cx);
        }
    }

    /// Includes page rows rendered beside the main Settings focus scope.
    pub(crate) fn contains_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        self.focus.contains_focused(window, cx)
            || self.nav_focus.iter().any(|focus| focus.is_focused(window))
            || self.back_focus.is_focused(window)
    }

    pub(crate) fn show_learned(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.select_page(SettingsPage::Learned, cx);
        cx.on_next_frame(window, |this, window, cx| {
            if let Some(view) = &this.learned {
                view.update(cx, |view, cx| view.focus_scope(window, cx));
            }
        });
    }

    pub(super) fn retry_runtime(&mut self, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::RetryRuntime);
    }

    pub(crate) fn set_project_context(
        &mut self,
        project: Option<(hull_core::ProjectId, String)>,
        cx: &mut Context<Self>,
    ) {
        let (project, name) = project.unzip();
        self.selected_project_name = name;
        if self.selected_project != project {
            self.selected_project = project;
            self.hooks = None;
            if let Some(skills) = &self.skills {
                skills.update(cx, |skills, cx| skills.set_project(project, cx));
            }
            // Hooks are the project-scoped Settings data. Reload the active page immediately
            // rather than waiting for an unrelated Runtime update after the project changes.
            self.reload_hooks(cx);
            cx.notify();
        }
    }
}

impl SettingsView {
    fn render_learned(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        settings_section(
            "What Hull has learned",
            "A global profile learned from your answers and overrides.",
            None,
            self.learned.as_ref().map_or_else(
                || {
                    if self.runtime_starting {
                        crate::components::loading_status(
                            "learned-profile-starting",
                            "Loading profile…",
                            cx,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .child("Connect Hull to see what it has learned.")
                            .into_any_element()
                    }
                },
                |view| {
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(view.clone())
                        .into_any_element()
                },
            ),
            cx,
        )
        .id("settings-learned-section")
        .flex_1()
        .flex()
        .flex_col()
        .into_any_element()
    }

    fn render_page_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match self.page {
            SettingsPage::Providers => div()
                .w_full()
                .child(
                    self.provider_profiles
                        .render(self.runtime_starting, window, cx),
                )
                .into_any_element(),
            SettingsPage::Appearance => self.render_appearance(window, cx).into_any_element(),
            SettingsPage::Learned => self.render_learned(cx),
            SettingsPage::Instructions => self.instructions.clone().into_any_element(),
            SettingsPage::Skills => self.skills.as_ref().map_or_else(
                || {
                    div()
                        .child("Connect Hull to manage skills.")
                        .into_any_element()
                },
                |skills| skills.clone().into_any_element(),
            ),
            SettingsPage::Mcp => self.mcp.clone().into_any_element(),
            SettingsPage::Hooks => self.render_hooks(cx),
            SettingsPage::Tools => self.render_tools(window, cx),
            SettingsPage::Shortcuts => self.render_shortcuts(window, cx),
            SettingsPage::Voice => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(spacing::MD))
                .child(self.render_voice_section(cx))
                .when_some(self.notice.clone(), |page, (id, text)| {
                    page.child(shortcuts_render::render_shortcut_notice(id, text, cx))
                })
                .into_any_element(),
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "offscreen-capture")]
        self.capture_siwc_models(window, cx);
        let theme = cx.hull_theme();
        let bottom_padding = px(spacing::XL);
        let is_mcp_page = matches!(self.page, SettingsPage::Mcp);
        let page_body = self.render_page_body(window, cx);
        div()
            .id("settings-shortcuts-page")
            .debug_selector(|| "settings-page-scroll".to_owned())
            .key_context("Settings")
            .on_action(
                cx.listener(|this, _: &FocusNextSettingsControl, window, cx| {
                    this.move_settings_focus(false, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &FocusPreviousSettingsControl, window, cx| {
                    this.move_settings_focus(true, window, cx);
                }),
            )
            .when(is_mcp_page, |page| {
                page.role(gpui::Role::Group).aria_label("MCP settings")
            })
            .test_support()
            .track_focus(&self.focus)
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(theme.bg)
            .text_color(theme.text)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.key_down(event, window, cx);
            }))
            .child(
                div()
                    .max_w(px(SETTINGS_COLUMN_FRAME_WIDTH + 2.0 * spacing::LG))
                    .mx_auto()
                    .w_full()
                    .px(px(spacing::LG))
                    .pt(px(SETTINGS_PAGE_TOP))
                    .pb(bottom_padding)
                    .when(self.page == SettingsPage::Learned, |page| {
                        page.pb(bottom_padding.max(px(FOOTER_BOTTOM_INSET)))
                    })
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .when(self.page == SettingsPage::Learned, |page| page.min_h_full())
                    .child(
                        div()
                            .w_full()
                            .max_w(px(SETTINGS_COLUMN_WIDTH))
                            .when(self.page == SettingsPage::Learned, |body| {
                                body.flex_1().flex().flex_col()
                            })
                            .child(page_body),
                    ),
            )
    }
}

fn render_voice_preference(cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    let enabled = cx
        .try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.hold_to_talk);
    let weak = cx.entity().downgrade();
    crate::components::outlined_surface(div().id("hold-to-talk-setting"), theme)
        .w_full()
        .p(px(spacing::MD + spacing::XXS))
        .min_h(px(102.))
        .flex()
        .items_start()
        .gap(px(spacing::MD))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Hold to talk"),
                )
                .child(
                    div()
                        .mt(px(spacing::XXS))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Hold the Dictate key or button to talk, release to insert."),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Tap still toggles dictation."),
                ),
        )
        .child(
            crate::components::toggle("hold-to-talk-switch", enabled, false, cx)
                .accessibility_label("Hold to talk")
                .on_change(move |checked, _, _, cx| {
                    // The view or window may already be closed.
                    weak.update(cx, |view, cx| {
                        let result = cx
                            .global_mut::<crate::voice_preferences::VoicePreferences>()
                            .set_hold_to_talk(checked);
                        view.notice = result
                            .err()
                            .map(|error| (None, format!("Could not save Hold to talk: {error}")));
                        cx.notify();
                    })
                    .ok();
                }),
        )
        .rounded(px(crate::theme::CONTROL_RADIUS))
}

fn render_busy_message_preference(cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    let enabled = cx
        .try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.steer_busy_messages);
    let weak = cx.entity().downgrade();
    crate::components::outlined_surface(div().id("steer-busy-messages-setting"), theme)
        .w_full()
        .p(px(spacing::MD + spacing::XXS))
        .min_h(px(102.))
        .flex()
        .items_start()
        .gap(px(spacing::MD))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(spacing::XXS))
                .line_height(px(crate::theme::BODY_LINE_HEIGHT))
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("Steer messages to busy seats"),
                )
                .child(
                    div()
                        .mt(px(spacing::XXS))
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("Send at the next model call. Turn off to queue a separate turn."),
                )
                .child(
                    div()
                        .text_size(px(BODY_SIZE))
                        .text_color(theme.text_muted)
                        .child("⌘↩ sends once with the other choice."),
                ),
        )
        .child(
            crate::components::toggle("steer-busy-messages-switch", enabled, false, cx)
                .accessibility_label("Steer messages to busy seats")
                .on_change(move |checked, _, _, cx| {
                    weak.update(cx, |view, cx| {
                        let result = cx
                            .global_mut::<crate::voice_preferences::VoicePreferences>()
                            .set_steer_busy_messages(checked);
                        view.notice = result.err().map(|error| {
                            (None, format!("Could not save busy-seat delivery: {error}"))
                        });
                        cx.notify();
                    })
                    .ok();
                }),
        )
        .rounded(px(crate::theme::CONTROL_RADIUS))
}

impl SettingsView {
    fn render_voice_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XL + spacing::SM + spacing::XXXS))
            .child(render_busy_message_preference(cx))
            .child(render_voice_preference(cx));
        #[cfg(feature = "voice")]
        let content = content.when_some(self.voice_install.clone(), |content, card| {
            content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::XS))
                    .child(
                        div()
                            .text_size(px(crate::theme::TITLE_SIZE))
                            .line_height(px(crate::theme::RELAXED_LINE_HEIGHT))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Voice model"),
                    )
                    .child(
                        div()
                            .mt(px(spacing::XXXS))
                            .text_size(px(META_SIZE))
                            .line_height(px(crate::theme::SETTINGS_ROW_META_LINE_HEIGHT))
                            .text_color(theme.text_muted)
                            .child("Audio stays on this Mac. Download only when you choose."),
                    )
                    .child(div().mt(px(spacing::SM)).child(card))
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Parakeet TDT 0.6B v3 int8 by NVIDIA · CC BY 4.0."),
                    ),
            )
        });
        settings_section(
            "Input",
            "Choose how to send messages and start dictation.",
            None,
            content,
            cx,
        )
    }
}
