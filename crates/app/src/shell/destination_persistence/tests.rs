use super::*;
use std::os::unix::fs::PermissionsExt;

fn scratch_launch(root: &Path) -> crate::launch::AppLaunch {
    let shell = root.join("login-shell");
    assert!(
        std::fs::write(
            &shell,
            "#!/bin/sh\n[ \"$1\" = -l ] && [ \"$2\" = -i ] && [ \"$3\" = -c ] || exit 9\nshift\nexec /bin/sh -c \"$3\"\n",
        )
        .is_ok(),
        "could not write the scratch login shell"
    );
    assert!(
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).is_ok(),
        "could not set permissions on the scratch login shell"
    );
    crate::launch::AppLaunch {
        data_dir: Some(root.to_owned()),
        shell_path: Some(shell),
        inherited_shell_environment: vec![
            ("HOME".into(), root.as_os_str().to_owned()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ],
    }
}

#[gpui::test]
async fn stale_project_restores_hull_chat_and_preserves_no_project_state(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let saved = SavedDestination {
        destination: AppDestination::ProjectHome,
        project: Some(ProjectId::new()),
        seat: None,
    };
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let (shell, window) = test_cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    window.update(|_, cx| {
        let shell = shell.read(cx);
        assert_eq!(shell.destination, AppDestination::HullConversation);
        assert!(shell.runtime_data.is_none());
    });
    assert!(!root.path().join("project-id").exists());
}

#[gpui::test]
async fn second_app_cannot_overwrite_the_owning_apps_last_screen(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut owner =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let saved = SavedDestination {
        destination: AppDestination::HullConversation,
        project: None,
        seat: None,
    };
    let original = serde_json::to_vec(&saved).unwrap();
    std::fs::write(root.path().join("last-destination.json"), &original).unwrap();
    test_cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_global(crate::keymap::KeymapState::load_from_path(
            root.path().join("keymap.json"),
        ));
    });
    let launch = scratch_launch(root.path());
    let handle = test_cx.add_window(|window, cx| AppShell::new(window, cx, launch));
    let shell = handle.root(test_cx).unwrap();
    let mut window = gpui::VisualTestContext::from_window(handle.into(), test_cx);
    window
        .condition(&shell, |shell, _| shell.runtime_startup_error.is_some())
        .await;
    window.update(|window, cx| shell.update(cx, |shell, cx| shell.open_settings(window, cx)));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains(UNSAVED_DURING_STARTUP)))
        );
    });
    window.cx.quit();
    assert_eq!(
        std::fs::read(root.path().join("last-destination.json")).unwrap(),
        original
    );
    crate::runtime_data::test_support::shutdown_test_host(&mut owner);
}

#[test]
fn a_saved_mission_page_opens_its_project() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectId::new();
    std::fs::write(
        root.path().join("last-destination.json"),
        serde_json::json!({
            "destination": {"ProjectScope": {"project": project}},
            "project": project,
            "seat": null,
        })
        .to_string(),
    )
    .unwrap();
    let saved = SavedDestination {
        destination: AppDestination::ProjectHome,
        project: Some(project),
        seat: None,
    };
    assert_eq!(read_destination(root.path()), Ok((Some(saved), None)));
}
