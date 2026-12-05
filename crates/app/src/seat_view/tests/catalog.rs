use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise the real menu, failure and Retry together."
)]
async fn discovery_refresh_survives_the_real_menu_dismissal(test_cx: &mut gpui::TestAppContext) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = requests.clone();
    let server = std::thread::spawn(move || {
        for attempt in 0..2 {
            let (mut socket, _) = listener.accept().unwrap();
            server_requests.fetch_add(1, Ordering::SeqCst);
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).unwrap();
            let (status, body) = if attempt == 0 {
                ("500 Internal Server Error", "{}")
            } else {
                ("200 OK", r#"{"data":[{"id":"offered-model"}]}"#)
            };
            write!(socket, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let config = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"base-model"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (data, target, seat) = project_seat_fixture(&runtime, root.path(), &executor, "Retry");
    let (view, window) = mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let selected_label = window.update(|_, cx| picker.read(cx).label());
    window.update(|window, cx| {
        let focus = view.read(cx).composer.read(cx).focus.model.clone();
        focus.focus(window, cx);
        window.draw(cx).clear(cx);
    });
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(5),
        |snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Refresh models"))
        },
    )
    .await;
    assert_eq!(
        snapshots
            .iter()
            .filter(|snapshot| snapshot.label() == Some("Couldn’t load models."))
            .count(),
        1,
        "the failed discovery remains visible inside the menu"
    );
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(!picker.read(cx).open);
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window)
        );
    });
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    let refresh = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            !picker.read(cx).is_loading(),
            "reopening must not retry discovery"
        );
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t load models.")),
            "reopening retains the same discovery failure"
        );
        let refresh = snapshots
            .into_iter()
            .find(|snapshot| snapshot.label() == Some("Refresh models"))
            .unwrap();
        assert_ne!(refresh.disabled(), Some(true), "reopened retry is enabled");
        refresh.bounds()
    });
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "reopening does not issue another request"
    );
    window.simulate_click(refresh.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            !picker.open
                && !picker.is_loading()
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == crate::model_display::name("offered-model"))
        })
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == crate::model_display::name("offered-model"))
        })
        .await;
    window.update(|_, cx| assert_eq!(picker.read(cx).label(), selected_label));
    server.join().unwrap();
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "one manual refresh issues one request"
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Verify cached rows survive a real menu close and reopen."
)]
async fn reopened_model_menu_keeps_cached_rows_and_selection(test_cx: &mut gpui::TestAppContext) {
    use std::time::Duration;

    crate::theme::prepare_test_app_context(test_cx);
    let (endpoint, stop_server, requests, server) =
        mock_model_catalog_server(r#"{"data":[{"id":"cached-model"}]}"#);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let config = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"base-model"}]});
    std::fs::write(root.path().join("provider-routes.json"), config.to_string()).unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (data, target, seat) = project_seat_fixture(&runtime, root.path(), &executor, "Refresh");
    executor.block_on(async {
        let selection = runtime
            .seat_model_selection(target.project, target.seat)
            .await
            .unwrap();
        let route = hull_core::SeatModelRoute::new("base").unwrap();
        let saved = runtime
            .request_seat_model_change(
                target.project,
                target.seat,
                selection.selection.revision,
                route,
            )
            .await
            .unwrap();
        assert_eq!(
            saved.current.as_ref().map(|route| route.route_id.as_str()),
            Some("base")
        );
    });
    let (view, window) = mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let open = |window: &mut gpui::VisualTestContext| {
        window.update(|window, cx| window.draw(cx).clear(cx));
        let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
        window.simulate_click(chip.center(), Modifiers::default());
    };
    let has_choice = |items: &[gpui_kit::base::test_support::ElementSnapshot], model: &str| {
        let label = crate::model_display::name(model);
        items.iter().any(|item| {
            item.visible()
                && item.disabled() != Some(true)
                && item.label().is_some_and(|text| text.starts_with(&label))
        })
    };
    let base_is_selected = |window: &mut gpui::VisualTestContext| {
        window.update(|_, cx| {
            picker.read(cx).choices().iter().any(|choice| {
                choice.label == crate::model_display::name("base-model")
                    && choice.selected
                    && !choice.disabled
            })
        })
    };
    open(window);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| has_choice(items, "cached-model") && has_choice(items, "base-model"),
    )
    .await;
    assert!(
        base_is_selected(window),
        "fixture must start with an explicit selection"
    );
    window.simulate_keystrokes("escape");
    window.condition(&picker, |picker, _| !picker.open).await;
    open(window);
    crate::notification_test_support::wait_for_rendered_view(
        window,
        Duration::from_secs(5),
        |items| has_choice(items, "cached-model") && has_choice(items, "base-model"),
    )
    .await;
    assert!(
        base_is_selected(window),
        "reopening keeps the saved selection"
    );
    window.update(|_, cx| {
        assert!(
            picker.read(cx).status.is_none(),
            "reopening cached rows does not report a failed live refresh: {:?}",
            picker.read(cx).status
        );
    });
    stop_server.send(()).unwrap();
    server.join().unwrap();
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "reopening reuses the complete cache without a second provider request"
    );
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn a_credentials_change_replaces_the_picker_models_with_the_new_accounts(
    test_cx: &mut gpui::TestAppContext,
) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = requests.clone();
    let server = std::thread::spawn(move || {
        for body in [
            r#"{"data":[{"id":"old-account-model"}],"has_more":false}"#,
            r#"{"data":[{"id":"new-account-model"}],"has_more":false}"#,
        ] {
            let (mut socket, _) = listener.accept().unwrap();
            server_requests.fetch_add(1, Ordering::SeqCst);
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).unwrap();
            write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let config = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"base-model"}]});
    std::fs::write(root.path().join("provider-routes.json"), config.to_string()).unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (data, target, seat) = project_seat_fixture(&runtime, root.path(), &executor, "Account");
    let (view, window) = mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|window, cx| window.draw(cx).clear(cx));
    let trigger = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(trigger.center(), Modifiers::default());
    let offers = |label: &'static str| {
        move |picker: &mut crate::model_picker::ModelPicker, _: &mut gpui::Context<_>| {
            picker
                .choices()
                .iter()
                .any(|choice| choice.label == crate::model_display::name(label))
        }
    };
    window.condition(&picker, offers("old-account-model")).await;

    window.update(|_, cx| picker.update(cx, |picker, cx| picker.provider_credentials_changed(cx)));

    window.condition(&picker, offers("new-account-model")).await;
    window.update(|_, cx| {
        assert!(
            !picker
                .read(cx)
                .choices()
                .iter()
                .any(|choice| choice.label == crate::model_display::name("old-account-model")),
            "the previous account's models are gone"
        );
    });
    server.join().unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

