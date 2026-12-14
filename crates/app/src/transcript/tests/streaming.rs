use super::super::history::committed_response_is_displayed;
use super::*;
use crate::{runtime_data::StartedRun, seat_view::SeatViewTarget};
use hull_runtime::{ContextUsageSnapshot, ContextUsageState, ProvisionalOutput};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "the real streamed turn is held before completion"
)]
async fn streamed_response_stays_visible_until_durable_completion(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::io::{Read, Write};
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let (begin, wait_for_attach) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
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
        wait_for_attach
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let delta = "data: {\"choices\":[{\"delta\":{\"content\":\"streamed answer\"}}]}\n\n";
        let finish =
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{delta}", delta.len() + finish.len()).unwrap();
        socket.flush().unwrap();
        wait.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        socket.write_all(finish.as_bytes()).unwrap();
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = crate::seat_view::SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    let run = RunId::new();
    let result = data
        .send_seat_message(target, None, "hello".to_owned(), run, Vec::new())
        .await
        .unwrap();
    let crate::runtime_data::SeatMessageResult::Started(started) = result else {
        panic!("run must be admitted");
    };
    let admitted = hull_runtime::RunAdmitted {
        project: started.project,
        task: started.task,
        owner: started.owner,
        run: started.run,
        attempt: started.attempt,
    };
    drop(started);
    let mut early = data.runtime.observe_live_response(run).unwrap();
    begin.send(()).unwrap();
    let mut deadline = Box::pin(window.executor().timer(std::time::Duration::from_secs(5)));
    while data
        .runtime
        .live_response(run)
        .is_none_or(|output| output.text != "streamed answer")
    {
        assert!(matches!(
            futures_util::future::select(Box::pin(early.recv()), deadline.as_mut()).await,
            futures_util::future::Either::Left((Some(()), _))
        ));
    }
    drop(early);
    let started = data.observe_admitted_run(admitted).unwrap();
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(started, cx);
        })
    });
    window
        .condition(&view, |view, _| {
            view.provisional_text == "streamed answer" && !view.rows.is_empty()
        })
        .await;
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.provisional_text.clear();
            view.recover_after_stream_lag(target, run, cx);
            assert_eq!(view.provisional_text, "streamed answer");
            let sequence = view.provisional_sequence;
            let attempt = view.provisional_attempt.unwrap();
            let queued = ProvisionalOutput {
                run,
                attempt,
                sequence,
                text: "streamed answer".into(),
                reasoning: String::new(),
                context_usage: None,
            };
            view.apply_provisional_event(target, run, true, Some(attempt), &queued, cx);
            assert_eq!(view.provisional_text, "streamed answer");
            let newer_attempt = attempt.next().unwrap();
            view.provisional_attempt = Some(newer_attempt);
            view.apply_provisional_event(target, run, true, None, &queued, cx);
            assert_eq!(view.provisional_text, "streamed answer");
            assert_eq!(view.provisional_attempt, Some(newer_attempt));
            view.provisional_attempt = Some(attempt);
            let next = ProvisionalOutput {
                sequence: sequence + 1,
                text: " next response".into(),
                reasoning: "check\u{202e} one\nnext".into(),
                ..queued
            };
            view.apply_provisional_event(target, run, true, Some(attempt), &next, cx);
            assert_eq!(view.provisional_text, "streamed answer next response");
            assert_eq!(view.provisional_reasoning, "check one\nnext");
            view.recover_after_stream_lag(target, run, cx);
        })
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        let provisional = snapshots
            .iter()
            .find(|item| item.label() == Some("Hull responding"))
            .expect("streamed reply is visible")
            .bounds();
        let transcript = view.read(cx);
        let last = transcript.rows.len().checked_sub(1).unwrap();
        let row = transcript
            .list
            .bounds_for_item(last)
            .expect("last transcript row is visible");
        assert!(
            provisional.top() >= row.top() && provisional.bottom() <= row.bottom(),
            "streaming content follows the last message within the scrollable transcript"
        );
    });
    release.send(()).unwrap();
    window.condition(&view, |view, _| view.provisional_text.is_empty() && view.rows.iter().any(|row| row.message().content().iter().any(|block| matches!(block, ContentBlock::Text { text } if text == "streamed answer")))).await;
    server.join().unwrap();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Hull responding"))
        );
    });
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
fn project_seat_stream_falls_back_when_name_has_no_visible_text(
    test_cx: &mut gpui::TestAppContext,
) {
    use crate::runtime_data::RuntimeProjectData;
    use hull_core::{ProjectId, SeatId};
    use hull_runtime::Runtime;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    let project = ProjectId::new();
    let target = SeatViewTarget {
        project: Some(project),
        seat: SeatId::new(),
    };
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let (view, window) = test_cx.add_window_view(move |window, cx| {
        TranscriptView::new(
            data.host_data(),
            target,
            "\u{202e}\n".into(),
            None,
            window,
            cx,
        )
    });
    let run = RunId::new();
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.run = Some(run);
            view.apply_provisional_event(
                target,
                run,
                true,
                None,
                &ProvisionalOutput {
                    run,
                    attempt: AttemptId::FIRST,
                    sequence: 1,
                    text: "Working".into(),
                    reasoning: String::new(),
                    context_usage: None,
                },
                cx,
            );
        });
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Seat responding"))
        );
    });
}

