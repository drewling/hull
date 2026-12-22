use super::*;
use crate::transcript::ContextUsage;
use hull_runtime::ProvisionalOutput;

#[gpui::test]
async fn streamed_response_stays_visible_until_durable_completion(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::io::Write;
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
        crate::runtime_data::test_support::read_provider_request(&mut socket);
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
        .send_seat_message(target, None, "hello".to_owned(), run, Vec::new(), false)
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
            let snapshot = hull_runtime::ContextUsageSnapshot {
                tokens: hull_core::TokenUsage {
                    input: 10,
                    cache_read: Some(0),
                    cache_write: Some(0),
                    context_total: Some(10),
                    ..Default::default()
                },
                context_window_tokens: Some(100),
            };
            let reading = hull_runtime::ContextUsageState::Reported(snapshot);
            view.update_context_usage(reading, cx);
            assert_eq!(view.context_usage(), ContextUsage::Latest(snapshot));
            let partial =
                hull_runtime::ContextUsageState::Reported(hull_runtime::ContextUsageSnapshot {
                    tokens: hull_core::TokenUsage {
                        input: 12,
                        ..Default::default()
                    },
                    context_window_tokens: Some(100),
                });
            view.update_context_usage(partial, cx);
            assert_eq!(view.context_usage(), ContextUsage::Previous(snapshot));
            let total_only = hull_runtime::ContextUsageSnapshot {
                tokens: hull_core::TokenUsage {
                    input: 12,
                    context_total: Some(12),
                    ..Default::default()
                },
                context_window_tokens: Some(100),
            };
            view.update_context_usage(hull_runtime::ContextUsageState::Reported(total_only), cx);
            assert_eq!(view.context_usage(), ContextUsage::Latest(total_only));
            view.update_context_usage(reading, cx);
            // Runtime holds no reading for the seat, as after a compaction.
            view.update_context_usage(hull_runtime::ContextUsageState::Unknown, cx);
            assert_eq!(view.context_usage(), ContextUsage::Unknown);
            view.update_context_usage(reading, cx);
            assert_eq!(view.context_usage(), ContextUsage::Latest(snapshot));
            view.settle_context_usage(run, cx);
            assert_eq!(view.context_usage(), ContextUsage::Unknown);
            view.provisional_text.clear();
            view.recover_after_stream_lag(target, run, cx);
            assert_eq!(view.provisional_text, "streamed answer");
            let sequence = view.provisional_sequence;
            let attempt = view.provisional_attempt.unwrap();
            let queued = ProvisionalOutput {
                starts_response: false,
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
                starts_response: true,
                sequence: sequence + 1,
                text: "next response".into(),
                reasoning: "check\u{202e} one\nnext".into(),
                ..queued
            };
            view.apply_provisional_event(target, run, true, Some(attempt), &next, cx);
            assert_eq!(view.provisional_text, "next response");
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
    // Before any reply text, reasoning shows only its Thinking row; without it, the Working line.
    for (reasoning, working) in [("weighing it up", false), ("", true)] {
        window.update(|window, cx| {
            let streamed = view.update(cx, |view, cx| {
                view.provisional_reasoning = reasoning.into();
                cx.notify();
                std::mem::take(&mut view.provisional_text)
            });
            window.draw(cx).clear(cx);
            let shown = gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label() == Some("Hull is working"));
            assert_eq!(shown, working, "reasoning {reasoning:?}");
            view.update(cx, |view, _| view.provisional_text = streamed);
        });
    }
    release.send(()).unwrap();
    window.condition(&view, |view, _| view.provisional_text.is_empty() && view.rows.iter().any(|row| row.message().into_iter().flat_map(|message| message.content()).any(|block| matches!(block, ContentBlock::Text { text } if text == "streamed answer")))).await;
    server.join().unwrap();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Hull responding"))
        );
    });
    window.update(|_, cx| {
        view.update(cx, |view, cx| {
            let reading =
                hull_runtime::ContextUsageState::Reported(hull_runtime::ContextUsageSnapshot {
                    tokens: hull_core::TokenUsage {
                        input: 10,
                        cache_read: Some(0),
                        cache_write: Some(0),
                        context_total: Some(10),
                        ..Default::default()
                    },
                    context_window_tokens: Some(100),
                });
            view.update_context_usage(reading, cx);
            let other = crate::seat_view::SeatViewTarget {
                project: Some(hull_core::ProjectId::new()),
                seat: hull_core::SeatId::new(),
            };
            view.set_target(data.clone(), other, "Other".into(), None, cx);
            assert_eq!(
                view.context_usage(),
                ContextUsage::Unknown,
                "a seat without a reading shows none"
            );
            view.set_target(data.clone(), target, "Hull".into(), None, cx);
            assert_eq!(
                view.context_usage(),
                ContextUsage::Unknown,
                "returning to history does not restore another seat's reading"
            );
        });
    });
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
            starts_response: false,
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
            starts_response: false,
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
            starts_response: false,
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
            starts_response: false,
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
            starts_response: true,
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
            starts_response: true,
            run_matches: true,
            active_attempt: Some(attempt),
            attempt,
            sequence: 4,
            delta: "second call",
        },
    ));
    assert_eq!(text, "second call");
    assert_eq!(last_sequence, 4);
}
