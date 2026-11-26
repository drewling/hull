use gpui::{
    Context, FocusHandle, InteractiveElement, Render, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    input::{InputEvent, InputState},
    switch::Switch,
};
use gpui_kit::TestSupportExt as _;

use crate::components::settings_section;
use crate::theme::ActiveHullTheme as _;
use crate::{
    keymap::{self, ActionId},
    theme::{BODY_SIZE, META_SIZE, NARROW_WINDOW_BREAKPOINT, learned_layout, spacing},
};
use std::collections::HashMap;

pub(crate) const SHORTCUT_ROW_HEIGHT: f32 = 44.0;

mod appearance;
mod mcp;
mod navigation;
mod pages;
mod providers;
mod shortcuts_input;
mod shortcuts_render;
mod skills;
mod tools;
#[cfg(feature = "voice")]
mod voice_install;

pub(crate) use pages::SettingsPage;

/// Width of the Settings page column in the approved frames (FigCraft page 03).
const SETTINGS_COLUMN_WIDTH: f32 = 700.0;
/// Space from the titlebar to the page title in the approved frames (title top at y 84 under a 38px bar).
const SETTINGS_PAGE_TOP: f32 = 46.0;

pub(crate) enum SettingsEvent {
    RetryRuntime,
    ProviderChanged,
    ReturnToContext,
    AppearanceChanged(Option<gpui::WindowAppearance>),
    ContrastChanged(bool),
}

impl gpui::EventEmitter<SettingsEvent> for SettingsView {}

