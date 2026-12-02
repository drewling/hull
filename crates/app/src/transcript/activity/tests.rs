use super::{RunId, SeatViewTarget, ToolActivityPhase, ToolActivitySnapshot, TranscriptView};
use crate::runtime_data::RuntimeProjectData;
use hull_core::{AttemptId, ProjectId, SeatId};
use hull_runtime::open_project_free_host_runtime;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises a real held tool call through the mounted transcript."
)]
async fn running_tool_activity_is_visible_until_the_tool_finishes(cx: &mut gpui::TestAppContext) {
    use std::io::{Read, Write};

    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let project = crate::runtime_data::test_support::create_host_project(&host).project();
    let fifo = root.path().join("test-project/release");
    assert!(
        std::process::Command::new("/usr/bin/mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let (server_done, server_result) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        for turn in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                bytes.extend_from_slice(&buffer[..count]);
                let request = String::from_utf8_lossy(&bytes);
                if let Some((head, body)) = request.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")?
                                .trim()
                                .parse::<usize>()
                                .ok()
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let delta = if turn == 0 {
                let arguments = serde_json::json!({"project_id":project,"command":"read line < release; printf finished"}).to_string();
                serde_json::json!({"tool_calls":[{"index":0,"id":"held-shell","type":"function","function":{"name":"shell","arguments":arguments}}]})
            } else {
                serde_json::json!({"content":"Done"})
            };
            let chunk = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":delta,"finish_reason":null}]});
            let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":if turn == 0 {"tool_calls"} else {"stop"}}]});
            let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        server_done.send(()).unwrap();
    });
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = cx.add_window_view(|window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    let run = RunId::new();
    let result = data
        .send_seat_message(target, None, "Run the command".to_owned(), run, None)
        .await
        .unwrap();
    let crate::runtime_data::SeatMessageResult::Started(started) = result else {
        panic!("run must be admitted")
    };
    window.update(|_, cx| view.update(cx, |view, cx| view.attach_started_run(started, cx)));
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(10),
        |view, _| {
            view.tool_activity
                .as_ref()
                .is_some_and(|activity| activity.phase == ToolActivityPhase::Active)
        },
    )
    .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Hull is working")
                    && item.role() == Some(gpui::Role::Status))
        );
    });
    let (released, release_result) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || released.send(std::fs::write(fifo, b"continue\n")));
    release_result
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the shell opens the release FIFO")
        .unwrap();
    writer.join().unwrap().unwrap();
    crate::notification_test_support::wait_for_view(
        window,
        &view,
        std::time::Duration::from_secs(10),
        |view, _| view.tool_activity.is_none(),
    )
    .await;
    server_result
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the provider receives the tool result");
    server.join().unwrap();
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "A mounted transcript follows activity through its terminal transition."
)]
fn live_activity_is_inline_and_preserves_tail_follow(cx: &mut gpui::TestAppContext) {
    use crate::transcript::{TranscriptHistoryLoadState, TranscriptRow, TranscriptRowKind};
    use hull_core::{ContentBlock, Message, MessageId, Role, TaskId};

    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::theme::init_test_app(cx);
        cx.set_reduce_motion(true);
    });
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let seat_id = SeatId::new();
    let seat = executor.block_on(async {
        runtime
            .create_seat(project, seat_id, "Builder".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .remove(0)
    });
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let run = RunId::new();
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(
            data.host_data(),
            target,
            "Builder".into(),
            Some(&seat),
            window,
            cx,
        )
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.run = Some(run);
            view.history_load_state = TranscriptHistoryLoadState::Loaded;
            view.rows = (0..30)
                .map(|index| TranscriptRow {
                    run,
                    kind: TranscriptRowKind::Prompt {
                        task: TaskId::new(),
                        index,
                        message: Message::new(
                            MessageId::new(),
                            Role::User,
                            vec![ContentBlock::Text {
                                text: format!("Work message {index}"),
                            }],
                        ),
                    },
                })
                .collect();
            view.list.reset(view.rows.len());
            view.follow_latest(cx);
            view.provisional_text = "Checking the project".into();
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 1,
                    active_call_count: 0,
                    description: None,
                    phase: ToolActivityPhase::Pending,
                },
                cx,
            );
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("transcript-inline-activity-status")
            .is_some(),
        "pending status follows the provisional message"
    );
    window.update(|window, cx| {
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let status = snapshots
            .iter()
            .find(|item| item.label() == Some("Hull is working"))
            .unwrap();
        let provisional = snapshots
            .iter()
            .find(|item| item.label() == Some("Builder responding"))
            .unwrap();
        assert_eq!(status.role(), Some(gpui::Role::Status));
        assert!(
            status.bounds().top() >= provisional.bounds().bottom(),
            "activity follows the provisional response"
        );
        let transcript = view.read(cx);
        let row = transcript.list.bounds_for_item(29).unwrap();
        assert!(
            status.bounds().bottom() <= row.bottom(),
            "activity belongs to the scrollable last row"
        );
        assert!(transcript.list.is_following_tail());
    });
    let pending_status = window
        .debug_bounds("transcript-inline-activity-status")
        .unwrap();
    let destination = format!(
        "Installing skill to /scratch/{}/.agents/skills/web-artifacts-builder",
        "release-review-with-long-project-directory/"
            .repeat(12)
            .trim_end_matches('/')
    );
    let position = window.update(|window, _| window.bounds().center());
    window.update(|window, cx| {
        window.dispatch_event(
            gpui::InputEvent::to_platform_input(gpui::ScrollWheelEvent {
                position,
                delta: gpui::ScrollDelta::Lines(gpui::point(0.0, 10_000.0)),
                ..Default::default()
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        assert!(
            !view.read(cx).list.is_following_tail(),
            "scrolling up leaves follow mode"
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 2,
                    active_call_count: 1,
                    description: Some(destination.clone()),
                    phase: ToolActivityPhase::Active,
                },
                cx,
            );
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !view.read(cx).list.is_following_tail(),
            "activity must not pull a reader to the tail"
        );
        view.update(cx, |view, cx| view.follow_latest(cx));
        window.draw(cx).clear(cx);
    });
    let active_status = window
        .debug_bounds("transcript-inline-activity-status")
        .unwrap();
    assert!(
        active_status.size.height > pending_status.size.height,
        "long destinations wrap"
    );
    window.update(|window, _| {
        let expected = format!("Hull: {destination}");
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some(expected.as_str())
                    && item.role() == Some(gpui::Role::Status))
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 3,
                    active_call_count: 0,
                    description: None,
                    phase: ToolActivityPhase::Finished,
                },
                cx,
            );
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("transcript-inline-activity-status")
            .is_none(),
        "finished status disappears"
    );
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 4,
                    active_call_count: 1,
                    description: None,
                    phase: ToolActivityPhase::Active,
                },
                cx,
            );
            view.finish_run_stream(target, run, cx);
        })
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("transcript-inline-activity-status")
            .is_none(),
        "completed run status disappears"
    );
    window.update(|_, cx| {
        assert_eq!(view.read(cx).list.item_count(), 30);
        assert!(view.read(cx).list.is_following_tail());
        view.update(cx, |view, cx| {
            view.rows.clear();
            view.list.reset(0);
            view.provisional_text.clear();
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 5,
                    active_call_count: 0,
                    description: None,
                    phase: ToolActivityPhase::Pending,
                },
                cx,
            );
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        window
            .debug_bounds("transcript-inline-activity-status")
            .is_none(),
        "an empty transcript does not show an inline status"
    );
    window.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label() == Some("Hull is working")
                        && item.role() == Some(gpui::Role::Status)
                }),
            "an empty transcript retains an accessible status"
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.provisional_text = "Streaming without a saved row".into();
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 6,
                    active_call_count: 1,
                    description: None,
                    phase: ToolActivityPhase::Active,
                },
                cx,
            );
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let status = snapshots
            .iter()
            .find(|item| item.label() == Some("Hull is working"))
            .unwrap();
        let provisional = snapshots
            .iter()
            .find(|item| item.label() == Some("Builder responding"))
            .unwrap();
        assert!(
            status.bounds().top() >= provisional.bounds().bottom(),
            "the provisional-only activity follows the streamed text"
        );
    });
}

