use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;

fn send_text(window: &mut gpui::VisualTestContext, view: &gpui::Entity<SeatView>, text: &str) {
    window.simulate_input(text);
    window.update(|_, cx| {
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        });
    });
}

/// A message sent to a busy seat waits in line and can be taken back: the text returns to the
/// composer ahead of a newer draft, and the seat never reads it.
#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "one gated run, one queued message and its take back form the scenario"
)]
async fn a_queued_message_can_be_taken_back_before_the_seat_reads_it(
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
    let (release, wait) = std::sync::mpsc::channel();
    // Only the first message ever reaches the provider; a second connection fails the test.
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
        assert!(!String::from_utf8_lossy(&bytes).contains("wrong database"));
        wait.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
    };
    let (view, window) = super::add_rooted_seat(test_cx, |window, cx| {
        SeatView::new(data.clone(), target, None, window, cx).unwrap()
    });
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    send_text(window, &view, "first message");
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(Some(_)))
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;

    send_text(window, &view, "use the wrong database");
    window
        .condition(&view, |view, cx| {
            view.queued_sends.len() == 1
                && !view.composer_sending
                && view.editor.read(cx).value().is_empty()
        })
        .await;
    window.simulate_input("also run the tests");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let take_back = window
        .debug_bounds("seat-chat.take-back-0")
        .expect("a queued message offers Take back")
        .center();

    // The seat reading the message first is reported, and the message stays queued.
    let run = window.update(|_, cx| view.read(cx).queued_sends[0].pending.run);
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let target = view.target;
            view.finish_take_back(target, run, Ok(false), window, cx);
        });
    });
    super::settle_toasts(window);
    window.update(|window, cx| {
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item
                    .label()
                    .is_some_and(|label| label.contains("already picked this up"))),
            "the notice says the seat already has it"
        );
        assert_eq!(view.read(cx).queued_sends.len(), 1);
    });

    // Leaving the chat parks the waiting message; returning brings Take back with it.
    window.update(|window, cx| {
        view.update(cx, |view, _| {
            let other = SeatViewTarget {
                project: Some(hull_core::ProjectId::new()),
                seat: hull_core::SeatId::new(),
            };
            view.swap_queued_sends(other);
            assert!(view.queued_sends.is_empty());
            assert_eq!(view.parked_queued_sends[&target].len(), 1);
            view.swap_queued_sends(target);
            assert_eq!(view.queued_sends.len(), 1);
        });
        window.refresh();
    });
    window.update(|window, cx| window.draw(cx).clear(cx));

    window.simulate_click(take_back, Modifiers::default());
    window
        .condition(&view, |view, _| view.queued_sends.is_empty())
        .await;
    window.update(|_, cx| {
        assert_eq!(
            view.read(cx).editor.read(cx).value(),
            "use the wrong database\n\nalso run the tests"
        );
    });

    release.send(()).unwrap();
    window
        .condition(&view, |view, _| matches!(view.current_run, Ok(None)))
        .await;
    server.join().unwrap();
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