fn offered_models_server() -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; 2048];
        let _ = socket.read(&mut request).unwrap();
        let body = r#"{"data":[{"id":"offered-model"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        socket.flush().unwrap();
    });
    (endpoint, server)
}

fn mock_model_catalog_server(
    body: &'static str,
) -> (
    String,
    mpsc::Sender<()>,
    Arc<AtomicUsize>,
    std::thread::JoinHandle<()>,
) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (stop, stopped) = mpsc::channel();
    let requests = Arc::new(AtomicUsize::new(0));
    let server_requests = requests.clone();
    let server = std::thread::spawn(move || {
        loop {
            if matches!(
                stopped.try_recv(),
                Ok(()) | Err(mpsc::TryRecvError::Disconnected)
            ) {
                break;
            }
            let (mut socket, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    match stopped.recv_timeout(Duration::from_millis(5)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    }
                }
                Err(error) => panic!("catalog fixture accept failed: {error}"),
            };
            server_requests.fetch_add(1, Ordering::SeqCst);
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            if request.is_empty() {
                continue;
            }
            assert!(String::from_utf8_lossy(&request).starts_with("GET /v1/models HTTP/1.1"));
            if let Err(error) = write!(
                socket,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            ) {
                assert!(
                    matches!(
                        error.kind(),
                        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                    ),
                    "catalog fixture response failed: {error}"
                );
            }
        }
    });
    (endpoint, stop, requests, server)
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Both host and project sends share the same missing-default scenario."
)]
async fn explicit_host_and_project_seats_send_without_a_working_default(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![
        text_turn("Host done"),
        text_turn("Seat done"),
    ]));
    let (runtime, data, target, seat_view, _) =
        scripted_model_fixture(root.path(), &executor, provider);
    let host = runtime.hull_seat_id();
    let alternate = hull_core::SeatModelRoute::new("alternate-route").unwrap();
    executor.block_on(async {
        let host_selection = runtime.seat_model_selection(None, host).await.unwrap();
        runtime
            .request_seat_model_change(
                None,
                host,
                host_selection.selection.revision,
                alternate.clone(),
            )
            .await
            .unwrap();
        let project = target.project.unwrap();
        let selection = runtime
            .seat_model_selection(project, target.seat)
            .await
            .unwrap();
        runtime
            .request_seat_model_change(
                project,
                target.seat,
                selection.selection.revision,
                alternate.clone(),
            )
            .await
            .unwrap();
        let mut settings = runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap();
        settings.default_route = None;
        runtime
            .set_initial_host_provider_route_settings(settings.clone())
            .unwrap();
        let host_run = RunId::new();
        let host_target = SeatViewTarget {
            project: None,
            seat: host,
        };
        let crate::runtime_data::SeatMessageResult::Started(started) = data
            .host_data()
            .send_seat_message(host_target, None, "Host message".into(), host_run, None)
            .await
            .unwrap()
        else {
            panic!("host message must start");
        };
        started.completion.await.unwrap().unwrap();
        assert_eq!(
            runtime
                .run_record(None, host_run)
                .await
                .unwrap()
                .unwrap()
                .route_id,
            "alternate-route"
        );
        settings.default_route = Some(RouteId::from("unavailable-default"));
        runtime
            .set_initial_host_provider_route_settings(settings)
            .unwrap();
        let seat_run = RunId::new();
        let crate::runtime_data::SeatMessageResult::Started(started) = data
            .send_seat_message(seat_view, "Seat message".into(), seat_run, None)
            .await
            .unwrap()
        else {
            panic!("seat message must start");
        };
        started.completion.await.unwrap().unwrap();
        assert_eq!(
            runtime
                .run_record(Some(project), seat_run)
                .await
                .unwrap()
                .unwrap()
                .route_id,
            "alternate-route"
        );
        runtime
            .shutdown(hull_runtime::ShutdownMode::Drain)
            .await
            .unwrap();
    });
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "The mounted composer and admitted run verify the complete send path."
)]
async fn hull_chat_sends_selected_model_without_a_default(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Done")]).with_gate(started.clone(), release.clone()),
    );
    let (runtime, data, _, _, _) = scripted_model_fixture(root.path(), &executor, provider);
    let seat = runtime.hull_seat_id();
    let selected = executor
        .block_on(runtime.seat_model_selection(None, seat))
        .unwrap();
    executor
        .block_on(runtime.request_seat_model_change(
            None,
            seat,
            selected.selection.revision,
            hull_core::SeatModelRoute::new("alternate-route").unwrap(),
        ))
        .unwrap();
    let mut settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    settings.default_route = None;
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat,
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        harness.read(cx).view.clone()
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading() && picker.selected_route_ready()
        })
        .await;
    window
        .condition(&view, |view, cx| {
            matches!(view.current_run, Ok(None))
                && !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.editor
                .update(cx, |editor, cx| editor.set_value("Hello", window, cx));
            view.send_message(cx);
            assert!(
                view.composer_sending,
                "the missing default must not block an available selection"
            );
        })
    });
    window
        .condition(&view, |view, _| {
            view.active_run().is_some() || !view.composer_sending
        })
        .await;
    window.update(|_, cx| {
        assert!(
            view.read(cx).active_run().is_some(),
            "selected-route send must be admitted"
        )
    });
    executor
        .block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), started.notified()).await
        })
        .unwrap();
    let run = executor
        .block_on(runtime.latest_run_for_seat(None, seat))
        .unwrap()
        .unwrap();
    assert_eq!(
        executor
            .block_on(runtime.run_record(None, run))
            .unwrap()
            .unwrap()
            .route_id,
        "alternate-route"
    );
    release.notify_one();
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercises the mounted composer and verifies that blocked Send preserves the draft and default."
)]
async fn hull_chat_offers_model_choice_when_saved_default_requires_sign_in(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (runtime, data, _, _, default) = scripted_model_fixture(
        root.path(),
        &executor,
        Arc::new(ScriptedProvider::new(vec![])),
    );
    let mut settings = runtime
        .active_host_provider_route_settings()
        .unwrap()
        .unwrap();
    let summary = settings
        .route_summaries
        .iter_mut()
        .find(|route| route.id == default)
        .unwrap();
    summary.oauth_provider = Some(hull_runtime::auth::AuthProvider::OpenAi);
    summary.provider_name = "OpenAI";
    summary.has_credential_metadata = false;
    let alternate = settings
        .route_summaries
        .iter_mut()
        .find(|route| route.id.as_str() == "alternate-route")
        .unwrap();
    alternate.has_credential_metadata = false;
    alternate.allows_keyless = true;
    runtime
        .set_initial_host_provider_route_settings(settings)
        .unwrap();
    let target = SeatViewTarget {
        project: None,
        seat: runtime.hull_seat_id(),
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| SeatViewFocusHarness {
        view: SeatView::new(data.host_data(), target, None, window, cx).unwrap(),
    });
    let view = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        harness.read(cx).view.clone()
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window
        .condition(&view, |view, cx| {
            !view.transcript.read(cx).is_initial_hull_history_pending()
        })
        .await;
    window.update(|window, cx| {
        view.update(cx, |view, cx| {
            let picker = picker.read(cx);
            assert_eq!(picker.label(), "Model unavailable");
            assert!(matches!(picker.menu_status(), Some(crate::composer_pill::ModelMenuNotice::Text(text)) if text.ends_with(" requires sign-in. Choose another configured model.")));
            assert!(picker.choices().iter().any(|choice| !choice.disabled && matches!(&choice.target, Some(crate::composer_pill::ModelChoiceTarget::Configured(route)) if route.route_id == "alternate-route")));
            assert!(!view.provider_feedback_visible(cx));
            assert!(matches!(
                view.send_blocker(cx),
                Some(super::super::send::SendBlocker::ComposerError(
                    "Choose another configured model."
                ))
            ));
            view.editor.update(cx, |editor, cx| {
                editor.set_value("Keep this draft", window, cx)
            });
            view.send_message(cx);
            assert!(!view.composer_sending);
            assert_eq!(view.editor.read(cx).value(), "Keep this draft");
        })
    });
    assert_eq!(
        runtime
            .active_host_provider_route_settings()
            .unwrap()
            .unwrap()
            .default_route,
        Some(default)
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn hull_chat_picker_saves_explicit_model(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, _, _, _) = scripted_model_fixture(root.path(), &executor, provider);
    let target = SeatViewTarget {
        project: None,
        seat: hull_core::SeatId::HULL_LEAD,
    };
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(data.host_data(), target, None, window, cx).unwrap();
        SeatViewFocusHarness { view }
    });
    let picker = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        harness.read(cx).view.read(cx).model_picker.clone().unwrap()
    });
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.select(
                crate::composer_pill::ModelChoiceTarget::Configured(
                    hull_core::SeatModelRoute::new("alternate-route").unwrap(),
                ),
                window,
                cx,
            )
        });
    });
    wait_for_model_selection_applied(window, &picker, "alternate-model").await;
    let saved = executor
        .block_on(runtime.seat_model_selection(None, target.seat))
        .unwrap();
    assert_eq!(
        saved.selection.current,
        Some(hull_core::SeatModelRoute::new("alternate-route").unwrap())
    );
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Covers failure, explicit Retry, and target switch through the mounted picker."
)]
async fn failed_model_save_toast_retries_without_changing_the_selected_model(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat_view, _) =
        scripted_model_fixture(root.path(), &executor, provider);
    let hull_data = crate::runtime_data::RuntimeModelData::new(data.host_data(), None);
    let (root_view, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let view = window.update(|_, cx| {
        root_view
            .read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading() && picker.selected_route_ready()
        })
        .await;
    let before = executor
        .block_on(runtime.seat_model_selection(target.project, target.seat))
        .unwrap()
        .selection;
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.select(
                crate::composer_pill::ModelChoiceTarget::Configured(
                    hull_core::SeatModelRoute::new("missing-route").unwrap(),
                ),
                window,
                cx,
            )
        });
    });
    let snapshots = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots.iter().any(|snapshot| {
                snapshot.label() == Some("Retry") && snapshot.bounds().origin.y >= gpui::px(0.)
            }) && snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t change model."))
        },
    )
    .await;
    assert_eq!(
        executor
            .block_on(runtime.seat_model_selection(target.project, target.seat))
            .unwrap()
            .selection,
        before
    );
    let retry = snapshots
        .iter()
        .find(|snapshot| snapshot.label() == Some("Retry"))
        .unwrap()
        .bounds();
    window.simulate_click(retry.center(), gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t change model."))
        },
    )
    .await;
    assert_eq!(
        executor
            .block_on(runtime.seat_model_selection(target.project, target.seat))
            .unwrap()
            .selection,
        before
    );
    window
        .executor()
        .advance_clock(std::time::Duration::from_secs(9));
    window.run_until_parked();
    let retry = crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.visible() && item.label() == Some("Retry changing model"))
        },
    )
    .await
    .into_iter()
    .find(|item| item.visible() && item.label() == Some("Retry changing model"))
    .unwrap()
    .bounds()
    .center();
    window.update(|window, cx| {
        use crate::toast_stack::ToastWindowExt as _;
        window.draw(cx).clear(cx);
        assert!(!window.has_toast::<crate::model_picker::ModelPicker>(cx));
    });
    window.simulate_click(retry, gpui::Modifiers::default());
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            snapshots
                .iter()
                .any(|item| item.label() == Some("Couldn’t change model."))
        },
    )
    .await;
    assert_eq!(
        executor
            .block_on(runtime.seat_model_selection(target.project, target.seat))
            .unwrap()
            .selection,
        before,
        "dismissal must not change the selected model"
    );
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.set_target(hull_data, Some(hull_core::SeatId::HULL_LEAD), window, cx);
        });
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let id = gpui::ElementId::from("composer-model-save-content-retry");
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|item| item.visible() && item.path().contains(&id))
        );
    });
    crate::notification_test_support::wait_for_rendered_view(
        window,
        std::time::Duration::from_secs(3),
        |snapshots| {
            !snapshots
                .iter()
                .any(|snapshot| snapshot.label() == Some("Couldn’t change model."))
        },
    )
    .await;
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn model_choice_finishes_after_picker_switches_seats(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![]));
    let (runtime, data, target, seat_view, _) =
        scripted_model_fixture(root.path(), &executor, provider);
    let mut changes = runtime.subscribe_changes();
    let (view, window) = mount_catalog_view(test_cx, data.clone(), target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading() && picker.selected_route_ready()
        })
        .await;
    let host_data = crate::runtime_data::RuntimeModelData::new(data.host_data(), None);
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.select(
                crate::composer_pill::ModelChoiceTarget::Configured(
                    hull_core::SeatModelRoute::new("alternate-route").unwrap(),
                ),
                window,
                cx,
            );
            picker.set_target(host_data, Some(hull_core::SeatId::HULL_LEAD), window, cx);
        })
    });
    let observed_runtime = runtime.clone();
    executor
        .spawn(async move {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let saved = observed_runtime
                        .seat_model_selection(target.project, target.seat)
                        .await
                        .unwrap();
                    if saved.selection.current
                        == Some(hull_core::SeatModelRoute::new("alternate-route").unwrap())
                    {
                        break;
                    }
                    changes.recv().await.unwrap();
                }
            })
            .await
            .unwrap();
        })
        .await
        .unwrap();
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    assert!(!window.update(|_, cx| picker.read(cx).label().contains("Alternate Model")));
    executor
        .block_on(runtime.shutdown(hull_runtime::ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "Exercise a late response across a mounted seat change."
)]
async fn late_catalog_response_does_not_replace_the_new_seat(test_cx: &mut gpui::TestAppContext) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (started, first_started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut connections = Vec::new();
        while connections.len() < 2 {
            match listener.accept() {
                Ok((mut socket, _)) => {
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut request = [0; 4096];
                    let count = socket.read(&mut request).unwrap();
                    assert!(
                        String::from_utf8_lossy(&request[..count]).starts_with("GET /v1/models")
                    );
                    connections.push(socket);
                    if connections.len() == 1 {
                        started.send(()).unwrap();
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "catalog request did not arrive"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("catalog fixture accept failed: {error}"),
            }
        }
        let mut current = connections.pop().unwrap();
        let mut old = connections.pop().unwrap();
        let body = r#"{"data":[{"id":"current-model"}]}"#;
        write!(current, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        let body = r#"{"data":[{"id":"obsolete-model"}]}"#;
        if let Err(error) = write!(
            old,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ) {
            assert!(matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ));
        }
    });
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let config = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"local","provider":"chat_completions","preset":"lmstudio","endpoint":endpoint,"model":"base-model"}]});
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root.path())).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (data, target, seat) =
        project_seat_fixture(&runtime, root.path(), &executor, "Late catalog");
    let (view, window) = mount_catalog_view(test_cx, data.clone(), target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|_, cx| picker.update(cx, |picker, cx| picker.set_open(true, cx)));
    let mut started = false;
    for _ in 0..250 {
        if first_started.try_recv().is_ok() {
            started = true;
            break;
        }
        window.executor().timer(Duration::from_millis(20)).await;
    }
    assert!(
        started,
        "first discovery never reached the provider fixture"
    );
    let host_data = crate::runtime_data::RuntimeModelData::new(data.host_data(), None);
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.set_target(host_data, Some(hull_core::SeatId::HULL_LEAD), window, cx);
        })
    });
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|_, cx| picker.update(cx, |picker, cx| picker.set_open(true, cx)));
    window
        .condition(&picker, |picker, _| {
            picker
                .choices()
                .iter()
                .any(|choice| choice.label == crate::model_display::name("current-model"))
        })
        .await;
    release.send(()).unwrap();
    server.join().unwrap();
    window.run_until_parked();
    window.update(|_, cx| {
        let choices = picker.read(cx).choices();
        assert!(
            choices
                .iter()
                .any(|choice| choice.label == crate::model_display::name("current-model"))
        );
        assert!(
            !choices
                .iter()
                .any(|choice| choice.label == crate::model_display::name("obsolete-model"))
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

pub(super) fn mount_catalog_view(
    test_cx: &mut gpui::TestAppContext,
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat_view: hull_core::SeatView,
) -> (Entity<SeatView>, &mut gpui::VisualTestContext) {
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        let harness = cx.new(|_| SeatViewFocusHarness { view });
        gpui_kit::base::Root::new(harness, window, cx)
    });
    let view = window.update(|_, cx| {
        harness
            .read(cx)
            .view()
            .clone()
            .downcast::<SeatViewFocusHarness>()
            .unwrap()
            .read(cx)
            .view
            .clone()
    });
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    (view, window)
}

fn project_seat_fixture(
    runtime: &Runtime,
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    project_name: &str,
) -> (RuntimeProjectData, SeatViewTarget, hull_core::SeatView) {
    let project = hull_core::ProjectId::new();
    let seat = hull_core::SeatId::new();
    executor
        .block_on(runtime.create_project(project, project_name.to_owned(), root.to_path_buf()))
        .unwrap();
    executor
        .block_on(runtime.create_seat(project, seat, "Builder".into(), "worker".into()))
        .unwrap();
    let seat_view = executor
        .block_on(runtime.seat_view_snapshot(project, 10))
        .unwrap()
        .seats
        .remove(0);
    let data = RuntimeProjectData::for_test_with_data_dir(
        runtime.clone(),
        executor.handle().clone(),
        project,
        project_name,
        root.to_path_buf(),
    );
    (
        data,
        SeatViewTarget {
            project: Some(project),
            seat,
        },
        seat_view,
    )
}

fn catalog_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    base: &str,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
) {
    let document = serde_json::json!({"default_route":"base","routes":[{"id":"base","provider_id":"base-provider","provider":"openai","endpoint":"https://api.openai.com/v1","model":base}]});
    std::fs::write(
        root.join("provider-routes.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let runtime = executor.block_on(Runtime::open_local(root)).unwrap();
    runtime.refresh_host_provider_routes(root).unwrap();
    let (data, target, seat_view) = project_seat_fixture(&runtime, root, executor, "Catalog");
    (runtime, data, target, seat_view)
}

pub(crate) fn scripted_model_fixture(
    root: &std::path::Path,
    executor: &tokio::runtime::Runtime,
    provider: Arc<ScriptedProvider>,
) -> (
    Runtime,
    RuntimeProjectData,
    SeatViewTarget,
    hull_core::SeatView,
    RouteId,
) {
    let route_id = RouteId::from("scripted-route");
    let provider_id = ProviderId::from("scripted-provider");
    let runtime = executor
        .block_on(Runtime::open_with_providers(
            root,
            vec![
                Route::new(
                    route_id.clone(),
                    provider_id.clone(),
                    "https://example.invalid/v1",
                    "fixture-model",
                    Some(hull_runtime::CredentialRef::from("test-credential")),
                ),
                Route::new(
                    RouteId::from("alternate-route"),
                    provider_id.clone(),
                    "https://example.invalid/v1",
                    "alternate-model",
                    Some(hull_runtime::CredentialRef::from("test-credential")),
                ),
            ],
            vec![ProviderRegistration {
                id: provider_id.clone(),
                name: "Scripted fixture".into(),
                adapter: provider,
            }],
        ))
        .unwrap();
    runtime
        .set_initial_host_provider_route_settings(hull_runtime::HostProviderRouteSettings {
            default_route: Some(route_id.clone()),
            configured_routes: vec![route_id.clone(), RouteId::from("alternate-route")],
            route_summaries: vec![
                hull_runtime::ConfiguredRouteSummary {
                    enabled: true,
                    id: route_id.clone(),
                    provider_id: provider_id.as_str().to_owned(),
                    credential_route: None,
                    model: "fixture-model".to_owned(),
                    provider_name: "OpenAI-compatible",
                    oauth_provider: None,
                    supports_effort: false,
                    allows_keyless: false,
                    has_credential_metadata: true,
                },
                hull_runtime::ConfiguredRouteSummary {
                    enabled: true,
                    id: RouteId::from("alternate-route"),
                    provider_id: provider_id.as_str().to_owned(),
                    credential_route: None,
                    model: "alternate-model".to_owned(),
                    provider_name: "OpenAI-compatible",
                    oauth_provider: None,
                    supports_effort: false,
                    allows_keyless: false,
                    has_credential_metadata: true,
                },
            ],
            ..Default::default()
        })
        .unwrap();
    let (data, target, seat_view) = project_seat_fixture(&runtime, root, executor, "Scripted");
    (runtime, data, target, seat_view, route_id)
}

fn saved_catalog_seat(
    runtime: &Runtime,
    executor: &tokio::runtime::Runtime,
    target: SeatViewTarget,
) -> hull_core::SeatView {
    executor
        .block_on(runtime.seat_view_snapshot(target.project.expect("project seat target"), 10))
        .unwrap()
        .seats
        .into_iter()
        .find(|seat| seat.seat == target.seat)
        .expect("saved seat")
}

async fn click_catalog_candidate(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    candidate: &str,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu chip");
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(picker, |picker, _| {
            picker.open
                && picker.choices().iter().any(|choice| {
                    choice.label == crate::model_display::name(candidate)
                        && !choice.disabled
                        && choice.disabled_reason.is_none()
                })
        })
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .find(|snapshot| {
                snapshot
                    .label()
                    .is_some_and(|label| label.starts_with(&crate::model_display::name(candidate)))
            })
            .expect("provider-discovered model row");
    });
    window.simulate_keystrokes("down enter");
}

