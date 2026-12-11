/// A window tall enough for the whole Learned page (width, height).
const TALL_WINDOW: (f32, f32) = (1280.0, 1000.0);

use super::*;

struct SettingsNavHost(gpui::Entity<SettingsView>);

impl gpui::Render for SettingsNavHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self
            .0
            .update(cx, |view, cx| view.render_sidebar(200., true, false, cx));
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

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Checks forward and reverse focus across the complete Learned section."
)]
async fn learned_tab_order_reaches_actions_and_returns_to_switch(
    test_cx: &mut gpui::TestAppContext,
) {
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
    // Enter on the default Cancel returns to Reset without changing the profile; the dialog
    // restores focus once its exit transition ends.
    clock.advance_clock(std::time::Duration::from_secs(1));
    clock.run_until_parked();
    frame(window);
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
