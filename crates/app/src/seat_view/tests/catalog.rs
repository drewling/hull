use super::*;

#[gpui::test]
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
            .send_seat_message(
                host_target,
                None,
                "Host message".into(),
                host_run,
                Vec::new(),
                false,
            )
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
            .send_seat_message(
                seat_view,
                "Seat message".into(),
                seat_run,
                Vec::new(),
                false,
            )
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
        let body = r#"{"data":[{"id":"base-model","display_name":"Current name"}]}"#;
        write!(current, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        released.blocking_recv().unwrap();
        let body = r#"{"data":[{"id":"base-model","display_name":"Obsolete name"}]}"#;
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
    // The menu names a model from its identifier, so the catalog entry shows which reply landed.
    let listed = |picker: &crate::model_picker::ModelPicker| {
        picker
            .selected_model()
            .and_then(|model| model.display_name.clone())
    };
    window
        .condition(&picker, move |picker, _| {
            listed(picker).as_deref() == Some("Current name")
        })
        .await;
    release.send(()).unwrap();
    server.join().unwrap();
    window.run_until_parked();
    window.update(|_, cx| {
        assert_eq!(listed(picker.read(cx)).as_deref(), Some("Current name"));
    });
    executor
        .block_on(runtime.shutdown(ShutdownMode::Drain))
        .unwrap();
}

pub(crate) fn mount_catalog_view(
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
        .pop()
        .unwrap();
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
