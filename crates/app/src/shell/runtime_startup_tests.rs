use crate::{
    fixtures::{AppScreen, fixture_snapshot},
    launch::AppLaunch,
};
use futures_util::{FutureExt as _, StreamExt as _};
use gpui::{AppContext as _, Entity, IntoElement, ParentElement, Render, Styled};

static SHARED_RUNTIME_HOST_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_shared_runtime_host_test() -> std::sync::MutexGuard<'static, ()> {
    SHARED_RUNTIME_HOST_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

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

fn wait_for_briefing_state(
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

fn runtime_bootstrap_condition(
    window: &mut gpui::VisualTestContext,
    shell: &Entity<super::AppShell>,
    timeout: std::time::Duration,
    predicate: &dyn Fn(&super::AppShell) -> bool,
) -> bool {
    let background_executor = window.executor();
    let mut notifications = window.notifications(shell);
    let foreground_executor = window.foreground_executor().clone();
    foreground_executor.block_test(async {
        let timeout = background_executor.timer(timeout).fuse();
        futures_util::pin_mut!(timeout);

        loop {
            let reached = window.update(|_, cx| {
                let shell = shell.read(cx);
                shell
                    .runtime_bootstrap_task
                    .as_ref()
                    .map_or(true, |task| task.is_ready())
                    && predicate(shell)
            });
            if reached {
                return true;
            }

            let notification = notifications.next().fuse();
            futures_util::pin_mut!(notification);
            futures_util::select! {
                _ = notification => {},
                _ = timeout => return false,
            }
        }
    })
}

fn wait_for_runtime_bootstrap(
    window: &mut gpui::VisualTestContext,
    shell: &Entity<super::AppShell>,
    phase: &str,
    predicate: impl Fn(&super::AppShell) -> bool,
) {
    assert!(
        runtime_bootstrap_condition(
            window,
            shell,
            std::time::Duration::from_secs(60),
            &predicate,
        ),
        "timed out waiting for runtime startup {phase}"
    );
    assert!(
        window.update(|_, cx| predicate(shell.read(cx))),
        "runtime startup {phase} did not reach the expected state"
    );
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

fn seed_away_return_interval(
    data: &super::runtime_data::RuntimeHostData,
    interval: hull_core::AwayIntervalId,
) {
    let seed_executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("presence setup executor starts");
    seed_executor.block_on(async {
        let policy = data.load_away_policy().await.expect("Away policy loads");
        data.set_away_presence(hull_core::SetPresenceInput {
            command_id: hull_core::CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Away,
            interval: Some(interval),
        })
        .await
        .expect("Away transition persists");
        let policy = data.load_away_policy().await.expect("Away policy reloads");
        data.set_away_presence(hull_core::SetPresenceInput {
            command_id: hull_core::CommandId::new(),
            actor: hull_core::Actor::User,
            expected_revision: policy.revision,
            mode: hull_core::PresenceMode::Present,
            interval: Some(interval),
        })
        .await
        .expect("Present transition persists");
    });
}

fn mount_runtime_startup_harness(
    test_cx: &mut gpui::TestAppContext,
    data_dir: std::path::PathBuf,
) -> (Entity<RuntimeStartupHarness>, &mut gpui::VisualTestContext) {
    test_cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| {
            super::AppShell::new(
                window,
                cx,
                AppLaunch {
                    data_dir: Some(data_dir),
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
    })
}

fn has_accessible_button(window: &mut gpui::VisualTestContext, label: &str) -> bool {
    window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .into_iter()
            .any(|snapshot| {
                snapshot.role() == Some(gpui::Role::Button) && snapshot.label() == Some(label)
            })
    })
}

#[gpui::test]
fn runtime_bootstrap_retry_recovers_after_the_data_directory_is_repaired(
    test_cx: &mut gpui::TestAppContext,
) {
    let _runtime_host_test_lock = lock_shared_runtime_host_test();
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
    wait_for_runtime_bootstrap(window, &shell, "failure", |shell| {
        shell.runtime_bootstrap_task.is_none()
            && shell.runtime_startup_error.as_deref() == Some("App data directory is unavailable")
    });
    assert!(!runtime_bootstrap_condition(
        window,
        &shell,
        std::time::Duration::from_millis(1),
        &|_| false,
    ));
    assert!(window.update(|_, cx| {
        let shell = shell.read(cx);
        shell.runtime_bootstrap_task.is_none()
            && shell.runtime_startup_error.as_deref() == Some("App data directory is unavailable")
    }));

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

    wait_for_runtime_bootstrap(window, &shell, "recovery", |shell| {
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

#[gpui::test]
fn returned_briefing_context_failure_keeps_retry_and_unseen_state_with_real_runtime(
    test_cx: &mut gpui::TestAppContext,
) {
    let _runtime_host_test_lock = lock_shared_runtime_host_test();
    test_cx.executor().allow_parking();
    test_cx.update(gpui_kit::init);

    let scratch = tempfile::tempdir().expect("temporary runtime root");
    let data_dir = scratch.path().join("runtime");
    let host = super::runtime_data::RuntimeHost::shared_at(data_dir.clone())
        .expect("real RuntimeHost starts");
    let data = host.data();
    let interval = hull_core::AwayIntervalId::new();
    seed_away_return_interval(&data, interval);

    let (harness, window) = mount_runtime_startup_harness(test_cx, data_dir.clone());
    let shell = window.update(|_, cx| harness.read(cx).shell.clone());
    window.simulate_resize(gpui::size(gpui::px(900.), gpui::px(600.)));
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.capture_mode = false;
            shell.start_runtime_host(cx);
        });
    });
    wait_for_briefing_state(
        window,
        &shell,
        "initial returned briefing failure",
        |shell| {
            shell.runtime_bootstrap_task.is_none()
                && shell.runtime_host.is_some()
                && shell.away_briefing_available()
                && shell.away_briefing_failed()
        },
    );

    let initial_state = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(matches!(
            shell.destination,
            super::AppDestination::ProjectHome
        ));
        shell.away_recovery_state_for_test()
    });
    assert_eq!(initial_state.0, Some(interval));
    assert!(initial_state.1, "initial briefing read should fail");
    assert!(!initial_state.2, "failed activity must remain unseen");
    assert!(!initial_state.3, "failed first page should stop loading");

    window.update(|window, cx| window.draw(cx).clear(cx));
    let footer_retry = has_accessible_button(window, "Retry latest Away briefing");
    assert!(
        footer_retry,
        "the failed first page must expose footer Retry"
    );
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| shell.open_away_briefing(window, cx));
    });

    wait_for_briefing_state(window, &shell, "manual briefing retry failure", |shell| {
        shell.destination == super::AppDestination::AwayBriefing
            && shell.away_briefing_failed()
            && shell.away_recovery_state_for_test().4 > initial_state.4
            && !shell.away_recovery_state_for_test().3
    });
    let retried_state = window.update(|_, cx| shell.read(cx).away_recovery_state_for_test());
    assert_eq!(
        retried_state.0,
        Some(interval),
        "return interval is preserved"
    );
    assert!(retried_state.1);
    assert!(!retried_state.2, "failed retry must not mark activity seen");
    let page_retry = has_accessible_button(window, "Retry");
    assert!(page_retry, "briefing error page must offer another Retry");

    window.update(|_, cx| {
        harness.update(cx, |harness, cx| {
            harness.render_shell = false;
            cx.notify();
        });
        shell.update(cx, |shell, _| {
            shell.runtime_data = None;
            shell.runtime_host = None;
        });
    });
    drop(data);
    drop(host);
}