fn assert_model_chip_focused(window: &mut gpui::VisualTestContext, view: &Entity<SeatView>) {
    window.update(|window, cx| {
        assert!(
            view.read(cx)
                .composer
                .read(cx)
                .focus
                .model
                .is_focused(window),
            "model chip regains focus after selection; editor={}, menu_open={}",
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle(cx)
                .is_focused(window),
            view.read(cx).model_picker.as_ref().unwrap().read(cx).open,
        );
    });
}

fn assert_removed_model_menu(window: &mut gpui::VisualTestContext) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let snapshots = gpui_kit::base::test_support::snapshots(window);
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::Status)
                && snapshot.label() == Some("Removed model, Choose another configured model")
        }));
        assert!(snapshots.iter().any(|snapshot| {
            snapshot.role() == Some(gpui::Role::MenuItem)
                && snapshot.label() == Some("Manage providers…")
        }));
        assert!(snapshots.iter().any(|snapshot| {
            snapshot
                .label()
                .is_some_and(|label| label.starts_with("Search models."))
        }));
        assert!(snapshots.iter().all(|snapshot| {
            snapshot.label().is_none_or(|label| {
                label != "Not connected" && label != "Connect OpenAI to choose a model"
            })
        }));
    });
}

async fn assert_reopens_by_keyboard(
    window: &mut gpui::VisualTestContext,
    view: &gpui::Entity<SeatView>,
    picker: &gpui::Entity<crate::model_picker::ModelPicker>,
) {
    window.simulate_keystrokes("enter");
    window
        .condition(picker, |picker, _| picker.open && !picker.is_loading())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    window.dispatch_action(gpui_kit::base::actions::Cancel);
    assert_model_chip_focused(window, view);
    window.simulate_keystrokes("space");
    window.condition(picker, |picker, _| picker.open).await;
}

