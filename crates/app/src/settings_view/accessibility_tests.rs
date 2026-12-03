/// A window tall enough for the whole Learned page (width, height).
const TALL_WINDOW: (f32, f32) = (1280.0, 1000.0);

use super::shortcuts_input::normalize_query;
use super::shortcuts_render::ordered_shortcut_sections;
use super::*;

pub(super) struct ShelfHost(pub(super) gpui::Entity<SettingsView>);

struct SettingsNavHost(gpui::Entity<SettingsView>);

impl gpui::Render for SettingsNavHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self
            .0
            .update(cx, |view, cx| view.render_sidebar(200., true, cx));
        let settings = self.0.clone();
        div()
            .size_full()
            .flex()
            .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                settings.update(cx, |view, cx| {
                    view.handle_nav_key(event, window, cx);
                });
            })
            .child(sidebar)
            .child(self.0.clone())
    }
}

impl gpui::Render for ShelfHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_kit::base::{ElementExt as _, Root};
        let sidebar = self
            .0
            .update(cx, |view, cx| view.render_sidebar(200., true, cx));
        div()
            .size_full()
            .flex()
            .child(sidebar)
            .on_prepaint(|bounds, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| {
                        root.set_content_bounds(bounds, cx);
                        root.begin_content_obstruction();
                    });
                }
            })
            .child(self.0.clone())
            .on_prepaint(|_, window, cx| {
                if let Some(root) = window.root::<Root>().flatten() {
                    root.update(cx, |root, cx| root.finish_content_obstruction(cx));
                }
            })
            .children(crate::toast_stack::ToastLayer::overlay(window, cx))
    }
}

#[gpui::test]
fn appearance_menu_opens_on_release_not_press(cx: &mut gpui::TestAppContext) {
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let settings = cx.new(|cx| {
            let mut settings = SettingsView::new(window, cx);
            settings.page = SettingsPage::Appearance;
            settings
        });
        gpui_kit::base::Root::new(settings, window, cx)
    });
    window.simulate_resize(gpui::size(px(760.), px(800.)));
    let trigger = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("System") && item.role() == Some(gpui::Role::Button))
            .expect("appearance selector")
            .bounds()
            .center()
    });
    window.simulate_mouse_down(trigger, gpui::MouseButton::Left, Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .all(|item| item.role() != Some(gpui::Role::Menu))
        );
    });
    window.simulate_mouse_up(trigger, gpui::MouseButton::Left, Default::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.role() == Some(gpui::Role::Menu))
        );
    });
    window.simulate_keystrokes("escape");
    window.simulate_mouse_down(trigger, gpui::MouseButton::Left, Default::default());
    window.simulate_mouse_up(
        gpui::point(px(740.), px(780.)),
        gpui::MouseButton::Left,
        Default::default(),
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .all(|item| item.role() != Some(gpui::Role::Menu))
        );
    });
}

#[gpui::test]
fn learned_compact_shelf_does_not_resize_when_notice_changes(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    cx.update(crate::theme::init_test_app);
    let (_, window) = cx.add_window_view(|window, cx| {
        let settings = cx.new(|cx| {
            let mut settings = SettingsView::new(window, cx);
            settings.page = SettingsPage::Learned;
            settings
        });
        let host = cx.new(|_| ShelfHost(settings));
        gpui_kit::base::Root::new(host, window, cx)
    });
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let before = window.debug_bounds("settings-page-scroll").unwrap();
    assert_eq!(before.size.height, px(408.));
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message("Couldn’t load profile.")
                .persistent()
                .with_dismiss("dismiss-profile"),
            cx,
        );
        window.push_toast(
            Notice::error()
                .message("Couldn’t refresh profile.")
                .persistent()
                .with_dismiss("dismiss-refresh"),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    let visible = window.debug_bounds("settings-page-scroll").unwrap();
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    assert_eq!(visible, before);
    assert!(shelf.top() >= visible.bottom() + px(12.));
    assert_eq!(shelf.size.height, px(48.));
    assert_eq!(shelf.bottom(), px(468.));
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label() == Some("Dismiss"))
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    assert_eq!(window.debug_bounds("settings-page-scroll").unwrap(), before);
    window.simulate_resize(gpui::size(px(760.), px(481.)));
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    assert_eq!(
        window
            .debug_bounds("settings-page-scroll")
            .unwrap()
            .size
            .height,
        px(481.)
    );
    window.simulate_resize(gpui::size(px(1280.), px(800.)));
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    assert_eq!(
        window
            .debug_bounds("settings-page-scroll")
            .unwrap()
            .size
            .height,
        px(800.)
    );
}

