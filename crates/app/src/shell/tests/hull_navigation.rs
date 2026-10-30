use super::*;
use crate::hull_conversation::HullConversationView;
use crate::shell::runtime_data::{HullConversationController, RuntimeProjectData};
use crate::shell::{AppDestination, AppShell};
use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, Store};

#[gpui::test]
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
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                    provider_usage_fixture: None,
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
