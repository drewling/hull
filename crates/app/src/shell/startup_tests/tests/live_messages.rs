use super::*;
use crate::{runtime_data::test_support, seat_view::SeatViewTarget, shell::AppDestination};
use hull_core::SeatId;
use hull_runtime::ShutdownMode;

fn serve_gated_reply(
    listener: &std::net::TcpListener,
    started: tokio::sync::oneshot::Sender<()>,
    release: &std::sync::mpsc::Receiver<()>,
) {
    let (mut socket, _) = listener.accept().unwrap();
    let _request = read_request(&mut socket);
    started.send(()).unwrap();
    release
        .recv_timeout(std::time::Duration::from_secs(20))
        .unwrap();
    let chunk = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{"content":"Reply completed while inactive."},"finish_reason":null}]});
    let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn serve_early_reply(
    listener: &std::net::TcpListener,
    started: tokio::sync::oneshot::Sender<()>,
    release: &std::sync::mpsc::Receiver<()>,
) {
    let (mut socket, _) = listener.accept().unwrap();
    let _request = read_request(&mut socket);
    let delta = "data: {\"choices\":[{\"delta\":{\"content\":\"Early external reply\"}}]}\n\n";
    let finish =
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{delta}", delta.len() + finish.len()).unwrap();
    socket.flush().unwrap();
    started.send(()).unwrap();
    release
        .recv_timeout(std::time::Duration::from_secs(20))
        .unwrap();
    socket.write_all(finish.as_bytes()).unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The mounted journey keeps the gated response, inactive window and observed completion together."
)]
async fn hull_chat_updates_after_completion_while_test_window_is_inactive(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::local_project_fixture();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(executor);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let route = serde_json::json!({"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":format!("http://{}/v1", listener.local_addr().unwrap()),"api_key_env":"PATH","model":"fixture"}]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&route).unwrap(),
    )
    .unwrap();
    let (started, received) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || serve_gated_reply(&listener, started, &held));
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    let (chat, host) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.hull_conversation.clone().unwrap(),
            shell.host_runtime_data().unwrap(),
        )
    });
    let target = SeatViewTarget {
        project: None,
        seat: host.hull_seat_id(),
    };
    let mut changes = host.subscribe_changes();
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Please respond once.");
    window.simulate_keystrokes("enter");
    let timeout = window.executor().timer(std::time::Duration::from_secs(10));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(received), Box::pin(timeout)).await,
            futures_util::future::Either::Left((Ok(()), _))
        ),
        "provider request must start"
    );
    let run = host
        .seat_run_state(target)
        .await
        .unwrap()
        .expect("run must be active")
        .run;
    let transcript = window.update(|_, cx| crate::seat_view::tests::transcript(chat.read(cx)));
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(10),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Stop response"))
        },
    )
    .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.set_destination(AppDestination::Inbox, cx)
        });
    });
    window.deactivate_window();
    assert!(!window.update(|window, _| window.is_window_active()));
    release.send(()).unwrap();
    let completed = host
        .executor()
        .spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Ok(hull_runtime::RuntimeChange::Run(change)) = changes.recv().await
                        && change.run == run
                        && change.state == Some(hull_core::RunState::Completed)
                    {
                        break;
                    }
                }
            })
            .await
        })
        .await
        .unwrap();
    completed.expect("run should complete durably");
    server.join().unwrap();
    window
        .condition(&transcript, |view, _| {
            crate::transcript::tests::settled_copy_target(view, "Reply completed while inactive.")
                .is_some()
        })
        .await;
    assert!(host.seat_run_state(target).await.unwrap().is_none());
    window.update(|window, cx| {
        assert!(
            !window.is_window_active(),
            "test must not reactivate the window"
        );
        window.draw(cx).clear(cx);
    });
    let snapshots = window.update(|window, _| gpui_kit::base::test_support::snapshots(window));
    assert!(
        !snapshots
            .iter()
            .any(|item| item.label() == Some("Stop response")),
        "completed run must clear Stop"
    );
    assert!(window.debug_bounds("hull-unread-dot").is_some());
    let entry = window
        .debug_bounds("sidebar-hull-conversation")
        .or_else(|| window.debug_bounds("rail-hull-conversation"))
        .expect("Hull entry is visible");
    window.simulate_click(entry.center(), gpui::Modifiers::default());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert_eq!(shell.read(cx).destination, AppDestination::HullConversation);
    });
    assert!(window.debug_bounds("hull-unread-dot").is_none());
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Covers external generation through the mounted shell and transcript."
)]
async fn opening_an_active_external_seat_shows_early_output(cx: &mut gpui::TestAppContext) {
    use crate::test_wait::RealCondition as _;
    cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::local_project_fixture();
    let project = data.project();
    let seat = SeatId::new();
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .unwrap();
    executor
        .block_on(runtime.create_task(project, task, "Work".into(), seat))
        .unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop((data, runtime, executor));

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let route = serde_json::json!({"default_route":"local","routes":[{"id":"local","provider_id":"local","provider":"chat_completions","endpoint":format!("http://{}/v1", listener.local_addr().unwrap()),"api_key_env":"PATH","model":"fixture"}]});
    std::fs::write(
        hull_runtime::host_provider_routes_path(root.path()),
        serde_json::to_vec(&route).unwrap(),
    )
    .unwrap();
    let (started, received) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || serve_early_reply(&listener, started, &held));
    let shell_path = controlled_shell(root.path(), "exec /bin/sh -c \"$3\"");
    let launch = initialized_scratch_launch(cx, root.path(), &shell_path);
    let (shell, window) = cx.add_window_view(|window, cx| AppShell::new(window, cx, launch));
    window
        .condition(&shell, |shell, _| {
            shell.destination_restore_finished && shell.hull_conversation.is_some()
        })
        .await;
    window.update(|_, cx| {
        shell.update(cx, |shell, cx| {
            shell.switch_project(project, "Test project".into(), true, cx)
        })
    });
    window
        .condition(&shell, |shell, _| {
            shell.snapshot.seats.iter().any(|item| item.seat == seat)
        })
        .await;
    let host = window.update(|_, cx| shell.read(cx).host_runtime_data().unwrap());
    let run = hull_core::RunId::new();
    let runtime = host.runtime.clone();
    let generation = host.executor().spawn(async move {
        runtime
            .generate(
                seat,
                hull_runtime::SeatMessageExecution {
                    run,
                    work: Some((hull_core::Scope::new(project, None, None).unwrap(), task)),
                    route: hull_runtime::RouteId::from("local"),
                    max_output_tokens: Some(32),
                },
                Vec::new(),
                None,
            )
            .await
    });
    let timeout = window.executor().timer(std::time::Duration::from_secs(10));
    assert!(matches!(
        futures_util::future::select(Box::pin(received), Box::pin(timeout)).await,
        futures_util::future::Either::Left((Ok(()), _))
    ));
    let mut observer = host.runtime.observe_live_response(run).unwrap();
    let mut deadline = Box::pin(window.executor().timer(std::time::Duration::from_secs(10)));
    while host
        .runtime
        .live_response(run)
        .is_none_or(|output| output.text != "Early external reply")
    {
        assert!(matches!(
            futures_util::future::select(Box::pin(observer.recv()), deadline.as_mut()).await,
            futures_util::future::Either::Left((Some(()), _))
        ));
    }
    drop(observer);
    window.update(|_, cx| {
        let sidebar = shell.read(cx).sidebar.clone();
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::OpenSeat(seat))
        });
    });
    window
        .real_condition_for(
            &shell,
            std::time::Duration::from_secs(10),
            "external seat view opens",
            |shell, _| shell.seat_view.is_some(),
        )
        .await;
    let transcript = window.update(|_, cx| {
        let shell = shell.read(cx);
        crate::seat_view::tests::transcript(shell.seat_view.as_ref().unwrap().read(cx))
    });
    window
        .real_condition_for(
            &transcript,
            std::time::Duration::from_secs(10),
            "early output visible",
            |view, _| {
                crate::transcript::tests::diagnostic(view, Some("Early external reply"))
                    .contains("provisional_match=true")
            },
        )
        .await;
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(10),
        |items| {
            items
                .iter()
                .any(|item| item.label() == Some("Worker responding") && item.visible())
        },
    )
    .await;
    release.send(()).unwrap();
    generation.await.unwrap().unwrap();
    server.join().unwrap();
}
