use super::*;
use crate::{runtime_data::test_support, seat_view::SeatViewTarget, shell::AppDestination};
use futures_util::FutureExt as _;
use hull_core::{LastActivity, SeatId};
use hull_runtime::ShutdownMode;

#[expect(
    clippy::too_many_lines,
    reason = "The synchronized provider follows each message in the team chain."
)]
fn serve_messages(
    listener: &std::net::TcpListener,
    project: hull_core::ProjectId,
    lead: SeatId,
    worker: SeatId,
    started: tokio::sync::oneshot::Sender<()>,
) {
    let mut started = Some(started);
    for _ in 0..9 {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        if let Some(started) = started.take() {
            started.send(()).unwrap();
        }
        let tools = request["tools"].as_array().unwrap();
        let named = |name: &str| {
            tools
                .iter()
                .filter_map(|tool| tool["function"]["name"].as_str())
                .find(|value| {
                    *value == name || (value.starts_with("hull_") && hex_name(name) == *value)
                })
        };
        let is_host = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| {
                message["role"] == "system"
                    && message["content"]
                        .as_str()
                        .is_some_and(|content| content.starts_with("You are Hull"))
            });
        let user = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find_map(|message| {
                (message["role"] == "user")
                    .then(|| message["content"].as_str())
                    .flatten()
            })
            .unwrap_or("");
        let arguments = if is_host && user.contains("Begin team chain") {
            Some(
                serde_json::json!({"project_id": project, "seat_id": lead, "text":"Lead please start Worker"}),
            )
        } else if !is_host && user.contains("Lead please start Worker") {
            Some(
                serde_json::json!({"project_id": project, "seat_id": worker, "text":"Worker please report"}),
            )
        } else if !is_host && user.contains("Worker please report") {
            Some(
                serde_json::json!({"project_id": project, "seat_id": lead, "text":"Worker reports completion"}),
            )
        } else if !is_host && user.contains("Worker reports completion") {
            Some(serde_json::json!({"to":"Hull","text":"Seat says the work is finished."}))
        } else {
            None
        };
        let arguments = arguments.filter(|wanted| {
            !request["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|message| message["tool_calls"].as_array())
                .flatten()
                .any(|call| {
                    call["function"]["arguments"]
                        .as_str()
                        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
                        .as_ref()
                        == Some(wanted)
                })
        });
        let delta = if let Some(arguments) = arguments {
            let name = named("send_message").expect("seat messaging tool");
            serde_json::json!({"tool_calls":[{"index":0,"id":"call_send","type":"function","function":{"name":name,"arguments":arguments.to_string()}}]})
        } else {
            serde_json::json!({"content": if is_host && user.contains("Begin team chain") { "Initial acknowledgement." } else if is_host { "Hull received the seat report." } else { "Seat finished." }})
        };
        let is_call = delta.get("tool_calls").is_some();
        let chunk = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":delta,"finish_reason":null}]});
        let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":if is_call { "tool_calls" } else { "stop" }}]});
        let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    }
}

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

fn hex_name(name: &str) -> String {
    format!(
        "hull_{}",
        name.as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

async fn wait_for_clipboard(
    window: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<AppShell>,
    category: &'static str,
    expected: &str,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut immediate = None;
    loop {
        let actual = window.update(|_, cx| {
            let actual = cx.read_from_clipboard().and_then(|item| item.text());
            if immediate.is_none() && actual.as_deref() != Some(expected) {
                let shell = shell.read(cx);
                let transcript = crate::seat_view::tests::transcript(
                    shell.hull_conversation.as_ref().unwrap().read(cx),
                );
                let diagnostic = crate::transcript::tests::diagnostic(transcript.read(cx), None);
                let any_copy_feedback = diagnostic
                    .split_once("copy_feedback=")
                    .and_then(|(_, value)| value.split_once(';'))
                    .and_then(|(value, _)| value.parse::<bool>().ok());
                immediate = Some((actual.is_some(), any_copy_feedback));
            }
            actual
        });
        if actual.as_deref() == Some(expected) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            let (copy_button_count, hull_destination, diagnostic) = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let copy_button_count = gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .filter(|item| {
                        item.visible()
                            && item
                                .label()
                                .is_some_and(|label| label.starts_with("Copy message"))
                    })
                    .count();
                let shell = shell.read(cx);
                (
                    copy_button_count,
                    shell.destination == crate::shell::AppDestination::HullConversation,
                    crate::seat_view::tests::diagnostic(
                        shell.hull_conversation.as_ref().unwrap().read(cx),
                        cx,
                    ),
                )
            });
            panic!(
                "copy did not reach clipboard: category={category}; immediate_clipboard_text_present_and_any_copy_feedback={immediate:?}; clipboard_matches_expected={}; visible_copy_button_count={copy_button_count}; hull_destination={hull_destination}; diagnostic={diagnostic}",
                actual.as_deref() == Some(expected)
            );
        }
        window.run_until_parked();
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    }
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