#[gpui::test]
fn switching_transcript_drops_the_previous_activity_subscription(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let (_root, runtime, executor, data) =
        crate::runtime_data::test_support::local_project_fixture();
    let project = data.project();
    let seat_id = SeatId::new();
    let seat = executor.block_on(async {
        runtime
            .create_seat(project, seat_id, "Builder".into(), "worker".into())
            .await
            .unwrap();
        runtime
            .seat_view_snapshot(project, 10)
            .await
            .unwrap()
            .seats
            .remove(0)
    });
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let host = data.host_data();
    let initial = host.clone();
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(initial, target, "Builder".into(), Some(&seat), window, cx)
    });
    let run = RunId::new();
    let subscription = runtime.prepare_tool_activity(run).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.run = Some(run);
            view.watch_tool_activity(subscription, target, run, cx);
            view.set_target(
                host,
                SeatViewTarget {
                    project: None,
                    seat: SeatId::HULL_LEAD,
                },
                "Hull".into(),
                None,
                cx,
            );
        });
    });
    window.run_until_parked();
    assert!(
        runtime.prepare_tool_activity(run).is_ok(),
        "switch releases the old activity subscription"
    );
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises ordered activity transitions on the mounted production consumer."
)]
fn activity_consumer_clears_terminal_unknown_and_mismatched_work(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::theme::init_test_app);
    let scratch = tempfile::tempdir().expect("scratch directory");
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("executor");
    let environment = executor.block_on(crate::runtime_data::test_support::test_shell_environment(
        scratch.path(),
    ));
    let runtime = executor
        .block_on(open_project_free_host_runtime(scratch.path(), environment))
        .expect("runtime without providers")
        .runtime;
    let project = ProjectId::new();
    let seat_id = SeatId::new();
    executor
        .block_on(runtime.create_project(project, "Activity".into(), scratch.path().to_owned()))
        .expect("fixture project");
    executor
        .block_on(runtime.create_seat(project, seat_id, "Builder".into(), "implementer".into()))
        .expect("fixture seat");
    let seat = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .expect("seat snapshot")
        .seats
        .into_iter()
        .next()
        .expect("seat");
    let data =
        RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Activity");
    let target = SeatViewTarget {
        project: Some(project),
        seat: seat_id,
    };
    let (view, window) = cx.add_window_view(move |window, cx| {
        TranscriptView::new(
            data.host_data(),
            target,
            seat.display_name.clone(),
            Some(&seat),
            window,
            cx,
        )
    });
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.load_task = None;
            view.run = Some(run);
            let pending = ToolActivitySnapshot {
                run,
                attempt,
                sequence: 1,
                active_call_count: 0,
                description: None,
                phase: ToolActivityPhase::Pending,
            };
            view.apply_tool_activity_snapshot(target, run, pending.clone(), cx);
            assert!(view.run_waiting());
            let active = ToolActivitySnapshot {
                sequence: 2,
                active_call_count: 1,
                phase: ToolActivityPhase::Active,
                ..pending.clone()
            };
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            assert!(view.tool_activity_active());
            assert!(!view.run_waiting());
            // A delayed Pending snapshot must not overwrite newer actual tool activity.
            view.apply_tool_activity_snapshot(target, run, pending, cx);
            assert!(view.tool_activity_active());
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    sequence: 3,
                    active_call_count: 0,
                    phase: ToolActivityPhase::Finished,
                    ..active.clone()
                },
                cx,
            );
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            view.clear_tool_activity(target, run, cx);
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
            view.apply_tool_activity_snapshot(target, run, active.clone(), cx);
            view.apply_tool_activity_snapshot(
                target,
                run,
                ToolActivitySnapshot {
                    run: RunId::new(),
                    sequence: 4,
                    ..active
                },
                cx,
            );
            assert!(!view.tool_activity_active());
            assert!(!view.run_waiting());
        });
    });
    window.update(|window, cx| window.draw(cx).clear(cx));
}
