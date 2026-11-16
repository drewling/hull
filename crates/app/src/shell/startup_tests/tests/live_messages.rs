use super::*;
use crate::{runtime_data::test_support, seat_view::SeatViewTarget};
use futures_util::{FutureExt as _, StreamExt as _};
use hull_core::{CommandId, LastActivity, SeatId};
use hull_runtime::ShutdownMode;

#[expect(
    clippy::too_many_lines,
    reason = "The synchronized provider follows the inline answer and each message through one team chain."
)]
fn serve_messages(
    listener: &std::net::TcpListener,
    project: hull_core::ProjectId,
    lead: SeatId,
    worker: SeatId,
    signals: (
        tokio::sync::oneshot::Sender<()>,
        tokio::sync::oneshot::Sender<()>,
    ),
) {
    let (started, question_requested) = signals;
    let mut started = Some(started);
    let mut question_requested = Some(question_requested);
    let mut asked_user = false;
    let mut answer_continuations = 0;
    for _ in 0..10 {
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
        let messages = request["messages"].as_array().unwrap();
        let is_host = messages.iter().any(|message| {
            message["role"] == "system"
                && message["content"]
                    .as_str()
                    .is_some_and(|content| content.starts_with("You are Hull"))
        });
        let answer_context = messages.last().is_some_and(|message| {
            message["role"] == "user"
                && message["content"].as_str().is_some_and(|content| {
                    content.contains("Use this structured response to continue the same work:")
                })
        });
        if answer_context {
            let content = messages
                .last()
                .and_then(|message| message["content"].as_str())
                .unwrap();
            assert!(
                content.contains("Which direction?") && content.contains("North"),
                "the continuation request must carry the selected answer"
            );
            answer_continuations += 1;
        }
        let user = messages
            .iter()
            .rev()
            .find_map(|message| {
                (message["role"] == "user")
                    .then(|| message["content"].as_str())
                    .flatten()
            })
            .unwrap_or("");
        let asks_user = !is_host && user.contains("Worker please report") && !asked_user;
        let (tool_name, arguments) = if is_host && user.contains("Begin team chain") {
            (
                "send_message",
                Some(
                    serde_json::json!({"project_id": project, "seat_id": lead, "text":"Lead please start Worker"}),
                ),
            )
        } else if !is_host && user.contains("Lead please start Worker") {
            (
                "send_message",
                Some(
                    serde_json::json!({"project_id": project, "seat_id": worker, "text":"Worker please report"}),
                ),
            )
        } else if asks_user {
            (
                "project.ask_user",
                Some(
                    serde_json::json!({"question":"Which direction?", "options":["North", "South"]}),
                ),
            )
        } else if answer_context {
            (
                "send_message",
                Some(
                    serde_json::json!({"project_id": project, "seat_id": lead, "text":"Worker reports completion"}),
                ),
            )
        } else if !is_host && user.contains("Worker reports completion") {
            (
                "send_message",
                Some(serde_json::json!({"to":"Hull","text":"Seat says the work is finished."})),
            )
        } else {
            ("send_message", None)
        };
        let arguments = arguments.filter(|wanted| {
            !messages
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
            let name = named(tool_name).expect(if tool_name == "project.ask_user" {
                "project ask_user tool"
            } else {
                "seat messaging tool"
            });
            if tool_name == "project.ask_user" {
                asked_user = true;
                if let Some(requested) = question_requested.take() {
                    requested.send(()).unwrap();
                }
            }
            let call_id = if tool_name == "project.ask_user" {
                "call_question"
            } else {
                "call_send"
            };
            serde_json::json!({"tool_calls":[{"index":0,"id":call_id,"type":"function","function":{"name":name,"arguments":arguments.to_string()}}]})
        } else {
            serde_json::json!({"content": if is_host && user.contains("Begin team chain") { "Initial acknowledgement." } else if is_host { "Hull received the seat report." } else { "Seat finished." }})
        };
        let is_call = delta.get("tool_calls").is_some();
        let chunk = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":delta,"finish_reason":null}]});
        let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":if is_call { "tool_calls" } else { "stop" }}]});
        let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    }
    assert!(asked_user, "the worker must ask the user once");
    assert_eq!(
        answer_continuations, 1,
        "the worker must continue once after the answer"
    );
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
    reason = "The mounted journey keeps the gated response, inactive window and observed completion together."
)]
async fn hull_chat_updates_after_completion_while_test_window_is_inactive(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let (root, store, runtime, executor, data) = test_support::decision_runtime_fixture();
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
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Mounted live messaging covers the worker question, inline answer, continuation, and Hull response."
)]
async fn inbound_seat_question_is_answered_inline_and_continues_once(
    cx: &mut gpui::TestAppContext,
) {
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
    let (question_requested, question) = tokio::sync::oneshot::channel();
    let (blocked_done, blocked_wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        serve_messages(
            &listener,
            project,
            lead,
            seat,
            (started, question_requested),
        );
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
    let (chat, host) = window.update(|_, cx| {
        let shell = shell.read(cx);
        (
            shell.hull_conversation.clone().unwrap(),
            shell.host_runtime_data().unwrap(),
        )
    });
    let (mut admitted, _provisional) = host.subscribe_run_streams();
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
    let timeout = window.executor().timer(std::time::Duration::from_secs(10));
    assert!(
        matches!(
            futures_util::future::select(Box::pin(question), Box::pin(timeout)).await,
            futures_util::future::Either::Left((Ok(()), _))
        ),
        "worker must request an inline question"
    );
    let sidebar = window.update(|_, cx| shell.read(cx).sidebar.clone());
    window.update(|_, cx| {
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::OpenSeat(seat))
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.destination == crate::shell::AppDestination::Seats && shell.seat_view.is_some()
        })
        .await;
    let worker_transcript = window.update(|_, cx| {
        let worker = shell.read(cx).seat_view.clone().unwrap();
        crate::seat_view::tests::transcript(worker.read(cx))
    });
    let worker_target = SeatViewTarget {
        project: Some(project),
        seat,
    };
    let mut worker_updates = window.notifications(&worker_transcript);
    let mut question_timeout =
        Box::pin(window.executor().timer(std::time::Duration::from_secs(10)));
    let editor = loop {
        window.update(|window, cx| window.draw(cx).clear(cx));
        if let Some(bounds) = window.debug_bounds("inbox-answer-editor") {
            break bounds;
        }
        match futures_util::future::select(worker_updates.next(), question_timeout).await {
            futures_util::future::Either::Left((Some(()), remaining)) => {
                question_timeout = remaining;
            }
            futures_util::future::Either::Left((None, _)) => {
                panic!("worker transcript was dropped while waiting for its question")
            }
            futures_util::future::Either::Right(_) => {
                let (labels, diagnostic, destination) = window.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    let labels = gpui_kit::base::test_support::snapshots(window)
                        .iter()
                        .filter_map(|item| item.label().map(str::to_owned))
                        .collect::<Vec<_>>();
                    (
                        labels,
                        crate::transcript::tests::diagnostic(worker_transcript.read(cx)),
                        format!("{:?}", shell.read(cx).destination),
                    )
                });
                let inbox_count = host.load_inbox_count(vec![project]).await.unwrap();
                let runs = host.load_seat_transcript_runs(worker_target).await;
                panic!(
                    "worker inline question did not render: destination={destination}; inbox_count={inbox_count}; labels={labels:?}; worker_runs={runs:?}; diagnostic={diagnostic}"
                );
            }
        }
    };
    window.simulate_click(editor.center(), gpui::Modifiers::default());
    window.simulate_input("North");
    window.simulate_keystrokes("secondary-enter");
    let continuation_deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let visible = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            crate::transcript::tests::settled_copy_target(
                worker_transcript.read(cx),
                "Seat finished.",
            )
            .is_some()
        });
        if visible {
            break;
        }
        let remaining = continuation_deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "production wake consumer did not render the worker continuation"
        );
        let timer = window
            .executor()
            .timer(remaining.min(std::time::Duration::from_secs(10)));
        match futures_util::future::select(worker_updates.next(), Box::pin(timer)).await {
            futures_util::future::Either::Left((Some(()), _)) => {}
            futures_util::future::Either::Left((None, _)) => {
                panic!("worker transcript was dropped before continuation")
            }
            futures_util::future::Either::Right(_) => {}
        }
    }
    assert!(
        host.seat_run_state(worker_target).await.unwrap().is_none(),
        "the worker continuation must settle after answering"
    );
    window.update(|_, _| {
        blocked_wait
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap()
    });
    let timeout = window.executor().timer(std::time::Duration::from_secs(20));
    match futures_util::future::select(Box::pin(completion), Box::pin(timeout)).await {
        futures_util::future::Either::Left((Ok(()), _)) => server.join().unwrap(),
        _ => panic!("local provider did not finish"),
    }
    let mut worker_run_count = 0;
    loop {
        match admitted.try_recv() {
            Ok(event) => {
                if event.project == Some(project) && event.owner == seat {
                    worker_run_count += 1;
                }
            }
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
            Err(error) => panic!("could not count worker runs: {error}"),
        }
    }
    let lead_text = "Message from Lead on Test project:\n\nSeat says the work is finished.";
    let hull_text = "Hull received the seat report.";
    let sidebar = window.update(|_, cx| shell.read(cx).sidebar.clone());
    window.update(|_, cx| {
        sidebar.update(cx, |_, cx| {
            cx.emit(crate::sidebar::SidebarEvent::OpenHullChat)
        });
    });
    window
        .condition(&shell, |shell, _| {
            shell.destination == crate::shell::AppDestination::HullConversation
        })
        .await;
    let transcript = window.update(|_, cx| crate::seat_view::tests::transcript(chat.read(cx)));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let (lead_id, hull_id) = loop {
        let result = window.update(|window, cx| {
            window.draw(cx).clear(cx);
            let transcript = transcript.read(cx);
            (
                crate::transcript::tests::settled_copy_target(transcript, lead_text),
                crate::transcript::tests::settled_copy_target(transcript, hull_text),
                crate::transcript::tests::diagnostic(transcript),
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
        item.visible() && item.path().last() == Some(&gpui::ElementId::from(id.to_owned()))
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
        .find(|item| is_target(item, &lead_id))
        .unwrap()
        .bounds();
    window.simulate_click(lead_copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(window, &shell, lead_text).await;
    let snapshots = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
    });
    let copy = snapshots
        .iter()
        .find(|item| is_target(item, &hull_id))
        .unwrap()
        .bounds();
    window.simulate_click(copy.center(), gpui::Modifiers::default());
    wait_for_clipboard(window, &shell, hull_text).await;
    window
        .condition(&shell, |shell, _| {
            shell
                .snapshot
                .seats
                .iter()
                .any(|item| item.seat == seat && matches!(item.last_activity, LastActivity::At(_)))
        })
        .await;
    assert_eq!(worker_run_count, 2, "one worker run plus one continuation");
    window.update(|_, cx| {
        assert_eq!(
            shell.read(cx).destination,
            crate::shell::AppDestination::HullConversation
        )
    });
}