pub(crate) struct SettingsView {
    filter: gpui::Entity<InputState>,
    focus: FocusHandle,
    list_focus: FocusHandle,
    chip_focus: HashMap<ActionId, FocusHandle>,
    _focus_out: Subscription,
    recording: Option<ActionId>,
    selected: Option<ActionId>,
    /// A message and the shortcut row it is about; `None` means it concerns the page, not a row.
    notice: Option<(Option<ActionId>, String)>,
    provider_profiles: providers::ProviderProfiles,
    window_handle: gpui::AnyWindowHandle,
    runtime_starting: bool,
    runtime_data: Option<crate::runtime_data::RuntimeHostData>,
    learned: Option<gpui::Entity<crate::user_model_view::UserModelView>>,
    skills: Option<gpui::Entity<skills::SkillsView>>,
    mcp: gpui::Entity<mcp::McpSettingsView>,
    selected_project: Option<hull_core::ProjectId>,
    builtin_tools: Vec<String>,
    builtin_tools_task: Option<gpui::Task<()>>,
    #[cfg(feature = "voice")]
    voice_install: Option<gpui::Entity<voice_install::VoiceInstall>>,
    scroll: gpui::ScrollHandle,
    page: SettingsPage,
    appearance: Option<gpui::WindowAppearance>,
    inline_nav: bool,
    nav_focus: Vec<FocusHandle>,
    back_focus: FocusHandle,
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
        let nav_focus = SettingsPage::ALL
            .iter()
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        Self {
            filter,
            focus,
            list_focus: cx.focus_handle().tab_stop(true),
            chip_focus,
            _focus_out: focus_out,
            recording: None,
            selected: None,
            notice: None,
            provider_profiles: providers::ProviderProfiles::default(),
            window_handle,
            runtime_starting: false,
            runtime_data: None,
            learned: None,
            skills: Some(cx.new(|cx| skills::SkillsView::new(None, None, window, cx))),
            mcp: cx.new(|cx| mcp::McpSettingsView::new(None, None, false, window, cx)),
            selected_project: None,
            builtin_tools: Vec::new(),
            builtin_tools_task: None,
            #[cfg(feature = "voice")]
            voice_install: None,
            scroll,
            page: SettingsPage::Providers,
            appearance: None,
            inline_nav: false,
            nav_focus,
            back_focus: cx.focus_handle().tab_stop(true),
        }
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
        self.runtime_data = data.clone();
        self.builtin_tools_task.take();
        self.builtin_tools.clear();
        if let Some(host) = data.clone() {
            self.builtin_tools_task = Some(cx.spawn(async move |this, cx| {
                let result = host.builtin_tool_names().await;
                this.update(cx, |view, cx| {
                    view.builtin_tools_task = None;
                    match result {
                        Ok(names) => view.builtin_tools = names,
                        Err(error) => tracing::warn!(%error, "built-in tools unavailable"),
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
        let mcp_data = data.clone();
        let project = self.selected_project;
        self.mcp.update(cx, |view, cx| {
            view.set_context(mcp_data, project, runtime_starting, cx)
        });
        self.provider_profiles.set_data(data.clone(), cx);
        #[cfg(feature = "voice")]
        if self.voice_install.is_none()
            && let Some(data) = &data
            && let Some(dir) = data.data_dir()
        {
            let (root, executor) = (dir.join("artifacts"), data.executor());
            self.voice_install =
                Some(cx.new(|cx| voice_install::VoiceInstall::new(root, executor, cx)));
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
                self.learned = Some(cx.new(|cx| {
                    crate::user_model_view::UserModelView::new(data, self.window_handle, cx)
                }));
            }
            (None, _) => self.learned = None,
        }
        cx.notify();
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
        project: Option<hull_core::ProjectId>,
        cx: &mut Context<Self>,
    ) {
        if self.selected_project != project {
            self.selected_project = project;
            if let Some(skills) = &self.skills {
                skills.update(cx, |skills, cx| skills.set_project(project, cx));
            }
            let data = self.runtime_data.clone();
            let runtime_starting = self.runtime_starting;
            self.mcp.update(cx, |view, cx| {
                view.set_context(data, project, runtime_starting, cx)
            });
        }
    }
}

impl SettingsView {
    fn render_learned(&self, cx: &mut Context<Self>, wide_sidebar: bool) -> gpui::AnyElement {
        settings_section(
            div()
                .relative()
                .top(px(-learned_layout::HEADER_TITLE_TOP_SHIFT))
                .left(px(learned_layout::HEADER_TITLE_LEFT_SHIFT))
                .child("What Hull has learned"),
            div()
                .relative()
                .top(px(-learned_layout::HEADER_SUBTITLE_TOP_SHIFT))
                .child("A global profile learned from your answers and overrides."),
            None,
            self.learned.as_ref().map_or_else(
                || {
                    div()
                        .child(if self.runtime_starting {
                            "Loading profile…"
                        } else {
                            "Connect Hull to see what it has learned."
                        })
                        .into_any_element()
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
        .when(wide_sidebar, |section| {
            section.ml(px(-learned_layout::COLUMN_SHIFT))
        })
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
                .when(
                    !self.inline_nav && window.bounds().size.width >= px(NARROW_WINDOW_BREAKPOINT),
                    |page| {
                        page.relative()
                            .left(px(-crate::theme::SETTINGS_PROVIDER_COLUMN_SHIFT))
                    },
                )
                .child(self.provider_profiles.render(self.runtime_starting, cx))
                .into_any_element(),
            SettingsPage::Appearance => self.render_appearance(cx).into_any_element(),
            SettingsPage::Learned => self.render_learned(
                cx,
                !self.inline_nav && window.bounds().size.width >= px(NARROW_WINDOW_BREAKPOINT),
            ),
            SettingsPage::Skills => self.skills.as_ref().map_or_else(
                || {
                    div()
                        .child("Connect Hull to manage skills.")
                        .into_any_element()
                },
                |skills| skills.clone().into_any_element(),
            ),
            SettingsPage::Mcp => self.mcp.clone().into_any_element(),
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
        let theme = cx.hull_theme();
        let is_mcp_page = matches!(self.page, SettingsPage::Mcp);
        let page_body = self.render_page_body(window, cx);
        div()
            .id("settings-shortcuts-page")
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
                    .max_w(px(SETTINGS_COLUMN_WIDTH + 2.0 * spacing::LG))
                    .mx_auto()
                    .w_full()
                    .px(px(spacing::LG))
                    .pt(px(SETTINGS_PAGE_TOP))
                    .pb(px(spacing::XL))
                    .when(self.page == SettingsPage::Learned, |page| {
                        page.pb(px(learned_layout::FOOTER_BOTTOM_INSET))
                    })
                    .flex()
                    .flex_col()
                    .gap(px(spacing::MD))
                    .when(self.page == SettingsPage::Learned, |page| page.min_h_full())
                    .when(self.inline_nav, |page| page.child(self.inline_nav_row(cx)))
                    .child(page_body),
            )
    }
}

fn render_voice_preference(cx: &mut Context<SettingsView>) -> impl IntoElement {
    let theme = cx.hull_theme();
    let enabled = cx
        .try_global::<crate::voice_preferences::VoicePreferences>()
        .is_none_or(|preferences| preferences.hold_to_talk);
    let weak = cx.entity().downgrade();
    theme
        .list_row(
            div()
                .id("hold-to-talk-setting")
                .px(px(spacing::SM))
                .py(px(spacing::XS))
                .flex()
                .items_center()
                .gap(px(spacing::MD))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(spacing::XXXS))
                        .child(div().text_size(px(BODY_SIZE)).child("Hold to talk"))
                        .child(
                            div()
                                .text_size(px(META_SIZE))
                                .text_color(theme.text_muted)
                                .child("Hold the Dictate key or button to talk, release to insert. Tap still toggles dictation."),
                        ),
                )
                .child(
                    Switch::new("hold-to-talk-switch")
                        .accessibility_label("Hold to talk")
                        .checked(enabled)
                        .tab_stop(true)
                        .on_change(move |checked, _, cx| {
                            // The view or window may already be closed.
                            weak.update(cx, |view, cx| {
                                let result = cx
                                    .global_mut::<crate::voice_preferences::VoicePreferences>()
                                    .set_hold_to_talk(*checked);
                                view.notice = result.err().map(|error| {
                                    (None, format!("Could not save Hold to talk: {error}"))
                                });
                                cx.notify();
                            }).ok();
                        }),
                ),
            false,
        )
}

impl SettingsView {
    fn render_voice_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.hull_theme();
        let content = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(spacing::XL))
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
                            .text_size(px(BODY_SIZE))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Voice model"),
                    )
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Audio stays on this Mac. Download only when you choose."),
                    )
                    .child(card)
                    .child(
                        div()
                            .text_size(px(META_SIZE))
                            .text_color(theme.text_muted)
                            .child("Parakeet TDT 0.6B v3 int8 by NVIDIA · CC BY 4.0. Bird glyph: Lucide (ISC), not an NVIDIA logo."),
                    ),
            )
        });
        settings_section(
            "Voice",
            "Choose how dictation starts and manage the voice model.",
            None,
            content,
            cx,
        )
    }
}

