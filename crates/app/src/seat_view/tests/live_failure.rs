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

#[gpui::test]
async fn stopped_seat_response_does_not_show_provider_error(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let provider =
        Arc::new(ScriptedProvider::new(vec![text_turn("Reply")]).with_gate(started, release));
    let (runtime, data, target, seat, _) =
        super::catalog::scripted_model_fixture(root.path(), &executor, provider.clone());
    let (view, window) = super::catalog::mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Stop this response");
    window.update(|_, cx| {
        view.read(cx).composer.clone().update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send);
        })
    });
    window
        .condition(&view, |view, _| {
            provider.request_count() == 1 && view.stream_run.is_some()
        })
        .await;
    let run = window.update(|_, cx| view.read(cx).stream_run.unwrap());
    window.update(|window, cx| window.draw(cx).clear(cx));
    let stop = window.debug_bounds("seat-chat.send").expect("Stop control");
    window.simulate_click(stop.center(), gpui::Modifiers::default());
    window
        .condition(&view, |view, _| {
            view.stream_run.is_none() && view.pending_sent_drafts.is_empty()
        })
        .await;
    window.update(|window, cx| {
        let view = view.read(cx);
        assert!(
            view.failed_sent_drafts.is_empty(),
            "Stop must not create a failed-draft action"
        );
        window.draw(cx).clear(cx);
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| {
                    item.label()
                        .is_some_and(|label| label.contains("Provider error:") || label == "Edit")
                })
        );
    });
    let record = executor
        .block_on(runtime.run_record(target.project, run))
        .unwrap()
        .unwrap();
    assert_eq!(record.state, hull_core::RunState::Cancelled);
    assert_eq!(provider.request_count(), 1);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[test]
fn changed_project_root_failure_explains_how_to_recover() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::ProjectRootChanged,
    )));
    assert_eq!(
        notice.as_deref(),
        Some("Project folder changed or is unavailable. Reopen it before trying again.")
    );
}

#[test]
fn provider_credential_failures_keep_their_actionable_detail_once() {
    let errors = [
        hull_runtime::ProviderError::Authentication,
        hull_runtime::ProviderError::MissingOAuthProfile,
        hull_runtime::ProviderError::CredentialStateUnavailable,
        hull_runtime::ProviderError::KeychainAccessDenied,
        hull_runtime::ProviderError::with_source(
            hull_runtime::FailureKind::Authentication,
            std::io::Error::other("private authentication detail"),
        ),
    ];

    for error in errors {
        let detail = error.to_string();
        let notice = super::super::presentation::turn_failure_message(&Ok(Err(
            hull_runtime::RuntimeError::Provider(error),
        )))
        .expect("provider error notice");
        assert!(notice.starts_with("Provider error: "));
        assert_eq!(notice.matches(&detail).count(), 1);
        assert!(!notice.contains("Check the transcript before sending again."));
    }
}

#[test]
fn credit_provider_failure_keeps_the_provider_detail_without_extra_guidance() {
    let error = hull_runtime::ProviderError::HttpResponse {
        status: 402,
        message: Some("Insufficient credit balance".to_owned()),
        source: Box::new(hull_runtime::ProviderError::Transient),
    };
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::Provider(error),
    )))
    .expect("provider error notice");

    assert_eq!(
        notice,
        "Provider error: The provider returned HTTP 402: Insufficient credit balance."
    );
}

#[test]
fn definitive_provider_rejections_do_not_add_transcript_guidance() {
    let errors = [
        hull_runtime::ProviderError::RateLimited { retry_after: None },
        hull_runtime::ProviderError::InvalidRequest,
        hull_runtime::ProviderError::ContextWindowExceeded,
        hull_runtime::ProviderError::UnsupportedCapability,
    ];

    for error in errors {
        let notice = super::super::presentation::turn_failure_message(&Ok(Err(
            hull_runtime::RuntimeError::Provider(error),
        )))
        .expect("provider error notice");
        assert!(!notice.contains("Check the transcript before sending again."));
    }
}

