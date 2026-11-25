use std::ffi::OsString;
use std::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use gpui_kit::base::test_support::ElementSnapshot;

use crate::{
    launch::AppLaunch, notification_test_support::wait_for_rendered_view,
    quit_warning::QuitWarningState, settings_view::SettingsPage,
};

#[gpui::test]
async fn production_main_window_opens_skill_folders_dialog(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let scratch = tempfile::tempdir().unwrap();
    // Fixture mode keeps this mounted dialog test independent of Runtime and provider access.
    let mut launch = AppLaunch::parse([
        OsString::from("--data-dir"),
        scratch.path().as_os_str().to_owned(),
    ])
    .expect("isolated launch should parse");
    launch.fixture = Some(crate::view_model::fixture_snapshot(
        crate::view_model::CaptureState::NoProject,
    ));
    cx.update(|cx| cx.set_global(QuitWarningState::default()));
    let (window_handle, shell) = cx.update(|cx| {
        crate::open_main_window(launch, size(px(1280.), px(800.)), true, cx)
            .expect("main window should open")
    });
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

    let rendered = wait_for_rendered_view(&mut window, Duration::from_secs(5), |items| {
        items
            .iter()
            .any(|item| item.label() == Some("Manage skill folders…"))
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
    assert!(window.simulate_close());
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
