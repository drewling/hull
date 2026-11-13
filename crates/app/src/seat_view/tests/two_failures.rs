use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "nine actual failures verify bounded recovery and durable fallback"
)]
async fn recovery_limit_keeps_oldest_message_in_transcript(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = requests.clone();
    let server = std::thread::spawn(move || {
        for _ in 0..9 {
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
            server_requests.fetch_add(1, Ordering::Release);
            write!(
                socket,
                "HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
            )
            .unwrap();
        }
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    for index in 0..9 {
        window.simulate_input(&format!("message {index}"));
        window.update(|_, cx| {
            let composer = view.read(cx).composer.clone();
            composer.update(cx, |_, cx| {
                cx.emit(crate::composer_pill::ComposerEvent::Send)
            });
        });
        window
            .condition(&view, |view, _| {
                !view.composer_sending
                    && view.pending_sent_drafts.is_empty()
                    && matches!(view.current_run, Ok(None))
                    && requests.load(Ordering::Acquire) > index
            })
            .await;
    }
    server.join().unwrap();
    let runs = data.load_seat_transcript_runs(target).await.unwrap();
    assert_eq!(runs.len(), 9);
    let oldest = runs.last().unwrap().run;
    let page = data
        .load_transcript_content_page(target, oldest, None)
        .await
        .unwrap();
    assert!(page.blocks.iter().any(|block| block.message.content().iter().any(|content| matches!(content, hull_core::ContentBlock::Text { text } if text == "message 0"))), "evicted action's message remains durable");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.label().is_some_and(
                    |label| label.contains("Earlier failed messages remain in the transcript.")
                )),
            "overflow disclosure is visible"
        );
    });
    window.simulate_input("newer draft");
    let copy = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Copy message"))
            .unwrap()
            .bounds()
    });
    window.simulate_click(copy.center(), Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "newer draft");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("message 1".to_owned())
        );
    });
    assert_eq!(requests.load(Ordering::Acquire), 9, "copy never dispatches");
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "one real gated run and queued follow-up form the scenario"
)]
async fn two_failed_runs_keep_both_recovery_actions_without_resending(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let routes = serde_json::json!({"default_route":"local", "routes":[{"id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":format!("http://{}/v1", listener.local_addr().unwrap()), "api_key_env":"PATH", "model":"fixture"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = requests.clone();
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        for index in 0..2 {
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
            server_requests.fetch_add(1, Ordering::Release);
            if index == 0 {
                wait.recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").unwrap();
            } else {
                write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").unwrap();
            }
        }
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.clone(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        view.update(cx, |view, cx| view.focus_composer(window, cx));
    });
    window.simulate_input("first message");
    window.update(|_, cx| {
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        });
    });
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(Some(_)))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    window.simulate_input("queued message");
    window.update(|_, cx| {
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        });
    });
    window
        .condition(&view, |view, _| view.composer_sending)
        .await;
    release.send(()).unwrap();
    window
        .condition(&view, |view, _| {
            !view.composer_sending
                && matches!(view.current_run, Ok(None))
                && view.pending_sent_drafts.is_empty()
                && requests.load(Ordering::Acquire) == 2
        })
        .await;
    server.join().unwrap();
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label.contains("couldn't verify the provider connection"))),
            "first run failure must stay visible despite queued follow-up"
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Edit and resend")),
            "first failed message remains available for review"
        );
    });
    window.simulate_input("newer unsent draft");
    let copy = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Copy message"))
            .expect("newer draft offers copy")
            .bounds()
    });
    window.simulate_click(copy.center(), Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "newer unsent draft");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("first message".to_owned())
        );
    });
    window.update(|window, cx| {
        let editor = view.read(cx).editor.clone();
        editor.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
        window.draw(cx).clear(cx);
    });
    let edit = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Edit and resend"))
            .expect("first failure offers edit")
            .bounds()
    });
    window.simulate_click(edit.center(), Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "first message");
        window.draw(cx).clear(cx);
    });
    let copy_second = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Copy message"))
            .expect("second failure remains reviewable")
            .bounds()
    });
    window.simulate_click(copy_second.center(), Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "first message");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("queued message".to_owned())
        );
    });
    assert_eq!(
        requests.load(Ordering::Acquire),
        2,
        "review must not start another request"
    );
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