#[gpui::test]
async fn dismissing_model_menu_during_selection_load_does_not_leave_a_discovery_notice(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, "base-model");
    let (view, window) = mount_catalog_view(test_cx, data, target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;

    let (started_sender, started_receiver) = std::sync::mpsc::channel();
    let (release_sender, release_receiver) = std::sync::mpsc::channel();
    let blocked_worker = executor.spawn_blocking(move || {
        started_sender.send(()).unwrap();
        release_receiver.recv().unwrap();
    });
    started_receiver.recv().unwrap();
    window.simulate_resize(gpui::size(gpui::px(760.0), gpui::px(480.0)));
    window.update(|window, cx| window.draw(cx).clear(cx));

    let trigger = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu trigger");
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| picker.open && picker.is_loading())
        .await;
    let (popup_visible, cached_row_visible) = window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        let label = crate::model_display::name("base-model");
        let items = gpui_kit::base::test_support::snapshots(window);
        (
            items.iter().any(|item| {
                item.visible()
                    && item.role() == Some(gpui::Role::MenuItem)
                    && item.label() == Some("Manage providers…")
            }),
            items.iter().any(|item| {
                item.visible()
                    && item.role() == Some(gpui::Role::MenuItemRadio)
                    && item
                        .label()
                        .is_some_and(|name| name.starts_with(label.as_str()))
            }),
        )
    });
    window.update(|_, cx| picker.update(cx, |picker, cx| picker.set_open(false, cx)));
    window.condition(&picker, |picker, _| !picker.open).await;
    assert!(window.update(|_, cx| picker.read(cx).is_loading()));

    release_sender.send(()).unwrap();
    executor.block_on(blocked_worker).unwrap();
    assert!(
        popup_visible,
        "clicking the model chip must render the narrow seat picker"
    );
    assert!(
        cached_row_visible,
        "opening the narrow seat picker must keep the cached model row visible while selection reload is held"
    );
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        let picker = picker.read(cx);
        let checking = crate::model_picker::LOADING_MODEL_STATUS;
        assert_ne!(picker.notice().as_deref(), Some(checking));
        assert!(
            !gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot.label().is_some_and(|label| label == checking)),
            "dismissed model discovery must not leave its checking notice in the composer"
        );
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn removed_model_menu_stays_truthful_when_routes_disappear_and_restores_chip_focus(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let base = hull_runtime::catalog_models("openai").first().unwrap().id;
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    let selection = executor
        .block_on(runtime.seat_model_selection(target.project, target.seat))
        .unwrap();
    executor
        .block_on(runtime.request_seat_model_change(
            target.project,
            target.seat,
            selection.selection.revision,
            hull_core::SeatModelRoute::new("base").unwrap(),
        ))
        .unwrap();
    std::fs::remove_file(root.path().join("provider-routes.json")).unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| {
            !picker.is_loading()
                && picker
                    .choices()
                    .iter()
                    .any(|choice| choice.label == crate::model_picker::REMOVED_MODEL_LABEL)
        })
        .await;
    let chip = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model chip");
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| picker.open && !picker.is_loading())
        .await;
    assert_removed_model_menu(window);
    window.simulate_keystrokes("escape");
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
    });
    assert_model_chip_focused(window, &view);
    assert_reopens_by_keyboard(window, &view, &picker).await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

