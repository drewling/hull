use super::*;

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
        runtime
            .request_seat_model_change(None, host, alternate.clone())
            .await
            .unwrap();
        let project = target.project.unwrap();
        runtime
            .request_seat_model_change(project, target.seat, alternate.clone())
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
async fn late_catalog_response_does_not_replace_the_new_seat(test_cx: &mut gpui::TestAppContext) {
    use std::io::{BufRead, Write};
    use std::net::TcpListener;

    test_cx.executor().allow_parking();
    test_cx.update(crate::theme::init_test_app);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let (started, first_started) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let server = std::thread::spawn(move || {
        let next_request = || loop {
            let (socket, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut reader = std::io::BufReader::new(socket);
            if reader.read_line(&mut request).unwrap() == 0 {
                continue;
            }
            assert!(request.starts_with("GET /v1/models"));
            break reader.into_inner();
        };
        let mut old = next_request();
        started.send(()).unwrap();
        let mut current = next_request();
        let body = r#"{"data":[{"id":"current-model"}]}"#;
        write!(current, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        released.blocking_recv().unwrap();
        let body = r#"{"data":[{"id":"obsolete-model"}]}"#;
        if let Err(error) = write!(
            old,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ) {
            assert!(
                matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                ),
                "writing the canceled catalog response failed: {error:?}"
            );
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
    first_started
        .await
        .expect("first discovery reaches the provider fixture");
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

fn assert_model_load_error(
    window: &mut gpui::VisualTestContext,
    picker: &gpui::Entity<crate::model_picker::ModelPicker>,
) {
    window.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
        window.draw(cx).clear(cx);
        assert!(
            matches!(picker.read(cx).menu_status(), Some((_, true))),
            "a selection read failure shows an error with a retry row"
        );
        assert!(
            gpui_kit::base::test_support::snapshots(window)
                .iter()
                .any(|snapshot| { snapshot.label() == Some("Retry") })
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
            picker.open && matches!(picker.menu_status(), Some((_, true))) && !picker.is_loading()
        })
        .await;
    assert_model_load_error(window, &picker);
    let retry = window
        .debug_bounds("model-selection-retry")
        .expect("retry button");
    window.simulate_click(retry.center(), Modifiers::default());
    window
        .condition(&picker, |picker, _| {
            picker.open && matches!(picker.menu_status(), Some((_, true))) && !picker.is_loading()
        })
        .await;
}
