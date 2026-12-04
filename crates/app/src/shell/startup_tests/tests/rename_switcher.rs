use super::*;
use hull_core::ProjectId;
use std::time::Duration;

#[gpui::test]
async fn renamed_project_updates_the_selected_switcher(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(test_cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(test_cx, launch);
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    let data = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let project = ProjectId::new();
    data.submit_project_command(move |runtime| async move {
        runtime
            .create_project(project, "Original project".into(), folder)
            .await
    })
    .await
    .unwrap();
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Original project".into(), true, cx);
        });
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    == Some("Project switcher, Original project. Press Command-Shift-O to open.")
            })
        },
    )
    .await;
    data.submit_project_command(move |runtime| async move {
        runtime
            .rename_project(project, "Renamed project".into())
            .await
    })
    .await
    .unwrap();
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label()
                    == Some("Project switcher, Renamed project. Press Command-Shift-O to open.")
            })
        },
    )
    .await;
}