#[gpui::test]
#[ignore = "CI-only flaky live-message refresh; follow-up qitem-hull-ci-live-message-refresh-followup"]
#[expect(
    clippy::too_many_lines,
    reason = "Mounted live messaging covers the real seat, Hull response, and sidebar without navigation."
)]
async fn inbound_seat_message_refreshes_open_hull_and_sidebar(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let (root, runtime, executor, data) = test_support::local_project_fixture();
    let project = data.project();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, seat, "Worker".into(), "worker".into()))
        .unwrap();
    let lead = SeatId::new();
    executor
        .block_on(runtime.create_seat(project, lead, "Lead".into(), "lead".into()))
        .unwrap();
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
    let (finished, completion) = tokio::sync::oneshot::channel();
    let (started, first) = tokio::sync::oneshot::channel();
    let (blocked_done, blocked_wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        serve_messages(&listener, project, lead, seat, started);
        blocked_done.send(()).unwrap();
        finished.send(()).expect("test remains active");
    });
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
    let chat = window.update(|_, cx| shell.read(cx).hull_conversation.clone().unwrap());
    window.update(|window, cx| chat.update(cx, |chat, cx| chat.focus_composer(window, cx)));
    window.simulate_input("Begin team chain");
    window.simulate_keystrokes("enter");
    let timeout = window.executor().timer(std::time::Duration::from_secs(10));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(first), Box::pin(timeout)).await,
            futures_util::future::Either::Left((Ok(()), _))
        ),
        "first provider request did not start"
    );
    window.update(|_, _| {
        blocked_wait
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap()
    });
    let timeout = window.executor().timer(std::time::Duration::from_secs(10));
    match futures_util::future::select(Box::pin(completion), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Ok(()), _)) => server.join().unwrap(),
        _ => panic!("local provider did not finish"),
    }
    let lead_text = "Message from Lead on Test project:\n\nSeat says the work is finished.";
    let hull_text = "Hull received the seat report.";
    let transcript = window.update(|_, cx| crate::seat_view::tests::transcript(chat.read(cx)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let (lead_id, hull_id) = loop {
        let result = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let transcript = transcript.read(cx);
            (
                crate::transcript::tests::settled_copy_target(transcript, lead_text),
                crate::transcript::tests::settled_copy_target(transcript, hull_text),
                crate::transcript::tests::diagnostic(transcript, None),
            )
        });
        if let (Some(lead), Some(hull)) = (result.0, result.1) {
            break (lead, hull);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "live chain did not settle: {}",
            result.2
        );
        window.run_until_parked();
        window
            .executor()
            .timer(std::time::Duration::from_millis(16))
            .await;
    };
    let is_target = |item: &gpui_kit::base::test_support::ElementSnapshot, id: &str| {
        item.path().last() == Some(&gpui::ElementId::from(id.to_owned()))
    };
    let snapshots =
        std::panic::AssertUnwindSafe(crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(10),
            |items| {
                items.iter().any(|item| is_target(item, &lead_id))
                    && items.iter().any(|item| is_target(item, &hull_id))
            },
        ))
        .catch_unwind()
        .await;
    let snapshots = match snapshots {
        Ok(snapshots) => snapshots,
        Err(_) => {
            let (
                lead_copy_target_rendered,
                hull_copy_target_rendered,
                hull_destination,
                roster_count,
                host,
                diagnostic,
            ) = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let snapshots = gpui_kit::base::test_support::snapshots(window);
                let shell = shell.read(cx);
                (
                    snapshots.iter().any(|item| is_target(item, &lead_id)),
                    snapshots.iter().any(|item| is_target(item, &hull_id)),
                    shell.destination == crate::shell::AppDestination::HullConversation,
                    shell.snapshot.seats.len(),
                    shell.host_runtime_data().unwrap(),
                    crate::seat_view::tests::diagnostic(
                        shell.hull_conversation.as_ref().unwrap().read(cx),
                        cx,
                    ),
                )
            });
            let durable_run_count = host
                .load_seat_transcript_runs(SeatViewTarget {
                    project: None,
                    seat: SeatId::HULL_LEAD,
                })
                .await
                .ok()
                .map(|runs| runs.len());
            panic!(
                "live chain did not render: lead_copy_target_rendered={lead_copy_target_rendered}; hull_copy_target_rendered={hull_copy_target_rendered}; hull_destination={hull_destination}; roster_count={roster_count}; durable_hull_run_count={durable_run_count:?}; diagnostic={diagnostic}"
            );
        }
    };
    let lead_copy = snapshots
        .iter()
        .find(|item| is_target(item, &lead_id))
        .expect("lead message copy button is rendered")
        .bounds();
    let hull_copy = snapshots
        .iter()
        .find(|item| is_target(item, &hull_id))
        .expect("Hull message copy button is rendered")
        .bounds();
    window.simulate_mouse_move(lead_copy.center(), None, gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(10),
        |items| {
            items
                .iter()
                .any(|item| item.visible() && is_target(item, &lead_id))
        },
    )
    .await;
    window.simulate_click(lead_copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(window, &shell, "lead report", lead_text).await;
    window.simulate_mouse_move(hull_copy.center(), None, gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(10),
        |items| {
            items
                .iter()
                .any(|item| item.visible() && is_target(item, &hull_id))
        },
    )
    .await;
    window.simulate_click(hull_copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(window, &shell, "Hull response", hull_text).await;
    window
        .condition(&shell, |shell, _| {
            shell
                .snapshot
                .seats
                .iter()
                .any(|item| item.seat == seat && matches!(item.last_activity, LastActivity::At(_)))
        })
        .await;
    window.update(|_, cx| {
        assert_eq!(
            shell.read(cx).destination,
            crate::shell::AppDestination::HullConversation
        )
    });
}