#[cfg(test)]
mod accessibility_tests {
    /// A window tall enough for the whole Learned page (width, height).
    const TALL_WINDOW: (f32, f32) = (1280.0, 1000.0);

    use super::shortcuts_input::normalize_query;
    use super::shortcuts_render::ordered_shortcut_sections;
    use super::*;

    #[gpui::test]
    #[expect(
        clippy::too_many_lines,
        reason = "Checks forward and reverse focus across the complete Learned section."
    )]
    async fn learned_tab_order_reaches_actions_and_returns_to_switch(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (_root, store, _runtime, _executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        let answer = crate::runtime_data::test_support::create_routed_question(&data, &store);
        store.answer_decision(answer).unwrap();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view.set_inline_nav(true, cx);
            view
        });
        // The shared nav row must carry focus into Learned from the initial Providers page.
        window.simulate_resize(gpui::size(gpui::px(TALL_WINDOW.0), gpui::px(TALL_WINDOW.1)));
        window.update(|window, cx| {
            assert_eq!(settings.read(cx).page, SettingsPage::Providers);
            assert!(settings.read(cx).inline_nav);
            window.draw(cx).clear(cx);
        });
        let learned = window
            .debug_bounds("settings-nav-Learned")
            .expect("Learned settings entry");
        window.simulate_click(learned.center(), gpui::Modifiers::default());
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| items.iter().any(|item| item.label() == Some("Forget")),
        )
        .await;
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
        let assert_focus =
            |window: &mut gpui::VisualTestContext, label: &str| {
                window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    assert!(gpui_kit::base::test_support::snapshots(window).iter()
                    .any(|item| item.label() == Some(label) && item.focused() == Some(true)),
                    "expected focus on {label}");
                });
            };
        window.simulate_keystrokes("tab");
        assert_focus(window, "Learn from answers and overrides");
        window.simulate_keystrokes("tab");
        assert_focus(window, "Update now");
        let frame = |window: &mut gpui::VisualTestContext| {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        };
        // Tab order follows the page: switch, Update now, each Forget, then Reset. Reset opens its confirmation
        // while the Forget button is still drawn.
        window.simulate_keystrokes("tab tab space");
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| item.label() == Some("Confirm"))
                    && items.iter().any(|item| item.label() == Some("Forget"))
            },
        )
        .await;
        window.simulate_keystrokes("escape");
        frame(window);
        // Shift-Tab from Reset reaches the direct Forget action without activating it.
        window.simulate_keystrokes("shift-tab tab space");
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| {
                items.iter().any(|item| item.label() == Some("Confirm"))
                    && items.iter().any(|item| item.label() == Some("Forget"))
            },
        )
        .await;
        window.simulate_keystrokes("escape");
        frame(window);
        // Shift-Tab walks back to Update now and the switch.
        for _ in 0..6 {
            let on_update = window.update(|window, _| {
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("Update now") && item.focused() == Some(true))
            });
            if on_update {
                break;
            }
            window.simulate_keystrokes("shift-tab");
            frame(window);
        }
        assert_focus(window, "Update now");
        window.simulate_keystrokes("shift-tab");
        assert_focus(window, "Learn from answers and overrides");
        assert_eq!(store.user_profile().unwrap().evidence.len(), 1);
    }

    #[test]
    fn shortcut_filter_matches_space_separated_command_keys() {
        let shortcut = normalize_query("cmd-k");
        let query = normalize_query("cmd k");
        assert!(shortcut.contains(&query));
    }

    #[test]
    fn interleaved_shortcut_bindings_share_one_ordered_section() {
        let sections = ordered_shortcut_sections();
        let section_names = sections
            .iter()
            .map(|(section, _)| *section)
            .collect::<Vec<_>>();
        assert_eq!(
            section_names,
            vec![
                "General",
                "Work",
                "Composer",
                "Inbox",
                "Navigation",
                "Chat",
                "Project Home"
            ]
        );

        let work = sections
            .iter()
            .find(|(section, _)| *section == "Work")
            .expect("Work section exists");
        assert_eq!(
            work.1.iter().map(|binding| binding.id).collect::<Vec<_>>(),
            vec![ActionId::NewWork]
        );

        let project_home = sections
            .iter()
            .find(|(section, _)| *section == "Project Home")
            .expect("Project Home section exists");
        assert_eq!(
            project_home
                .1
                .iter()
                .map(|binding| binding.id)
                .collect::<Vec<_>>(),
            vec![
                ActionId::NextProjectHomeRow,
                ActionId::PreviousProjectHomeRow,
                ActionId::OpenProjectHomeRow
            ]
        );
    }

    #[gpui::test]
    async fn selecting_a_settings_page_shows_only_that_page(test_cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
            cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
                root.path(),
            )));
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|_, cx| settings.update(cx, |view, cx| view.set_inline_nav(true, cx)));
        let has = |label: &'static str| {
            move |items: &[gpui_kit::base::test_support::ElementSnapshot]| {
                items.iter().any(|item| item.label() == Some(label))
            }
        };
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            has("Reconnect"),
        )
        .await;
        // The narrow layout is one row of entries, side by side.
        let entries = [
            window.debug_bounds("settings-nav-Providers"),
            window.debug_bounds("settings-nav-Learned"),
            window.debug_bounds("settings-nav-Shortcuts"),
            window.debug_bounds("settings-nav-Voice"),
        ]
        .map(|bounds| bounds.expect("entry is laid out"));
        for pair in entries.windows(2) {
            assert_eq!(pair[0].top(), pair[1].top(), "entries share one row");
            assert!(
                pair[1].left() >= pair[0].right(),
                "entries sit side by side"
            );
        }
        let voice = window.debug_bounds("settings-nav-Voice").unwrap();
        window.simulate_click(voice.center(), gpui::Modifiers::default());
        // Providers' Reconnect action disappears once the Voice page replaces it.
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            |items| !has("Reconnect")(items),
        )
        .await;
        let mcp = window
            .debug_bounds("settings-nav-MCP")
            .expect("MCP entry is laid out");
        window.simulate_click(mcp.center(), gpui::Modifiers::default());
        crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(5),
            has("MCP settings"),
        )
        .await;
    }

    #[gpui::test]
    async fn back_to_hull_asks_the_shell_to_leave_settings(test_cx: &mut gpui::TestAppContext) {
        struct Host(gpui::Entity<SettingsView>);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let sidebar = self.0.update(cx, |view, cx| view.render_sidebar(248., cx));
                div().size_full().child(sidebar)
            }
        }
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let returned = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = returned.clone();
        let (_host, window) = test_cx.add_window_view(move |window, cx| {
            let settings = cx.new(|cx| SettingsView::new(window, cx));
            cx.subscribe(&settings, move |_, _, event: &SettingsEvent, _| {
                seen.set(matches!(event, SettingsEvent::ReturnToContext));
            })
            .detach();
            Host(settings)
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let back = window.debug_bounds("settings-back").unwrap();
        window.simulate_click(back.center(), gpui::Modifiers::default());
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(returned.get());
    }

    #[gpui::test]
    async fn arrow_keys_move_between_settings_pages(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.set_inline_nav(true, cx);
                window.focus(&view.nav_focus[0], cx);
            });
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("down down up");
        window.update(|window, cx| {
            let focused = settings
                .read(cx)
                .nav_focus
                .iter()
                .position(|handle| handle.is_focused(window));
            assert_eq!(
                focused,
                Some(1),
                "Providers, down, down, up lands on Learned"
            );
        });
    }

    #[gpui::test]
    async fn find_from_another_page_opens_the_shortcuts_filter(test_cx: &mut gpui::TestAppContext) {
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Voice, cx);
                view.focus_filter(window, cx);
            });
        });
        for _ in 0..3 {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
        window.update(|window, cx| {
            let (page, focused) = settings.update(cx, |view, cx| {
                (view.page, view.filter_has_focus(window, cx))
            });
            assert_eq!(page, SettingsPage::Shortcuts);
            assert!(focused);
        });
    }

    #[gpui::test]
    async fn a_filter_with_no_match_says_so_to_assistive_technology(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let keymap_dir = tempfile::tempdir().expect("temporary keymap directory");
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::with_path(
                keymap_dir.path().join("keymap.json"),
            ));
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Shortcuts, cx);
                view.filter
                    .update(cx, |input, cx| input.set_value("zzzz", window, cx));
            });
        });
        for _ in 0..3 {
            window.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
        }
        window.update(|window, _| {
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some("No shortcuts match “zzzz”.")),
                "the no-match message is in the accessibility tree"
            );
        });
    }

    #[gpui::test]
    async fn a_failed_voice_preference_save_is_shown_on_the_voice_page(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Voice, cx);
                view.notice = Some((None, "Could not save Hold to talk: disk full".to_owned()));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(window.debug_bounds("settings-notice").is_some());
    }

    #[gpui::test]
    async fn a_shortcut_refusal_shows_in_its_row_and_on_the_page_only_when_the_row_is_hidden(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Shortcuts, cx);
                view.notice = Some((
                    Some(ActionId::OpenCommandPalette),
                    "Already used by Open lead chat".to_owned(),
                ));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            window.debug_bounds("settings-notice").is_none(),
            "the row is visible, so the message lives in the row only"
        );
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.filter
                    .update(cx, |filter, cx| filter.set_value("zzzzzq", window, cx));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            window.debug_bounds("settings-notice").is_some(),
            "the filter hid the row, so the page shows the message"
        );
    }

    #[gpui::test]
    async fn a_page_wide_shortcut_error_is_not_pinned_to_any_row(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::default());
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Shortcuts, cx);
                // The restore-defaults and open-keymap-file errors are about the page, not a row.
                view.notice = Some((None, "Could not save keymap: disk full".to_owned()));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        assert!(
            window.debug_bounds("settings-notice").is_some(),
            "a page-wide message shows on the page even while every row is visible"
        );
    }

    #[gpui::test]
    async fn a_row_matched_by_add_shortcut_is_navigable_and_keeps_one_notice(
        test_cx: &mut gpui::TestAppContext,
    ) {
        // The keymap writes to disk on every change, so this state lives in a temporary directory that
        // outlives the test body and never touches the real user keymap.
        let keymap_dir = tempfile::tempdir().expect("temporary keymap directory");
        let mut keymap =
            crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
        // Unbind one action: its chip now reads "Add shortcut".
        keymap
            .set(ActionId::OpenCommandPalette, None)
            .expect("unbinding saves");
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(keymap);
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Shortcuts, cx);
                view.filter.update(cx, |filter, cx| {
                    filter.set_value("Add shortcut", window, cx)
                });
                view.notice = Some((
                    Some(ActionId::OpenCommandPalette),
                    "Already used by Open lead chat".to_owned(),
                ));
                cx.notify();
            });
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        // A real Down keystroke with the list focused must land on the drawn row.
        window.update(|window, cx| {
            settings.update(cx, |view, cx| window.focus(&view.list_focus, cx));
            window.draw(cx).clear(cx);
        });
        window.simulate_keystrokes("down");
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let selected = settings.update(cx, |view, _| view.selected);
            assert_eq!(
                selected,
                Some(ActionId::OpenCommandPalette),
                "Down must select the one drawn row"
            );
        });
        assert!(
            window.debug_bounds("settings-notice").is_none(),
            "the row is drawn, so its message lives in the row and is not repeated on the page"
        );
    }

    #[gpui::test]
    async fn recording_grows_only_the_recording_row_and_the_rows_below_reflow(
        test_cx: &mut gpui::TestAppContext,
    ) {
        let keymap_dir = tempfile::tempdir().expect("temporary keymap directory");
        test_cx.update(|cx| {
            crate::theme::init_test_app(cx);
            cx.set_global(crate::keymap::KeymapState::with_path(
                keymap_dir.path().join("keymap.json"),
            ));
        });
        let (settings, window) = test_cx.add_window_view(SettingsView::new);
        window.simulate_resize(gpui::size(gpui::px(TALL_WINDOW.0), gpui::px(TALL_WINDOW.1)));
        let (first, second) = shortcuts_render::ordered_shortcut_sections()
            .into_iter()
            .next()
            .map(|(_, bindings)| (bindings[0].id, bindings[1].id))
            .expect("the first group has two shortcuts");
        window.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.select_page(SettingsPage::Shortcuts, cx);
            });
        });
        let chip_top = |window: &mut gpui::VisualTestContext, id: ActionId| {
            window.update(|window, cx| window.draw(cx).clear(cx));
            let name: &'static str =
                Box::leak(format!("shortcut-chip-{}", id.key()).into_boxed_str());
            window.debug_bounds(name).expect("chip is laid out").top()
        };
        let resting_second = chip_top(window, second);
        let resting_first = chip_top(window, first);
        window.update(|window, cx| {
            settings.update(cx, |view, cx| view.start_recording(first, window, cx));
        });
        let recording_second = chip_top(window, second);
        assert!(
            recording_second > resting_second,
            "the recording row gains its hint line, so the row below moves down"
        );
        // The recording row's controls may shift by at most one pixel, measured as 1px at this size.
        let first_recording = chip_top(window, first);
        assert!(
            (first_recording - resting_first).abs() <= gpui::px(1.),
            "the recording row's own controls stay level with its label, within one pixel"
        );
        window.update(|_, cx| {
            settings.update(cx, |view, cx| view.cancel_recording_for_pointer_down(cx));
        });
        assert_eq!(
            chip_top(window, second),
            resting_second,
            "ending recording removes the hint line, so the rows return to their resting pitch"
        );
    }

    #[gpui::test]
    async fn leaving_settings_drops_a_pending_voice_focus_restore(
        test_cx: &mut gpui::TestAppContext,
    ) {
        test_cx.executor().allow_parking();
        test_cx.update(crate::theme::init_test_app);
        let (_root, _store, _runtime, _executor, data) =
            crate::runtime_data::test_support::decision_runtime_fixture();
        let (settings, window) = test_cx.add_window_view(|window, cx| {
            let mut view = SettingsView::new(window, cx);
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view
        });
        let model_root = tempfile::tempdir().unwrap();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let handle = executor.handle().clone();
        window.update(|_, cx| {
            let card = cx.new(|cx| {
                voice_install::VoiceInstall::new(model_root.path().to_path_buf(), handle, cx)
            });
            settings.update(cx, |view, _| view.voice_install = Some(card.clone()));
            card.update(cx, |card, _| card.restore_focus = true);
            settings.update(cx, |view, cx| view.leave(cx));
            assert!(
                !card.read(cx).restore_focus,
                "a later visit must not inherit it"
            );
        });
    }
}