fn context_usage_snapshot(input: u64) -> ContextUsageSnapshot {
    ContextUsageSnapshot {
        tokens: hull_core::TokenUsage {
            input,
            output: 1,
            cache_read: None,
            cache_write: None,
            cache_write_details: None,
        },
        context_window_tokens: Some(128),
    }
}

fn context_usage_event(
    run: RunId,
    attempt: AttemptId,
    sequence: u64,
    context_usage: ContextUsageState,
) -> ProvisionalOutput {
    ProvisionalOutput {
        run,
        attempt,
        sequence,
        text: String::new(),
        reasoning: String::new(),
        context_usage: Some(context_usage),
    }
}

async fn settle_buffered_context(
    test_cx: &mut gpui::TestAppContext,
    data: crate::runtime_data::RuntimeHostData,
    updates: &[(u64, ContextUsageState)],
    initial: ContextUsageState,
    expected: ContextUsageState,
) {
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    let run = RunId::new();
    let attempt = AttemptId::FIRST;
    let (provisional_sender, provisional) = tokio::sync::mpsc::channel(8);
    for (sequence, context_usage) in updates {
        provisional_sender
            .send(context_usage_event(run, attempt, *sequence, *context_usage))
            .await
            .unwrap();
    }
    let (completion_sender, completion) = tokio::sync::oneshot::channel();
    drop(completion_sender);
    let started = StartedRun {
        project: None,
        task: None,
        owner: data.hull_seat_id(),
        run,
        attempt,
        tool_activity: None,
        provisional: crate::runtime_data::RunProvisionalReceiver::PerRun(provisional),
        completion,
    };
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.attach_started_run(started, cx);
            view.set_context_usage(initial, cx);
            view.active_run_waiting = true;
        })
    });
    window
        .condition(&view, |view, _| {
            view.context_usage == expected && !view.active_run_waiting
        })
        .await;
}

