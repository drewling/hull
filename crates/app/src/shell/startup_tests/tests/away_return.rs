use super::*;
use crate::away::footer::AwayFooterStatus;
use gpui::AppContext as _;
use std::time::Duration;

fn question_provider(
    root: &std::path::Path,
) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let route = serde_json::json!({"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":format!("http://{}/v1", listener.local_addr().unwrap()),"api_key_env":"PATH","model":"fixture"}]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root),
        serde_json::to_vec(&route).unwrap(),
    )
    .unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || serve_question(&listener, &wait));
    (release, server)
}

#[gpui::test]
async fn away_page_notice_clears_on_departure_without_erasing_rapid_return(
    cx: &mut gpui::TestAppContext,
) {
    use crate::away::{AwayEvent, AwayPageNotice};
    use crate::toast_stack::ToastWindowExt as _;
    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = mount_shell_with_toasts(cx, launch);
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&shell, |shell, _| shell.destination_restore_finished)
        .await;
    let failure = std::rc::Rc::new(());
    window.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            shell.open_away_briefing(window, cx);
            let away = shell.away.clone();
            shell.on_away_event(
                &away,
                &AwayEvent::BriefingPageFailed(failure.clone()),
                window,
                cx,
            );
        });
        assert!(window.has_toast::<AwayPageNotice>(cx));
        shell.update(cx, |shell, cx| shell.dismiss_away_briefing(window, cx));
    });
    window.run_until_parked();
    clock.advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    window.update(|window, cx| {
        assert!(!window.has_toast::<AwayPageNotice>(cx));
        shell.update(cx, |shell, cx| {
            shell.open_away_briefing(window, cx);
            let away = shell.away.clone();
            shell.on_away_event(
                &away,
                &AwayEvent::BriefingPageFailed(failure.clone()),
                window,
                cx,
            );
            shell.dismiss_away_briefing(window, cx);
            shell.open_away_briefing(window, cx);
            shell.on_away_event(
                &away,
                &AwayEvent::BriefingPageFailed(failure.clone()),
                window,
                cx,
            );
        });
    });
    window.run_until_parked();
    window.update(|window, cx| assert!(window.has_toast::<AwayPageNotice>(cx)));
}

#[gpui::test]
async fn reopening_failed_briefing_keeps_retry_after_toast_expiry(cx: &mut gpui::TestAppContext) {
    use crate::toast_stack::ToastWindowExt as _;
    let clock = cx.executor();
    clock.allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let mounted = slot.clone();
    let (_root, window) = cx.add_window_view(move |window, cx| {
        let shell = cx.new(|cx| AppShell::new(window, cx, launch));
        *mounted.borrow_mut() = Some(shell.clone());
        gpui_kit::base::Root::new(shell, window, cx)
    });
    let shell = slot.borrow().clone().expect("mounted shell");
    window.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(900.)));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let away = window.update(|_, cx| shell.read(cx).away.clone());
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Present
                && !away.footer_state().busy
                && away.returned == crate::away::Returned::Checked
        })
        .await;
    let failure = std::rc::Rc::new(());
    window.update(|window, cx| {
        away.update(cx, |away, _| away.briefing_failure = Some(failure.clone()));
        shell.update(cx, |shell, cx| shell.open_away_briefing(window, cx));
    });
    window.run_until_parked();
    window.update(|window, cx| {
        let notification = window.toasts(cx).first().cloned().expect("failure toast");
        notification.update(cx, |notice, cx| notice.dismiss(window, cx));
        shell.update(cx, |shell, cx| {
            shell.dismiss_away_briefing(window, cx);
            shell.open_away_briefing(window, cx);
        });
        assert!(
            away.read(cx)
                .briefing_failure
                .as_ref()
                .is_some_and(|live| std::rc::Rc::ptr_eq(live, &failure)),
            "reopening retains the same failure without retrying"
        );
    });
    let items = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items.iter().any(|item| {
                item.label() == Some("Retry")
                    && item.bounds().top() >= gpui::px(0.)
                    && item.bounds().bottom() <= gpui::px(900.)
            })
        },
    )
    .await;
    assert_eq!(
        items
            .iter()
            .filter(|item| item.label() == Some("Retry"))
            .count(),
        1
    );
    clock.advance_clock(Duration::from_secs(8));
    window.run_until_parked();
    clock.advance_clock(Duration::from_millis(300));
    window.run_until_parked();
    let retry = window.update(|window, cx| {
        assert!(away.read(cx).briefing_failure.is_some());
        window.draw(cx).clear(cx);
        let items = gpui_kit::base::test_support::snapshots(window);
        let mut retries = items
            .iter()
            .filter(|item| matches!(item.label(), Some("Retry" | "Retry briefing")));
        let retry = retries.next().expect("content Retry after expiry");
        assert_eq!(retry.label(), Some("Retry briefing"));
        assert_eq!(
            retry.path().last(),
            Some(&gpui::ElementId::from("away-briefing-content-retry"))
        );
        assert!(retries.next().is_none());
        retry.bounds()
    });
    let replacement = std::rc::Rc::new(());
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseDownEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        away.update(cx, |away, _| {
            away.briefing_failure = Some(replacement.clone())
        });
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::MouseUpEvent {
                position: retry.center(),
                button: gpui::MouseButton::Left,
                modifiers: gpui::Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
        assert!(
            away.read(cx)
                .briefing_failure
                .as_ref()
                .is_some_and(|live| std::rc::Rc::ptr_eq(live, &replacement))
        );
        window.draw(cx).clear(cx);
    });
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    window
        .condition(&away, |away, _| away.briefing_failure.is_none())
        .await;
}

