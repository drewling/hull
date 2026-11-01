use super::PaletteActivationHarness;
use crate::fixtures::{AppScreen, fixture_snapshot};
use gpui::AppContext as _;

#[gpui::test]
async fn switch_project_works_after_new_work_closes(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    let (_root, _executor, data, _runtime_seat, fixture) = super::seat_detail_focus_fixture();
    let project = data.project();
    let (harness, test_window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            super::super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        });
        let composer = cx.new(|cx| {
            crate::shell::runtime_data::new_work::NewWorkComposer::new_closed_for_test(
                data,
                shell.downgrade(),
                window,
                cx,
            )
        });
        shell.update(cx, |shell, _| shell.new_work = Some(composer));
        PaletteActivationHarness { shell }
    });

    test_window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let composer = shell
            .read(cx)
            .new_work
            .as_ref()
            .expect("composer exists")
            .clone();
        shell.update(cx, |shell, cx| shell.focus_handle.focus(window, cx));
        composer.update(cx, |composer, cx| {
            composer.open_for_project(project, "Focus test", window, cx);
        });
    });
    test_window
        .condition(&harness, |harness, cx| {
            harness
                .shell
                .read(cx)
                .new_work
                .as_ref()
                .is_some_and(|composer| composer.read(cx).is_open())
        })
        .await;
    test_window.simulate_keystrokes("cmd-shift-o");
    test_window.update(|_, cx| assert!(!harness.read(cx).shell.read(cx).ui.switcher_open));

    test_window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        let composer = shell
            .read(cx)
            .new_work
            .as_ref()
            .expect("composer exists")
            .clone();
        composer.update(cx, |composer, cx| {
            composer.close(window, cx);
        });
    });
    test_window.simulate_keystrokes("cmd-shift-o");
    test_window.update(|_, cx| assert!(harness.read(cx).shell.read(cx).ui.switcher_open));
}

#[gpui::test]
fn switch_project_works_from_command_palette(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        }),
    });

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.palette.open();
            shell.focus_handle.focus(window, cx);
        });
    });
    window.simulate_keystrokes("cmd-shift-o");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.palette.is_open());
        assert!(shell.ui.switcher_open);
    });
}

#[gpui::test]
fn open_hull_palette_command_navigates_without_runtime(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (harness, window) = test_cx.add_window_view(|window, cx| PaletteActivationHarness {
        shell: cx.new(|cx| {
            super::super::AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
                },
            )
        }),
    });

    window.simulate_keystrokes("cmd-k");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.palette.set_query("Open Hull");
            cx.notify();
        });
    });
    window.simulate_keystrokes("enter");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(!shell.palette.is_open());
        assert!(shell.destination == super::super::AppDestination::HullConversation);
        assert!(shell.hull_conversation.is_none());
    });
}