fn assert_model_load_error(
    window: &mut gpui::VisualTestContext,
    picker: &gpui::Entity<crate::model_picker::ModelPicker>,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            matches!(
                picker.read(cx).menu_status(),
                Some(crate::composer_pill::ModelMenuNotice::SelectionUnavailableWithRoutes)
            ),
            "a selection read failure with saved routes uses the inline retry state"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| {
                    snapshot.label().is_some_and(|label| {
                        label.starts_with("Can’t confirm the current model. Retry")
                    })
                })
        );
    });
    assert!(
        window
            .debug_bounds("model-choice-disabled-reason")
            .is_none(),
        "load error is not repeated below choices"
    );
}

#[gpui::test]
async fn model_menu_shows_retry_when_selection_cannot_load(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let base = hull_runtime::catalog_models("openai").first().unwrap().id;
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    let (harness, window) = test_cx.add_window_view(|window, cx| {
        let view = SeatView::new(
            data.host_data(),
            target,
            Some((data, seat_view)),
            window,
            cx,
        )
        .unwrap();
        SeatViewFocusHarness { view }
    });
    let view = window.update(|_, cx| harness.read(cx).view.clone());
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
    let chip = window.debug_bounds("model-menu-trigger-button").unwrap();
    window.simulate_click(chip.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open
                && matches!(
                    picker.menu_status(),
                    Some(crate::composer_pill::ModelMenuNotice::SelectionUnavailableWithRoutes)
                )
                && !picker.is_loading()
        })
        .await;
    assert_model_load_error(window, &picker);
    let retry = window
        .debug_bounds("model-selection-retry")
        .expect("retry button");
    window.simulate_click(retry.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open
                && matches!(
                    picker.menu_status(),
                    Some(crate::composer_pill::ModelMenuNotice::SelectionUnavailableWithRoutes)
                )
                && !picker.is_loading()
        })
        .await;
}