#[gpui::test]
async fn away_switch_recovers_when_foreground_reads_are_busy(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let (away, data) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.away.clone(),
            shell
                .host_runtime_data()
                .unwrap()
                .for_project(hull_core::ProjectId::new(), "Unused"),
        )
    });
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Present && !away.footer_state().busy
        })
        .await;
    let guards = crate::runtime_data::test_support::occupy_read_slots(&data, window).await;
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(true, cx)));
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Away && !away.footer_state().busy
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Away is on")
                    && item.role() == Some(gpui::Role::Status))
        );
    });
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(false, cx)));
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Present && !away.footer_state().busy
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Away is on"))
        );
    });
    drop(guards);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The admitted question and pressured Away return are one mounted scenario."
)]
async fn returning_with_a_pending_hull_question_opens_the_briefing(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let (release, server) = question_provider(root.path());
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let (chat, away, pressure_data) = window.update(|_, cx| {
        let shell = shell.read(cx);
        assert!(shell.runtime_data.is_none());
        (
            shell.hull_conversation.clone().unwrap(),
            shell.away.clone(),
            shell
                .host_runtime_data()
                .unwrap()
                .for_project(hull_core::ProjectId::new(), "Unused"),
        )
    });
    window
        .condition(&away, |away, _| {
            matches!(away.footer_state().status, AwayFooterStatus::Present)
                && !away.footer_state().busy
        })
        .await;
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(true, cx)));
    window
        .condition(&away, |away, _| {
            matches!(away.footer_state().status, AwayFooterStatus::Away)
                && !away.footer_state().busy
        })
        .await;
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Ask me a question");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Send message"))
        },
    )
    .await;
    window.simulate_keystrokes("enter");
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Stop response"))
        },
    )
    .await;
    release.send(()).unwrap();
    server.join().unwrap();
    window
        .condition(&shell, |shell, cx| {
            shell.workspace_inbox_count.read(cx).state
                == crate::decisions::InboxCountState::Ready(1)
        })
        .await;
    let guards = crate::runtime_data::test_support::occupy_read_slots(&pressure_data, window).await;
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(false, cx)));
    window
        .condition(&away, |away, _| {
            matches!(away.footer_state().status, AwayFooterStatus::Present)
                && !away.footer_state().busy
        })
        .await;
    wait_for_briefing(window, &shell).await;
    drop(guards);
}

async fn wait_for_briefing(window: &mut gpui::VisualTestContext, shell: &gpui::Entity<AppShell>) {
    window
        .condition(shell, |shell, _| {
            shell.destination == crate::shell::AppDestination::AwayBriefing
        })
        .await;
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| items.iter().any(|item| item.label() == Some("Done")),
    )
    .await;
    assert!(snapshots.iter().any(|item| item.label() == Some("Done")));
}
