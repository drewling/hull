use super::*;
use crate::hull_conversation::HullConversationView;
use crate::shell::runtime_data::{HullConversationController, RuntimeProjectData};
use crate::shell::{AppDestination, AppShell};
use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, Store};

#[gpui::test]
#[allow(
    clippy::too_many_lines,
    reason = "This test verifies multi-step shell navigation and focus restoration in one window."
)]
fn hull_navigation_retains_view_project_and_composer_focus(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("isolated data directory");
    // GPUI's deterministic scheduler requires completion wakes on this test thread.
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Runtime executor starts");
    let project = ProjectId::new();
    let store = Store::open(root.path().join("hull.sqlite")).expect("test Store opens");
    store
        .create_project(CommandId::new(), project, "Selected project")
        .expect("project persists");
    let runtime =
        Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).expect("Runtime starts");
    let data = RuntimeProjectData::for_test(
        runtime.clone(),
        executor.handle().clone(),
        project,
        "Selected project",
    );
    let controller = HullConversationController::new(runtime, executor.handle().clone());
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = cx.new(|cx| {
            AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture_snapshot(AppScreen::Populated)),
                },
            )
        });
        shell.update(cx, |shell, cx| {
            shell.runtime_data = Some(data);
            shell.hull_conversation =
                Some(cx.new(|cx| HullConversationView::new(controller, window, cx)));
        });
        PaletteActivationHarness { shell }
    });

    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    executor.block_on(async { tokio::task::yield_now().await });
    window.run_until_parked();

    let hull_row = window
        .debug_bounds("sidebar-hull-conversation")
        .expect("mounted Hull conversation sidebar row");
    window.simulate_click(hull_row.center(), gpui::Modifiers::default());
    window.run_until_parked();

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            assert!(
                shell.destination == AppDestination::HullConversation,
                "clicking Hull's mounted sidebar row opens the conversation"
            );
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(project),
                "opening Hull must retain the selected Runtime project"
            );
            let view = shell.hull_conversation.clone().expect("retained Hull view");
            let identity = view.entity_id();

            view.update(cx, |view, cx| view.focus_composer(window, cx));
            let composer_focus = window.focused(cx).expect("composer receives focus");
            shell.open_settings(window, cx);
            assert!(shell.destination == AppDestination::Settings);
            assert!(shell.return_from_settings(window, cx));
            assert!(shell.destination == AppDestination::HullConversation);
            assert_eq!(
                window.focused(cx),
                Some(composer_focus),
                "successful provider recovery returns focus to the originating Hull composer"
            );

            shell.open_settings(window, cx);
            let stale_generation = shell.destination_generation();
            shell.open_hull_conversation(window, cx);
            shell.open_settings(window, cx);
            assert!(
                !shell.return_from_settings_if_current(stale_generation, window, cx),
                "a completion from an earlier Settings visit must not close the reopened screen"
            );
            assert!(shell.destination == AppDestination::Settings);
            assert!(shell.return_from_settings(window, cx));

            shell.open_settings(window, cx);
            shell.open_hull_conversation(window, cx);
            assert_eq!(
                shell
                    .hull_conversation
                    .as_ref()
                    .map(gpui::Entity::entity_id),
                Some(identity)
            );
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(project)
            );

            view.update(cx, |view, cx| view.focus_composer(window, cx));
            let composer_focus = window.focused(cx).expect("composer receives focus");
            shell.remember_palette_focus(window, cx);
            shell.focus_handle.focus(window, cx);
            shell.restore_palette_focus(window, cx);
            assert_eq!(window.focused(cx), Some(composer_focus));

            shell.handle_key_down(
                &gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("Enter key"),
                    is_held: false,
                    prefer_character_input: false,
                },
                window,
                cx,
            );
            assert!(shell.destination == AppDestination::HullConversation);
            assert!(
                shell.selected_index.is_none(),
                "chat Enter must not select a roster seat"
            );
        });
    });
}

#[gpui::test]
fn command_palette_learned_entry_focuses_scope_after_mount(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);
    test_cx.update(|cx| cx.set_global(crate::keymap::KeymapState::default()));
    let (_root, _executor, data, _seat, fixture) = super::seat_detail_focus_fixture();
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            AppShell::new(
                window,
                cx,
                crate::launch::AppLaunch {
                    data_dir: None,
                    fixture: Some(fixture),
                },
            )
        });
        shell.update(cx, |shell, _| shell.runtime_data = Some(data));
        PaletteActivationHarness { shell }
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    window.simulate_keystrokes("cmd-k");
    window.update(|_, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, _| {
            assert!(shell.palette.is_open());
            shell.palette.insert_text("What Hull has learned");
            assert_eq!(
                shell.palette.selected_id(),
                Some(&crate::palette::PaletteResultId::Command(
                    crate::palette::PaletteCommandId::OpenUserModel,
                ))
            );
        });
    });
    window.simulate_keystrokes("enter");
    window.update(|window, cx| window.draw(cx).clear(cx));
    window.run_until_parked();
    let scope = window.update(|window, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(matches!(shell.destination, AppDestination::UserModel));
        assert!(!shell.palette.is_open());
        let view = shell
            .user_model_view
            .as_ref()
            .expect("Learned view mounted")
            .read(cx);
        let scope = view.scope_focus_handle_for_test();
        assert!(
            window
                .focused(cx)
                .as_ref()
                .is_some_and(|focused| focused == &scope)
        );
        scope
    });

    for _ in 0..3 {
        window.simulate_keystrokes("tab");
    }
    window.update(|window, cx| {
        assert!(
            window
                .focused(cx)
                .as_ref()
                .is_some_and(|focused| focused != &scope),
            "Tab must move focus away from Scope"
        );
    });
    window.update(|window, _| {
        assert!(
            !scope.is_focused(window),
            "Scope must not keep a stale focus ring"
        );
    });
}