async fn select_discovered_model(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    model: &str,
) {
    window
        .condition(picker, |picker, _| {
            picker.open
                && picker.choices().iter().any(|choice| {
                    choice.label == crate::model_display::name(model)
                        && matches!(
                            &choice.target,
                            Some(crate::composer_pill::ModelChoiceTarget::Catalog { .. })
                        )
                })
        })
        .await;
    let target = window.update(|_, cx| {
        picker
            .read(cx)
            .choices()
            .into_iter()
            .find(|choice| choice.label == crate::model_display::name(model))
            .and_then(|choice| choice.target)
            .expect("discovered model choice")
    });
    window.update(|window, cx| picker.update(cx, |picker, cx| picker.select(target, window, cx)));
    wait_for_model_selection_applied(window, picker, model).await;
}

async fn select_catalog_model_for_remount(
    test_cx: &mut gpui::TestAppContext,
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat: hull_core::SeatView,
    model: &str,
) {
    let (view, window) = mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let trigger = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu chip");
    window.simulate_click(trigger.center(), Modifiers::default());
    select_discovered_model(window, &picker, model).await;
}

async fn assert_remounted_catalog_choices(
    test_cx: &mut gpui::TestAppContext,
    data: RuntimeProjectData,
    target: SeatViewTarget,
    seat: hull_core::SeatView,
    selected_model: &str,
) {
    let (view, window) = mount_catalog_view(test_cx, data, target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let trigger = window
        .debug_bounds("model-menu-trigger-button")
        .expect("model menu chip");
    window.simulate_click(trigger.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open
                && picker.choices().iter().any(|choice| {
                    choice.label == crate::model_display::name(selected_model)
                        && choice.selected
                        && matches!(
                            &choice.target,
                            Some(crate::composer_pill::ModelChoiceTarget::Catalog { .. })
                        )
                })
        })
        .await;
    let choices = window.update(|_, cx| picker.read(cx).choices());
    for model in ["mock-chat", "mock-chat-large", "mock-chat-mini"] {
        let matching = choices
            .iter()
            .filter(|choice| choice.label == crate::model_display::name(model))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 1, "model appears once: {model}");
        assert!(matches!(
            &matching[0].target,
            Some(crate::composer_pill::ModelChoiceTarget::Catalog { .. })
        ));
        assert_eq!(matching[0].selected, model == selected_model);
    }
    let first_available = choices
        .iter()
        .find(|choice| choice.heading.as_deref() == Some("OpenAI-compatible"))
        .expect("provider model group");
    assert_eq!(first_available.label, "Mock Chat");
}

