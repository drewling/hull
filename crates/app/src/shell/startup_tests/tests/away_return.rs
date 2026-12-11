use super::*;
use crate::away::footer::AwayFooterStatus;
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
    window.simulate_resize(gpui::size(gpui::px(760.), gpui::px(480.)));
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(true, cx)));
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Away && !away.footer_state().busy
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let title = window
        .debug_bounds("hull-welcome-title")
        .expect("empty Hull chat shows its welcome");
    window.update(|window, _| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let badge = snapshots
            .iter()
            .find(|item| {
                item.label() == Some("Away is on") && item.role() == Some(gpui::Role::Status)
            })
            .expect("Away is on");
        assert!(
            badge.bounds().bottom() <= title.top(),
            "the badge floats above the welcome"
        );
    });
    window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(false, cx)));
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Present && !away.footer_state().busy
        })
        .await;
    // The badge remains mounted while its exit animation runs.
    window.executor().advance_clock(Duration::from_secs(1));
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Away is on"))
        );
    });
    assert_eq!(
        window.debug_bounds("hull-welcome-title"),
        Some(title),
        "toggling Away moves nothing underneath"
    );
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

#[gpui::test]
async fn clearing_the_briefing_hides_it_for_good_and_keeps_the_away_switch(
    cx: &mut gpui::TestAppContext,
) {
    use crate::away::footer::AwayBriefingState;

    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        cx.set_global(crate::voice_preferences::VoicePreferences::load(Some(
            root.path(),
        )));
    });
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let away = window.update(|_, cx| shell.read(cx).away.clone());
    for mode in [true, false] {
        window
            .condition(&away, |away, _| !away.footer_state().busy)
            .await;
        window.update(|_, cx| away.update(cx, |away, cx| away.request_mode(mode, cx)));
    }
    window
        .condition(&away, |away, _| {
            away.footer_state().briefing == AwayBriefingState::Available
        })
        .await;
    window.update(|_, cx| {
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::ShowAwayBriefing)
        });
    });
    wait_for_briefing(window, &shell).await;

    // Clearing it from the open briefing closes the briefing too.
    window.update(|window, cx| {
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::ClearAwayBriefing)
        });
        window.draw(cx).clear(cx);
    });
    window.update(|_, cx| {
        assert_ne!(
            shell.read(cx).destination,
            crate::shell::AppDestination::AwayBriefing
        );
        assert_eq!(
            away.read(cx).footer_state().briefing,
            AwayBriefingState::Hidden
        );
        assert_eq!(
            away.read(cx).footer_state().status,
            AwayFooterStatus::Present
        );
    });

    // A relaunch reads the same Away interval and still has no briefing.
    let (preferences, data) = window.update(|_, cx| {
        (
            crate::voice_preferences::VoicePreferences::load(Some(root.path())),
            shell.read(cx).host_runtime_data().unwrap(),
        )
    });
    assert!(preferences.dismissed_away_briefing.is_some());
    window.update(|_, cx| {
        cx.set_global(preferences);
        away.update(cx, |away, cx| away.connect(data, false, cx));
    });
    window
        .condition(&away, |away, _| {
            away.footer_state().status == AwayFooterStatus::Present
                && !away.footer_state().busy
                && away.returned == crate::away::Returned::Checked
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            away.read(cx).footer_state().briefing,
            AwayBriefingState::Hidden
        );
    });
}
