use super::*;
use crate::{runtime_data::test_support, seat_view::SeatViewTarget};
use futures_util::FutureExt as _;
use hull_core::{CommandId, LastActivity, SeatId};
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
    expected: &str,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let actual = window.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        if actual.as_deref() == Some(expected) {
            return;
        }
        if std::time::Instant::now() >= deadline {
            let (labels, destination, diagnostic) = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let labels = gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .filter_map(|item| item.label().map(|label| (label.to_owned(), item.bounds())))
                    .collect::<Vec<_>>();
                let shell = shell.read(cx);
                (
                    labels,
                    format!("{:?}", shell.destination),
                    crate::seat_view::tests::diagnostic(
                        shell.hull_conversation.as_ref().unwrap().read(cx),
                        cx,
                    ),
                )
            });
            panic!(
                "copy did not reach clipboard: expected={expected:?}; actual={actual:?}; destination={destination}; labels_and_bounds={labels:?}; diagnostic={diagnostic}"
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
    reason = "Mounted live messaging covers the real seat, Hull response, and sidebar without navigation."
)]
async fn inbound_seat_message_refreshes_open_hull_and_sidebar(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    let (root, store, runtime, executor, data) = test_support::decision_runtime_fixture();
    let project = data.project();
    let seat = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            seat,
            "Worker".into(),
            "worker".into(),
        ))
        .unwrap();
    let lead = SeatId::new();
    executor
        .block_on(runtime.create_seat(
            CommandId::new(),
            project,
            lead,
            "Lead".into(),
            "lead".into(),
        ))
        .unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    drop(data);
    drop(runtime);
    drop(store);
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
    let snapshots =
        std::panic::AssertUnwindSafe(crate::notification_test_support::wait_for_rendered_view(
            window,
            std::time::Duration::from_secs(10),
            |items| {
                let lead = items.iter().find(|item| {
                    item.label().is_some_and(|label| {
                        label.starts_with("Copy message ") && label.ends_with(" from Lead")
                    })
                });
                lead.is_some_and(|lead| {
                    items.iter().any(|item| {
                        item.label().is_some_and(|label| {
                            label.starts_with("Copy message ") && label.ends_with(" from Hull")
                        }) && item.bounds().origin.y > lead.bounds().origin.y
                    })
                })
            },
        ))
        .catch_unwind()
        .await;
    let snapshots = match snapshots {
        Ok(snapshots) => snapshots,
        Err(_) => {
            let (labels, host, destination, roster, diagnostic) = window.update(|window, cx| {
                window.draw(cx).clear(cx);
                let labels = gpui_kit::base::test_support::snapshots(window)
                    .iter()
                    .filter_map(|item| item.label().map(str::to_owned))
                    .collect::<Vec<_>>();
                let shell = shell.read(cx);
                (
                    labels,
                    shell.host_runtime_data().unwrap(),
                    format!("{:?}", shell.destination),
                    format!("{:?}", shell.snapshot.seats),
                    crate::seat_view::tests::diagnostic(
                        shell.hull_conversation.as_ref().unwrap().read(cx),
                        cx,
                    ),
                )
            });
            let runs = host
                .load_seat_transcript_runs(SeatViewTarget {
                    project: None,
                    seat: SeatId::HULL_LEAD,
                })
                .await;
            panic!(
                "live chain did not render: destination={destination}; roster={roster}; labels={labels:?}; durable_hull_runs={runs:?}; diagnostic={diagnostic}"
            );
        }
    };
    let lead_copy = snapshots
        .iter()
        .find(|item| {
            item.label().is_some_and(|label| {
                label.starts_with("Copy message ") && label.ends_with(" from Lead")
            })
        })
        .unwrap()
        .bounds();
    window.simulate_click(lead_copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(
        window,
        &shell,
        "Message from Lead on Test project:\n\nSeat says the work is finished.",
    )
    .await;
    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    let lead_copy = snapshots
        .iter()
        .find(|item| {
            item.label().is_some_and(|label| {
                label.starts_with("Copy message ") && label.ends_with(" from Lead")
            })
        })
        .expect("Lead copy remains visible after the first click")
        .bounds();
    let copy = snapshots
        .iter()
        .filter(|item| {
            item.label().is_some_and(|label| {
                label.starts_with("Copy message ") && label.ends_with(" from Hull")
            }) && item.bounds().origin.y > lead_copy.origin.y
        })
        .max_by(|left, right| {
            left.bounds()
                .origin
                .y
                .partial_cmp(&right.bounds().origin.y)
                .unwrap()
        })
        .unwrap()
        .bounds();
    window.simulate_click(copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(window, &shell, "Hull received the seat report.").await;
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
