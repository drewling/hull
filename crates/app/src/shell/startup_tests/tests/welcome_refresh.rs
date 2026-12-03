use super::*;
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use hull_core::ProjectId;
use std::time::Duration;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The mounted shell follows a project list through refresh, recovery and failure."
)]
async fn welcome_examples_hide_during_refresh_without_hiding_existing_projects(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("project");
    std::fs::create_dir(&folder).unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(cx, launch);
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let (data, sidebar) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (shell.host_runtime_data().unwrap(), shell.sidebar.clone())
    });
    let project = ProjectId::new();
    data.submit_project_command(move |runtime| async move {
        runtime
            .create_project(project, "Refresh project".into(), folder)
            .await
    })
    .await
    .unwrap();
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Review priorities: What needs my attention?"))
                && items.iter().any(|item| item.label() == Some("Add project"))
        },
    )
    .await;
    window.run_until_parked();
    let pressure = data.for_project(project, "Refresh project");
    let guards = crate::runtime_data::test_support::occupy_read_slots(&pressure, window).await;
    let mut updates = window.notifications(&sidebar);
    data.submit_project_command(move |runtime| async move {
        runtime
            .rename_project(project, "Renamed project".into())
            .await
    })
    .await
    .unwrap();
    let mut timeout = Box::pin(window.executor().timer(Duration::from_secs(5)));
    loop {
        match select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => {
                timeout = remaining;
                let refreshing =
                    window.update(|_, cx| sidebar.read(cx).loaded_project_count().is_none());
                if refreshing {
                    break;
                }
            }
            Either::Left((None, _)) => panic!("sidebar was dropped"),
            Either::Right(_) => panic!("sidebar did not notify when refresh began"),
        }
    }
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        assert!(
            items
                .iter()
                .any(|item| item.label() == Some("Project Refresh project")),
            "existing project row remains visible"
        );
        assert!(
            items.iter().any(|item| item.label() == Some("Add project")),
            "background refresh keeps the add-project control"
        );
        assert!(
            !items
                .iter()
                .any(|item| item.label() == Some("Review priorities: What needs my attention?")),
            "examples hide during refresh"
        );
    });
    drop(guards);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Project Renamed project"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Review priorities: What needs my attention?"))
        },
    )
    .await;

    let guards = crate::runtime_data::test_support::occupy_read_slots(&pressure, window).await;
    data.submit_project_command(move |runtime| async move {
        runtime
            .rename_project(project, "Unavailable project".into())
            .await
    })
    .await
    .unwrap();
    window
        .condition(&sidebar, |sidebar, _| {
            sidebar.loaded_project_count().is_none()
        })
        .await;
    data.submit_project_command(|runtime| async move {
        runtime.shutdown(hull_runtime::ShutdownMode::Drain).await
    })
    .await
    .unwrap();
    drop(guards);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let ready = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
            let items = gpui_kit::base::test_support::snapshots(window);
            items.iter().any(|item| item.label() == Some("Retry"))
                && items
                    .iter()
                    .any(|item| item.label() == Some("Project Renamed project"))
                && !items
                    .iter()
                    .any(|item| item.label() == Some("Review priorities: What needs my attention?"))
        });
        if ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "retained project and Retry toast did not appear"
        );
        window.run_until_parked();
        window.executor().timer(Duration::from_millis(16)).await;
    }
}
