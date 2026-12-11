use std::time::Duration;

use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use gpui_kit::base::test_support::ElementSnapshot;

use crate::{
    notification_test_support::wait_for_rendered_view, quit_warning::QuitWarningState,
    settings_view::SettingsPage,
};

#[gpui::test]
async fn production_main_window_opens_skill_folders_dialog(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let scratch = tempfile::tempdir().unwrap();
    let skill = scratch.path().join(".agents/skills/folder-fixture");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: folder-fixture\ndescription: Scratch skill\n---\nScratch instructions.",
    )
    .unwrap();
    let shell_path =
        super::startup_tests::controlled_shell(scratch.path(), "exec /bin/sh -c \"$3\"");
    let launch = super::startup_tests::scratch_launch(scratch.path(), &shell_path);
    cx.update(|cx| cx.set_global(QuitWarningState::default()));
    let (window_handle, shell) = cx
        .update(|cx| crate::open_main_window(launch, size(px(1280.), px(800.)), true, cx))
        .await
        .expect("main window should open");
    let mut window = VisualTestContext::from_window(window_handle, cx);
    let initial = wait_for_rendered_view(&mut window, Duration::from_secs(5), |items| {
        items
            .iter()
            .any(|item| item.label() == Some("Connect a provider"))
    })
    .await;
    assert!(
        initial
            .iter()
            .any(|item| item.label() == Some("Connect a provider"))
    );

    window
        .condition(&shell, |shell, _| shell.runtime_host.is_some())
        .await;

    // Use production page actions so the regression does not depend on fixture sidebar geometry.
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_settings(window, cx);
            let settings = shell
                .settings_view
                .as_ref()
                .expect("opening Settings creates its view");
            settings.update(cx, |view, cx| view.select_page(SettingsPage::Skills, cx));
        });
    });

    let listed = wait_for_rendered_view(&mut window, Duration::from_secs(5), |items| {
        items
            .iter()
            .any(|item| item.label() == Some("Manage skill folders…"))
            && items
                .iter()
                .any(|item| item.label() == Some("View folder-fixture skill details"))
    })
    .await;
    // The built-in skills push the folder button below the fold, so scroll to it as a user would.
    let page = listed
        .iter()
        .find(|item| item.visible() && item.label() == Some("Discover skills"))
        .expect("Skills page header")
        .bounds()
        .center();
    window.simulate_event(ScrollEvent {
        position: page,
        delta: ScrollDelta::Pixels(point(px(0.), px(-10000.))),
        ..Default::default()
    });
    let rendered = wait_for_rendered_view(&mut window, Duration::from_secs(5), |items| {
        items
            .iter()
            .any(|item| item.visible() && item.label() == Some("Manage skill folders…"))
    })
    .await;
    click_visible_label(&mut window, &rendered, "Manage skill folders…");

    let rendered = wait_for_rendered_view(&mut window, Duration::from_secs(5), |items| {
        items.iter().any(|item| item.label() == Some("Add folder"))
            && items.iter().any(|item| item.label() == Some("Done"))
    })
    .await;
    assert!(
        rendered
            .iter()
            .any(|item| item.label() == Some("Add folder"))
    );
    click_visible_label(&mut window, &rendered, "Done");
    assert!(
        !window.simulate_close(),
        "the last window remains open while graceful shutdown drains"
    );
}

fn click_visible_label(window: &mut VisualTestContext, snapshots: &[ElementSnapshot], label: &str) {
    let center = snapshots
        .iter()
        .find(|item| item.visible() && item.label() == Some(label))
        .expect("expected visible control")
        .bounds()
        .center();
    window.simulate_click(center, Modifiers::default());
}
