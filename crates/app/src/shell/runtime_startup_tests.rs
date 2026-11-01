use crate::{
    fixtures::{AppScreen, fixture_snapshot},
    launch::AppLaunch,
};
use gpui::{AppContext as _, Entity, IntoElement, ParentElement, Render, Styled};

struct RuntimeStartupHarness {
    shell: Entity<super::AppShell>,
    render_shell: bool,
}

impl Render for RuntimeStartupHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let content = gpui::div().size_full();
        if self.render_shell {
            content.child(self.shell.clone())
        } else {
            content
        }
    }
}

fn wait_for_startup_state(
    window: &mut gpui::VisualTestContext,
    shell: &Entity<super::AppShell>,
    phase: &str,
    predicate: impl Fn(&super::AppShell) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        window.run_until_parked();
        let reached = window.update(|_, cx| predicate(shell.read(cx)));
        if reached {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for runtime startup {phase}"
        );
    }
}

fn retry_button_is_disabled(window: &mut gpui::VisualTestContext) -> Option<bool> {
    window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .find(|snapshot| {
                snapshot.role() == Some(gpui::Role::Button) && snapshot.label() == Some("Retry")
            })
            .map(|snapshot| snapshot.disabled() == Some(true))
    })
}

fn click_retry(
    window: &mut gpui::VisualTestContext,
    position: gpui::Point<gpui::Pixels>,
    shell: &Entity<super::AppShell>,
) {
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.dispatch_event(
            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        assert!(shell.read(cx).runtime_bootstrap_task.is_some());
    });
}

#[gpui::test]
fn runtime_bootstrap_retry_recovers_after_the_data_directory_is_repaired(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);

    let scratch = tempfile::tempdir().expect("temporary runtime root");
    let data_dir = scratch.path().join("runtime");
    std::fs::write(&data_dir, b"not a directory").expect("create invalid runtime root");

    let launch_data_dir = data_dir.clone();
    let (harness, window) = test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                AppLaunch {
                    data_dir: Some(launch_data_dir.clone()),
                    fixture: Some(fixture_snapshot(AppScreen::NoSeats)),
                    provider_usage_fixture: None,
                    capture_decision: None,
                    capture_answered: false,
                    capture_retry_proposal: false,
                },
            )
        });
        RuntimeStartupHarness {
            shell,
            render_shell: true,
        }
    });
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());

    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.capture_mode = false;
            shell.start_runtime_host(cx);
            assert!(shell.runtime_bootstrap_task.is_some());
        });
    });
    wait_for_startup_state(window, &shell, "failure", |shell| {
        shell.runtime_bootstrap_task.is_none()
            && shell.runtime_startup_error.as_deref() == Some("App data directory is unavailable")
    });

    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(window.update(|_, cx| { shell.read(cx).destination == super::AppDestination::Inbox }));
    let labels = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .filter_map(|snapshot| snapshot.label().map(str::to_owned))
            .collect::<Vec<_>>()
    });
    assert!(
        labels
            .iter()
            .any(|label| label == "Runtime could not start")
    );
    assert!(
        labels
            .iter()
            .any(|label| label == "App data directory is unavailable")
    );
    assert_eq!(retry_button_is_disabled(window), Some(false));
    let retry_bounds = window
        .debug_bounds("runtime-bootstrap-retry")
        .expect("rendered startup Retry button");

    std::fs::remove_file(&data_dir).expect("remove invalid temporary runtime root");
    std::fs::create_dir(&data_dir).expect("repair temporary runtime root");
    click_retry(window, retry_bounds.center(), &shell);
    assert_eq!(retry_button_is_disabled(window), Some(true));
    window.update(|_, cx| {
        harness.update(cx, |harness, cx| {
            harness.render_shell = false;
            cx.notify();
        });
    });

    wait_for_startup_state(window, &shell, "recovery", |shell| {
        shell.runtime_bootstrap_task.is_none()
            && shell.runtime_startup_error.is_none()
            && shell.runtime_host.is_some()
    });

    // Drop the temporary RuntimeHost before its temporary data directory goes away.
    window.update(|_, cx| {
        shell.update(cx, |shell, _| {
            shell.runtime_data = None;
            shell.runtime_host = None;
        });
    });
}