#[gpui::test]
async fn remount_after_multiple_catalog_selections_keeps_offered_models_available_once(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (endpoint, stop_server, _requests, server) = mock_model_catalog_server(
        r#"{"object":"list","data":[{"id":"mock-chat","object":"model"},{"id":"mock-chat-large","object":"model"},{"id":"mock-chat-mini","object":"model"}]}"#,
    );
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, first_seat) = catalog_fixture(root.path(), &executor, "mock-chat");
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "primary",
            "routes": [{
                "id": "primary",
                "provider_id": "qa-local",
                "provider": "chat_completions",
                "endpoint": endpoint,
                "model": "mock-chat"
            }]
        })
        .to_string(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    select_catalog_model_for_remount(test_cx, data.clone(), target, first_seat, "mock-chat-large")
        .await;

    let seat = saved_catalog_seat(&runtime, &executor, target);
    select_catalog_model_for_remount(test_cx, data.clone(), target, seat, "mock-chat-mini").await;
    let seat = saved_catalog_seat(&runtime, &executor, target);
    assert_remounted_catalog_choices(test_cx, data, target, seat, "mock-chat-mini").await;
    stop_server.send(()).unwrap();
    server.join().unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

async fn assert_immediate_save_does_not_claim_next_turn(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
) {
    let before_refresh = window.update(|_, cx| picker.read(cx).notice());
    assert_ne!(
        before_refresh.as_deref(),
        Some(crate::model_picker::MODEL_SELECTION_SAVED_FOR_NEXT_TURN)
    );
    window.update(|_, cx| {
        picker.update(cx, |picker, cx| picker.refresh_after_change(cx));
    });
    window
        .condition(picker, |picker, _| !picker.is_loading())
        .await;
    let after_refresh = window.update(|_, cx| picker.read(cx).notice());
    assert_ne!(
        after_refresh.as_deref(),
        Some(crate::model_picker::MODEL_SELECTION_SAVED_FOR_NEXT_TURN),
        "an immediate model save does not claim a next-turn change"
    );
}

async fn wait_for_model_selection_applied(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    model: &str,
) {
    window
        .condition(picker, |picker, _| {
            !picker.is_loading()
                && picker.submission_blocker().is_none()
                && picker.label() == crate::model_display::name(model)
        })
        .await;
}

async fn generate_seat_model_test_turn(
    runtime: Runtime,
    target: SeatViewTarget,
    task: hull_core::TaskId,
    prompt: &'static str,
) -> Result<(), hull_runtime::RuntimeError> {
    runtime
        .generate_with_seat_model_selection(
            hull_core::RunId::new(),
            task,
            hull_core::Scope::new(target.project.expect("project seat target"), None, None)
                .expect("valid project scope"),
            target.seat,
            vec![hull_core::Message::new(
                hull_core::MessageId::new(),
                hull_core::Role::User,
                vec![hull_core::ContentBlock::Text {
                    text: prompt.to_owned(),
                }],
            )],
            Some(32),
            None,
        )
        .await
}

struct PendingModelFailureFixture {
    root: std::path::PathBuf,
    runtime: Runtime,
    target: SeatViewTarget,
    task: hull_core::TaskId,
    executor: tokio::runtime::Runtime,
    started: Arc<Notify>,
    release: Arc<Notify>,
}

fn pending_model_failure_fixture(
    root: &std::path::Path,
    executor: tokio::runtime::Runtime,
    started: Arc<Notify>,
    release: Arc<Notify>,
) -> (
    PendingModelFailureFixture,
    RuntimeProjectData,
    hull_core::SeatView,
) {
    let provider = Arc::new(
        ScriptedProvider::new(vec![text_turn("Hull replied")])
            .with_gate(started.clone(), release.clone()),
    );
    let (runtime, data, target, _, route_id) = scripted_model_fixture(root, &executor, provider);
    let project = target.project.expect("project seat target");
    let task = hull_core::TaskId::new();
    executor
        .block_on(runtime.create_task(project, task, "Notice failure".to_owned(), target.seat))
        .unwrap();
    executor
        .block_on(runtime.request_seat_model_change(
            project,
            target.seat,
            0,
            hull_core::SeatModelRoute::new(route_id.as_str()).unwrap(),
        ))
        .unwrap();
    let seat = saved_catalog_seat(&runtime, &executor, target);
    (
        PendingModelFailureFixture {
            root: root.to_owned(),
            runtime,
            target,
            task,
            executor,
            started,
            release,
        },
        data,
        seat,
    )
}

async fn assert_failed_model_change_notice(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
) {
    window
        .condition(picker, |picker, _| !picker.is_loading())
        .await;
    let notice = window.update(|_, cx| picker.read(cx).notice());
    assert!(
        notice
            .as_deref()
            .is_some_and(|notice| notice.starts_with("Couldn’t apply ")),
        "failed model change must replace the saved notice; got {notice:?}"
    );
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| snapshot
                    .label()
                    .is_some_and(|label| label.contains("Couldn’t apply ")))
        );
    });
}