#[gpui::test]
async fn completion_drains_buffered_usage_and_response_boundary_reset(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let prior = ContextUsageState::Reported(context_usage_snapshot(8));
    let latest = ContextUsageState::Reported(context_usage_snapshot(40));
    settle_buffered_context(
        test_cx,
        data.clone(),
        &[
            (1, ContextUsageState::Unknown),
            (2, ContextUsageState::Reported(context_usage_snapshot(20))),
            (3, ContextUsageState::Unknown),
            (4, latest),
        ],
        prior,
        latest,
    )
    .await;
    settle_buffered_context(
        test_cx,
        data.clone(),
        &[
            (1, ContextUsageState::Reported(context_usage_snapshot(20))),
            (2, ContextUsageState::Unknown),
        ],
        latest,
        ContextUsageState::Unknown,
    )
    .await;
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
async fn per_run_stream_close_keeps_completion_listener_for_transcript_finalization(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = test_cx.add_window_view(|window, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, window, cx)
    });
    let run = RunId::new();
    let (provisional_sender, provisional) = tokio::sync::mpsc::channel(1);
    let (completion_sender, completion) = tokio::sync::oneshot::channel();
    let started = StartedRun {
        project: None,
        task: None,
        owner: target.seat,
        run,
        attempt: AttemptId::FIRST,
        tool_activity: None,
        provisional: crate::runtime_data::RunProvisionalReceiver::PerRun(provisional),
        completion,
    };
    window.update(|_, cx| view.update(cx, |view, cx| view.attach_started_run(started, cx)));
    provisional_sender
        .send(ProvisionalOutput {
            run,
            attempt: AttemptId::FIRST,
            sequence: 1,
            text: "partial answer".into(),
            reasoning: String::new(),
            context_usage: None,
        })
        .await
        .unwrap();
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).provisional_text, "partial answer"));
    drop(provisional_sender);
    window.run_until_parked();
    window.update(|_, cx| assert_eq!(view.read(cx).provisional_text, "partial answer"));

    completion_sender
        .send(Ok(hull_core::RunState::Completed))
        .unwrap();
    window.run_until_parked();
    // The live reply stays until the run's refreshed page lands, then clears.
    window
        .condition(&view, |view, _| view.provisional_text.is_empty())
        .await;
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[test]
fn provisional_output_resets_text_and_sequence_on_attempt_change() {
    let earlier = AttemptId::FIRST;
    let current = earlier.next().unwrap();

    let mut text = "superseded output".to_owned();
    let mut displayed_attempt = Some(earlier);
    let mut last_sequence = 4;
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(current),
            attempt: current,
            sequence: 5,
            delta: "new attempt",
        },
    ));
    assert_eq!(text, "new attempt");
    assert_eq!(displayed_attempt, Some(current));
    assert_eq!(last_sequence, 5);
    assert!(!append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: None,
            attempt: earlier,
            sequence: 5,
            delta: "stale output",
        },
    ));
    assert_eq!(text, "new attempt");
    assert!(!append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: false,
            active_attempt: None,
            attempt: current,
            sequence: 2,
            delta: "wrong run",
        },
    ));
    assert_eq!(text, "new attempt");

    let mut activity_text = "superseded output".to_owned();
    let mut activity_attempt = Some(earlier);
    let mut activity_sequence = 4;
    apply_activity_attempt_change(&mut activity_text, &mut activity_attempt, current);
    assert_eq!(activity_text, "");
    assert_eq!(activity_attempt, Some(current));
    assert_eq!(activity_sequence, 4);
    assert!(append_provisional_output(
        &mut activity_text,
        &mut activity_attempt,
        &mut activity_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(current),
            attempt: current,
            sequence: 5,
            delta: "current output",
        },
    ));
    assert_eq!(activity_text, "current output");
    assert_eq!(activity_sequence, 5);
}

#[test]
fn provisional_output_ignores_buffered_deltas_and_accepts_later_response() {
    let attempt = AttemptId::FIRST;

    let mut text = "first call".to_owned();
    let mut displayed_attempt = Some(attempt);
    let mut last_sequence = 3;
    assert!(!append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(attempt),
            attempt,
            sequence: 1,
            delta: " stale",
        },
    ));
    assert_eq!(text, "first call");
    assert_eq!(last_sequence, 3);
    assert!(append_provisional_output(
        &mut text,
        &mut displayed_attempt,
        &mut last_sequence,
        ProvisionalOutputEvent {
            run_matches: true,
            active_attempt: Some(attempt),
            attempt,
            sequence: 4,
            delta: " then second call",
        },
    ));
    assert_eq!(text, "first call then second call");
    assert_eq!(last_sequence, 4);
}

#[test]
fn earlier_committed_response_does_not_clear_a_later_live_response() {
    let committed = AttemptId::FIRST;
    let next = committed.next().unwrap();
    assert!(committed_response_is_displayed(
        Some(committed),
        4,
        Some(committed),
        4
    ));
    assert!(!committed_response_is_displayed(
        Some(committed),
        4,
        Some(next),
        5
    ));
    assert!(
        !committed_response_is_displayed(Some(committed), 4, Some(committed), 5),
        "an identical next update is still a new response sequence"
    );
}