#[gpui::test]
async fn learned_loaded_focus_and_scroll_survive_notice(test_cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::{Notice, ToastWindowExt as _};
    let clock = test_cx.executor();
    clock.allow_parking();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let answer = crate::runtime_data::test_support::ask_routed_question(&data);
    executor.block_on(runtime.answer_decision(answer)).unwrap();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| {
            let mut settings = SettingsView::new(window, cx);
            settings.set_runtime_state(Some(data.host_data()), false, cx);
            settings
        });
        *capture.borrow_mut() = Some(settings.clone());
        let host = cx.new(|_| ShelfHost(settings));
        gpui_kit::base::Root::new(host, window, cx)
    });
    let settings = slot.borrow().clone().unwrap();
    window.simulate_resize(gpui::size(px(760.), px(480.)));
    let learned = window.debug_bounds("settings-nav-Learned").unwrap();
    window.simulate_click(learned.center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Forget")),
    )
    .await;
    let mut focused = false;
    for _ in 0..30 {
        window.simulate_keystrokes("tab");
        focused = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Update now") && item.focused() == Some(true))
        });
        if focused {
            break;
        }
    }
    assert!(focused);
    let before_scroll = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        settings.read(cx).scroll.offset()
    });
    let before_viewport = window.debug_bounds("settings-page-scroll").unwrap();
    window.update(|window, cx| {
        window.push_toast(
            Notice::error()
                .message("Couldn’t refresh profile.")
                .persistent()
                .with_dismiss("loaded-profile-dismiss"),
            cx,
        );
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
    });
    window.update(|window, cx| {
        assert_eq!(settings.read(cx).scroll.offset(), before_scroll);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Update now") && item.focused() == Some(true))
        );
    });
    assert_eq!(
        window.debug_bounds("settings-page-scroll").unwrap(),
        before_viewport
    );
    let shelf = window.debug_bounds("hull-toasts-flow-scroll").unwrap();
    let dismiss = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Dismiss") && item.bounds().top() >= shelf.top())
            .unwrap()
            .bounds()
            .center()
    });
    window.simulate_click(dismiss, gpui::Modifiers::default());
    clock.advance_clock(std::time::Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        for _ in 0..4 {
            window.draw(cx).clear(cx);
        }
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Couldn’t refresh profile."))
        );
        assert_eq!(settings.read(cx).scroll.offset(), before_scroll);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Update now") && item.focused() == Some(true))
        );
    });
    assert_eq!(
        window.debug_bounds("settings-page-scroll").unwrap(),
        before_viewport
    );
}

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
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::routed_question_runtime_fixture();
    let answer = crate::runtime_data::test_support::ask_routed_question(&data);
    executor.block_on(runtime.answer_decision(answer)).unwrap();
    let mounted = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = mounted.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| {
            let mut view = SettingsView::new(window, cx);
            view.set_runtime_state(Some(data.host_data()), false, cx);
            view
        });
        *slot.borrow_mut() = Some(settings.clone());
        let host = cx.new(|_| SettingsNavHost(settings));
        gpui_kit::base::Root::new(host, window, cx)
    });
    let settings = mounted.borrow().clone().expect("mounted Settings view");
    // The Settings sidebar carries focus into Learned from the initial Providers page.
    window.simulate_resize(gpui::size(gpui::px(TALL_WINDOW.0), gpui::px(TALL_WINDOW.1)));
    window.update(|window, cx| {
        assert_eq!(settings.read(cx).page, SettingsPage::Providers);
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
    let assert_focus = |window: &mut gpui::VisualTestContext, label: &str| {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(
                gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .any(|item| item.label() == Some(label) && item.focused() == Some(true)),
                "expected focus on {label}"
            );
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
    // Tab order follows the page: switch, Update now, each Forget, then Reset.
    // Reset opens the shared dialog with Cancel focused.
    window.simulate_keystrokes("tab tab space");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| item.label() == Some("Cancel"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Reset profile"))
        },
    )
    .await;
    frame(window);
    window.simulate_keystrokes("enter");
    frame(window);
    // Enter on the default Cancel returns to Reset without changing the profile.
    // Shift-Tab from Reset reaches the direct Forget action without activating it.
    window.simulate_keystrokes("shift-tab tab space");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |items| {
            items.iter().any(|item| item.label() == Some("Cancel"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Reset profile"))
        },
    )
    .await;
    frame(window);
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
    assert_eq!(
        executor
            .block_on(runtime.user_profile())
            .unwrap()
            .evidence
            .len(),
        1
    );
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
    let (_, window) = test_cx.add_window_view(|window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        SettingsNavHost(settings)
    });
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
    // Settings destinations stay in a vertical sidebar.
    let entries = [
        window.debug_bounds("settings-nav-Providers"),
        window.debug_bounds("settings-nav-Learned"),
        window.debug_bounds("settings-nav-Shortcuts"),
        window.debug_bounds("settings-nav-Voice"),
    ]
    .map(|bounds| bounds.expect("entry is laid out"));
    for pair in entries.windows(2) {
        assert_eq!(pair[0].left(), pair[1].left(), "entries share a left edge");
        assert!(
            pair[1].top() >= pair[0].bottom(),
            "entries stack vertically"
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
            let sidebar = self
                .0
                .update(cx, |view, cx| view.render_sidebar(248., false, cx));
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
    let back = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|item| item.label() == Some("Back to Hull"))
            .unwrap()
            .bounds()
    });
    let providers = window.debug_bounds("settings-nav-Providers").unwrap();
    let learned = window.debug_bounds("settings-nav-Learned").unwrap();
    assert_eq!(back.left(), gpui::px(crate::sidebar::SIDEBAR_ROW_INSET));
    assert_eq!(
        back.right(),
        gpui::px(248. - 1. - crate::sidebar::SIDEBAR_ROW_INSET)
    );
    assert_eq!(
        learned.top() - providers.bottom(),
        gpui::px(crate::theme::spacing::XXS)
    );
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
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let capture = slot.clone();
    let (_, window) = test_cx.add_window_view(move |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(window, cx));
        *capture.borrow_mut() = Some(settings.clone());
        SettingsNavHost(settings)
    });
    let settings = slot.borrow().as_ref().unwrap().clone();
    window.update(|window, cx| {
        settings.update(cx, |view, _| {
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
async fn deferred_shortcuts_find_preserves_newer_focus_and_page(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        settings.update(cx, |view, cx| {
            view.focus_filter(window, cx);
            view.focus.focus(window, cx);
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(settings.read(cx).focus.is_focused(window));
        assert!(!settings.update(cx, |view, cx| view.filter_has_focus(window, cx)));
    });
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.focus_filter(window, cx);
            view.leave(cx);
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(settings.read(cx).focus.is_focused(window));
        assert!(!settings.update(cx, |view, cx| view.filter_has_focus(window, cx)));
    });
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.focus_filter(window, cx);
            view.select_page(SettingsPage::Voice, cx);
        });
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert_eq!(settings.read(cx).page, SettingsPage::Voice);
        assert!(!settings.update(cx, |view, cx| view.filter_has_focus(window, cx)));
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
async fn a_page_wide_shortcut_error_is_not_pinned_to_any_row(test_cx: &mut gpui::TestAppContext) {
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
    let mut keymap = crate::keymap::KeymapState::with_path(keymap_dir.path().join("keymap.json"));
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
fn tab_reveals_shortcut_controls_in_a_short_window(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::default());
    });
    let (settings, window) = test_cx.add_window_view(SettingsView::new);
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    let bindings: Vec<_> = ordered_shortcut_sections()
        .into_iter()
        .flat_map(|(_, bindings)| bindings)
        .take(6)
        .map(|binding| binding.id)
        .collect();
    window.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.select_page(SettingsPage::Shortcuts, cx);
            view.chip_focus.get(&bindings[0]).unwrap().focus(window, cx);
        });
        window.draw(cx).clear(cx);
    });
    for id in bindings.iter().skip(1) {
        window.simulate_keystrokes("tab");
        let viewport = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let view = settings.read(cx);
            assert!(view.chip_focus.get(id).unwrap().is_focused(window));
            view.scroll.bounds()
        });
        let selector: &'static str =
            Box::leak(format!("shortcut-chip-{}", id.key()).into_boxed_str());
        let bounds = window.debug_bounds(selector).unwrap();
        assert!(
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom(),
            "focused {id:?} at {bounds:?} outside {viewport:?}"
        );
    }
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
        let name: &'static str = Box::leak(format!("shortcut-chip-{}", id.key()).into_boxed_str());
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
async fn leaving_settings_drops_a_pending_voice_focus_restore(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let (_root, _runtime, _executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let (settings, window) = test_cx.add_window_view(|window, cx| {
        let mut view = SettingsView::new(window, cx);
        view.set_runtime_state(Some(data.host_data()), false, cx);
        view
    });
    let model_root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = executor.handle().clone();
    window.update(|window, cx| {
        let card = cx.new(|cx| {
            voice_install::VoiceInstall::new(
                model_root.path().to_path_buf(),
                handle,
                window.window_handle(),
                cx,
            )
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
