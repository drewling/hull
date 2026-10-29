use super::*;
use crate::hull_conversation::HullConversationView;
use crate::shell::runtime_data::{HullConversationController, RuntimeProjectData};
use crate::shell::{AppDestination, AppShell};
use hull_core::{CommandId, ProjectId};
use hull_runtime::{Runtime, Store};

#[gpui::test]
fn project_free_host_keeps_hull_available_when_a_project_is_created(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.update(gpui_kit::init);
    let root = tempfile::tempdir().expect("isolated host directory");
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("test caller executor");
    let host = crate::shell::runtime_data::RuntimeHost::with_test_executor(
        root.path().to_path_buf(),
        executor.handle().clone(),
    )
    .expect("project-free host starts");
    assert!(host.selected_project_data().is_none());
    assert_eq!(
        executor
            .block_on(host.data().load_projects(0, 10))
            .result
            .unwrap()
            .projects,
        [] as [hull_runtime::ProjectListItem; 0]
    );
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let shell = new_shortcuts_shell(window, cx);
        shell.update(cx, |shell, cx| {
            shell.runtime_data = None;
            shell.runtime_host = Some(host.clone());
            shell.open_hull_conversation(window, cx);
        });
        PaletteActivationHarness { shell }
    });
    let view_id = window.update(|_, cx| {
        let shell = harness.read(cx).shell.read(cx);
        assert!(shell.destination == AppDestination::HullConversation);
        assert!(shell.runtime_data.is_none());
        shell.hull_conversation.as_ref().unwrap().entity_id()
    });

    let project = ProjectId::new();
    let project_root = root.path().join("explicit-project");
    std::fs::create_dir(&project_root).unwrap();
    executor
        .block_on(
            host.data()
                .submit_project_command(hull_runtime::RuntimeCommand::CreateProject {
                    command_id: CommandId::new(),
                    project,
                    name: "Explicit project".into(),
                    root: Some(project_root),
                }),
        )
        .expect("explicit project creation uses the existing host");
    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Explicit project".into(), cx);
            assert!(shell.destination == AppDestination::ProjectHome);
            assert_eq!(shell.runtime_data.as_ref().unwrap().project(), project);
            assert!(std::sync::Arc::ptr_eq(
                shell.runtime_host.as_ref().unwrap(),
                &host
            ));
            shell.open_settings(window, cx);
            shell.open_hull_conversation(window, cx);
            assert!(shell.destination == AppDestination::HullConversation);
            assert_eq!(shell.runtime_data.as_ref().unwrap().project(), project);
            assert_eq!(
                shell.hull_conversation.as_ref().unwrap().entity_id(),
                view_id
            );
        });
    });
}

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

    executor.block_on(async { tokio::task::yield_now().await });
    window.run_until_parked();

    window.update(|window, cx| {
        let shell = harness.read(cx).shell.clone();
        shell.update(cx, |shell, cx| {
            shell.open_hull_conversation(window, cx);
            let view = shell.hull_conversation.clone().expect("retained Hull view");
            let identity = view.entity_id();
            assert!(shell.destination == AppDestination::HullConversation);
            assert_eq!(
                shell.runtime_data.as_ref().map(RuntimeProjectData::project),
                Some(project)
            );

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