#[test]
fn pre_dispatch_route_errors_keep_actionable_settings_guidance() {
    let errors = [
        hull_runtime::RuntimeError::ProviderConfigurationUnavailable,
        hull_runtime::RuntimeError::SeatModelRouteUnavailable,
        hull_runtime::RuntimeError::UnknownRoute,
        hull_runtime::RuntimeError::InvalidRouteSet,
    ];

    for error in errors {
        let expected_error = error.to_string();
        let notice = super::super::presentation::turn_failure_message(&Ok(Err(error)))
            .expect("pre-dispatch error notice");
        assert!(notice.contains(&expected_error));
        assert!(notice.contains("Settings"));
        assert!(!notice.contains("Check the transcript before sending again."));
    }
}

#[test]
fn transient_provider_failure_warns_that_the_response_may_be_incomplete() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::Transient),
    )))
    .expect("provider error notice");

    assert_eq!(
        notice,
        "Provider error: The response stream ended unexpectedly before all output was received. Check the transcript before sending again."
    );
}

#[test]
fn wrapped_transient_provider_failure_uses_the_ambiguous_copy() {
    let error = hull_runtime::ProviderError::with_source(
        hull_runtime::FailureKind::Transient,
        std::io::Error::other("private transport detail"),
    );
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::Provider(error),
    )))
    .expect("provider error notice");

    assert_eq!(
        notice,
        "Provider error: The response stream ended unexpectedly before all output was received. Check the transcript before sending again."
    );
}

#[test]
fn ambiguous_http_provider_failure_keeps_its_scrubbed_detail() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::Provider(hull_runtime::ProviderError::HttpResponse {
            status: 503,
            message: Some("provider maintenance".to_owned()),
            source: Box::new(hull_runtime::ProviderError::Transient),
        }),
    )))
    .expect("provider error notice");

    assert_eq!(
        notice,
        "Provider error: The provider returned HTTP 503: provider maintenance. Check the transcript before sending again."
    );
}

#[test]
fn preflight_authentication_failure_directs_to_settings_without_transcript_guidance() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::ProviderRoutePreflight(
            hull_runtime::ProviderError::Authentication,
        ),
    )))
    .expect("preflight error notice");

    assert!(notice.starts_with("Provider error: "));
    assert_eq!(notice.to_ascii_lowercase().matches("settings").count(), 1);
    assert!(!notice.contains("Check the transcript before sending again."));
}

#[test]
fn preflight_invalid_request_does_not_repeat_settings_guidance() {
    for error in [
        hull_runtime::ProviderError::InvalidRequest,
        hull_runtime::ProviderError::with_source(
            hull_runtime::FailureKind::InvalidRequest,
            std::io::Error::other("private detail"),
        ),
    ] {
        let detail = error.to_string();
        let notice = super::super::presentation::turn_failure_message(&Ok(Err(
            hull_runtime::RuntimeError::ProviderRoutePreflight(error),
        )))
        .expect("preflight error notice");
        assert!(notice.contains(&detail));
        assert_eq!(notice.to_ascii_lowercase().matches("settings").count(), 1);
    }
}

#[test]
fn preflight_credit_failure_keeps_the_provider_detail_without_extra_guidance() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::ProviderRoutePreflight(
            hull_runtime::ProviderError::HttpResponse {
                status: 402,
                message: Some("Insufficient credit balance".to_owned()),
                source: Box::new(hull_runtime::ProviderError::Transient),
            },
        ),
    )))
    .expect("preflight error notice");

    assert_eq!(
        notice,
        "Provider error: The provider returned HTTP 402: Insufficient credit balance."
    );
}

