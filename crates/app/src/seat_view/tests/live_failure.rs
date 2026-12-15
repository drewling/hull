use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn wait_for_composer(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<SeatView>,
    requests: &AtomicUsize,
    phase: &str,
    ready: impl Fn(&SeatView, &gpui::App) -> bool,
) {
    use futures_util::{StreamExt as _, future::Either};
    let mut updates = window.notifications(view);
    let mut timeout = Box::pin(window.executor().timer(std::time::Duration::from_secs(20)));
    loop {
        if window.update(|_, cx| ready(view.read(cx), cx)) {
            return;
        }
        match futures_util::future::select(updates.next(), timeout).await {
            Either::Left((Some(()), remaining)) => timeout = remaining,
            Either::Left((None, _)) => panic!("composer view dropped during {phase}"),
            Either::Right(_) => {
                let state = window.update(|_, cx| {
                    let view = view.read(cx);
                    format!("current_run={:?}; sending={}; pending={}; failures={}; editor_bytes={}; composer_error={:?}; provider_requests={}", view.current_run, view.composer_sending, view.pending_sent_drafts.len(), view.failed_sent_drafts.len(), view.editor.read(cx).value().len(), view.composer_error, requests.load(Ordering::Acquire))
                });
                panic!("composer did not reach {phase}: {state}");
            }
        }
    }
}

#[test]
fn failure_notices_preserve_recovery_guidance_and_safe_provider_details() {
    use super::super::presentation::turn_failure_message;
    use hull_runtime::{ProviderError, RuntimeError};

    assert_eq!(
        turn_failure_message(&Ok(Err(RuntimeError::AttachmentUnavailable))).as_deref(),
        Some("File unavailable. Attach it again.")
    );
    let notice = turn_failure_message(&Ok(Err(RuntimeError::ProjectRootChanged)));
    assert_eq!(
        notice.as_deref(),
        Some("Project folder changed or is unavailable. Reopen it before trying again.")
    );

    for error in [
        ProviderError::RateLimited { retry_after: None },
        ProviderError::InvalidRequest,
        ProviderError::ContextWindowExceeded,
        ProviderError::UnsupportedCapability,
    ] {
        let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(error))))
            .expect("provider error notice");
        assert!(!notice.contains("Check the transcript before sending again."));
    }

    for error in [
        RuntimeError::ProviderConfigurationUnavailable,
        RuntimeError::SeatModelRouteUnavailable,
        RuntimeError::UnknownRoute,
        RuntimeError::InvalidRouteSet,
    ] {
        let expected_error = error.to_string();
        let notice = turn_failure_message(&Ok(Err(error))).expect("pre-dispatch error notice");
        assert!(notice.contains(&expected_error));
        assert!(notice.contains("Settings"));
        assert!(!notice.contains("Check the transcript before sending again."));
    }

    let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(ProviderError::Transient))))
        .expect("provider error notice");
    assert_eq!(
        notice,
        "Provider error: The response stream ended unexpectedly before all output was received. Check the transcript before sending again."
    );

    let notice = turn_failure_message(&Ok(Err(RuntimeError::Provider(
        ProviderError::HttpResponse {
            status: 503,
            message: Some("provider maintenance".to_owned()),
            source: Box::new(ProviderError::Transient),
        },
    ))))
    .expect("provider error notice");
    assert_eq!(
        notice,
        "Provider error: The provider returned HTTP 503: provider maintenance. Check the transcript before sending again."
    );

    let notice = turn_failure_message(&Ok(Err(RuntimeError::ProviderRoutePreflight(
        ProviderError::Authentication,
    ))))
    .expect("preflight error notice");
    assert!(notice.starts_with("Provider error: "));
    assert_eq!(notice.to_ascii_lowercase().matches("settings").count(), 1);
    assert!(!notice.contains("Check the transcript before sending again."));
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The two real provider turns and retained failed transcript form one recovery journey."
)]
async fn successful_later_turn_clears_old_composer_failure_but_keeps_failed_message(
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
                write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").unwrap();
            } else {
                let chunk = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{"content":"Recovered"},"finish_reason":null}]});
                let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
                let body = format!("data: {chunk}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
                write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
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
    wait_for_composer(window, &view, &requests, "initial idle", |view, _| {
        matches!(view.current_run, Ok(None))
    })
    .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("First failed request");
    window.update(|_, cx| {
        view.read(cx).composer.clone().update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        })
    });
    wait_for_composer(
        window,
        &view,
        &requests,
        "first failure and cleared draft",
        |view, cx| {
            !view.failed_sent_drafts.is_empty()
                && !view.composer_sending
                && view.pending_sent_drafts.is_empty()
                && matches!(view.current_run, Ok(None))
                && view.editor.read(cx).value().is_empty()
        },
    )
    .await;
    window.simulate_input("Fresh successful request");
    window.update(|_, cx| {
        view.read(cx).composer.clone().update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        })
    });
    wait_for_composer(
        window,
        &view,
        &requests,
        "successful second turn",
        |view, _| {
            !view.composer_sending
                && view.pending_sent_drafts.is_empty()
                && view.failed_sent_drafts.is_empty()
                && matches!(view.current_run, Ok(None))
        },
    )
    .await;
    server.join().unwrap();
    assert_eq!(
        requests.load(Ordering::Acquire),
        2,
        "both turns reached the provider"
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            !snapshots.iter().any(|item| item.label() == Some("Edit")),
            "old failure action must not remain under a successful turn"
        );
        assert!(
            !snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label.contains("The provider returned HTTP 401"))),
            "old error must no longer be shown in the composer"
        );
    });
    let runs = data.load_seat_transcript_runs(target).await.unwrap();
    assert_eq!(runs.len(), 2);
    assert!(
        runs.iter()
            .any(|run| run.state == Some(hull_core::RunState::Failed)),
        "failure remains in durable history"
    );
    let mut found = false;
    for run in runs {
        let page = data
            .load_transcript_page(target, run.run, None)
            .await
            .unwrap();
        found |= page.blocks.iter().any(|block| block.message.content().iter().any(|content| matches!(content, hull_core::ContentBlock::Text { text } if text == "First failed request")));
    }
    assert!(found, "failed request remains in durable history");
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
