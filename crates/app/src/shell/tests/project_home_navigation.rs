use super::*;

#[gpui::test]
fn first_tab_on_project_home_starts_in_the_sidebar(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });
    window.update(|_, cx| {
        harness.read(cx).shell.clone().update(cx, |shell, cx| {
            shell.destination = super::AppDestination::ProjectHome;
            cx.notify();
        });
    });

    window.simulate_keystrokes("tab");

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(
            !shell.main_content_focus.contains_focused(window, cx),
            "the first Tab must reach the sidebar before the main pane"
        );
    });
}

#[gpui::test]
fn project_home_question_actions_are_keyboard_reachable(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                },
            )
        }),
    });
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.destination = super::AppDestination::ProjectHome;
            let (first, _) = crate::decisions::tests::fixture();
            let mut second = first.clone();
            second.request.id = hull_core::DecisionId::new();
            let selection = crate::shell::runtime_data::ProjectSelection::new(
                hull_core::ProjectId::new(),
                hull_core::CommandId::new(),
            );
            let mut home = crate::project_home::ProjectHomeModel::new(selection, "Focus test");
            home.needs_you = crate::project_home::ProjectHomeSection::Ready(
                crate::project_home::NeedsYouSection {
                    rows: [first, second]
                        .into_iter()
                        .map(|decision| crate::project_home::NeedsYouRow {
                            decision,
                            requester_name: Some("Reviewer".to_owned()),
                            waiting_seconds: 60,
                        })
                        .collect(),
                    next: None,
                },
            );
            shell.project_home = Some(home);
            shell.main_content_focus.focus(window, cx);
            cx.notify();
        });
    });

    window.simulate_keystrokes("tab tab tab");

    let first_question = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window
            .focused(cx)
            .expect("first decision question has focus")
    });

    window.simulate_keystrokes("tab");
    let answer = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(
            shell.main_content_focus.contains_focused(window, cx),
            "Tab must keep focus inside the main pane while reaching Answer"
        );
        window.focused(cx).expect("Answer action has focus")
    });
    assert_ne!(
        first_question, answer,
        "Tab reaches Answer after the question"
    );

    window.simulate_keystrokes("tab");
    let snooze = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window.focused(cx).expect("Snooze action has focus")
    });
    assert_ne!(answer, snooze, "Tab reaches Snooze after Answer");

    window.simulate_keystrokes("tab");
    let second_question = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        window
            .focused(cx)
            .expect("second decision question has focus")
    });
    assert_ne!(snooze, second_question, "Tab advances to the next question");

    window.simulate_keystrokes("shift-tab");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.main_content_focus.contains_focused(window, cx));
        assert_eq!(window.focused(cx), Some(snooze));
    });
}
