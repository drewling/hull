use super::*;
use crate::{runtime_data::RuntimeProjectData, seat_view::SeatViewTarget};
use hull_core::{CommandId, ProjectId, RunTarget, SeatId};
use hull_runtime::{NewRun, Runtime, Store};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "the loopback failure must be saved and reopened"
)]
async fn failed_host_turn_is_visible_after_scratch_host_reopens(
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
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut buffer = [0; 4096];
        assert_ne!(socket.read(&mut buffer).unwrap(), 0);
        let body = "{}";
        write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let run = RunId::new();
    let result = data
        .send_seat_message(target, None, "durable prompt".to_owned(), run)
        .await
        .unwrap();
    let crate::runtime_data::SeatMessageResult::Started(started) = result else {
        panic!("run was not admitted");
    };
    assert!(matches!(started.completion.await, Ok(Err(_))));
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
    drop(host);
    let mut reopened =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = reopened.data();
    let (view, window) = test_cx.add_window_view(move |_, cx| {
        TranscriptView::new(data.clone(), target, "Hull".into(), None, cx)
    });
    window
        .condition(&view, |view, _| view.rows.iter().any(|row| row.run == run))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label == "Response failed.")),
            "persisted failed state remains visible after reopen"
        );
    });
    crate::runtime_data::test_support::shutdown_test_host(&mut reopened);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "this mounts and pages two durable runs"
)]
fn older_run_loads_before_newer_run(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("chronology.sqlite")).unwrap();
    let mut ids = Vec::new();
    for text in ["older message", "newer message"] {
        let run = RunId::new();
        store
            .begin_run(&NewRun {
                id: run,
                target: RunTarget::Host,
                seat: SeatId::HULL_LEAD,
                route_id: "route".into(),
                model: "model".into(),
            })
            .unwrap();
        store
            .append_transcript(
                run,
                AttemptId::FIRST,
                Message::new(
                    MessageId::new(),
                    Role::User,
                    vec![ContentBlock::Text {
                        text: text.to_owned(),
                    }],
                ),
            )
            .unwrap();
        store
            .finish_run(
                CommandId::new(),
                run,
                hull_core::RunState::Failed,
                SeatId::HULL_LEAD,
                None,
            )
            .unwrap();
        ids.push(run);
    }
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Test".into(),
            root.path().to_owned(),
        ))
        .unwrap();
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let (view, window) = test_cx.add_window_view(move |_, cx| {
        TranscriptView::new(data.host_data(), target, "Hull".into(), None, cx)
    });
    for _ in 0..10_000 {
        window.run_until_parked();
        if window.update(|_, cx| view.read(cx).rows.iter().any(|row| row.run == ids[1])) {
            break;
        }
        executor.block_on(async { tokio::task::yield_now().await });
    }
    window.update(|_, cx| view.update(cx, |view, cx| view.request_older_run(cx)));
    for _ in 0..10_000 {
        window.run_until_parked();
        if window.update(|_, cx| view.read(cx).rows.len() == 2) {
            break;
        }
        executor.block_on(async { tokio::task::yield_now().await });
    }
    window.update(|window, cx| {
        let actual: Vec<_> = view.read(cx).rows.iter().map(|row| row.run).collect();
        assert_eq!(actual, ids, "older messages precede newer messages");
        window.draw(cx).clear(cx);
        let failures = gpui_kit::base::test_support::snapshots(window)
            .iter()
            .filter(|item| {
                item.label()
                    .is_some_and(|label| label == "Response failed.")
            })
            .count();
        assert_eq!(failures, 2, "each durable failed run remains visible");
    });
}

#[gpui::test]
fn hull_lead_history_shows_project_free_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(root.path().join("history.sqlite")).unwrap();
    let run = RunId::new();
    store
        .begin_run(&NewRun {
            id: run,
            target: RunTarget::Host,
            seat: SeatId::HULL_LEAD,
            route_id: "route".into(),
            model: "model".into(),
        })
        .unwrap();
    store
        .append_transcript(
            run,
            AttemptId::FIRST,
            Message::new(
                MessageId::new(),
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "Host response".into(),
                }],
            ),
        )
        .unwrap();
    let runtime = Runtime::new(store, root.path().join("artifacts"), vec![], vec![]).unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let project = ProjectId::new();
    executor
        .block_on(runtime.create_project(
            CommandId::new(),
            project,
            "Test".into(),
            root.path().to_owned(),
        ))
        .unwrap();
    let runs = executor
        .block_on(runtime.seat_transcript_runs(None, SeatId::HULL_LEAD))
        .unwrap();
    assert!(runs.iter().any(|item| item.run == run));
    let target = SeatViewTarget {
        project: None,
        seat: SeatId::HULL_LEAD,
    };
    let data = RuntimeProjectData::for_test(runtime, executor.handle().clone(), project, "Test");
    let (view, window) = test_cx.add_window_view(move |_, cx| {
        TranscriptView::new(data.host_data(), target, "Hull".into(), None, cx)
    });
    for _ in 0..10_000 {
        window.run_until_parked();
        if window.update(|_, cx| !view.read(cx).rows.is_empty() || view.read(cx).error.is_some()) {
            break;
        }
        executor.block_on(async { tokio::task::yield_now().await });
    }
    window.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.error.is_none(), "history load failed: {:?}", view.error);
        assert!(view.rows.iter().any(|row| matches!(&row.kind, TranscriptRowKind::Block(block)
            if block.message.content().iter().any(|content| matches!(content, ContentBlock::Text { text } if text == "Host response")))));
    });
}