#[test]
fn saved_plan_preflight_failure_does_not_suggest_checking_the_transcript() {
    let notice = super::super::presentation::turn_failure_message(&Ok(Err(
        hull_runtime::RuntimeError::SavedPlanRefreshFailed(Box::new(
            hull_runtime::RuntimeError::UnknownRoute,
        )),
    )))
    .expect("preflight error notice");

    assert!(notice.contains("before provider dispatch"));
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
            .load_transcript_content_page(target, run.run, None)
            .await
            .unwrap();
        found |= page.blocks.iter().any(|block| block.message.content().iter().any(|content| matches!(content, hull_core::ContentBlock::Text { text } if text == "First failed request")));
    }
    assert!(found, "failed request remains in durable history");
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "the real 401 and both review actions form one mounted scenario"
)]
async fn provider_rejection_is_visible_and_the_sent_composer_is_cleared(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let routes = serde_json::json!({"default_route":"local", "routes":[{
        "id":"local", "provider_id":"local", "provider":"chat_completions", "endpoint":endpoint, "api_key_env":"PATH", "model":"fixture"
    }]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&routes).unwrap(),
    )
    .unwrap();
    let request_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let server_seen = request_seen.clone();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 4096];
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
        let body = r#"{"error":{"message":"fixture authentication rejected"}}"#;
        write!(socket, "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        server_seen.store(true, std::sync::atomic::Ordering::Release);
    });
    let mut host =
        crate::runtime_data::test_support::start_test_host(root.path().to_owned()).unwrap();
    let data = host.data();
    assert!(matches!(
        data.provider_recovery_status(),
        hull_runtime::ProviderRecoveryStatus::Configured { .. }
    ));
    let target = SeatViewTarget {
        project: None,
        seat: data.hull_seat_id(),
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
    window.simulate_input("Hello Hull");
    window.update(|_, cx| {
        let composer = view.read(cx).composer.clone();
        composer.update(cx, |_, cx| {
            cx.emit(crate::composer_pill::ComposerEvent::Send)
        });
    });
    window
        .condition(&view, |view, _| {
            let seen = request_seen.load(std::sync::atomic::Ordering::Acquire);
            !view.composer_sending && seen && matches!(view.current_run, Ok(None))
        })
        .await;
    server.join().unwrap();
    let runs = data.load_seat_transcript_runs(target).await.unwrap();
    assert_eq!(runs.len(), 1);
    let page = data
        .load_transcript_content_page(target, runs[0].run, None)
        .await
        .unwrap();
    assert!(page.blocks.iter().any(|block| block.message.role() == hull_core::Role::User && block.message.content().iter().any(|content| matches!(content, hull_core::ContentBlock::Text { text } if text == "Hello Hull"))), "admitted message remains in durable transcript");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(
            view.editor.read(cx).value(),
            "",
            "admitted text must leave the composer"
        );
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| {
                    label.contains("Provider error: The provider returned HTTP 401.")
                })),
            "safe provider refusal message must be visible"
        );
        assert!(
            !snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label.contains("fixture authentication rejected"))),
            "credentialed provider response body must stay hidden"
        );
        assert!(
            snapshots
                .iter()
                .any(|item| item.label().is_some_and(|label| label == "Edit")),
            "failure offers a review action"
        );
        assert!(
            !snapshots.iter().any(|item| item
                .label()
                .is_some_and(|label| label == "Response failed.")),
            "live failure is not duplicated in the transcript"
        );
    });
    window.simulate_input("A newer draft");
    let copy = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Copy message"))
            .expect("newer draft changes review to copy")
            .bounds()
    });
    window.simulate_click(copy.center(), Modifiers::default());
    window.update(|window, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "A newer draft");
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("Hello Hull".to_owned())
        );
        let editor = view.read(cx).editor.clone();
        editor.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
        window.draw(cx).clear(cx);
    });
    let edit = window.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|item| item.label().is_some_and(|label| label == "Edit"))
            .expect("review action returns when composer is empty")
            .bounds()
    });
    window.simulate_click(edit.center(), Modifiers::default());
    window.update(|_, cx| {
        assert_eq!(view.read(cx).editor.read(cx).value(), "Hello Hull");
        assert!(
            matches!(view.read(cx).current_run, Ok(None)),
            "review does not dispatch"
        );
    });
    let after_review = data.load_seat_transcript_runs(target).await.unwrap();
    assert_eq!(
        after_review.len(),
        1,
        "copy and edit actions must not create a run"
    );
    assert_eq!(after_review[0].run, runs[0].run);
    drop(data);
    crate::runtime_data::test_support::shutdown_test_host(&mut host);
}