async fn save_alternate_model_during_active_turn(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    fixture: &PendingModelFailureFixture,
) -> tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>> {
    let active_turn = fixture.executor.spawn(generate_seat_model_test_turn(
        fixture.runtime.clone(),
        fixture.target,
        fixture.task,
        "Hold the current route",
    ));
    fixture
        .executor
        .block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                fixture.started.notified(),
            )
            .await
        })
        .expect("the active provider turn starts");
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.select(
                crate::composer_pill::ModelChoiceTarget::Configured(
                    hull_core::SeatModelRoute::new("alternate-route").unwrap(),
                ),
                window,
                cx,
            );
        });
    });
    window
        .condition(picker, |picker, _| {
            picker.status.as_deref()
                == Some(crate::model_picker::MODEL_SELECTION_SAVED_FOR_NEXT_TURN)
        })
        .await;
    let project = fixture.target.project.expect("project seat target");
    assert!(
        fixture
            .executor
            .block_on(
                fixture
                    .runtime
                    .seat_model_selection(project, fixture.target.seat)
            )
            .unwrap()
            .selection
            .pending
            .is_some()
    );
    active_turn
}

async fn fail_pending_model_and_refresh_notice(
    window: &mut gpui::VisualTestContext,
    picker: &Entity<crate::model_picker::ModelPicker>,
    fixture: &PendingModelFailureFixture,
    active_turn: tokio::task::JoinHandle<Result<(), hull_runtime::RuntimeError>>,
) {
    std::fs::write(fixture.root.join("provider-routes.json"), r#"{"default_route":"scripted-route","routes":[{"id":"scripted-route","provider_id":"ollama","provider":"chat_completions","preset":"ollama","model":"fixture-model"}]}"#).unwrap();
    fixture
        .runtime
        .refresh_host_provider_routes(&fixture.root)
        .unwrap();
    fixture.release.notify_one();
    fixture.executor.block_on(active_turn).unwrap().unwrap();
    let failed_turn = fixture.executor.block_on(generate_seat_model_test_turn(
        fixture.runtime.clone(),
        fixture.target,
        fixture.task,
        "Reject the unavailable pending route",
    ));
    assert!(failed_turn.is_err());
    let project = fixture.target.project.expect("project seat target");
    assert!(
        fixture
            .executor
            .block_on(
                fixture
                    .runtime
                    .seat_model_selection(project, fixture.target.seat)
            )
            .unwrap()
            .selection
            .pending_failed
    );
    window.update(|_, cx| {
        picker.update(cx, |picker, cx| picker.refresh_after_change(cx));
    });
    assert_failed_model_change_notice(window, picker).await;
}

#[gpui::test]
async fn immediate_model_save_never_claims_next_turn(test_cx: &mut gpui::TestAppContext) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let provider = Arc::new(ScriptedProvider::new(vec![text_turn("Hull replied")]));
    let (runtime, data, target, seat_view, route_id) =
        scripted_model_fixture(root.path(), &executor, provider.clone());
    let (view, window) = mount_catalog_view(test_cx, data, target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let route_id = route_id.as_str().to_owned();
    window.update(|window, cx| {
        picker.update(cx, |picker, cx| {
            picker.select(
                crate::composer_pill::ModelChoiceTarget::Configured(hull_core::SeatModelRoute {
                    route_id,
                }),
                window,
                cx,
            );
        });
    });
    wait_for_model_selection_applied(window, &picker, "fixture-model").await;
    assert_immediate_save_does_not_claim_next_turn(window, &picker).await;
    window.update(|window, cx| view.update(cx, |view, cx| view.focus_composer(window, cx)));
    window.simulate_input("Hello Hull");
    window.update(|window, cx| window.draw(cx).clear(cx));
    let send = window
        .debug_bounds("seat-chat.send")
        .expect("Hull composer Send control");
    window.simulate_click(send.center(), Modifiers::default());
    window
        .condition(&view, |_, _| provider.request_count() == 1)
        .await;
    assert!(window.update(|_, cx| {
        picker.read(cx).notice().as_deref()
            != Some(crate::model_picker::MODEL_SELECTION_SAVED_FOR_NEXT_TURN)
    }));
    window
        .condition(&view, |view, _| {
            !view.composer_sending && matches!(&view.current_run, Ok(None))
        })
        .await;
    assert_eq!(provider.request_count(), 1);
    assert!(window.update(|_, cx| {
        let picker = picker.read(cx);
        picker.status.is_none()
            && picker.notice().as_deref()
                != Some(crate::model_picker::MODEL_SELECTION_SAVED_FOR_NEXT_TURN)
    }));
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn failed_pending_refresh_replaces_the_saved_model_notice(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (fixture, data, seat) =
        pending_model_failure_fixture(root.path(), executor, started, release);
    let (view, window) = mount_catalog_view(test_cx, data, fixture.target, seat);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    let active_turn = save_alternate_model_during_active_turn(window, &picker, &fixture).await;
    fail_pending_model_and_refresh_notice(window, &picker, &fixture, active_turn).await;
    fixture
        .executor
        .block_on(fixture.runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

#[gpui::test]
async fn selecting_provider_discovered_model_saves_it_for_the_seat(
    test_cx: &mut gpui::TestAppContext,
) {
    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let root = tempfile::tempdir().unwrap();
    let (endpoint, server) = offered_models_server();
    let base = "base-model";
    let candidate = "offered-model";
    let executor = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (runtime, data, target, seat_view) = catalog_fixture(root.path(), &executor, base);
    std::fs::write(
        root.path().join("provider-routes.json"),
        serde_json::json!({
            "default_route": "base",
            "routes": [{
                "id": "base",
                "provider_id": "fixture",
                "provider": "chat_completions",
                "endpoint": endpoint,
                "model": base
            }]
        })
        .to_string(),
    )
    .unwrap();
    runtime.refresh_host_provider_routes(root.path()).unwrap();
    let (view, window) = mount_catalog_view(test_cx, data, target, seat_view);
    let picker = window.update(|_, cx| view.read(cx).model_picker.clone().unwrap());
    window
        .condition(&picker, |picker, _| !picker.is_loading())
        .await;
    click_catalog_candidate(window, &picker, candidate).await;
    wait_for_model_selection_applied(window, &picker, candidate).await;
    assert_immediate_save_does_not_claim_next_turn(window, &picker).await;
    assert_model_chip_focused(window, &view);
    assert_reopens_by_keyboard(window, &view, &picker).await;
    let selection = executor
        .block_on(runtime.seat_model_selection(target.project.unwrap(), target.seat))
        .unwrap();
    assert!(
        matches!(selection.current_route, hull_runtime::SeatModelRouteStatus::Configured { ref model, .. } if model == candidate)
    );
    server.join().unwrap();
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}
